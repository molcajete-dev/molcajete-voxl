use std::net::SocketAddr;
use std::path::PathBuf;

use anyhow::{Context, bail};
use clap::Parser;

use crate::telemetry::{LogFormat, TelemetryConfig};

/// Command-line and environment configuration for `molcajete-voxl`.
#[derive(Debug, Clone, Parser)]
#[command(name = "molcajete-voxl", version, about)]
pub struct CliArgs {
    /// TCP bind address for HTTP, manifest, internal gateway API, WS, and client assets.
    #[arg(long, env = "MOLCAJETE_VOXL_LISTEN", default_value = "0.0.0.0:4832")]
    pub listen: SocketAddr,

    /// Bearer shared secret expected from molcajete-gateway on /manifest.json and /internal/*.
    #[arg(long, env = "MOLCAJETE_VOXL_SHARED_SECRET")]
    pub shared_secret: Option<String>,

    /// Path to file containing the trimmed shared secret.
    #[arg(long, env = "MOLCAJETE_VOXL_SHARED_SECRET_FILE")]
    pub shared_secret_file: Option<PathBuf>,

    /// Tracing filter level (overridden by RUST_LOG when present).
    #[arg(long, env = "MOLCAJETE_VOXL_LOG_LEVEL", default_value = "info")]
    pub log_level: String,

    /// Log output format (text or json).
    #[arg(
        long,
        env = "MOLCAJETE_VOXL_LOG_FORMAT",
        value_enum,
        default_value_t = LogFormat::Text
    )]
    pub log_format: LogFormat,

    /// Address of the telemetry HTTP listener (/metrics, /healthz, /debug/pprof/*).
    #[arg(long, env = "MOLCAJETE_VOXL_TELEMETRY_LISTEN")]
    pub telemetry_listen: Option<SocketAddr>,

    /// Serve CPU profiles on the telemetry listener (default: false).
    #[arg(
        long,
        env = "MOLCAJETE_VOXL_PROFILING",
        num_args = 0..=1,
        require_equals = true,
        default_missing_value = "true",
        default_value_t = false
    )]
    pub profiling: bool,
}

/// Validated runtime configuration.
#[derive(Debug, Clone)]
pub struct Config {
    pub listen: SocketAddr,
    pub shared_secret: Option<String>,
    pub log_level: String,
    pub log_format: LogFormat,
    pub telemetry_listen: Option<SocketAddr>,
    pub profiling: bool,
}

impl Config {
    /// Returns resolved telemetry listener and logging settings.
    pub fn telemetry(&self) -> TelemetryConfig {
        TelemetryConfig {
            log_format: self.log_format,
            telemetry_listen: self.telemetry_listen,
            profiling: self.profiling,
        }
    }
    /// Resolve runtime config from parsed CLI/env options.
    pub fn from_args(args: CliArgs) -> anyhow::Result<Self> {
        if args.shared_secret.is_some() && args.shared_secret_file.is_some() {
            bail!("--shared-secret and --shared-secret-file are mutually exclusive");
        }

        let shared_secret = match (args.shared_secret, args.shared_secret_file) {
            (Some(s), None) => {
                let trimmed = s.trim().to_string();
                if trimmed.is_empty() {
                    bail!("--shared-secret must not be empty");
                }
                Some(trimmed)
            }
            (None, Some(path)) => {
                let content = std::fs::read_to_string(&path)
                    .with_context(|| format!("failed to read {}", path.display()))?;
                let trimmed = content.trim().to_string();
                if trimmed.is_empty() {
                    bail!("shared secret file {} is empty", path.display());
                }
                Some(trimmed)
            }
            (None, None) => None,
            (Some(_), Some(_)) => unreachable!(),
        };

        Ok(Self {
            listen: args.listen,
            shared_secret,
            log_level: args.log_level,
            log_format: args.log_format,
            telemetry_listen: args.telemetry_listen,
            profiling: args.profiling,
        })
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn defaults_to_port_4832_without_secret() -> anyhow::Result<()> {
        let args = CliArgs::try_parse_from(["molcajete-voxl"])?;
        let cfg = Config::from_args(args)?;
        assert_eq!(cfg.listen, "0.0.0.0:4832".parse::<SocketAddr>()?);
        assert!(cfg.shared_secret.is_none());
        assert_eq!(cfg.log_level, "info");
        Ok(())
    }

    #[test]
    fn rejects_conflicting_or_empty_shared_secrets() {
        let both = CliArgs::try_parse_from([
            "molcajete-voxl",
            "--shared-secret",
            "abc",
            "--shared-secret-file",
            "/tmp/nope",
        ])
        .unwrap();
        assert!(Config::from_args(both).is_err());

        let empty = CliArgs::try_parse_from(["molcajete-voxl", "--shared-secret", "   "]).unwrap();
        assert!(Config::from_args(empty).is_err());
    }

    #[test]
    fn telemetry_flags_parse_defaults_and_overrides() -> anyhow::Result<()> {
        let defaults = Config::from_args(CliArgs::try_parse_from(["molcajete-voxl"])?)?;
        assert_eq!(defaults.log_format, LogFormat::Text);
        assert_eq!(defaults.telemetry_listen, None);
        assert!(!defaults.profiling);

        let configured = Config::from_args(CliArgs::try_parse_from([
            "molcajete-voxl",
            "--log-format",
            "json",
            "--telemetry-listen",
            "127.0.0.1:9103",
            "--profiling",
        ])?)?;
        assert_eq!(configured.log_format, LogFormat::Json);
        assert_eq!(configured.telemetry_listen, Some("127.0.0.1:9103".parse()?));
        assert!(configured.profiling);
        Ok(())
    }
}
