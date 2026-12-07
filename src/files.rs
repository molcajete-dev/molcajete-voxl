use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::extract::{RawQuery, Request, State};
use axum::http::header::{CACHE_CONTROL, CONTENT_DISPOSITION, CONTENT_LENGTH, CONTENT_TYPE};
use axum::http::{HeaderMap, HeaderName, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use serde_json::json;

use crate::server::AppState;
use crate::session::ActiveSession;
use crate::upstream::UpstreamConfig;

const X_VOXL_UPLOAD: &str = "x-voxl-upload";
const X_VOXL_DROP_BATCH: &str = "x-voxl-drop-batch";

#[derive(Clone, Copy)]
enum FileOp {
    List,
    Download,
    Upload,
    DropStart,
    DropFinish,
}

impl FileOp {
    fn upstream_path(self) -> &'static str {
        match self {
            Self::List => "/files/list",
            Self::Download => "/files/download",
            Self::Upload => "/files/upload",
            Self::DropStart => "/files/drop/start",
            Self::DropFinish => "/files/drop",
        }
    }

    fn is_allowed(self, session: &ActiveSession) -> bool {
        match self {
            Self::List => session.policy.can_list_files(),
            Self::Download => session.policy.allow_download(),
            Self::Upload | Self::DropStart | Self::DropFinish => session.policy.allow_upload(),
        }
    }
}

fn json_error(status: StatusCode, msg: &str) -> Response {
    (
        status,
        [(CONTENT_TYPE, HeaderValue::from_static("application/json"))],
        json!({ "error": msg }).to_string(),
    )
        .into_response()
}

pub async fn list(
    State(state): State<Arc<AppState>>,
    RawQuery(query): RawQuery,
    req: Request,
) -> Response {
    proxy_files(state, query, req, FileOp::List).await
}

pub async fn download(
    State(state): State<Arc<AppState>>,
    RawQuery(query): RawQuery,
    req: Request,
) -> Response {
    proxy_files(state, query, req, FileOp::Download).await
}

pub async fn upload(
    State(state): State<Arc<AppState>>,
    RawQuery(query): RawQuery,
    req: Request,
) -> Response {
    proxy_files(state, query, req, FileOp::Upload).await
}

pub async fn drop_start(
    State(state): State<Arc<AppState>>,
    RawQuery(query): RawQuery,
    req: Request,
) -> Response {
    proxy_files(state, query, req, FileOp::DropStart).await
}

pub async fn drop_finish(
    State(state): State<Arc<AppState>>,
    RawQuery(query): RawQuery,
    req: Request,
) -> Response {
    proxy_files(state, query, req, FileOp::DropFinish).await
}

async fn proxy_files(
    state: Arc<AppState>,
    raw_query: Option<String>,
    req: Request,
    op: FileOp,
) -> Response {
    let (session_token, forward_query) = split_session_query(raw_query.as_deref());
    let Some(token) = session_token else {
        return json_error(StatusCode::UNAUTHORIZED, "Missing session token");
    };

    let Some(session) = state.sessions.get_by_token(&token).await else {
        return json_error(StatusCode::UNAUTHORIZED, "Invalid or expired session token");
    };

    if !op.is_allowed(&session) {
        return json_error(
            StatusCode::FORBIDDEN,
            "File transfer operation is not permitted",
        );
    }

    let timeout = match op {
        FileOp::Download | FileOp::Upload => Duration::from_secs(600),
        _ => Duration::from_secs(30),
    };
    let client = match session.upstream.build_http_client(timeout) {
        Ok(c) => c,
        Err(e) => {
            return json_error(
                StatusCode::BAD_GATEWAY,
                &format!("Failed to build upstream HTTP client: {e}"),
            );
        }
    };

    let target_url = match forward_query {
        Some(q) if !q.is_empty() => format!(
            "{}{}?{q}",
            session.upstream.http_base_url(),
            op.upstream_path()
        ),
        _ => format!("{}{}", session.upstream.http_base_url(), op.upstream_path()),
    };

    let (parts, body) = req.into_parts();
    let method = match reqwest::Method::from_bytes(parts.method.as_str().as_bytes()) {
        Ok(m) => m,
        Err(_) => return json_error(StatusCode::BAD_REQUEST, "Invalid HTTP method"),
    };

    let mut out_headers = HeaderMap::new();
    session.upstream.apply_upstream_headers(&mut out_headers);

    for header_name in [
        CONTENT_TYPE.as_str(),
        CONTENT_LENGTH.as_str(),
        X_VOXL_UPLOAD,
        X_VOXL_DROP_BATCH,
    ] {
        if let Some(val) = parts.headers.get(header_name)
            && let Ok(s) = val.to_str()
            && let Ok(name) = HeaderName::from_bytes(header_name.as_bytes())
        {
            UpstreamConfig::append_header_if_valid(&mut out_headers, name, s);
        }
    }

    let reqwest_body = match op {
        FileOp::Upload | FileOp::DropStart | FileOp::DropFinish => {
            reqwest::Body::wrap_stream(body.into_data_stream())
        }
        FileOp::List | FileOp::Download => reqwest::Body::default(),
    };

    let upstream_resp = match client
        .request(method, &target_url)
        .headers(out_headers)
        .body(reqwest_body)
        .send()
        .await
    {
        Ok(r) => r,
        Err(e) => {
            return json_error(
                StatusCode::BAD_GATEWAY,
                &format!("Upstream file request failed: {e}"),
            );
        }
    };

    let status =
        StatusCode::from_u16(upstream_resp.status().as_u16()).unwrap_or(StatusCode::BAD_GATEWAY);
    let mut resp_headers = HeaderMap::new();
    for name in [
        CONTENT_TYPE,
        CONTENT_DISPOSITION,
        CONTENT_LENGTH,
        CACHE_CONTROL,
    ] {
        if let Some(val) = upstream_resp.headers().get(&name) {
            resp_headers.insert(name, val.clone());
        }
    }
    // The client starts a download from a link. Its frame has an opaque
    // origin, where the link's `download` attribute counts for nothing, so
    // only this header keeps the file from replacing the client's page.
    if matches!(op, FileOp::Download) && status.is_success() {
        resp_headers
            .entry(CONTENT_DISPOSITION)
            .or_insert(HeaderValue::from_static("attachment"));
    }

    let stream = upstream_resp.bytes_stream();
    let mut response = Response::new(Body::from_stream(stream));
    *response.status_mut() = status;
    *response.headers_mut() = resp_headers;
    response
}

fn split_session_query(raw: Option<&str>) -> (Option<String>, Option<String>) {
    let Some(raw) = raw.filter(|s| !s.is_empty()) else {
        return (None, None);
    };
    let mut session: Option<String> = None;
    let mut ser = form_urlencoded::Serializer::new(String::new());
    for (k, v) in form_urlencoded::parse(raw.as_bytes()) {
        if k == "session" {
            let trimmed = v.trim();
            if !trimmed.is_empty() {
                session = Some(trimmed.to_string());
            }
        } else {
            ser.append_pair(&k, &v);
        }
    }
    let filtered = ser.finish();
    let forward = if filtered.is_empty() {
        None
    } else {
        Some(filtered)
    };
    (session, forward)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn strips_session_query_param_and_preserves_others() {
        let (tok, rest) =
            split_session_query(Some("path=Downloads%2Ffoo&session=abc123&name=a.txt"));
        assert_eq!(tok.as_deref(), Some("abc123"));
        assert_eq!(rest.as_deref(), Some("path=Downloads%2Ffoo&name=a.txt"));

        let (tok2, rest2) = split_session_query(Some("session=only"));
        assert_eq!(tok2.as_deref(), Some("only"));
        assert!(rest2.is_none());

        let (tok3, _) = split_session_query(Some("session=   "));
        assert!(tok3.is_none());
    }
}
