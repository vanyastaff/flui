//! The HTTPS client every command that asks the network fetches with: `ureq`
//! over rustls, the system's trust store deciding through the platform
//! verifier, as the built-in HTTP capability of a Linux host does (ADR-0280).

use std::sync::Arc;
use std::time::Duration;

/// A client that speaks only `https`, follows no redirect, gives an answer of
/// any status to its caller, and ends each exchange after `deadline`, the
/// connection included.
pub(crate) fn agent(deadline: Duration) -> ureq::Agent {
    let tls = ureq::tls::TlsConfig::builder()
        .provider(ureq::tls::TlsProvider::Rustls)
        .root_certs(ureq::tls::RootCerts::PlatformVerifier)
        .unversioned_rustls_crypto_provider(Arc::new(rustls::crypto::aws_lc_rs::default_provider()))
        .build();
    ureq::Agent::config_builder()
        .tls_config(tls)
        .https_only(true)
        .max_redirects(0)
        .http_status_as_error(false)
        .timeout_global(Some(deadline))
        .build()
        .new_agent()
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    /// A key or an archive never leaves in the clear: an address without TLS
    /// is refused before anything connects to it.
    #[test]
    fn an_address_without_tls_is_refused() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("a port");
        let address = listener.local_addr().expect("its address");
        listener.set_nonblocking(true).expect("no waiting");
        let refused = super::agent(Duration::from_secs(5))
            .get(format!("http://{address}/"))
            .call()
            .expect_err("no TLS");
        assert!(
            matches!(refused, ureq::Error::RequireHttpsOnly(_)),
            "{refused}"
        );
        assert!(listener.accept().is_err(), "nothing connected");
    }
}
