use std::sync::Arc;

use axum::Json;
use axum::Router;
use axum::extract::{Path, Request, State};
use axum::http::header::{AUTHORIZATION, CACHE_CONTROL, CONTENT_TYPE};
use axum::http::{HeaderValue, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post, put};
use rust_embed::Embed;
use serde::Serialize;

use crate::files;
use crate::manifest::{PluginManifest, build_manifest};
use crate::session::{CreateSessionError, CreateSessionRequest, SessionStore};
use crate::upstream::{ActionRequest, ActionResponse, handle_test_connection};
use crate::ws::ws_handler;

#[derive(Embed)]
#[folder = "web/dist"]
struct ClientAssets;

/// Shared application state injected into Axum handlers.
#[derive(Clone)]
pub struct AppState {
    pub shared_secret: Option<String>,
    pub manifest: PluginManifest,
    pub sessions: SessionStore,
}

impl AppState {
    pub fn new(shared_secret: Option<String>) -> Arc<Self> {
        Arc::new(Self {
            shared_secret,
            manifest: build_manifest(),
            sessions: SessionStore::default(),
        })
    }
}

/// Build the full Axum router for `molcajete-voxl`.
pub fn build_router(state: Arc<AppState>) -> Router {
    let protected = Router::new()
        .route("/manifest.json", get(get_manifest))
        .route("/internal/sessions", post(create_session))
        .route("/internal/sessions/{session_id}", delete(delete_session))
        .route("/internal/actions/{action_id}", post(run_action))
        .layer(middleware::from_fn_with_state(
            Arc::clone(&state),
            require_shared_secret,
        ));

    Router::new()
        .route("/healthz", get(healthz))
        .route("/ws", get(ws_handler))
        .route("/files/list", get(files::list))
        .route("/files/download", get(files::download))
        .route("/files/upload", put(files::upload))
        .route("/files/drop/start", post(files::drop_start))
        .route("/files/drop", post(files::drop_finish))
        .route("/client", get(client_index))
        .route("/client/", get(client_index))
        .route("/client/{*path}", get(client_asset))
        .merge(protected)
        .with_state(state)
}

#[derive(Serialize)]
struct ErrorBody {
    error: String,
}

fn error_response(status: StatusCode, msg: impl Into<String>) -> Response {
    (status, Json(ErrorBody { error: msg.into() })).into_response()
}

async fn require_shared_secret(
    State(state): State<Arc<AppState>>,
    req: Request,
    next: Next,
) -> Response {
    let Some(expected) = state.shared_secret.as_deref() else {
        return next.run(req).await;
    };

    let token = req
        .headers()
        .get(AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "));

    match token {
        Some(provided) if constant_time_eq(provided.as_bytes(), expected.as_bytes()) => {
            next.run(req).await
        }
        _ => error_response(StatusCode::UNAUTHORIZED, "Invalid or missing bearer token"),
    }
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

async fn healthz() -> StatusCode {
    StatusCode::OK
}

async fn get_manifest(State(state): State<Arc<AppState>>) -> Json<PluginManifest> {
    Json(state.manifest.clone())
}

async fn create_session(
    State(state): State<Arc<AppState>>,
    Json(req): Json<CreateSessionRequest>,
) -> Response {
    match state.sessions.create(req).await {
        Ok(resp) => (StatusCode::OK, Json(resp)).into_response(),
        Err(
            err @ (CreateSessionError::UnsupportedProtocol(_)
            | CreateSessionError::InvalidConfig(_)),
        ) => error_response(StatusCode::BAD_REQUEST, err.to_string()),
    }
}

async fn delete_session(
    State(state): State<Arc<AppState>>,
    Path(session_id): Path<String>,
) -> StatusCode {
    state.sessions.end(&session_id).await;
    StatusCode::NO_CONTENT
}

async fn run_action(Path(action_id): Path<String>, Json(req): Json<ActionRequest>) -> Response {
    if req.protocol != "voxl" {
        return (
            StatusCode::BAD_REQUEST,
            Json(ActionResponse::failed(format!(
                "Unsupported protocol: {}",
                req.protocol
            ))),
        )
            .into_response();
    }

    match action_id.as_str() {
        "test-connection" => {
            (StatusCode::OK, Json(handle_test_connection(&req).await)).into_response()
        }
        _ => error_response(
            StatusCode::NOT_FOUND,
            format!("Unknown setup action: {action_id}"),
        ),
    }
}

async fn client_index() -> Response {
    serve_asset("index.html")
}

async fn client_asset(Path(path): Path<String>) -> Response {
    let trimmed = path.trim_start_matches('/');
    if trimmed.is_empty() {
        return serve_asset("index.html");
    }
    serve_asset(trimmed)
}

fn serve_asset(path: &str) -> Response {
    let Some(file) = ClientAssets::get(path) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let mime = mime_guess::from_path(path)
        .first_or_octet_stream()
        .essence_str()
        .to_string();
    let mut resp = Response::new(axum::body::Body::from(file.data.into_owned()));
    if let Ok(ct) = HeaderValue::from_str(&mime) {
        resp.headers_mut().insert(CONTENT_TYPE, ct);
    }
    if path == "index.html" {
        resp.headers_mut()
            .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    }
    resp
}
