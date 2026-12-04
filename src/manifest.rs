use std::collections::BTreeMap;

use serde::Serialize;

/// Gateway external protocol plugin manifest (`apiVersion: 1`).
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginManifest {
    pub api_version: u32,
    pub id: &'static str,
    pub name: &'static str,
    pub version: &'static str,
    pub protocols: Vec<ProtocolManifest>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProtocolManifest {
    pub id: &'static str,
    pub label: &'static str,
    pub labels: BTreeMap<&'static str, &'static str>,
    pub fields: Vec<FieldManifest>,
    pub secret_parameters: Vec<&'static str>,
    pub capabilities: CapabilitiesManifest,
    pub setup_actions: Vec<SetupActionManifest>,
    pub client: ClientManifest,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FieldManifest {
    pub name: &'static str,
    pub label: &'static str,
    pub labels: BTreeMap<&'static str, &'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<&'static str>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub descriptions: BTreeMap<&'static str, &'static str>,
    pub kind: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub section: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub placeholder: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_value: Option<&'static str>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub is_required: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub is_secret: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<SelectOption>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SelectOption {
    pub value: String,
    pub label: String,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub labels: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CapabilitiesManifest {
    pub recording: bool,
    pub sharing: bool,
    pub tickets: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SetupActionManifest {
    pub id: &'static str,
    pub label: &'static str,
    pub labels: BTreeMap<&'static str, &'static str>,
    pub description: &'static str,
    pub descriptions: BTreeMap<&'static str, &'static str>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClientManifest {
    pub entry_path: &'static str,
    pub iframe_allow: Vec<&'static str>,
}

fn i18n(en: &'static str, ko: &'static str) -> BTreeMap<&'static str, &'static str> {
    BTreeMap::from([("en", en), ("ko", ko)])
}

fn opt(value: &str, en: &str, ko: &str) -> SelectOption {
    SelectOption {
        value: value.to_string(),
        label: en.to_string(),
        labels: BTreeMap::from([
            ("en".to_string(), en.to_string()),
            ("ko".to_string(), ko.to_string()),
        ]),
    }
}

/// Build the static `apiVersion: 1` plugin manifest exposed at `GET /manifest.json`.
pub fn build_manifest() -> PluginManifest {
    PluginManifest {
        api_version: 1,
        id: "voxl",
        name: "Voxl",
        version: env!("CARGO_PKG_VERSION"),
        protocols: vec![ProtocolManifest {
            id: "voxl",
            label: "Voxl",
            labels: i18n("Voxl", "Voxl"),
            fields: vec![
                FieldManifest {
                    name: "hostname",
                    label: "Hostname",
                    labels: i18n("Hostname", "호스트 이름"),
                    description: None,
                    descriptions: BTreeMap::new(),
                    kind: "text",
                    section: None,
                    placeholder: Some("127.0.0.1"),
                    default_value: None,
                    is_required: true,
                    is_secret: false,
                    options: Vec::new(),
                },
                FieldManifest {
                    name: "port",
                    label: "Port",
                    labels: i18n("Port", "포트"),
                    description: None,
                    descriptions: BTreeMap::new(),
                    kind: "number",
                    section: None,
                    placeholder: Some("6901"),
                    default_value: Some("6901"),
                    is_required: false,
                    is_secret: false,
                    options: Vec::new(),
                },
                FieldManifest {
                    name: "scheme",
                    label: "Scheme",
                    labels: i18n("Scheme", "프로토콜"),
                    description: Some(
                        "Use HTTPS when the voxl host runs with --tls or --tls-cert.",
                    ),
                    descriptions: i18n(
                        "Use HTTPS when the voxl host runs with --tls or --tls-cert.",
                        "voxl 호스트가 --tls 또는 --tls-cert 옵션으로 실행 중이면 HTTPS를 선택하세요.",
                    ),
                    kind: "select",
                    section: None,
                    placeholder: None,
                    default_value: Some("http"),
                    is_required: false,
                    is_secret: false,
                    options: vec![
                        opt("http", "HTTP (ws://)", "HTTP (ws://)"),
                        opt("https", "HTTPS (wss://)", "HTTPS (wss://)"),
                    ],
                },
                FieldManifest {
                    name: "password",
                    label: "Password",
                    labels: i18n("Password", "비밀번호"),
                    description: Some(
                        "Leave empty when the voxl host runs with --enable-basic-auth=false.",
                    ),
                    descriptions: i18n(
                        "Leave empty when the voxl host runs with --enable-basic-auth=false.",
                        "voxl 호스트에서 --enable-basic-auth=false로 인증을 끈 경우 비워 두세요.",
                    ),
                    kind: "password",
                    section: None,
                    placeholder: None,
                    default_value: Some(""),
                    is_required: false,
                    is_secret: true,
                    options: Vec::new(),
                },
                FieldManifest {
                    name: "username",
                    label: "Username",
                    labels: i18n("Username", "사용자 이름"),
                    description: Some(
                        "Optional; only needed when voxl runs with --basic-auth-user.",
                    ),
                    descriptions: i18n(
                        "Optional; only needed when voxl runs with --basic-auth-user.",
                        "선택 사항입니다. voxl에서 --basic-auth-user를 지정한 경우에만 입력하세요.",
                    ),
                    kind: "text",
                    section: None,
                    placeholder: None,
                    default_value: Some(""),
                    is_required: false,
                    is_secret: false,
                    options: Vec::new(),
                },
                FieldManifest {
                    name: "tls-insecure",
                    label: "Allow self-signed TLS",
                    labels: i18n("Allow self-signed TLS", "자체 서명 TLS 인증서 허용"),
                    description: Some(
                        "Skip CA verification for hosts running voxl --tls without a trusted certificate.",
                    ),
                    descriptions: i18n(
                        "Skip CA verification for hosts running voxl --tls without a trusted certificate.",
                        "신뢰된 인증서 없이 voxl --tls로 실행 중인 호스트에 연결할 때 CA 검증을 건너뜁니다.",
                    ),
                    kind: "switch",
                    section: Some("security"),
                    placeholder: None,
                    default_value: Some("false"),
                    is_required: false,
                    is_secret: false,
                    options: Vec::new(),
                },
                FieldManifest {
                    name: "tls-fingerprint",
                    label: "TLS certificate SHA-256",
                    labels: i18n("TLS certificate SHA-256", "TLS 인증서 SHA-256 지문"),
                    description: Some(
                        "Optional 64-hex SHA-256 digest to pin a self-signed voxl --tls certificate.",
                    ),
                    descriptions: i18n(
                        "Optional 64-hex SHA-256 digest to pin a self-signed voxl --tls certificate.",
                        "자체 서명된 voxl --tls 인증서를 고정할 때 사용하는 선택적 64자리 SHA-256 지문입니다.",
                    ),
                    kind: "text",
                    section: Some("security"),
                    placeholder: Some("sha256:0123abcd..."),
                    default_value: Some(""),
                    is_required: false,
                    is_secret: false,
                    options: Vec::new(),
                },
                FieldManifest {
                    name: "host-header",
                    label: "Host header override",
                    labels: i18n("Host header override", "Host 헤더 재정의"),
                    description: Some(
                        "Optional HTTP Host header sent to the voxl host (for --allowed-hosts setups).",
                    ),
                    descriptions: i18n(
                        "Optional HTTP Host header sent to the voxl host (for --allowed-hosts setups).",
                        "voxl 호스트로 보낼 선택적 HTTP Host 헤더입니다 (--allowed-hosts 환경용).",
                    ),
                    kind: "text",
                    section: Some("security"),
                    placeholder: None,
                    default_value: Some(""),
                    is_required: false,
                    is_secret: false,
                    options: Vec::new(),
                },
                FieldManifest {
                    name: "dynamic-resize",
                    label: "Dynamic resize",
                    labels: i18n("Dynamic resize", "창 크기에 맞춰 해상도 자동 조정"),
                    description: Some(
                        "Resize the remote desktop when the viewer window changes size (if host supports it).",
                    ),
                    descriptions: i18n(
                        "Resize the remote desktop when the viewer window changes size (if host supports it).",
                        "브라우저 창 크기에 맞춰 원격 데스크톱 해상도를 자동 조정합니다 (호스트 지원 시).",
                    ),
                    kind: "switch",
                    section: Some("display"),
                    placeholder: None,
                    default_value: Some("true"),
                    is_required: false,
                    is_secret: false,
                    options: Vec::new(),
                },
                FieldManifest {
                    name: "present-mode",
                    label: "Video presenter",
                    labels: i18n("Video presenter", "비디오 렌더링 방식"),
                    description: None,
                    descriptions: BTreeMap::new(),
                    kind: "select",
                    section: Some("display"),
                    placeholder: None,
                    default_value: Some("auto"),
                    is_required: false,
                    is_secret: false,
                    options: vec![
                        opt(
                            "auto",
                            "Auto (MediaStreamTrackGenerator -> Canvas)",
                            "자동 (MediaStreamTrackGenerator -> Canvas)",
                        ),
                        opt("canvas", "OffscreenCanvas 2D", "OffscreenCanvas 2D"),
                    ],
                },
                FieldManifest {
                    name: "audio",
                    label: "Enable audio",
                    labels: i18n("Enable audio", "오디오 사용"),
                    description: None,
                    descriptions: BTreeMap::new(),
                    kind: "switch",
                    section: Some("input"),
                    placeholder: None,
                    default_value: Some("true"),
                    is_required: false,
                    is_secret: false,
                    options: Vec::new(),
                },
                FieldManifest {
                    name: "microphone",
                    label: "Enable microphone",
                    labels: i18n("Enable microphone", "마이크 전달 사용"),
                    description: None,
                    descriptions: BTreeMap::new(),
                    kind: "switch",
                    section: Some("input"),
                    placeholder: None,
                    default_value: Some("false"),
                    is_required: false,
                    is_secret: false,
                    options: Vec::new(),
                },
                FieldManifest {
                    name: "file-transfer",
                    label: "File transfer",
                    labels: i18n("File transfer", "파일 전송"),
                    description: None,
                    descriptions: BTreeMap::new(),
                    kind: "select",
                    section: Some("input"),
                    placeholder: None,
                    default_value: Some("both"),
                    is_required: false,
                    is_secret: false,
                    options: vec![
                        opt("both", "Upload & download", "업로드 및 다운로드 모두 허용"),
                        opt("download", "Download only", "다운로드만 허용"),
                        opt("upload", "Upload only", "업로드만 허용"),
                        opt("none", "Disabled", "사용 안 함"),
                    ],
                },
            ],
            secret_parameters: vec!["password"],
            capabilities: CapabilitiesManifest {
                recording: false,
                sharing: false,
                tickets: true,
            },
            setup_actions: vec![SetupActionManifest {
                id: "test-connection",
                label: "Test connection",
                labels: i18n("Test connection", "연결 테스트"),
                description: "Verify reachability, TLS settings, and credentials against the voxl host.",
                descriptions: i18n(
                    "Verify reachability, TLS settings, and credentials against the voxl host.",
                    "voxl 호스트 연결 가능 여부, TLS 설정 및 인증 정보를 확인합니다.",
                ),
            }],
            client: ClientManifest {
                entry_path: "/client/index.html",
                iframe_allow: vec![
                    "fullscreen",
                    "autoplay",
                    "clipboard-read",
                    "clipboard-write",
                    "microphone",
                ],
            },
        }],
    }
}
