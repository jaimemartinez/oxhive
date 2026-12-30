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
use std::collections::HashMap;
use std::net::{IpAddr, Ipv6Addr};
use std::path::Path;
use std::sync::{Arc, Mutex};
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

/// Connections at once: from one address and in total. Nobody can use up what the others need.
const EACH: usize = 128;
const ALL: usize = 1024;
/// Between one request and the next, and what the next may take to say what it is.
const IDLE: Duration = Duration::from_secs(60);
/// The same, when more than half of the places are taken.
const CROWDED: Duration = Duration::from_secs(10);

#[derive(Default)]
struct Places(Mutex<HashMap<IpAddr, usize>>);

struct Place(Arc<Places>, IpAddr);

impl Places {
    fn take(self: &Arc<Self>, ip: IpAddr, each: usize) -> Option<Place> {
        // Whoever has one address of IPv6 has all of its /64.
        let home = match ip.to_canonical() {
            IpAddr::V6(a) => IpAddr::V6(Ipv6Addr::from(u128::from(a) >> 64 << 64)),
            a => a,
        };
        let mut used = self.0.lock().unwrap();
        let n = used.entry(home).or_default();
        // Nobody stays with none: `each` is never 0, and who leaves last is taken out.
        (*n < each).then(|| {
            *n += 1;
            Place(self.clone(), home)
        })
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        let mut used = self.0.0.lock().unwrap();
        if let Some(n) = used.get_mut(&self.1) {
            *n -= 1;
            if *n == 0 {
                used.remove(&self.1);
            }
        }
    }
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
    let turns = Arc::new(tokio::sync::Semaphore::new(ALL));
    // Without HTTPS there is a proxy in front, and everybody comes from its address.
    let (places, each) = (Arc::new(Places::default()), if tls.is_some() { EACH } else { ALL });
    let _clock = Ticking(tokio::spawn(async move {
        loop {
            let far = ticks.clone();
            let _ = tokio::task::spawn_blocking(move || far.tick()).await;
            tokio::time::sleep(Duration::from_secs(300)).await;
        }
    }));
    loop {
        let turn = turns.clone().acquire_owned().await?;
        let (tcp, peer) = match listener.accept().await {
            Ok(c) => c,
            Err(e) => {
                eprintln!("Error: {e}");
                tokio::time::sleep(Duration::from_millis(200)).await;
                continue;
            }
        };
        // Closed without an answer: whoever has that many does not need one.
        let Some(place) = places.take(peer.ip(), each) else { continue };
        let idle = if turns.available_permits() < ALL / 2 { CROWDED } else { IDLE };
        let (app, tls) = (TowerToHyperService::new(app.clone()), tls.clone());
        tokio::spawn(async move {
            let (_turn, _place) = (turn, place);
            let _ = tcp.set_nodelay(true);
            let mut http = hyper::server::conn::http1::Builder::new();
            http.timer(TokioTimer::new()).header_read_timeout(idle);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_address_has_its_share() {
        let places = Arc::new(Places::default());
        let ip = |s: &str| s.parse::<IpAddr>().unwrap();
        let mut held: Vec<_> = (0..2).map(|_| places.take(ip("192.0.2.1"), 2).unwrap()).collect();
        // The same one, as a port of both families says it.
        assert!(places.take(ip("192.0.2.1"), 2).is_none() && places.take(ip("::ffff:192.0.2.1"), 2).is_none());
        held.push(places.take(ip("192.0.2.2"), 2).unwrap());
        for a in ["2001:db8::1", "2001:db8::ffff:2"] {
            held.push(places.take(ip(a), 2).unwrap());
        }
        assert!(places.take(ip("2001:db8::3"), 2).is_none() && places.take(ip("2001:db8:0:1::3"), 2).is_some());
        held.remove(0);
        assert!(places.take(ip("192.0.2.1"), 2).is_some());
        held.clear();
        assert!(places.0.lock().unwrap().is_empty());
    }
}
