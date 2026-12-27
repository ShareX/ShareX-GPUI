//! Which servers' certificates are trusted.

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::client::WebPkiServerVerifier;
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{DigitallySignedStruct, RootCertStore, SignatureScheme};
use std::sync::Arc;

/// Checks a certificate against a list of authorities, and asks the operating system about one that fails, as .NET always
/// does. The system fetches an authority's certificate that the server should have sent along but didn't, and takes a
/// server's own certificate that its user trusts; rustls's check knows neither.
#[derive(Debug)]
struct ServerCheck {
    own: Arc<WebPkiServerVerifier>,
    system: Option<Arc<dyn ServerCertVerifier>>,
}

/// The check of servers' certificates, with `roots` as the authorities.
pub(crate) fn server_check(roots: RootCertStore) -> Result<Arc<dyn ServerCertVerifier>, String> {
    let own = WebPkiServerVerifier::builder_with_provider(Arc::new(roots), crate::http::tls_provider()).build().map_err(|e| e.to_string())?;
    Ok(Arc::new(ServerCheck { own, system: system_check() }))
}

#[cfg(any(windows, target_os = "macos"))]
fn system_check() -> Option<Arc<dyn ServerCertVerifier>> {
    match rustls_platform_verifier::Verifier::new(crate::http::tls_provider()) {
        Ok(verifier) => Some(Arc::new(verifier)),
        Err(e) => {
            log::warn!("the system can't check certificates: {e}");
            None
        }
    }
}

/// Elsewhere the system has only a list of authorities, which is among the roots already.
#[cfg(not(any(windows, target_os = "macos")))]
fn system_check() -> Option<Arc<dyn ServerCertVerifier>> {
    None
}

impl ServerCertVerifier for ServerCheck {
    fn verify_server_cert(&self, end_entity: &CertificateDer<'_>, intermediates: &[CertificateDer<'_>], name: &ServerName<'_>, ocsp: &[u8], now: UnixTime) -> Result<ServerCertVerified, rustls::Error> {
        self.own.verify_server_cert(end_entity, intermediates, name, ocsp, now).or_else(|refused| {
            let system = self.system.as_ref().ok_or_else(|| refused.clone())?;
            // The reason stays the one that is explained to the user.
            system.verify_server_cert(end_entity, intermediates, name, ocsp, now).map_err(|_| refused)
        })
    }

    fn verify_tls12_signature(&self, message: &[u8], cert: &CertificateDer<'_>, dss: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.own.verify_tls12_signature(message, cert, dss)
    }

    fn verify_tls13_signature(&self, message: &[u8], cert: &CertificateDer<'_>, dss: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.own.verify_tls13_signature(message, cert, dss)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.own.supported_verify_schemes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A system that trusts one certificate.
    #[derive(Debug)]
    struct Trusts(CertificateDer<'static>);

    impl ServerCertVerifier for Trusts {
        fn verify_server_cert(&self, end_entity: &CertificateDer<'_>, _: &[CertificateDer<'_>], _: &ServerName<'_>, _: &[u8], _: UnixTime) -> Result<ServerCertVerified, rustls::Error> {
            if *end_entity == self.0 { Ok(ServerCertVerified::assertion()) } else { Err(rustls::Error::General("the system's reason".into())) }
        }
        fn verify_tls12_signature(&self, _: &[u8], _: &CertificateDer<'_>, _: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, rustls::Error> {
            unreachable!()
        }
        fn verify_tls13_signature(&self, _: &[u8], _: &CertificateDer<'_>, _: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, rustls::Error> {
            unreachable!()
        }
        fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
            unreachable!()
        }
    }

    fn self_signed(host: &str) -> CertificateDer<'static> {
        rcgen::generate_simple_self_signed([host.to_string()]).unwrap().cert.der().clone()
    }

    #[test]
    fn a_certificate_only_the_system_trusts_is_accepted() {
        let (known, other) = (self_signed("nas.example"), self_signed("nas.example"));
        let own = WebPkiServerVerifier::builder_with_provider(Arc::new(crate::http::tls_roots()), crate::http::tls_provider()).build().unwrap();
        let check = ServerCheck { own, system: Some(Arc::new(Trusts(known.clone()))) };
        let name = ServerName::try_from("nas.example").unwrap();
        let verify = |cert| check.verify_server_cert(cert, &[], &name, &[], UnixTime::now());
        assert!(verify(&known).is_ok());
        let refused = verify(&other).unwrap_err().to_string();
        assert!(refused.starts_with("invalid peer certificate"), "{refused}");
    }

    #[test]
    fn a_certificate_nobody_trusts_is_refused() {
        let check = server_check(crate::http::tls_roots()).unwrap();
        let name = ServerName::try_from("nas.example").unwrap();
        assert!(check.verify_server_cert(&self_signed("nas.example"), &[], &name, &[], UnixTime::now()).is_err());
    }
}
