use std::fmt;
use std::sync::Arc;

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{CryptoProvider, WebPkiSupportedAlgorithms, ring};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{
    ClientConfig, DigitallySignedStruct, Error as TlsError, RootCertStore, SignatureScheme,
};
use sha2::{Digest, Sha256};

#[allow(deprecated)]
fn ring_provider() -> CryptoProvider {
    ring::default_provider()
}

pub fn install_default_crypto_provider() {
    let _ = ring_provider().install_default();
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TlsPolicy {
    System,
    PinnedSha256([u8; 32]),
    Insecure,
}

/// Parses a SHA-256 certificate fingerprint (optional `sha256:` prefix, colons/spaces allowed).
pub fn parse_sha256_fingerprint(raw: &str) -> Result<[u8; 32], String> {
    let trimmed = raw.trim();
    let without_prefix = trimmed
        .strip_prefix("sha256:")
        .or_else(|| trimmed.strip_prefix("SHA256:"))
        .unwrap_or(trimmed);
    let cleaned: String = without_prefix
        .chars()
        .filter(|c| !c.is_ascii_whitespace() && *c != ':')
        .collect();
    if cleaned.len() != 64 {
        return Err(format!(
            "tls-fingerprint must be 64 hex characters (got {})",
            cleaned.len()
        ));
    }
    let decoded = hex::decode(&cleaned).map_err(|e| format!("invalid tls-fingerprint hex: {e}"))?;
    let mut out = [0u8; 32];
    out.copy_from_slice(&decoded);
    Ok(out)
}

pub fn build_client_config(policy: &TlsPolicy) -> anyhow::Result<Arc<ClientConfig>> {
    let builder = ClientConfig::builder_with_provider(Arc::new(ring_provider()))
        .with_safe_default_protocol_versions()?;

    let config = match policy {
        TlsPolicy::System => {
            let mut roots = RootCertStore::empty();
            roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
            let native = rustls_native_certs::load_native_certs();
            for cert in native.certs {
                let _ = roots.add(cert);
            }
            builder.with_root_certificates(roots).with_no_client_auth()
        }
        TlsPolicy::PinnedSha256(expected) => builder
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(CustomCertVerifier::pinned(*expected)))
            .with_no_client_auth(),
        TlsPolicy::Insecure => builder
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(CustomCertVerifier::insecure()))
            .with_no_client_auth(),
    };

    Ok(Arc::new(config))
}

struct CustomCertVerifier {
    expected_sha256: Option<[u8; 32]>,
    algs: WebPkiSupportedAlgorithms,
}

impl fmt::Debug for CustomCertVerifier {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CustomCertVerifier")
            .field("pinned", &self.expected_sha256.is_some())
            .finish()
    }
}

impl CustomCertVerifier {
    fn pinned(expected: [u8; 32]) -> Self {
        Self {
            expected_sha256: Some(expected),
            algs: ring_provider().signature_verification_algorithms,
        }
    }

    fn insecure() -> Self {
        Self {
            expected_sha256: None,
            algs: ring_provider().signature_verification_algorithms,
        }
    }
}

impl ServerCertVerifier for CustomCertVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, TlsError> {
        if let Some(expected) = self.expected_sha256 {
            let actual = Sha256::digest(end_entity.as_ref());
            if actual.as_slice() != expected {
                return Err(TlsError::General(format!(
                    "TLS certificate SHA-256 mismatch: expected {}, got {}",
                    hex::encode(expected),
                    hex::encode(actual)
                )));
            }
        }
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, TlsError> {
        rustls::crypto::verify_tls12_signature(message, cert, dss, &self.algs)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, TlsError> {
        rustls::crypto::verify_tls13_signature(message, cert, dss, &self.algs)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.algs.supported_schemes()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn parses_hex_fingerprints_with_prefix_and_colons() {
        let raw = "sha256:00:11:22:33:44:55:66:77:88:99:aa:bb:cc:dd:ee:ff:00:11:22:33:44:55:66:77:88:99:aa:bb:cc:dd:ee:ff";
        let parsed = parse_sha256_fingerprint(raw).unwrap();
        assert_eq!(parsed[0], 0x00);
        assert_eq!(parsed[1], 0x11);
        assert_eq!(parsed[31], 0xff);

        assert!(parse_sha256_fingerprint("deadbeef").is_err());
        assert!(parse_sha256_fingerprint(&"zz".repeat(32)).is_err());
    }

    #[test]
    fn builds_all_tls_policy_configs() {
        install_default_crypto_provider();
        assert!(build_client_config(&TlsPolicy::System).is_ok());
        assert!(build_client_config(&TlsPolicy::PinnedSha256([0xab; 32])).is_ok());
        assert!(build_client_config(&TlsPolicy::Insecure).is_ok());
    }
}
