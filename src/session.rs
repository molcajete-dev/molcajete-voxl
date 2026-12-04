use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use rand::RngCore;
use serde::{Deserialize, Serialize};
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;

use crate::policy::SessionPolicy;
use crate::upstream::{PresentMode, UpstreamConfig};

const PENDING_CONNECT_TTL: Duration = Duration::from_secs(60);
const IDLE_DISCONNECTED_TTL: Duration = Duration::from_secs(180);

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateSessionRequest {
    pub session_id: String,
    pub user: SessionUser,
    pub connection: SessionConnection,
    #[serde(default)]
    pub restrictions: SessionRestrictions,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionUser {
    #[allow(dead_code)]
    pub id: String,
    pub username: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionConnection {
    pub id: String,
    #[allow(dead_code)]
    pub name: String,
    pub protocol: String,
    #[serde(default)]
    pub parameters: HashMap<String, String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionRestrictions {
    #[serde(default)]
    pub read_only: bool,
    #[serde(default)]
    pub disable_copy: bool,
    #[serde(default)]
    pub disable_paste: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateSessionResponse {
    pub token: String,
    pub client_path: String,
}

#[derive(Debug)]
pub struct ActiveSession {
    pub session_id: String,
    pub username: String,
    pub connection_id: String,
    pub upstream: UpstreamConfig,
    pub policy: SessionPolicy,
    pub cancel: CancellationToken,
    ws_seq: AtomicU64,
    ws_slot: Mutex<Option<(u64, CancellationToken)>>,
    activity: Mutex<SessionActivity>,
}

#[derive(Debug)]
struct SessionActivity {
    created_at: Instant,
    last_seen: Instant,
    ever_connected: bool,
    active_ws: bool,
}

impl ActiveSession {
    /// Registers a newly accepted browser WebSocket, cancelling any prior
    /// WebSocket task for the same session so reconnects do not leave zombies.
    pub async fn attach_ws(&self) -> (u64, CancellationToken) {
        let id = self.ws_seq.fetch_add(1, Ordering::Relaxed) + 1;
        let child = self.cancel.child_token();
        let prev = {
            let mut slot = self.ws_slot.lock().await;
            slot.replace((id, child.clone()))
        };
        if let Some((_, old)) = prev {
            old.cancel();
        }
        let mut act = self.activity.lock().await;
        act.ever_connected = true;
        act.active_ws = true;
        act.last_seen = Instant::now();
        (id, child)
    }

    pub async fn detach_ws(&self, id: u64) {
        let mut slot = self.ws_slot.lock().await;
        if slot.as_ref().is_some_and(|(cur_id, _)| *cur_id == id) {
            *slot = None;
            let mut act = self.activity.lock().await;
            act.active_ws = false;
            act.last_seen = Instant::now();
        }
    }

    pub async fn touch(&self) {
        let mut act = self.activity.lock().await;
        act.last_seen = Instant::now();
    }

    async fn is_expired(&self, now: Instant) -> bool {
        if self.cancel.is_cancelled() {
            return true;
        }
        let act = self.activity.lock().await;
        if act.active_ws {
            return false;
        }
        if !act.ever_connected {
            return now.duration_since(act.created_at) > PENDING_CONNECT_TTL;
        }
        now.duration_since(act.last_seen) > IDLE_DISCONNECTED_TTL
    }
}

#[derive(Clone, Default)]
pub struct SessionStore {
    inner: Arc<Mutex<StoreInner>>,
}

#[derive(Default)]
struct StoreInner {
    by_token: HashMap<String, Arc<ActiveSession>>,
    id_to_token: HashMap<String, String>,
}

#[derive(Debug, thiserror::Error)]
pub enum CreateSessionError {
    #[error("unsupported protocol: {0}")]
    UnsupportedProtocol(String),
    #[error("{0}")]
    InvalidConfig(#[from] crate::upstream::UpstreamConfigError),
}

impl SessionStore {
    pub async fn create(
        &self,
        req: CreateSessionRequest,
    ) -> Result<CreateSessionResponse, CreateSessionError> {
        if req.connection.protocol != "voxl" {
            return Err(CreateSessionError::UnsupportedProtocol(
                req.connection.protocol,
            ));
        }

        let upstream = UpstreamConfig::from_parameters(&req.connection.parameters)?;
        let policy = SessionPolicy::new(&upstream, &req.restrictions);

        let mut token_bytes = [0u8; 32];
        rand::rng().fill_bytes(&mut token_bytes);
        let token = hex::encode(token_bytes);
        let client_path = match upstream.present_mode {
            PresentMode::Auto => format!("/client/index.html?session={token}"),
            PresentMode::Canvas => format!("/client/index.html?session={token}&present=canvas"),
        };

        let now = Instant::now();
        let session = Arc::new(ActiveSession {
            session_id: req.session_id.clone(),
            username: req.user.username,
            connection_id: req.connection.id,
            upstream,
            policy,
            cancel: CancellationToken::new(),
            ws_seq: AtomicU64::new(0),
            ws_slot: Mutex::new(None),
            activity: Mutex::new(SessionActivity {
                created_at: now,
                last_seen: now,
                ever_connected: false,
                active_ws: false,
            }),
        });

        let mut inner = self.inner.lock().await;
        if let Some(old_token) = inner.id_to_token.remove(&req.session_id)
            && let Some(old_session) = inner.by_token.remove(&old_token)
        {
            old_session.cancel.cancel();
        }
        inner.id_to_token.insert(req.session_id, token.clone());
        inner.by_token.insert(token.clone(), session);

        Ok(CreateSessionResponse { token, client_path })
    }

    pub async fn get_by_token(&self, token: &str) -> Option<Arc<ActiveSession>> {
        let session = {
            let inner = self.inner.lock().await;
            inner.by_token.get(token).cloned()
        }?;
        if session.cancel.is_cancelled() {
            return None;
        }
        session.touch().await;
        Some(session)
    }

    pub async fn end(&self, session_id: &str) {
        let removed = {
            let mut inner = self.inner.lock().await;
            inner
                .id_to_token
                .remove(session_id)
                .and_then(|tok| inner.by_token.remove(&tok))
        };
        if let Some(session) = removed {
            session.cancel.cancel();
        }
    }

    pub async fn reap_expired(&self) {
        let entries: Vec<(String, Arc<ActiveSession>)> = {
            let inner = self.inner.lock().await;
            inner
                .by_token
                .iter()
                .map(|(k, v)| (k.clone(), Arc::clone(v)))
                .collect()
        };

        let now = Instant::now();
        let mut to_remove = Vec::new();
        for (tok, session) in entries {
            if session.is_expired(now).await {
                to_remove.push((tok, session));
            }
        }
        if to_remove.is_empty() {
            return;
        }

        let mut inner = self.inner.lock().await;
        for (tok, session) in to_remove {
            if inner
                .by_token
                .get(&tok)
                .is_some_and(|cur| Arc::ptr_eq(cur, &session))
            {
                inner.by_token.remove(&tok);
                if inner
                    .id_to_token
                    .get(&session.session_id)
                    .is_some_and(|t| t == &tok)
                {
                    inner.id_to_token.remove(&session.session_id);
                }
                session.cancel.cancel();
            }
        }
    }
}
