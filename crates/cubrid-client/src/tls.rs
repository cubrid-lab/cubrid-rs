//! rustls configuration shared by the sync and Tokio clients.

use std::sync::Arc;

use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, ServerName};
use rustls::{ClientConfig, RootCertStore};

use crate::dsn::Dsn;

fn invalid(message: String) -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::InvalidInput, message)
}

/// The verifying client configuration and server name for `dsn`.
///
/// Internal: exposed only so that `cubrid-tokio` uses the same trust rules.
pub fn client_config(dsn: &Dsn) -> std::io::Result<(Arc<ClientConfig>, ServerName<'static>)> {
    let mut roots = RootCertStore::empty();
    match &dsn.ssl_ca {
        Some(path) => {
            let certs = CertificateDer::pem_file_iter(path)
                .map_err(|e| invalid(format!("cannot read ssl_ca {path}: {e}")))?;
            for cert in certs {
                let cert = cert.map_err(|e| invalid(format!("bad PEM in ssl_ca {path}: {e}")))?;
                roots
                    .add(cert)
                    .map_err(|e| invalid(format!("bad certificate in ssl_ca {path}: {e}")))?;
            }
            if roots.is_empty() {
                return Err(invalid(format!("no certificate in ssl_ca {path}")));
            }
        }
        None => roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned()),
    }
    // rustls deprecates its ring provider (0.23.48+) only because it has no
    // post-quantum key exchange; CUBRID 11.4 brokers (OpenSSL 1.1.1) cannot
    // negotiate one either.
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| invalid(e.to_string()))?
        .with_root_certificates(roots)
        .with_no_client_auth();
    let name = ServerName::try_from(dsn.host.clone())
        .map_err(|e| invalid(format!("invalid TLS server name {}: {e}", dsn.host)))?;
    Ok((Arc::new(config), name))
}
