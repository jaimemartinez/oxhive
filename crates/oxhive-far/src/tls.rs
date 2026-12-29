//! HTTPS with a certificate of its own, which is given to the other server together with the key.

use crate::keys::private;
use crate::{Far, handle};
use anyhow::{Context, Result};
use axum::Router;
use hyper_util::rt::{TokioIo, TokioTimer};
use hyper_util::service::TowerToHyperService;
use rcgen::{CertificateParams, KeyPair};
use rustls::ServerConfig;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use tokio::net::TcpListener;
use tokio_rustls::TlsAcceptor;

/// The certificate in PEM, for these names and addresses. With other names there is another, but of
/// the same key, so those who trust the first one go on trusting it. Without names, the last one.
pub fn certificate(dir: &Path, names: &[String]) -> Result<String> {
    let (cert, key, for_names) = (dir.join("certificate.pem"), dir.join("certificate.key"), dir.join("certificate.names"));
    let wanted = names.join("\n");
    if !cert.exists() || !names.is_empty() && std::fs::read_to_string(&for_names).ok().as_ref() != Some(&wanted) {
        if !key.exists() {
            private(&key, KeyPair::generate()?.serialize_pem().as_bytes())?;
        }
        let pair = KeyPair::from_pem(&std::fs::read_to_string(&key)?).context("certificate.key is damaged")?;
        let made = CertificateParams::new(names.to_vec()).and_then(|p| p.self_signed(&pair)).context("cannot make a certificate for those names")?;
        private(&cert, made.pem().as_bytes())?;
        private(&for_names, wanted.as_bytes())?;
    }
    std::fs::read_to_string(&cert).context("cannot read the certificate")
}

fn config(dir: &Path) -> Result<ServerConfig> {
    let certs = CertificateDer::pem_file_iter(dir.join("certificate.pem"))?.collect::<Result<Vec<_>, _>>()?;
    let key = PrivateKeyDer::from_pem_file(dir.join("certificate.key"))?;
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    Ok(ServerConfig::builder_with_provider(provider).with_safe_default_protocol_versions()?.with_no_client_auth().with_single_cert(certs, key)?)
}

/// Until whoever listens stops.
struct Ticking(tokio::task::JoinHandle<()>);

impl Drop for Ticking {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// `dir` with the certificate, or None to go without HTTPS.
pub async fn serve(listener: TcpListener, far: Arc<Far>, dir: Option<&Path>) -> Result<()> {
    let tls = dir.map(config).transpose()?.map(|c| TlsAcceptor::from(Arc::new(c)));
    let ticks = far.clone();
    let app = Router::new().fallback(handle).with_state(far);
    let turns = Arc::new(tokio::sync::Semaphore::new(1024));
    let _clock = Ticking(tokio::spawn(async move {
        loop {
            let far = ticks.clone();
            let _ = tokio::task::spawn_blocking(move || far.tick()).await;
            tokio::time::sleep(Duration::from_secs(300)).await;
        }
    }));
    loop {
        let turn = turns.clone().acquire_owned().await?;
        let (tcp, _) = match listener.accept().await {
            Ok(c) => c,
            Err(e) => {
                eprintln!("Error: {e}");
                tokio::time::sleep(Duration::from_millis(200)).await;
                continue;
            }
        };
        let (app, tls) = (TowerToHyperService::new(app.clone()), tls.clone());
        tokio::spawn(async move {
            let _turn = turn;
            let _ = tcp.set_nodelay(true);
            let mut http = hyper::server::conn::http1::Builder::new();
            http.timer(TokioTimer::new()).header_read_timeout(Duration::from_secs(60));
            match tls {
                None => drop(http.serve_connection(TokioIo::new(tcp), app).await),
                Some(t) => {
                    if let Ok(Ok(s)) = tokio::time::timeout(Duration::from_secs(20), t.accept(tcp)).await {
                        drop(http.serve_connection(TokioIo::new(s), app).await);
                    }
                }
            }
        });
    }
}
