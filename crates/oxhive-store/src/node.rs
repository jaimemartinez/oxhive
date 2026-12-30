//! Who this node is and which ones it trusts: the same identity and the same list that the VM
//! manager keeps in the data folder. Pairing two nodes there is all that they need.

use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};
use tokio_rustls::rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use tokio_rustls::rustls::crypto::{CryptoProvider, aws_lc_rs as provider, verify_tls13_signature};
use tokio_rustls::rustls::pki_types::pem::PemObject;
use tokio_rustls::rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName, UnixTime};
use tokio_rustls::rustls::server::NoServerSessionStorage;
use tokio_rustls::rustls::server::danger::{ClientCertVerified, ClientCertVerifier};
use tokio_rustls::rustls::version::TLS13;
use tokio_rustls::rustls::{self, CertificateError, ClientConfig, DigitallySignedStruct, DistinguishedName, ServerConfig, SignatureScheme};

/// So that a connection meant for the manager cannot end up here, nor the other way round. The number is for what an earlier version
/// would take for something else: with another one they do not talk, and say so. See `link::Msg` for what does not need it.
const PROTOCOL: &[u8] = b"oxhive-store/2";
/// How often the list is read again.
const FRESH: Duration = Duration::from_secs(1);

pub struct Identity {
    file: PathBuf,
    cert: CertificateDer<'static>,
    key: PrivateKeyDer<'static>,
    pub fingerprint: String,
    trusted: Mutex<(Option<Instant>, Vec<String>)>,
}

pub fn fingerprint(cert: &[u8]) -> String {
    Sha256::digest(cert).iter().map(|b| format!("{b:02x}")).collect()
}

impl Identity {
    pub fn load(data: &Path) -> io::Result<Arc<Self>> {
        let pem = std::fs::read(data.join("node.pem"))?;
        let damaged = |_| io::Error::other("damaged node identity (node.pem)");
        let cert = CertificateDer::from_pem_slice(&pem).map_err(damaged)?;
        let key = PrivateKeyDer::from_pem_slice(&pem).map_err(damaged)?;
        Ok(Arc::new(Self { file: data.join("nodes.json"), fingerprint: fingerprint(&cert), cert, key, trusted: Default::default() }))
    }

    /// Whether it is still paired with this one. If the list cannot be read, nobody is.
    pub fn trusts(&self, fingerprint: &str) -> bool {
        #[derive(serde::Deserialize)]
        struct Paired {
            fingerprint: String,
        }
        let mut t = self.trusted.lock().unwrap_or_else(PoisonError::into_inner);
        // Whoever is not on it may have just been paired.
        let limit = if t.1.iter().any(|f| f == fingerprint) { FRESH } else { FRESH / 20 };
        if t.0.is_none_or(|at| at.elapsed() > limit) {
            let all: Vec<Paired> = std::fs::read(&self.file).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
            *t = (Some(Instant::now()), all.into_iter().map(|p| p.fingerprint).collect());
        }
        t.1.iter().any(|f| f == fingerprint)
    }

    /// To talk to that node and no other.
    pub fn client(self: &Arc<Self>, fingerprint: &str) -> Result<ClientConfig, rustls::Error> {
        let provider = Arc::new(provider::default_provider());
        let pinned = Pinned { only: Some(fingerprint.into()), me: self.clone(), provider: provider.clone() };
        let mut config = ClientConfig::builder_with_provider(provider)
            .with_protocol_versions(&[&TLS13])?
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(pinned))
            .with_client_auth_cert(vec![self.cert.clone()], self.key.clone_key())?;
        config.alpn_protocols = vec![PROTOCOL.to_vec()];
        Ok(config)
    }

    /// To be talked to by the paired ones.
    pub fn server(self: &Arc<Self>) -> Result<ServerConfig, rustls::Error> {
        let provider = Arc::new(provider::default_provider());
        let pinned = Pinned { only: None, me: self.clone(), provider: provider.clone() };
        let mut config = ServerConfig::builder_with_provider(provider)
            .with_protocol_versions(&[&TLS13])?
            .with_client_cert_verifier(Arc::new(pinned))
            .with_single_cert(vec![self.cert.clone()], self.key.clone_key())?;
        // A resumed session would skip the certificate, and the node may no longer be paired.
        config.session_storage = Arc::new(NoServerSessionStorage {});
        config.send_tls13_tickets = 0;
        config.alpn_protocols = vec![PROTOCOL.to_vec()];
        Ok(config)
    }
}

/// How many connections each node has with this one, so that a single one does not take the places of all.
#[derive(Default)]
pub struct Places(Mutex<HashMap<String, usize>>);

/// While it exists, that connection counts.
pub struct Taken(Arc<Places>, String);

impl Places {
    /// Of one node at the same time. All of what it does here together needs far fewer.
    pub const EACH: usize = 256;

    pub fn take(self: &Arc<Self>, fingerprint: &str) -> Option<Taken> {
        let mut all = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let mine = all.entry(fingerprint.into()).or_default();
        (*mine < Self::EACH).then(|| {
            *mine += 1;
            Taken(self.clone(), fingerprint.into())
        })
    }
}

impl Drop for Taken {
    fn drop(&mut self) {
        let mut all = self.0.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(n) = all.get_mut(&self.1) {
            *n -= 1;
            if *n == 0 {
                all.remove(&self.1);
            }
        }
    }
}

pub fn agreed(protocol: Option<&[u8]>) -> bool {
    protocol == Some(PROTOCOL)
}

/// Accepts a certificate by its fingerprint. That its owner holds the key is checked by rustls.
struct Pinned {
    only: Option<String>,
    me: Arc<Identity>,
    provider: Arc<CryptoProvider>,
}

impl std::fmt::Debug for Pinned {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("Pinned")
    }
}

impl Pinned {
    fn check(&self, cert: &CertificateDer) -> Result<(), rustls::Error> {
        let seen = fingerprint(cert);
        let ok = self.only.as_ref().is_none_or(|f| *f == seen) && self.me.trusts(&seen);
        if ok { Ok(()) } else { Err(CertificateError::ApplicationVerificationFailure.into()) }
    }

    fn old() -> rustls::Error {
        rustls::Error::General("only TLS 1.3 is accepted".into())
    }

    fn signature(&self, m: &[u8], c: &CertificateDer, d: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls13_signature(m, c, d, &self.provider.signature_verification_algorithms)
    }

    fn schemes(&self) -> Vec<SignatureScheme> {
        self.provider.signature_verification_algorithms.supported_schemes()
    }
}

impl ServerCertVerifier for Pinned {
    fn verify_server_cert(&self, cert: &CertificateDer, _: &[CertificateDer], _: &ServerName, _: &[u8], _: UnixTime) -> Result<ServerCertVerified, rustls::Error> {
        self.check(cert).map(|()| ServerCertVerified::assertion())
    }
    fn verify_tls12_signature(&self, _: &[u8], _: &CertificateDer, _: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, rustls::Error> {
        Err(Self::old())
    }
    fn verify_tls13_signature(&self, m: &[u8], c: &CertificateDer, d: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.signature(m, c, d)
    }
    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.schemes()
    }
}

impl ClientCertVerifier for Pinned {
    fn root_hint_subjects(&self) -> &[DistinguishedName] {
        &[]
    }
    fn verify_client_cert(&self, cert: &CertificateDer, _: &[CertificateDer], _: UnixTime) -> Result<ClientCertVerified, rustls::Error> {
        self.check(cert).map(|()| ClientCertVerified::assertion())
    }
    fn verify_tls12_signature(&self, _: &[u8], _: &CertificateDer, _: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, rustls::Error> {
        Err(Self::old())
    }
    fn verify_tls13_signature(&self, m: &[u8], c: &CertificateDer, d: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.signature(m, c, d)
    }
    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.schemes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_node_only_fills_its_own_places() {
        let all = Arc::new(Places::default());
        let mut one: Vec<_> = (0..Places::EACH).map(|_| all.take("a").unwrap()).collect();
        assert!(all.take("a").is_none());
        assert!(all.take("b").is_some());
        one.pop();
        let again = all.take("a").unwrap();
        assert!(all.take("a").is_none());
        drop((one, again));
        assert!(all.0.lock().unwrap().is_empty());
    }
}
