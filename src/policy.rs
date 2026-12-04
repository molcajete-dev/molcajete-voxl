use std::sync::atomic::{AtomicBool, Ordering};

use serde_json::{Map, Value, json};

use crate::session::SessionRestrictions;
use crate::upstream::{FileTransferMode, PresentMode, UpstreamConfig};

const READ_ONLY_COMMANDS: &[&str] = &["a", "v", "au", "kf", "po"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClientTextAction {
    Forward { pong_seq: Option<u64> },
    Drop,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServerTextAction {
    Forward,
    Rewrite(String),
    Ping(u64),
    Drop,
}

/// Enforces `molcajete` gateway restrictions and connection-level capabilities
/// in both directions on the `voxl` WebSocket and `/files/*` HTTP endpoints.
#[derive(Debug)]
pub struct SessionPolicy {
    pub restriction_read_only: bool,
    pub disable_copy: bool,
    pub disable_paste: bool,
    pub cfg_audio: bool,
    pub cfg_microphone: bool,
    pub cfg_dynamic_resize: bool,
    pub cfg_file_transfer: FileTransferMode,
    pub present_mode: PresentMode,

    upstream_read_only: AtomicBool,
    upstream_audio: AtomicBool,
    upstream_mic: AtomicBool,
    upstream_files_upload: AtomicBool,
    upstream_files_download: AtomicBool,
}

impl SessionPolicy {
    pub fn new(cfg: &UpstreamConfig, restrictions: &SessionRestrictions) -> Self {
        Self {
            restriction_read_only: restrictions.read_only,
            disable_copy: restrictions.disable_copy,
            disable_paste: restrictions.disable_paste,
            cfg_audio: cfg.audio,
            cfg_microphone: cfg.microphone,
            cfg_dynamic_resize: cfg.dynamic_resize,
            cfg_file_transfer: cfg.file_transfer,
            present_mode: cfg.present_mode,

            upstream_read_only: AtomicBool::new(false),
            upstream_audio: AtomicBool::new(true),
            upstream_mic: AtomicBool::new(true),
            upstream_files_upload: AtomicBool::new(true),
            upstream_files_download: AtomicBool::new(true),
        }
    }

    pub fn effective_read_only(&self) -> bool {
        self.restriction_read_only || self.upstream_read_only.load(Ordering::Acquire)
    }

    pub fn effective_audio(&self) -> bool {
        self.cfg_audio && self.upstream_audio.load(Ordering::Acquire)
    }

    pub fn effective_mic(&self) -> bool {
        !self.effective_read_only()
            && self.cfg_microphone
            && self.upstream_mic.load(Ordering::Acquire)
    }

    pub fn effective_resize(&self) -> bool {
        !self.effective_read_only() && self.cfg_dynamic_resize
    }

    pub fn allow_download(&self) -> bool {
        matches!(
            self.cfg_file_transfer,
            FileTransferMode::Both | FileTransferMode::Download
        ) && self.upstream_files_download.load(Ordering::Acquire)
    }

    pub fn allow_upload(&self) -> bool {
        !self.effective_read_only()
            && matches!(
                self.cfg_file_transfer,
                FileTransferMode::Both | FileTransferMode::Upload
            )
            && self.upstream_files_upload.load(Ordering::Acquire)
    }

    pub fn can_list_files(&self) -> bool {
        self.allow_download() || self.allow_upload()
    }

    pub fn filter_client_text(&self, text: &str) -> ClientTextAction {
        let (cmd, rest) = text.split_once(',').unwrap_or((text, ""));
        let cmd = cmd.trim();

        if self.effective_read_only() && !READ_ONLY_COMMANDS.contains(&cmd) {
            return ClientTextAction::Drop;
        }

        match cmd {
            "po" => {
                let seq = rest.trim().parse::<u64>().ok();
                ClientTextAction::Forward { pong_seq: seq }
            }
            "au" => {
                if !self.effective_audio() && rest.trim() == "1" {
                    ClientTextAction::Drop
                } else {
                    ClientTextAction::Forward { pong_seq: None }
                }
            }
            "mi" if !self.effective_mic() => ClientTextAction::Drop,
            "sz" if !self.effective_resize() => ClientTextAction::Drop,
            "c" if self.disable_paste => ClientTextAction::Drop,
            _ => ClientTextAction::Forward { pong_seq: None },
        }
    }

    pub fn filter_client_binary(&self, data: &[u8]) -> bool {
        if self.effective_read_only() {
            return false;
        }
        let Some(&tag) = data.first() else {
            return false;
        };
        match tag {
            // 0x11: clipboard image (PNG)
            0x11 => !self.disable_paste,
            // 0x12: mic Opus, 0x13: mic PCM
            0x12 | 0x13 => self.effective_mic(),
            _ => true,
        }
    }

    pub fn filter_server_text(&self, text: &str) -> ServerTextAction {
        let Ok(mut val) = serde_json::from_str::<Value>(text) else {
            return ServerTextAction::Forward;
        };
        let Some(obj) = val.as_object_mut() else {
            return ServerTextAction::Forward;
        };
        let Some(msg_type) = obj.get("t").and_then(Value::as_str) else {
            return ServerTextAction::Forward;
        };

        match msg_type {
            "hello" => match self.clamp_hello(obj) {
                Some(rewritten) => ServerTextAction::Rewrite(rewritten),
                None => ServerTextAction::Forward,
            },
            "ping" => match obj.get("s").and_then(Value::as_u64) {
                Some(seq) => ServerTextAction::Ping(seq),
                None => ServerTextAction::Forward,
            },
            "clip" => {
                if self.disable_copy {
                    ServerTextAction::Drop
                } else {
                    ServerTextAction::Forward
                }
            }
            "mic" => {
                if !self.effective_mic() {
                    ServerTextAction::Drop
                } else {
                    ServerTextAction::Forward
                }
            }
            _ => ServerTextAction::Forward,
        }
    }

    pub fn filter_server_binary(&self, data: &[u8]) -> bool {
        let Some(&tag) = data.first() else {
            return false;
        };
        match tag {
            // 0x02: desktop audio (Opus)
            0x02 => self.effective_audio(),
            // 0x04: clipboard image (PNG)
            0x04 => !self.disable_copy,
            // 0x01 (Video), 0x03 (Cursor), and future binary frames pass untouched.
            _ => true,
        }
    }

    /// Updates upstream capability flags from `hello` and clamps the JSON payload
    /// in place while preserving any unknown fields (e.g. future HW-encoder metadata).
    fn clamp_hello(&self, obj: &mut Map<String, Value>) -> Option<String> {
        let upstream_ro = obj
            .get("readOnly")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let upstream_au = obj.get("audio").and_then(Value::as_bool).unwrap_or(false);
        let upstream_mi = obj.get("mic").and_then(Value::as_bool).unwrap_or(false);
        self.upstream_read_only
            .store(upstream_ro, Ordering::Release);
        self.upstream_audio.store(upstream_au, Ordering::Release);
        self.upstream_mic.store(upstream_mi, Ordering::Release);

        let effective_ro = self.restriction_read_only || upstream_ro;
        let effective_au = self.cfg_audio && upstream_au;
        let effective_mi = !effective_ro && self.cfg_microphone && upstream_mi;

        obj.insert("readOnly".to_string(), Value::Bool(effective_ro));
        obj.insert("audio".to_string(), Value::Bool(effective_au));
        obj.insert("mic".to_string(), Value::Bool(effective_mi));

        if effective_ro || !self.cfg_dynamic_resize {
            obj.remove("resize");
        }
        if effective_ro {
            obj.remove("displays");
        }

        if let Some(files_val) = obj.get_mut("files")
            && let Some(files_obj) = files_val.as_object_mut()
        {
            let up_ul = files_obj
                .get("upload")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let up_dl = files_obj
                .get("download")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let up_drop = files_obj
                .get("drop")
                .and_then(Value::as_bool)
                .unwrap_or(false);

            self.upstream_files_upload.store(up_ul, Ordering::Release);
            self.upstream_files_download.store(up_dl, Ordering::Release);

            let allow_ul = !effective_ro
                && matches!(
                    self.cfg_file_transfer,
                    FileTransferMode::Both | FileTransferMode::Upload
                )
                && up_ul;
            let allow_dl = matches!(
                self.cfg_file_transfer,
                FileTransferMode::Both | FileTransferMode::Download
            ) && up_dl;

            if !allow_ul && !allow_dl {
                obj.remove("files");
            } else {
                files_obj.insert("upload".to_string(), Value::Bool(allow_ul));
                files_obj.insert("download".to_string(), Value::Bool(allow_dl));
                if files_obj.contains_key("drop") {
                    files_obj.insert("drop".to_string(), Value::Bool(allow_ul && up_drop));
                }
            }
        } else {
            self.upstream_files_upload.store(false, Ordering::Release);
            self.upstream_files_download.store(false, Ordering::Release);
        }

        obj.insert(
            "molcajete".to_string(),
            json!({
                "disableCopy": self.disable_copy,
                "disablePaste": self.disable_paste,
                "presentMode": self.present_mode.as_str(),
            }),
        );

        serde_json::to_string(obj).ok()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::collections::HashMap;

    use super::*;

    fn base_cfg() -> UpstreamConfig {
        let mut p = HashMap::new();
        p.insert("hostname".into(), "127.0.0.1".into());
        p.insert("audio".into(), "true".into());
        p.insert("microphone".into(), "true".into());
        p.insert("dynamic-resize".into(), "true".into());
        p.insert("file-transfer".into(), "both".into());
        UpstreamConfig::from_parameters(&p).unwrap()
    }

    fn sample_hello() -> String {
        json!({
            "t": "hello",
            "w": 1920,
            "h": 1080,
            "os": "linux",
            "audio": true,
            "mic": true,
            "resize": { "scale": 1.0 },
            "displays": { "selected": 1, "available": [{ "id": 1, "name": "Main" }] },
            "files": { "drop": true, "upload": true, "download": true, "dir": "Downloads" },
            "encoder": "videotoolbox"
        })
        .to_string()
    }

    #[test]
    fn read_only_clamps_hello_and_blocks_mutating_commands() {
        let cfg = base_cfg();
        let policy = SessionPolicy::new(
            &cfg,
            &SessionRestrictions {
                read_only: true,
                disable_copy: false,
                disable_paste: false,
            },
        );

        let ServerTextAction::Rewrite(rewritten) = policy.filter_server_text(&sample_hello())
        else {
            panic!("expected rewritten hello");
        };
        let v: Value = serde_json::from_str(&rewritten).unwrap();
        assert_eq!(v["readOnly"], true);
        assert_eq!(v["mic"], false);
        assert_eq!(v["audio"], true);
        assert!(v.get("resize").is_none());
        assert!(v.get("displays").is_none());
        assert_eq!(v["files"]["upload"], false);
        assert_eq!(v["files"]["drop"], false);
        assert_eq!(v["files"]["download"], true);
        assert_eq!(v["encoder"], "videotoolbox");

        assert_eq!(
            policy.filter_client_text("a,42"),
            ClientTextAction::Forward { pong_seq: None }
        );
        assert_eq!(
            policy.filter_client_text("po,99"),
            ClientTextAction::Forward { pong_seq: Some(99) }
        );
        assert_eq!(policy.filter_client_text("m,10,20"), ClientTextAction::Drop);
        assert_eq!(policy.filter_client_text("k,65,1"), ClientTextAction::Drop);
        assert_eq!(policy.filter_client_text("c,hello"), ClientTextAction::Drop);
        assert_eq!(
            policy.filter_client_text("sz,800,600"),
            ClientTextAction::Drop
        );
        assert!(!policy.filter_client_binary(&[0x11, 1, 2, 3]));
        assert!(!policy.filter_client_binary(&[0x12, 1, 2, 3]));
        assert!(!policy.allow_upload());
        assert!(policy.allow_download());
    }

    #[test]
    fn clipboard_and_media_policies_enforce_both_directions() {
        let mut p = HashMap::new();
        p.insert("hostname".into(), "127.0.0.1".into());
        p.insert("audio".into(), "false".into());
        p.insert("microphone".into(), "false".into());
        p.insert("dynamic-resize".into(), "false".into());
        p.insert("file-transfer".into(), "none".into());
        let cfg = UpstreamConfig::from_parameters(&p).unwrap();

        let policy = SessionPolicy::new(
            &cfg,
            &SessionRestrictions {
                read_only: false,
                disable_copy: true,
                disable_paste: true,
            },
        );

        let ServerTextAction::Rewrite(rewritten) = policy.filter_server_text(&sample_hello())
        else {
            panic!("expected rewritten hello");
        };
        let v: Value = serde_json::from_str(&rewritten).unwrap();
        assert_eq!(v["audio"], false);
        assert_eq!(v["mic"], false);
        assert!(v.get("files").is_none());
        assert!(v.get("resize").is_none());
        assert_eq!(v["molcajete"]["disableCopy"], true);
        assert_eq!(v["molcajete"]["disablePaste"], true);

        // Copy blocked (server -> client)
        assert_eq!(
            policy.filter_server_text(r#"{"t":"clip","d":"secret"}"#),
            ServerTextAction::Drop
        );
        assert!(!policy.filter_server_binary(&[0x04, 0x89, 0x50]));
        // Audio blocked
        assert!(!policy.filter_server_binary(&[0x02, 0x01]));
        // Video & cursor still pass
        assert!(policy.filter_server_binary(&[0x01, 0x00]));
        assert!(policy.filter_server_binary(&[0x03, 0x00]));

        // Paste blocked (client -> server)
        assert_eq!(policy.filter_client_text("c,paste"), ClientTextAction::Drop);
        assert!(!policy.filter_client_binary(&[0x11, 0x01]));
        // Audio/mic/resize commands blocked
        assert_eq!(policy.filter_client_text("au,1"), ClientTextAction::Drop);
        assert_eq!(
            policy.filter_client_text("au,0"),
            ClientTextAction::Forward { pong_seq: None }
        );
        assert_eq!(policy.filter_client_text("mi,1"), ClientTextAction::Drop);
        assert_eq!(
            policy.filter_client_text("sz,100,100"),
            ClientTextAction::Drop
        );
        // Normal input still works
        assert_eq!(
            policy.filter_client_text("m,100,200"),
            ClientTextAction::Forward { pong_seq: None }
        );
        assert!(!policy.can_list_files());
    }
}
