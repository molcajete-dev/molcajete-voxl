use std::net::SocketAddr;
use std::path::PathBuf;

use anyhow::{Context, bail};
use clap::Parser;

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
}

/// Validated runtime configuration.
#[derive(Debug, Clone)]
pub struct Config {
    pub listen: SocketAddr,
    pub shared_secret: Option<String>,
    pub log_level: String,
}

impl Config {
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
}
