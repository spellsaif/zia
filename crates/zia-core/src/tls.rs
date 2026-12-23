//! Pure-Rust TLS configuration helpers backed by `rustls` (`ring`) and `webpki-roots`.

use std::fs;
use std::path::Path;
use std::sync::{Arc, OnceLock};

use compio::tls::{TlsAcceptor, TlsConnector};
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName};
use rustls::{ClientConfig, RootCertStore, ServerConfig};

fn ring_provider() -> Arc<rustls::crypto::CryptoProvider> {
    // Stay on `ring` for v0.1.0 so Linux/macOS/Windows builds do not require cmake/nasm for aws-lc-sys.
    #[allow(deprecated)]
    let provider = rustls::crypto::ring::default_provider();
    Arc::new(provider)
}

/// Returns the lazily initialized default TLS client configuration trusting Mozilla root CAs.
pub fn default_client_config() -> Arc<ClientConfig> {
    static DEFAULT: OnceLock<Arc<ClientConfig>> = OnceLock::new();
    Arc::clone(DEFAULT.get_or_init(|| {
        let mut roots = RootCertStore::empty();
        roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        let config = ClientConfig::builder_with_provider(ring_provider())
            .with_safe_default_protocol_versions()
            .expect("ring provider supports default TLS protocol versions")
            .with_root_certificates(roots)
            .with_no_client_auth();
        Arc::new(config)
    }))
}

/// Parses one or more X.509 certificates from a PEM byte slice.
pub fn load_certs_from_pem(pem: &[u8]) -> Result<Vec<CertificateDer<'static>>, String> {
    let certs: Vec<CertificateDer<'static>> = CertificateDer::pem_slice_iter(pem)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|err| format!("failed to parse TLS certificate PEM: {err}"))?;
    if certs.is_empty() {
        return Err("TLS certificate PEM contains no certificates".to_string());
    }
    Ok(certs)
}

/// Parses a single private key (PKCS#8, PKCS#1, or SEC1) from a PEM byte slice.
pub fn load_private_key_from_pem(pem: &[u8]) -> Result<PrivateKeyDer<'static>, String> {
    PrivateKeyDer::from_pem_slice(pem)
        .map_err(|err| format!("failed to parse TLS private key PEM: {err}"))
}

/// Builds a [`ClientConfig`] trusting the standard WebPKI roots plus the supplied PEM CA cert(s).
pub fn client_config_with_extra_ca_pem(ca_pem: &[u8]) -> Result<Arc<ClientConfig>, String> {
    let certs = load_certs_from_pem(ca_pem)?;
    let mut roots = RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    for cert in certs {
        roots
            .add(cert)
            .map_err(|err| format!("failed to add custom CA certificate: {err}"))?;
    }
    let config = ClientConfig::builder_with_provider(ring_provider())
        .with_safe_default_protocol_versions()
        .map_err(|err| format!("failed to configure TLS protocol versions: {err}"))?
        .with_root_certificates(roots)
        .with_no_client_auth();
    Ok(Arc::new(config))
}

/// Builds a [`ServerConfig`] from PEM-encoded certificate chain and private key bytes.
pub fn load_server_config_from_pem(
    cert_pem: &[u8],
    key_pem: &[u8],
) -> Result<Arc<ServerConfig>, String> {
    let certs = load_certs_from_pem(cert_pem)?;
    let key = load_private_key_from_pem(key_pem)?;
    let mut config = ServerConfig::builder_with_provider(ring_provider())
        .with_safe_default_protocol_versions()
        .map_err(|err| format!("failed to configure TLS protocol versions: {err}"))?
        .with_no_client_auth()
        .with_single_cert(certs, key)
        .map_err(|err| format!("invalid TLS certificate or private key: {err}"))?;
    config.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
    Ok(Arc::new(config))
}

/// Loads a [`TlsAcceptor`] from PEM certificate and private key files on disk.
pub fn load_tls_acceptor_from_paths(
    cert_path: &Path,
    key_path: &Path,
) -> Result<TlsAcceptor, String> {
    let cert_pem = fs::read(cert_path)
        .map_err(|err| format!("failed to read TLS cert '{}': {err}", cert_path.display()))?;
    let key_pem = fs::read(key_path)
        .map_err(|err| format!("failed to read TLS key '{}': {err}", key_path.display()))?;
    let config = load_server_config_from_pem(&cert_pem, &key_pem)?;
    Ok(TlsAcceptor::from(config))
}

/// Wraps a [`ClientConfig`] in a `compio` [`TlsConnector`].
pub fn connector_from_config(config: Arc<ClientConfig>) -> TlsConnector {
    TlsConnector::from(config)
}

/// Normalizes a URL host string (stripping IPv6 brackets) for TLS SNI / verification.
pub fn normalize_tls_domain(host: &str) -> Result<String, String> {
    let trimmed = host.trim_start_matches('[').trim_end_matches(']');
    ServerName::try_from(trimmed.to_string())
        .map_err(|_| format!("invalid TLS server name: {host}"))?;
    Ok(trimmed.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_tls_domain_handles_dns_ipv4_and_ipv6() {
        assert_eq!(normalize_tls_domain("example.com").unwrap(), "example.com");
        assert_eq!(normalize_tls_domain("127.0.0.1").unwrap(), "127.0.0.1");
        assert_eq!(normalize_tls_domain("[::1]").unwrap(), "::1");
        assert!(normalize_tls_domain("").is_err());
    }

    #[test]
    fn pem_loaders_reject_empty_or_invalid_inputs() {
        assert!(load_certs_from_pem(b"").is_err());
        assert!(load_private_key_from_pem(b"not a key").is_err());
        assert!(client_config_with_extra_ca_pem(b"").is_err());
    }
}
