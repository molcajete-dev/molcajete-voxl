#![allow(clippy::unwrap_used)]

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::extract::ws::{Message as AxumMsg, WebSocket, WebSocketUpgrade};
use axum::extract::{RawQuery, Request, State};
use axum::http::header::{AUTHORIZATION, CACHE_CONTROL, CONTENT_TYPE, HOST, ORIGIN};
use axum::http::{HeaderMap, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use futures_util::{SinkExt, StreamExt};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::net::TcpListener;
use tokio::sync::Mutex;
use tokio_rustls::TlsAcceptor;
use tokio_tungstenite::tungstenite::Message as TungMsg;
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;
use tower::ServiceExt;

use molcajete_voxl::server::{AppState, build_router};
use molcajete_voxl::tls::install_default_crypto_provider;

#[derive(Clone)]
struct MockVoxlState {
    expected_auth: Option<String>,
    received_ws_text: Arc<Mutex<Vec<String>>>,
    received_ws_bin: Arc<Mutex<Vec<Vec<u8>>>>,
    seen_file_reqs: Arc<Mutex<Vec<SeenFileReq>>>,
    emit_media_burst: bool,
}

#[derive(Debug, Clone)]
struct SeenFileReq {
    path: String,
    query: Option<String>,
    upload_hdr: Option<String>,
    drop_batch_hdr: Option<String>,
    body: Vec<u8>,
}

impl MockVoxlState {
    fn new(expected_auth: Option<&str>, emit_media_burst: bool) -> Arc<Self> {
        Arc::new(Self {
            expected_auth: expected_auth.map(str::to_string),
            received_ws_text: Arc::new(Mutex::new(Vec::new())),
            received_ws_bin: Arc::new(Mutex::new(Vec::new())),
            seen_file_reqs: Arc::new(Mutex::new(Vec::new())),
            emit_media_burst,
        })
    }
}

async fn mock_origin_and_auth(
    State(st): State<Arc<MockVoxlState>>,
    req: Request,
    next: Next,
) -> Response {
    if req.headers().contains_key(ORIGIN) {
        return (StatusCode::FORBIDDEN, "unexpected Origin header").into_response();
    }
    if req.uri().path() == "/healthz" {
        return next.run(req).await;
    }
    if let Some(expected) = st.expected_auth.as_deref() {
        let got = req
            .headers()
            .get(AUTHORIZATION)
            .and_then(|v| v.to_str().ok());
        if got != Some(expected) {
            return (StatusCode::UNAUTHORIZED, "unauthorized").into_response();
        }
    }
    next.run(req).await
}

async fn mock_healthz() -> &'static str {
    "ok"
}

async fn mock_stats() -> Response {
    (
        [(CONTENT_TYPE, "application/json")],
        json!({ "clients": [{ "id": 1 }], "target_kbps": 15000 }).to_string(),
    )
        .into_response()
}

async fn mock_ws(ws: WebSocketUpgrade, State(st): State<Arc<MockVoxlState>>) -> Response {
    ws.on_upgrade(move |sock| handle_mock_ws(sock, st))
}

async fn handle_mock_ws(mut sock: WebSocket, st: Arc<MockVoxlState>) {
    let hello = json!({
        "t": "hello",
        "w": 1280,
        "h": 720,
        "os": "linux",
        "audio": true,
        "mic": true,
        "resize": { "scale": 1.0 },
        "displays": { "selected": 1, "available": [{ "id": 1, "name": "D1" }, { "id": 2, "name": "D2" }] },
        "files": { "drop": true, "upload": true, "download": true, "dir": "Downloads" },
        "encoder": "videotoolbox"
    });
    let _ = sock.send(AxumMsg::Text(hello.to_string().into())).await;
    let _ = sock
        .send(AxumMsg::Text(
            json!({ "t": "ping", "s": 77 }).to_string().into(),
        ))
        .await;

    if st.emit_media_burst {
        // Video (0x01), Audio (0x02), Cursor (0x03), Clipboard image (0x04), Clipboard text
        let _ = sock
            .send(AxumMsg::Binary(vec![0x01, 0x01, 0, 0, 0, 1].into()))
            .await;
        let _ = sock
            .send(AxumMsg::Binary(vec![0x02, 0xaa, 0xbb].into()))
            .await;
        let _ = sock
            .send(AxumMsg::Binary(vec![0x03, 0x10, 0x20].into()))
            .await;
        let _ = sock
            .send(AxumMsg::Binary(vec![0x04, 0x89, 0x50].into()))
            .await;
        let _ = sock
            .send(AxumMsg::Text(
                json!({ "t": "clip", "d": "secret-from-host" })
                    .to_string()
                    .into(),
            ))
            .await;
        let _ = sock
            .send(AxumMsg::Text(
                json!({ "t": "mic", "on": true }).to_string().into(),
            ))
            .await;
    }

    while let Some(Ok(msg)) = sock.next().await {
        match msg {
            AxumMsg::Text(t) => st.received_ws_text.lock().await.push(t.to_string()),
            AxumMsg::Binary(b) => st.received_ws_bin.lock().await.push(b.to_vec()),
            AxumMsg::Close(_) => break,
            _ => {}
        }
    }
}

async fn mock_files_handler(
    State(st): State<Arc<MockVoxlState>>,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
    req: Request,
) -> Response {
    let path = req.uri().path().to_string();
    let body = axum::body::to_bytes(req.into_body(), 1024 * 1024)
        .await
        .unwrap()
        .to_vec();
    st.seen_file_reqs.lock().await.push(SeenFileReq {
        path: path.clone(),
        query,
        upload_hdr: headers
            .get("x-voxl-upload")
            .and_then(|v| v.to_str().ok())
            .map(str::to_string),
        drop_batch_hdr: headers
            .get("x-voxl-drop-batch")
            .and_then(|v| v.to_str().ok())
            .map(str::to_string),
        body,
    });

    match path.as_str() {
        "/files/list" => (
            [(CONTENT_TYPE, "application/json")],
            json!({ "path": "Downloads", "entries": [] }).to_string(),
        )
            .into_response(),
        "/files/download" => (
            [(CONTENT_TYPE, "application/octet-stream")],
            b"downloaded-payload".as_slice(),
        )
            .into_response(),
        "/files/upload" => (
            [(CONTENT_TYPE, "application/json")],
            json!({ "path": "Downloads/test.txt", "dropReceipt": "rcpt-1" }).to_string(),
        )
            .into_response(),
        "/files/drop/start" => (
            [(CONTENT_TYPE, "application/json")],
            json!({ "batch": "batch-1" }).to_string(),
        )
            .into_response(),
        "/files/drop" => (
            [(CONTENT_TYPE, "application/json")],
            json!({ "dropped": true }).to_string(),
        )
            .into_response(),
        _ => StatusCode::NOT_FOUND.into_response(),
    }
}

fn mock_voxl_router(st: Arc<MockVoxlState>) -> Router {
    Router::new()
        .route("/healthz", get(mock_healthz))
        .route("/stats", get(mock_stats))
        .route("/ws", get(mock_ws))
        .route("/files/list", get(mock_files_handler))
        .route("/files/download", get(mock_files_handler))
        .route("/files/upload", put(mock_files_handler))
        .route("/files/drop/start", post(mock_files_handler))
        .route("/files/drop", post(mock_files_handler))
        .layer(middleware::from_fn_with_state(
            Arc::clone(&st),
            mock_origin_and_auth,
        ))
        .with_state(st)
}

async fn spawn_mock_voxl(st: Arc<MockVoxlState>) -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = mock_voxl_router(st);
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    addr
}

async fn spawn_plugin(secret: Option<&str>) -> (SocketAddr, Arc<AppState>) {
    let state = AppState::new(secret.map(str::to_string));
    let app = build_router(Arc::clone(&state));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (addr, state)
}

async fn create_session_via_http(
    plugin_addr: SocketAddr,
    session_id: &str,
    parameters: Value,
    restrictions: Value,
) -> (String, String) {
    let client = reqwest::Client::new();
    let resp = client
        .post(format!("http://{plugin_addr}/internal/sessions"))
        .json(&json!({
            "sessionId": session_id,
            "user": { "id": "u-1", "username": "alice" },
            "connection": {
                "id": "conn-1",
                "name": "Dev VM",
                "protocol": "voxl",
                "parameters": parameters,
            },
            "restrictions": restrictions,
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body: Value = resp.json().await.unwrap();
    (
        body["token"].as_str().unwrap().to_string(),
        body["clientPath"].as_str().unwrap().to_string(),
    )
}

#[tokio::test]
async fn manifest_assets_and_shared_secret_work() {
    install_default_crypto_provider();
    let state = AppState::new(Some("plugin-secret".into()));
    let app = build_router(state);

    let unauth = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/manifest.json")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);

    let ok = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/manifest.json")
                .header(AUTHORIZATION, "Bearer plugin-secret")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(ok.status(), StatusCode::OK);
    let manifest: Value =
        serde_json::from_slice(&ok.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(manifest["apiVersion"], 1);
    assert_eq!(manifest["id"], "voxl");
    assert_eq!(manifest["protocols"][0]["id"], "voxl");
    assert_eq!(
        manifest["protocols"][0]["secretParameters"],
        json!(["password"])
    );
    let allow = manifest["protocols"][0]["client"]["iframeAllow"]
        .as_array()
        .unwrap();
    assert!(allow.iter().any(|v| v == "microphone"));

    for (path, expected_mime, expect_no_store) in [
        ("/client/index.html", "text/html", true),
        ("/client/client.js", "text/javascript", false),
        ("/client/worker.js", "text/javascript", false),
        ("/client/audio.js", "text/javascript", false),
        ("/client/mic.js", "text/javascript", false),
    ] {
        let resp = app
            .clone()
            .oneshot(Request::builder().uri(path).body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK, "asset {path}");
        let ct = resp.headers().get(CONTENT_TYPE).unwrap().to_str().unwrap();
        assert!(
            ct.contains(expected_mime)
                || (expected_mime == "text/javascript" && ct.contains("javascript")),
            "unexpected content-type for {path}: {ct}"
        );
        if expect_no_store {
            assert_eq!(resp.headers().get(CACHE_CONTROL).unwrap(), "no-store");
        }
    }
}

#[tokio::test]
async fn setup_action_test_connection_handles_success_auth_failure_and_unreachable() {
    install_default_crypto_provider();
    let mock_st = MockVoxlState::new(Some("Bearer voxl-pass"), false);
    let mock_addr = spawn_mock_voxl(mock_st).await;
    let (plugin_addr, _) = spawn_plugin(None).await;

    let client = reqwest::Client::new();
    let ok_resp: Value = client
        .post(format!(
            "http://{plugin_addr}/internal/actions/test-connection"
        ))
        .json(&json!({
            "protocol": "voxl",
            "parameters": {
                "hostname": mock_addr.ip().to_string(),
                "port": mock_addr.port().to_string(),
                "password": "voxl-pass",
            }
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(ok_resp["status"], "completed");

    let bad_auth: Value = client
        .post(format!(
            "http://{plugin_addr}/internal/actions/test-connection"
        ))
        .json(&json!({
            "protocol": "voxl",
            "parameters": {
                "hostname": mock_addr.ip().to_string(),
                "port": mock_addr.port().to_string(),
                "password": "wrong",
            }
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(bad_auth["status"], "failed");
    assert!(bad_auth["message"].as_str().unwrap().contains("401"));

    let closed_resp: Value = client
        .post(format!(
            "http://{plugin_addr}/internal/actions/test-connection"
        ))
        .json(&json!({
            "protocol": "voxl",
            "parameters": {
                "hostname": "127.0.0.1",
                "port": "1",
            }
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(closed_resp["status"], "failed");
}

#[tokio::test]
async fn ws_relay_preserves_unknown_fields_tracks_stats_and_disconnects_on_delete() {
    install_default_crypto_provider();
    let mock_st = MockVoxlState::new(Some("Bearer secret-1"), true);
    let mock_addr = spawn_mock_voxl(Arc::clone(&mock_st)).await;
    let (plugin_addr, _) = spawn_plugin(None).await;

    let (token, client_path) = create_session_via_http(
        plugin_addr,
        "sess-full",
        json!({
            "hostname": mock_addr.ip().to_string(),
            "port": mock_addr.port().to_string(),
            "password": "secret-1",
            "audio": "true",
            "microphone": "true",
            "dynamic-resize": "true",
            "file-transfer": "both",
            "present-mode": "canvas",
        }),
        json!({ "readOnly": false, "disableCopy": false, "disablePaste": false }),
    )
    .await;
    assert!(client_path.contains("present=canvas"));

    let (mut ws, _) =
        tokio_tungstenite::connect_async(format!("ws://{plugin_addr}/ws?session={token}"))
            .await
            .unwrap();

    // Expect hello (preserving unknown "encoder": "videotoolbox"), ping, and all 4 binary frames + clip + mic
    let mut saw_hello = false;
    let mut saw_video = false;
    let mut saw_audio = false;
    let mut saw_cursor = false;
    let mut saw_clip_img = false;
    let mut saw_clip_txt = false;

    for _ in 0..10 {
        let msg = tokio::time::timeout(Duration::from_secs(2), ws.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        match msg {
            TungMsg::Text(t) => {
                let v: Value = serde_json::from_str(t.as_str()).unwrap();
                match v["t"].as_str().unwrap() {
                    "hello" => {
                        saw_hello = true;
                        assert_eq!(v["encoder"], "videotoolbox");
                        assert_eq!(v["molcajete"]["presentMode"], "canvas");
                        assert_eq!(v["audio"], true);
                        assert_eq!(v["mic"], true);
                    }
                    "ping" => {
                        ws.send(TungMsg::Text(format!("po,{}", v["s"]).into()))
                            .await
                            .unwrap();
                    }
                    "clip" => {
                        saw_clip_txt = true;
                        assert_eq!(v["d"], "secret-from-host");
                    }
                    _ => {}
                }
            }
            TungMsg::Binary(b) => match b[0] {
                0x01 => saw_video = true,
                0x02 => saw_audio = true,
                0x03 => saw_cursor = true,
                0x04 => saw_clip_img = true,
                _ => {}
            },
            _ => {}
        }
        if saw_hello && saw_video && saw_audio && saw_cursor && saw_clip_img && saw_clip_txt {
            break;
        }
    }
    assert!(saw_hello && saw_video && saw_audio && saw_cursor && saw_clip_img && saw_clip_txt);

    // Send input and verify upstream receives it
    ws.send(TungMsg::Text("m,100,200".into())).await.unwrap();
    ws.send(TungMsg::Binary(vec![0x11, 0x01, 0x02].into()))
        .await
        .unwrap();

    // Wait for periodic molcajete_stats message (5s interval)
    let stats_msg = tokio::time::timeout(Duration::from_secs(7), async {
        loop {
            if let Some(Ok(TungMsg::Text(t))) = ws.next().await
                && let Ok(v) = serde_json::from_str::<Value>(t.as_str())
                && v["t"] == "molcajete_stats"
            {
                return v;
            }
        }
    })
    .await
    .unwrap();
    assert!(stats_msg["bytesToBrowser"].as_u64().unwrap() > 0);
    assert!(stats_msg["bytesToHost"].as_u64().unwrap() > 0);
    assert!(stats_msg["rttMs"].is_number());

    // End session via DELETE /internal/sessions/{id} -> closes WS with 4410
    let del_resp = reqwest::Client::new()
        .delete(format!("http://{plugin_addr}/internal/sessions/sess-full"))
        .send()
        .await
        .unwrap();
    assert_eq!(del_resp.status(), StatusCode::NO_CONTENT);

    let close_msg = tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            match ws.next().await {
                Some(Ok(TungMsg::Close(frame))) => return frame,
                Some(Ok(_)) => continue,
                other => panic!("expected close frame, got {other:?}"),
            }
        }
    })
    .await
    .unwrap();
    assert_eq!(close_msg.unwrap().code, CloseCode::Library(4410));

    // Subsequent WS and /files/list fail with 401
    let ws_err =
        tokio_tungstenite::connect_async(format!("ws://{plugin_addr}/ws?session={token}")).await;
    assert!(ws_err.is_err());

    let files_resp = reqwest::Client::new()
        .get(format!("http://{plugin_addr}/files/list?session={token}"))
        .send()
        .await
        .unwrap();
    assert_eq!(files_resp.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn enforces_read_only_clipboard_media_and_file_policies_end_to_end() {
    install_default_crypto_provider();
    let mock_st = MockVoxlState::new(Some("Bearer pw"), true);
    let mock_addr = spawn_mock_voxl(Arc::clone(&mock_st)).await;
    let (plugin_addr, _) = spawn_plugin(None).await;

    // 1. readOnly = true + disableCopy = true + audio = false + file-transfer = download
    let (ro_token, _) = create_session_via_http(
        plugin_addr,
        "sess-ro",
        json!({
            "hostname": mock_addr.ip().to_string(),
            "port": mock_addr.port().to_string(),
            "password": "pw",
            "audio": "false",
            "microphone": "true",
            "dynamic-resize": "true",
            "file-transfer": "download",
        }),
        json!({ "readOnly": true, "disableCopy": true, "disablePaste": true }),
    )
    .await;

    let (mut ws, _) =
        tokio_tungstenite::connect_async(format!("ws://{plugin_addr}/ws?session={ro_token}"))
            .await
            .unwrap();

    // Send disallowed commands AND allowed commands
    ws.send(TungMsg::Text("m,10,20".into())).await.unwrap();
    ws.send(TungMsg::Text("k,65,1".into())).await.unwrap();
    ws.send(TungMsg::Text("c,pasted".into())).await.unwrap();
    ws.send(TungMsg::Text("sz,800,600".into())).await.unwrap();
    ws.send(TungMsg::Text("au,1".into())).await.unwrap();
    ws.send(TungMsg::Text("a,5".into())).await.unwrap();
    ws.send(TungMsg::Text("kf".into())).await.unwrap();
    ws.send(TungMsg::Binary(vec![0x11, 0x99].into()))
        .await
        .unwrap();

    // Read hello + ping; ensure audio (0x02), clip image (0x04), and clip text are NOT forwarded
    let mut got_hello = false;
    let mut got_video = false;
    let deadline = tokio::time::Instant::now() + Duration::from_millis(500);
    while tokio::time::Instant::now() < deadline {
        match tokio::time::timeout(Duration::from_millis(150), ws.next()).await {
            Ok(Some(Ok(TungMsg::Text(t)))) => {
                let v: Value = serde_json::from_str(t.as_str()).unwrap();
                match v["t"].as_str().unwrap() {
                    "hello" => {
                        got_hello = true;
                        assert_eq!(v["readOnly"], true);
                        assert_eq!(v["audio"], false);
                        assert_eq!(v["mic"], false);
                        assert!(v.get("resize").is_none());
                        assert_eq!(v["files"]["upload"], false);
                        assert_eq!(v["files"]["download"], true);
                    }
                    "clip" | "mic" => panic!("disallowed server message forwarded: {t}"),
                    _ => {}
                }
            }
            Ok(Some(Ok(TungMsg::Binary(b)))) => match b[0] {
                0x01 => got_video = true,
                0x02 | 0x04 => panic!("disallowed server binary tag {} forwarded", b[0]),
                _ => {}
            },
            _ => break,
        }
    }
    assert!(got_hello && got_video);

    // Wait briefly for upstream to record forwarded client commands
    tokio::time::sleep(Duration::from_millis(100)).await;
    {
        let sent = mock_st.received_ws_text.lock().await;
        assert!(sent.contains(&"a,5".to_string()));
        assert!(sent.contains(&"kf".to_string()));
        assert!(!sent.iter().any(|s| s.starts_with("m,")
            || s.starts_with("k,")
            || s.starts_with("c,")
            || s.starts_with("sz,")
            || s == "au,1"));
        assert!(mock_st.received_ws_bin.lock().await.is_empty());
    }

    // File download & list work, and `session` is stripped before reaching upstream; upload/drop are 403
    let http = reqwest::Client::new();
    let list_res = http
        .get(format!(
            "http://{plugin_addr}/files/list?session={ro_token}&path=Downloads"
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(list_res.status(), StatusCode::OK);

    let dl_res = http
        .get(format!(
            "http://{plugin_addr}/files/download?session={ro_token}&path=Downloads%2Fa.txt"
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(dl_res.status(), StatusCode::OK);
    assert_eq!(
        dl_res.bytes().await.unwrap().as_ref(),
        b"downloaded-payload"
    );

    let ul_res = http
        .put(format!(
            "http://{plugin_addr}/files/upload?session={ro_token}&path=Downloads&name=x.txt"
        ))
        .body("blocked")
        .send()
        .await
        .unwrap();
    assert_eq!(ul_res.status(), StatusCode::FORBIDDEN);

    let drop_res = http
        .post(format!(
            "http://{plugin_addr}/files/drop/start?session={ro_token}"
        ))
        .body("{}")
        .send()
        .await
        .unwrap();
    assert_eq!(drop_res.status(), StatusCode::FORBIDDEN);

    // Verify upstream file queries had `session` stripped
    {
        let seen = mock_st.seen_file_reqs.lock().await;
        assert_eq!(seen.len(), 2);
        for req in seen.iter() {
            assert!(
                !req.query.as_deref().unwrap_or("").contains("session="),
                "session leaked to upstream: {:?}",
                req.query
            );
        }
    }

    // 2. Writable session with file-transfer = both forwards upload + custom headers cleanly
    let (rw_token, _) = create_session_via_http(
        plugin_addr,
        "sess-rw",
        json!({
            "hostname": mock_addr.ip().to_string(),
            "port": mock_addr.port().to_string(),
            "password": "pw",
            "file-transfer": "both",
        }),
        json!({}),
    )
    .await;

    let ul_ok = http
        .put(format!(
            "http://{plugin_addr}/files/upload?session={rw_token}&path=Downloads&name=test.txt"
        ))
        .header("X-Voxl-Upload", "1")
        .header("X-Voxl-Drop-Batch", "batch-1")
        .body("hello-file")
        .send()
        .await
        .unwrap();
    assert_eq!(ul_ok.status(), StatusCode::OK);

    let seen = mock_st.seen_file_reqs.lock().await;
    let last = seen.last().unwrap();
    assert_eq!(last.path, "/files/upload");
    assert_eq!(last.upload_hdr.as_deref(), Some("1"));
    assert_eq!(last.drop_batch_hdr.as_deref(), Some("batch-1"));
    assert_eq!(last.body, b"hello-file");
}

#[tokio::test]
async fn tls_pinning_and_host_header_override_work_with_self_signed_voxl() {
    install_default_crypto_provider();
    let cert = rcgen::generate_simple_self_signed(vec!["localhost".to_string()]).unwrap();
    let cert_der = cert.cert.der().clone();
    let fingerprint = hex::encode(Sha256::digest(cert_der.as_ref()));
    let key_der = rustls::pki_types::PrivateKeyDer::Pkcs8(
        rustls::pki_types::PrivatePkcs8KeyDer::from(cert.key_pair.serialize_der()),
    );

    let tls_cfg = rustls::ServerConfig::builder()
        .with_no_client_auth()
        .with_single_cert(vec![cert_der], key_der)
        .unwrap();
    let acceptor = TlsAcceptor::from(Arc::new(tls_cfg));

    // Check Host header override arrives at TLS mock server
    let seen_host = Arc::new(Mutex::new(None::<String>));
    let seen_host_clone = Arc::clone(&seen_host);
    let tls_app = Router::new()
        .route("/healthz", get(|| async { "ok" }))
        .route(
            "/stats",
            get(move |headers: HeaderMap| {
                let seen = Arc::clone(&seen_host_clone);
                async move {
                    *seen.lock().await = headers
                        .get(HOST)
                        .and_then(|v| v.to_str().ok())
                        .map(str::to_string);
                    (
                        [(CONTENT_TYPE, "application/json")],
                        json!({ "clients": [], "target_kbps": 8000 }).to_string(),
                    )
                }
            }),
        );

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let tls_addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let acceptor = acceptor.clone();
            let app = tls_app.clone();
            tokio::spawn(async move {
                if let Ok(tls_stream) = acceptor.accept(stream).await {
                    let io = hyper_util::rt::TokioIo::new(tls_stream);
                    let svc = hyper::service::service_fn(move |req| {
                        let app = app.clone();
                        async move { app.oneshot(req).await }
                    });
                    let _ = hyper_util::server::conn::auto::Builder::new(
                        hyper_util::rt::TokioExecutor::new(),
                    )
                    .serve_connection(io, svc)
                    .await;
                }
            });
        }
    });

    let (plugin_addr, _) = spawn_plugin(None).await;
    let client = reqwest::Client::new();

    // 1. Default strict TLS fails against self-signed cert
    let strict_res: Value = client
        .post(format!(
            "http://{plugin_addr}/internal/actions/test-connection"
        ))
        .json(&json!({
            "protocol": "voxl",
            "parameters": {
                "hostname": tls_addr.ip().to_string(),
                "port": tls_addr.port().to_string(),
                "scheme": "https",
            }
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(strict_res["status"], "failed");

    // 2. Pinned SHA-256 fingerprint + host-header succeeds
    let pinned_res: Value = client
        .post(format!(
            "http://{plugin_addr}/internal/actions/test-connection"
        ))
        .json(&json!({
            "protocol": "voxl",
            "parameters": {
                "hostname": tls_addr.ip().to_string(),
                "port": tls_addr.port().to_string(),
                "scheme": "https",
                "tls-fingerprint": format!("sha256:{fingerprint}"),
                "host-header": "custom.voxl.local",
            }
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(pinned_res["status"], "completed", "{pinned_res:?}");
    assert_eq!(seen_host.lock().await.as_deref(), Some("custom.voxl.local"));

    // 3. Mismatched fingerprint fails
    let wrong_fp_res: Value = client
        .post(format!(
            "http://{plugin_addr}/internal/actions/test-connection"
        ))
        .json(&json!({
            "protocol": "voxl",
            "parameters": {
                "hostname": tls_addr.ip().to_string(),
                "port": tls_addr.port().to_string(),
                "scheme": "https",
                "tls-fingerprint": "00".repeat(32),
            }
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(wrong_fp_res["status"], "failed");
}
