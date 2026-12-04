use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use axum::extract::ws::{CloseFrame, Message as AxumMsg, WebSocket, WebSocketUpgrade};
use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use serde_json::json;
use tokio::sync::{Mutex, mpsc};
use tokio_tungstenite::Connector;
use tokio_tungstenite::tungstenite::Message as TungMsg;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use tracing::{debug, info, warn};

use crate::policy::{ClientTextAction, ServerTextAction};
use crate::server::AppState;
use crate::session::ActiveSession;
use crate::tls::{TlsPolicy, build_client_config};

const MAX_WS_BYTES: usize = 64 << 20;
const STATS_INTERVAL: Duration = Duration::from_secs(5);
const MAX_PENDING_PINGS: usize = 64;

const CLOSE_SESSION_ENDED: u16 = 4410;
const CLOSE_UPSTREAM_FAILED: u16 = 4402;
const CLOSE_REPLACED: u16 = 4409;

#[derive(Debug, Deserialize)]
pub struct WsQuery {
    pub session: Option<String>,
}

pub async fn ws_handler(
    ws: WebSocketUpgrade,
    Query(query): Query<WsQuery>,
    State(state): State<Arc<AppState>>,
) -> Response {
    let Some(token) = query
        .session
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return (StatusCode::UNAUTHORIZED, "Missing session token").into_response();
    };

    let Some(session) = state.sessions.get_by_token(token).await else {
        return (StatusCode::UNAUTHORIZED, "Invalid or expired session token").into_response();
    };

    ws.max_message_size(MAX_WS_BYTES)
        .on_upgrade(move |socket| handle_ws(socket, session))
}

async fn handle_ws(socket: WebSocket, session: Arc<ActiveSession>) {
    let (ws_id, ws_cancel) = session.attach_ws().await;
    let session_id = session.session_id.clone();
    let mut session_metrics = SessionGuard::new();
    info!(
        session_id = %session_id,
        user = %session.username,
        connection_id = %session.connection_id,
        upstream = %session.upstream.ws_url(),
        "Browser WebSocket connected to molcajete-voxl"
    );

    let (mut browser_tx, mut browser_rx) = socket.split();

    let connect_started = Instant::now();
    let upstream_stream = match connect_upstream(&session).await {
        Ok(stream) => {
            metrics::histogram!("molcajete_voxl_upstream_connect_seconds", "outcome" => "ok")
                .record(connect_started.elapsed().as_secs_f64());
            stream
        }
        Err(reason) => {
            metrics::histogram!("molcajete_voxl_upstream_connect_seconds", "outcome" => "error")
                .record(connect_started.elapsed().as_secs_f64());
            session_metrics.set_outcome("upstream_failed");
            warn!(session_id = %session_id, error = %reason, "Failed to connect upstream voxl WebSocket");
            let truncated: String = reason.chars().take(120).collect();
            let _ = browser_tx
                .send(AxumMsg::Close(Some(CloseFrame {
                    code: CLOSE_UPSTREAM_FAILED,
                    reason: truncated.into(),
                })))
                .await;
            session.detach_ws(ws_id).await;
            return;
        }
    };

    let (mut up_tx, mut up_rx) = upstream_stream.split();

    let bytes_to_browser = Arc::new(AtomicU64::new(0));
    let bytes_to_host = Arc::new(AtomicU64::new(0));
    let pending_pings = Arc::new(Mutex::new(VecDeque::<(u64, Instant)>::new()));
    let latest_rtt_tenths_ms = Arc::new(AtomicU64::new(u64::MAX));

    let (to_browser_tx, mut to_browser_rx) = mpsc::channel::<AxumMsg>(256);

    // Browser writer task
    let browser_writer = tokio::spawn(async move {
        while let Some(msg) = to_browser_rx.recv().await {
            if browser_tx.send(msg).await.is_err() {
                break;
            }
        }
        let _ = browser_tx.close().await;
    });

    // Periodic stats emitter for molcajete:plugin:stats bridge
    let stats_tx = to_browser_tx.clone();
    let stats_cancel = ws_cancel.clone();
    let b2b_stats = Arc::clone(&bytes_to_browser);
    let b2h_stats = Arc::clone(&bytes_to_host);
    let rtt_stats = Arc::clone(&latest_rtt_tenths_ms);
    let stats_task = tokio::spawn(async move {
        let mut interval = tokio::time::interval(STATS_INTERVAL);
        interval.tick().await;
        loop {
            tokio::select! {
                _ = stats_cancel.cancelled() => break,
                _ = interval.tick() => {
                    let raw_rtt = rtt_stats.load(Ordering::Relaxed);
                    let rtt_ms = (raw_rtt != u64::MAX).then_some((raw_rtt as f64) / 10.0);
                    let payload = json!({
                        "t": "molcajete_stats",
                        "rttMs": rtt_ms,
                        "bytesToBrowser": b2b_stats.load(Ordering::Relaxed),
                        "bytesToHost": b2h_stats.load(Ordering::Relaxed),
                    })
                    .to_string();
                    if stats_tx.try_send(AxumMsg::Text(payload.into())).is_err() {
                        debug!("dropping stats message under backpressure");
                    }
                }
            }
        }
    });

    // Upstream -> Browser loop
    let u2b_session = Arc::clone(&session);
    let u2b_cancel = ws_cancel.clone();
    let u2b_tx = to_browser_tx.clone();
    let u2b_bytes = Arc::clone(&bytes_to_browser);
    let u2b_pings = Arc::clone(&pending_pings);
    let u2b_task = tokio::spawn(async move {
        while let Some(item) = tokio::select! {
            _ = u2b_cancel.cancelled() => None,
            next = up_rx.next() => next,
        } {
            let msg = match item {
                Ok(m) => m,
                Err(e) => {
                    debug!(error = %e, "upstream voxl WebSocket read error");
                    break;
                }
            };

            match msg {
                TungMsg::Text(text) => {
                    let s = text.as_str();
                    match u2b_session.policy.filter_server_text(s) {
                        ServerTextAction::Forward => {
                            let len = s.len() as u64;
                            u2b_bytes.fetch_add(len, Ordering::Relaxed);
                            metrics::counter!(
                                "molcajete_voxl_relayed_bytes_total",
                                "direction" => "to_browser"
                            )
                            .increment(len);
                            metrics::counter!(
                                "molcajete_voxl_ws_messages_total",
                                "direction" => "to_browser",
                                "kind" => "text"
                            )
                            .increment(1);
                            if u2b_tx
                                .send(AxumMsg::Text(s.to_owned().into()))
                                .await
                                .is_err()
                            {
                                break;
                            }
                        }
                        ServerTextAction::Rewrite(rewritten) => {
                            let len = rewritten.len() as u64;
                            u2b_bytes.fetch_add(len, Ordering::Relaxed);
                            metrics::counter!(
                                "molcajete_voxl_relayed_bytes_total",
                                "direction" => "to_browser"
                            )
                            .increment(len);
                            metrics::counter!(
                                "molcajete_voxl_ws_messages_total",
                                "direction" => "to_browser",
                                "kind" => "text"
                            )
                            .increment(1);
                            if u2b_tx.send(AxumMsg::Text(rewritten.into())).await.is_err() {
                                break;
                            }
                        }
                        ServerTextAction::Ping(seq) => {
                            {
                                let mut pings = u2b_pings.lock().await;
                                if pings.len() >= MAX_PENDING_PINGS {
                                    pings.pop_front();
                                }
                                pings.push_back((seq, Instant::now()));
                            }
                            let len = s.len() as u64;
                            u2b_bytes.fetch_add(len, Ordering::Relaxed);
                            metrics::counter!(
                                "molcajete_voxl_relayed_bytes_total",
                                "direction" => "to_browser"
                            )
                            .increment(len);
                            metrics::counter!(
                                "molcajete_voxl_ws_messages_total",
                                "direction" => "to_browser",
                                "kind" => "text"
                            )
                            .increment(1);
                            if u2b_tx
                                .send(AxumMsg::Text(s.to_owned().into()))
                                .await
                                .is_err()
                            {
                                break;
                            }
                        }
                        ServerTextAction::Drop => {}
                    }
                }
                TungMsg::Binary(bytes) => {
                    if u2b_session.policy.filter_server_binary(&bytes) {
                        let len = bytes.len() as u64;
                        u2b_bytes.fetch_add(len, Ordering::Relaxed);
                        metrics::counter!(
                            "molcajete_voxl_relayed_bytes_total",
                            "direction" => "to_browser"
                        )
                        .increment(len);
                        metrics::counter!(
                            "molcajete_voxl_ws_messages_total",
                            "direction" => "to_browser",
                            "kind" => "binary"
                        )
                        .increment(1);
                        if u2b_tx.send(AxumMsg::Binary(bytes)).await.is_err() {
                            break;
                        }
                    }
                }
                TungMsg::Ping(data) => {
                    if u2b_tx.send(AxumMsg::Ping(data)).await.is_err() {
                        break;
                    }
                }
                TungMsg::Pong(_) => {}
                TungMsg::Close(_) => break,
                TungMsg::Frame(_) => {}
            }
        }
    });

    // Browser -> Upstream loop
    let b2u_session = Arc::clone(&session);
    let b2u_cancel = ws_cancel.clone();
    let b2u_bytes = Arc::clone(&bytes_to_host);
    let b2u_pings = Arc::clone(&pending_pings);
    let b2u_rtt = Arc::clone(&latest_rtt_tenths_ms);
    let b2u_task = tokio::spawn(async move {
        while let Some(item) = tokio::select! {
            _ = b2u_cancel.cancelled() => None,
            next = browser_rx.next() => next,
        } {
            let msg = match item {
                Ok(m) => m,
                Err(e) => {
                    debug!(error = %e, "browser WebSocket read error");
                    break;
                }
            };

            b2u_session.touch().await;

            match msg {
                AxumMsg::Text(text) => {
                    let s = text.as_str();
                    match b2u_session.policy.filter_client_text(s) {
                        ClientTextAction::Forward { pong_seq } => {
                            if let Some(seq) = pong_seq {
                                let mut pings = b2u_pings.lock().await;
                                while let Some(&(front_seq, sent_at)) = pings.front() {
                                    if front_seq < seq {
                                        pings.pop_front();
                                    } else if front_seq == seq {
                                        let elapsed = sent_at.elapsed();
                                        let tenths =
                                            (elapsed.as_secs_f64() * 10000.0).round() as u64;
                                        b2u_rtt.store(tenths, Ordering::Relaxed);
                                        metrics::histogram!("molcajete_voxl_rtt_seconds")
                                            .record(elapsed.as_secs_f64());
                                        pings.pop_front();
                                        break;
                                    } else {
                                        break;
                                    }
                                }
                            }
                            let len = s.len() as u64;
                            b2u_bytes.fetch_add(len, Ordering::Relaxed);
                            metrics::counter!(
                                "molcajete_voxl_relayed_bytes_total",
                                "direction" => "to_host"
                            )
                            .increment(len);
                            metrics::counter!(
                                "molcajete_voxl_ws_messages_total",
                                "direction" => "to_host",
                                "kind" => "text"
                            )
                            .increment(1);
                            if up_tx
                                .send(TungMsg::Text(s.to_owned().into()))
                                .await
                                .is_err()
                            {
                                break;
                            }
                        }
                        ClientTextAction::Drop => {}
                    }
                }
                AxumMsg::Binary(bytes) => {
                    if b2u_session.policy.filter_client_binary(&bytes) {
                        let len = bytes.len() as u64;
                        b2u_bytes.fetch_add(len, Ordering::Relaxed);
                        metrics::counter!(
                            "molcajete_voxl_relayed_bytes_total",
                            "direction" => "to_host"
                        )
                        .increment(len);
                        metrics::counter!(
                            "molcajete_voxl_ws_messages_total",
                            "direction" => "to_host",
                            "kind" => "binary"
                        )
                        .increment(1);
                        if up_tx.send(TungMsg::Binary(bytes)).await.is_err() {
                            break;
                        }
                    }
                }
                AxumMsg::Ping(data) => {
                    if up_tx.send(TungMsg::Ping(data)).await.is_err() {
                        break;
                    }
                }
                AxumMsg::Pong(_) => {}
                AxumMsg::Close(_) => break,
            }
        }
        let _ = up_tx.close().await;
    });

    let mut u2b_handle = u2b_task;
    let mut b2u_handle = b2u_task;
    tokio::select! {
        _ = ws_cancel.cancelled() => {
            let close_frame = if session.cancel.is_cancelled() {
                CloseFrame {
                    code: CLOSE_SESSION_ENDED,
                    reason: "Session ended".into(),
                }
            } else {
                CloseFrame {
                    code: CLOSE_REPLACED,
                    reason: "Replaced by newer connection".into(),
                }
            };
            let _ = to_browser_tx.send(AxumMsg::Close(Some(close_frame))).await;
        }
        _ = &mut u2b_handle => {}
        _ = &mut b2u_handle => {}
    }

    ws_cancel.cancel();
    stats_task.abort();
    u2b_handle.abort();
    b2u_handle.abort();
    drop(to_browser_tx);
    let _ = browser_writer.await;

    session.detach_ws(ws_id).await;
    info!(session_id = %session_id, "Browser WebSocket disconnected from molcajete-voxl");
}

type UpstreamStream =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

async fn connect_upstream(session: &ActiveSession) -> Result<UpstreamStream, String> {
    let url = session.upstream.ws_url();
    let mut req = url
        .as_str()
        .into_client_request()
        .map_err(|e| format!("invalid upstream WS URL: {e}"))?;

    session.upstream.apply_upstream_headers(req.headers_mut());

    let ws_cfg = WebSocketConfig::default()
        .max_message_size(Some(MAX_WS_BYTES))
        .max_frame_size(Some(MAX_WS_BYTES));

    let connector = match session.upstream.tls_policy {
        TlsPolicy::System => Connector::Plain, // overridden below for https
        TlsPolicy::PinnedSha256(_) | TlsPolicy::Insecure => Connector::Plain,
    };
    let connector = match session.upstream.scheme {
        crate::upstream::Scheme::Http => connector,
        crate::upstream::Scheme::Https => {
            let tls_cfg = build_client_config(&session.upstream.tls_policy)
                .map_err(|e| format!("TLS config error: {e}"))?;
            Connector::Rustls(tls_cfg)
        }
    };

    let (stream, _) =
        tokio_tungstenite::connect_async_tls_with_config(req, Some(ws_cfg), false, Some(connector))
            .await
            .map_err(|e| format!("{e}"))?;
    Ok(stream)
}

struct SessionGuard {
    started_at: Instant,
    outcome: &'static str,
}

impl SessionGuard {
    fn new() -> Self {
        metrics::gauge!("molcajete_voxl_sessions_active").increment(1.0);
        Self {
            started_at: Instant::now(),
            outcome: "closed",
        }
    }

    fn set_outcome(&mut self, outcome: &'static str) {
        self.outcome = outcome;
    }
}

impl Drop for SessionGuard {
    fn drop(&mut self) {
        metrics::gauge!("molcajete_voxl_sessions_active").decrement(1.0);
        metrics::counter!("molcajete_voxl_sessions_total", "outcome" => self.outcome).increment(1);
        metrics::histogram!("molcajete_voxl_session_duration_seconds")
            .record(self.started_at.elapsed().as_secs_f64());
    }
}
