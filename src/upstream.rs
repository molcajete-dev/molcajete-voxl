use std::collections::HashMap;
use std::net::Ipv6Addr;
use std::time::Duration;

use base64::Engine;
use reqwest::header::{AUTHORIZATION, HOST, HeaderMap, HeaderName, HeaderValue};
use reqwest::{Client, StatusCode, redirect};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::tls::{TlsPolicy, build_client_config, parse_sha256_fingerprint};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scheme {
    Http,
    Https,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileTransferMode {
    Both,
    Download,
    Upload,
    None,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PresentMode {
    Auto,
    Canvas,
}

impl PresentMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Canvas => "canvas",
        }
    }
}

#[derive(Debug, Clone)]
pub struct UpstreamConfig {
    pub hostname: String,
    pub port: u16,
    pub scheme: Scheme,
    pub username: Option<String>,
    pub password: Option<String>,
    pub tls_policy: TlsPolicy,
    pub host_header: Option<String>,
    pub dynamic_resize: bool,
    pub present_mode: PresentMode,
    pub audio: bool,
    pub microphone: bool,
    pub file_transfer: FileTransferMode,
}

#[derive(Debug, thiserror::Error)]
pub enum UpstreamConfigError {
    #[error("connection parameters must include hostname")]
    MissingHostname,
    #[error("invalid hostname: {0}")]
    InvalidHostname(String),
    #[error("invalid port: {0}")]
    InvalidPort(String),
    #[error("unsupported scheme: {0} (expected http or https)")]
    InvalidScheme(String),
    #[error("invalid tls-fingerprint: {0}")]
    InvalidFingerprint(String),
    #[error("invalid host-header: {0}")]
    InvalidHostHeader(String),
    #[error("invalid file-transfer mode: {0}")]
    InvalidFileTransfer(String),
    #[error("invalid present-mode: {0}")]
    InvalidPresentMode(String),
}

fn parse_bool(params: &HashMap<String, String>, key: &str, default: bool) -> bool {
    match params
        .get(key)
        .map(|s| s.trim().to_ascii_lowercase())
        .as_deref()
    {
        Some("true" | "1" | "yes" | "on") => true,
        Some("false" | "0" | "no" | "off") => false,
        _ => default,
    }
}

fn opt_trimmed(params: &HashMap<String, String>, key: &str) -> Option<String> {
    params
        .get(key)
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

impl UpstreamConfig {
    pub fn from_parameters(params: &HashMap<String, String>) -> Result<Self, UpstreamConfigError> {
        let raw_host = params
            .get("hostname")
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .ok_or(UpstreamConfigError::MissingHostname)?;

        let hostname = raw_host
            .strip_prefix('[')
            .and_then(|s| s.strip_suffix(']'))
            .unwrap_or(raw_host)
            .to_string();

        if hostname.is_empty()
            || hostname.contains("://")
            || hostname
                .chars()
                .any(|c| c.is_whitespace() || matches!(c, '/' | '?' | '#' | '@' | '[' | ']'))
        {
            return Err(UpstreamConfigError::InvalidHostname(raw_host.to_string()));
        }

        let port = match opt_trimmed(params, "port") {
            Some(p) => {
                let parsed: u16 = p
                    .parse()
                    .map_err(|_| UpstreamConfigError::InvalidPort(p.clone()))?;
                if parsed == 0 {
                    return Err(UpstreamConfigError::InvalidPort(p));
                }
                parsed
            }
            None => 6901,
        };

        let scheme = match opt_trimmed(params, "scheme")
            .map(|s| s.to_ascii_lowercase())
            .as_deref()
        {
            None | Some("http") => Scheme::Http,
            Some("https") => Scheme::Https,
            Some(other) => return Err(UpstreamConfigError::InvalidScheme(other.to_string())),
        };

        let password = params.get("password").filter(|s| !s.is_empty()).cloned();
        let username = opt_trimmed(params, "username");

        let tls_policy = if let Some(fp) = opt_trimmed(params, "tls-fingerprint") {
            let digest =
                parse_sha256_fingerprint(&fp).map_err(UpstreamConfigError::InvalidFingerprint)?;
            TlsPolicy::PinnedSha256(digest)
        } else if parse_bool(params, "tls-insecure", false) {
            TlsPolicy::Insecure
        } else {
            TlsPolicy::System
        };

        let host_header = match opt_trimmed(params, "host-header") {
            Some(h) => {
                if h.contains('\r') || h.contains('\n') || HeaderValue::from_str(&h).is_err() {
                    return Err(UpstreamConfigError::InvalidHostHeader(h));
                }
                Some(h)
            }
            None => None,
        };

        let dynamic_resize = parse_bool(params, "dynamic-resize", true);

        let present_mode = match opt_trimmed(params, "present-mode")
            .map(|s| s.to_ascii_lowercase())
            .as_deref()
        {
            None | Some("auto") => PresentMode::Auto,
            Some("canvas") => PresentMode::Canvas,
            Some(other) => return Err(UpstreamConfigError::InvalidPresentMode(other.to_string())),
        };

        let audio = parse_bool(params, "audio", true);
        let microphone = parse_bool(params, "microphone", false);

        let file_transfer = match opt_trimmed(params, "file-transfer")
            .map(|s| s.to_ascii_lowercase())
            .as_deref()
        {
            None | Some("both") => FileTransferMode::Both,
            Some("download") => FileTransferMode::Download,
            Some("upload") => FileTransferMode::Upload,
            Some("none") => FileTransferMode::None,
            Some(other) => return Err(UpstreamConfigError::InvalidFileTransfer(other.to_string())),
        };

        Ok(Self {
            hostname,
            port,
            scheme,
            username,
            password,
            tls_policy,
            host_header,
            dynamic_resize,
            present_mode,
            audio,
            microphone,
            file_transfer,
        })
    }

    fn formatted_authority(&self) -> String {
        if self.hostname.parse::<Ipv6Addr>().is_ok() {
            format!("[{}]:{}", self.hostname, self.port)
        } else {
            format!("{}:{}", self.hostname, self.port)
        }
    }

    pub fn http_base_url(&self) -> String {
        let scheme = match self.scheme {
            Scheme::Http => "http",
            Scheme::Https => "https",
        };
        format!("{scheme}://{}", self.formatted_authority())
    }

    pub fn ws_url(&self) -> String {
        let scheme = match self.scheme {
            Scheme::Http => "ws",
            Scheme::Https => "wss",
        };
        format!("{scheme}://{}/ws", self.formatted_authority())
    }

    pub fn authorization_header(&self) -> Option<String> {
        let password = self.password.as_deref()?;
        if let Some(user) = self.username.as_deref() {
            let encoded =
                base64::engine::general_purpose::STANDARD.encode(format!("{user}:{password}"));
            Some(format!("Basic {encoded}"))
        } else {
            Some(format!("Bearer {password}"))
        }
    }

    pub fn build_http_client(&self, timeout: Duration) -> anyhow::Result<Client> {
        let tls = build_client_config(&self.tls_policy)?;
        let client = Client::builder()
            .use_preconfigured_tls((*tls).clone())
            .redirect(redirect::Policy::none())
            .timeout(timeout)
            .build()?;
        Ok(client)
    }

    /// Populates Authorization and optional Host headers; omits Origin so voxl's
    /// origin guard admits server-to-server connections cleanly.
    pub fn apply_upstream_headers(&self, headers: &mut HeaderMap) {
        if let Some(auth) = self.authorization_header()
            && let Ok(val) = HeaderValue::from_str(&auth)
        {
            headers.insert(AUTHORIZATION, val);
        }
        if let Some(host) = self.host_header.as_deref()
            && let Ok(val) = HeaderValue::from_str(host)
        {
            headers.insert(HOST, val);
        }
    }

    pub fn append_header_if_valid(headers: &mut HeaderMap, name: HeaderName, value: &str) {
        if let Ok(val) = HeaderValue::from_str(value) {
            headers.insert(name, val);
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActionRequest {
    pub protocol: String,
    #[serde(default)]
    pub parameters: HashMap<String, String>,
    #[serde(default)]
    #[allow(dead_code)]
    pub input: Option<Value>,
    #[serde(default)]
    #[allow(dead_code)]
    pub continuation: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ActionResponse {
    pub status: &'static str,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub continuation: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub poll_interval_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub set_parameters: Option<Map<String, Value>>,
}

impl ActionResponse {
    pub fn completed(message: impl Into<String>) -> Self {
        Self {
            status: "completed",
            message: message.into(),
            code: None,
            continuation: None,
            poll_interval_ms: None,
            set_parameters: None,
        }
    }

    pub fn failed(message: impl Into<String>) -> Self {
        Self {
            status: "failed",
            message: message.into(),
            code: None,
            continuation: None,
            poll_interval_ms: None,
            set_parameters: None,
        }
    }
}

/// Executes the `test-connection` setup action against the configured `voxl` host.
pub async fn handle_test_connection(req: &ActionRequest) -> ActionResponse {
    let cfg = match UpstreamConfig::from_parameters(&req.parameters) {
        Ok(c) => c,
        Err(e) => return ActionResponse::failed(e.to_string()),
    };

    let client = match cfg.build_http_client(Duration::from_secs(6)) {
        Ok(c) => c,
        Err(e) => {
            return ActionResponse::failed(format!("Failed to configure HTTP/TLS client: {e}"));
        }
    };

    let mut headers = HeaderMap::new();
    cfg.apply_upstream_headers(&mut headers);

    let health_url = format!("{}/healthz", cfg.http_base_url());
    let health_resp = match client
        .get(&health_url)
        .headers(headers.clone())
        .send()
        .await
    {
        Ok(r) => r,
        Err(e) => {
            return ActionResponse::failed(format!(
                "Could not reach voxl host at {}: {e}",
                cfg.http_base_url()
            ));
        }
    };
    if health_resp.status() == StatusCode::FORBIDDEN {
        let body = health_resp.text().await.unwrap_or_default();
        return ActionResponse::failed(format!(
            "voxl host refused request (403 Forbidden): {body}. Configure --allowed-hosts or Host header override."
        ));
    }
    if !health_resp.status().is_success() {
        return ActionResponse::failed(format!(
            "voxl /healthz returned unexpected status {}",
            health_resp.status()
        ));
    }

    let stats_url = format!("{}/stats", cfg.http_base_url());
    let stats_resp = match client.get(&stats_url).headers(headers).send().await {
        Ok(r) => r,
        Err(e) => return ActionResponse::failed(format!("Failed querying /stats: {e}")),
    };

    match stats_resp.status() {
        StatusCode::OK => {
            let stats: Value = stats_resp.json().await.unwrap_or(Value::Null);
            let clients = stats
                .get("clients")
                .and_then(|v| v.as_array())
                .map_or(0, |a| a.len());
            let target_kbps = stats
                .get("target_kbps")
                .and_then(|v| v.as_u64())
                .unwrap_or(0);
            ActionResponse::completed(format!(
                "Connected to voxl at {} ({} active viewer(s), target bitrate {} kbps).",
                cfg.http_base_url(),
                clients,
                target_kbps
            ))
        }
        StatusCode::UNAUTHORIZED => ActionResponse::failed(
            "Authentication failed (401 Unauthorized). Check password and optional username.",
        ),
        StatusCode::FORBIDDEN => {
            let body = stats_resp.text().await.unwrap_or_default();
            ActionResponse::failed(format!("voxl host refused /stats (403 Forbidden): {body}"))
        }
        other => ActionResponse::failed(format!("voxl /stats returned status {other}")),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn parses_defaults_ipv6_and_auth_headers() {
        let mut params = HashMap::new();
        params.insert("hostname".into(), "::1".into());
        let cfg = UpstreamConfig::from_parameters(&params).unwrap();
        assert_eq!(cfg.http_base_url(), "http://[::1]:6901");
        assert_eq!(cfg.ws_url(), "ws://[::1]:6901/ws");
        assert!(cfg.authorization_header().is_none());

        params.insert("password".into(), "s3cr3t".into());
        let cfg_bearer = UpstreamConfig::from_parameters(&params).unwrap();
        assert_eq!(
            cfg_bearer.authorization_header().as_deref(),
            Some("Bearer s3cr3t")
        );

        params.insert("username".into(), "alice".into());
        let cfg_basic = UpstreamConfig::from_parameters(&params).unwrap();
        assert_eq!(
            cfg_basic.authorization_header().as_deref(),
            Some("Basic YWxpY2U6czNjcjN0")
        );
    }

    #[test]
    fn rejects_malformed_parameters() {
        let mut bad_host = HashMap::new();
        bad_host.insert("hostname".into(), "http://127.0.0.1".into());
        assert!(UpstreamConfig::from_parameters(&bad_host).is_err());

        let mut bad_port = HashMap::new();
        bad_port.insert("hostname".into(), "127.0.0.1".into());
        bad_port.insert("port".into(), "0".into());
        assert!(UpstreamConfig::from_parameters(&bad_port).is_err());

        let mut bad_fp = HashMap::new();
        bad_fp.insert("hostname".into(), "127.0.0.1".into());
        bad_fp.insert("tls-fingerprint".into(), "short".into());
        assert!(UpstreamConfig::from_parameters(&bad_fp).is_err());
    }
}
