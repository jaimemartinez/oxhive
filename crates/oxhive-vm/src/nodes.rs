//! Other nodes this one trusts, and the encrypted channel with them.
//!
//! Each node has a certificate of its own and pairing means writing down the fingerprint of the
//! other's, on both sides. There is no authority and the dates are not looked at: a certificate
//! that expires would cut the nodes off without anybody having changed anything.

use crate::error::{Error, Result};
use crate::listen::Door;
use crate::manager::write_atomic;
use crate::model::is_safe_name;
use crate::remote::{Attend, PROTOCOL, Remote};
use anyhow::{Context, bail};
use oxhive_store::node::Places;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock, RwLock};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;
use tokio_rustls::rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use tokio_rustls::rustls::crypto::{CryptoProvider, aws_lc_rs as provider, verify_tls13_signature};
use tokio_rustls::rustls::pki_types::pem::PemObject;
use tokio_rustls::rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName, UnixTime};
use tokio_rustls::rustls::server::NoServerSessionStorage;
use tokio_rustls::rustls::server::danger::{ClientCertVerified, ClientCertVerifier};
use tokio_rustls::rustls::version::TLS13;
use tokio_rustls::rustls::{CertificateError, ClientConfig, DigitallySignedStruct, DistinguishedName, ServerConfig, SignatureScheme};
use tokio_rustls::{TlsAcceptor, TlsConnector, TlsStream, rustls};

const CONNECT: Duration = Duration::from_secs(5);
const MAX_LINE: u64 = 1 << 20;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Peer {
    pub name: String,
    /// SHA-256 of its certificate, in hexadecimal: this is its identity.
    pub fingerprint: String,
    /// Where it listens. Without one it can send machines to this node but not receive them.
    #[serde(default)]
    pub address: Option<String>,
}

type Peers = Arc<RwLock<Vec<Peer>>>;

/// What the audit log says in the place of what names nothing.
pub const NOT_KNOWN: &str = "(not known)";

/// Whether it can be the fingerprint of a node, also as it is copied from its page.
pub fn is_fingerprint(s: &str) -> bool {
    let (digits, rest): (Vec<char>, Vec<char>) = s.chars().partition(char::is_ascii_hexdigit);
    digits.len() == 64 && rest.iter().all(|c| [':', ' '].contains(c))
}

pub struct Nodes {
    file: PathBuf,
    cert: CertificateDer<'static>,
    key: PrivateKeyDer<'static>,
    pub fingerprint: String,
    peers: Peers,
    /// Where the others reach this one.
    pub door: Arc<Door>,
    pub remote: Arc<Remote>,
    /// Who attends to the networks between nodes.
    pub networks: Arc<OnceLock<Attend>>,
}

fn fingerprint(cert: &[u8]) -> String {
    Sha256::digest(cert).iter().map(|b| format!("{b:02x}")).collect()
}

/// Accepts a certificate by its fingerprint. That its owner holds the key is checked by rustls.
#[derive(Debug)]
struct Pinned {
    accepted: Accepted,
    provider: Arc<CryptoProvider>,
}

#[derive(Debug)]
enum Accepted {
    One(String),
    Paired(Peers),
}

impl Pinned {
    fn check(&self, cert: &CertificateDer) -> std::result::Result<(), rustls::Error> {
        let seen = fingerprint(cert);
        let known = match &self.accepted {
            Accepted::One(f) => *f == seen,
            Accepted::Paired(p) => p.read().unwrap().iter().any(|p| p.fingerprint == seen),
        };
        if known { Ok(()) } else { Err(CertificateError::ApplicationVerificationFailure.into()) }
    }

    fn signature(&self, message: &[u8], cert: &CertificateDer, dss: &DigitallySignedStruct) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls13_signature(message, cert, dss, &self.provider.signature_verification_algorithms)
    }

    fn old_tls() -> rustls::Error {
        rustls::Error::General("only TLS 1.3 is accepted".into())
    }

    fn schemes(&self) -> Vec<SignatureScheme> {
        self.provider.signature_verification_algorithms.supported_schemes()
    }
}

impl ServerCertVerifier for Pinned {
    fn verify_server_cert(&self, cert: &CertificateDer, _: &[CertificateDer], _: &ServerName, _: &[u8], _: UnixTime) -> std::result::Result<ServerCertVerified, rustls::Error> {
        self.check(cert).map(|()| ServerCertVerified::assertion())
    }
    fn verify_tls12_signature(&self, _: &[u8], _: &CertificateDer, _: &DigitallySignedStruct) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        Err(Self::old_tls())
    }
    fn verify_tls13_signature(&self, m: &[u8], c: &CertificateDer, d: &DigitallySignedStruct) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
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
    fn verify_client_cert(&self, cert: &CertificateDer, _: &[CertificateDer], _: UnixTime) -> std::result::Result<ClientCertVerified, rustls::Error> {
        self.check(cert).map(|()| ClientCertVerified::assertion())
    }
    fn verify_tls12_signature(&self, _: &[u8], _: &CertificateDer, _: &DigitallySignedStruct) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        Err(Self::old_tls())
    }
    fn verify_tls13_signature(&self, m: &[u8], c: &CertificateDer, d: &DigitallySignedStruct) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        self.signature(m, c, d)
    }
    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.schemes()
    }
}

/// Why there is no connection with another node, for whoever reads it. What the libraries said is
/// only in `Debug`.
#[derive(Debug)]
struct Broken(String, #[allow(dead_code)] std::io::Error);

impl std::fmt::Display for Broken {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Broken {}

/// Whether the other end is gone, whichever way it went.
pub(crate) fn is_cut(e: &std::io::Error) -> bool {
    use std::io::ErrorKind::*;
    matches!(e.kind(), UnexpectedEof | ConnectionReset | ConnectionAborted | BrokenPipe | NotConnected)
}

pub(crate) fn broken(e: std::io::Error) -> anyhow::Error {
    use std::io::ErrorKind::*;
    let text = match (e.get_ref().and_then(|e| e.downcast_ref()), e.kind()) {
        (Some(rustls::Error::AlertReceived(_)), _) => "the other node refused the connection".into(),
        (Some(rustls::Error::InvalidCertificate(_)), _) => "who answers there is not the node that was paired".into(),
        (Some(_), _) => "what arrives is not from a node, or it was damaged on its way".into(),
        _ if is_cut(&e) => "the other node cut the connection".into(),
        (_, ConnectionRefused) => "nothing listens at that address and port".into(),
        (_, TimedOut) => "it does not answer".into(),
        (_, HostUnreachable | NetworkUnreachable | NetworkDown) => "the network has no way to get there".into(),
        _ => format!("the connection failed: {e}"),
    };
    Broken(text, e).into()
}

/// One connection with another node: questions and answers, one JSON per line, until it is
/// used for something else.
pub struct Link(pub BufReader<TlsStream<TcpStream>>);

impl Link {
    pub async fn send(&mut self, v: &impl Serialize) -> anyhow::Result<()> {
        let mut line = serde_json::to_vec(v)?;
        line.push(b'\n');
        self.write(&line).await?;
        self.0.flush().await.map_err(broken)
    }

    /// Without waiting until it has left.
    pub async fn write(&mut self, bytes: &[u8]) -> anyhow::Result<()> {
        self.0.write_all(bytes).await.map_err(broken)
    }

    pub async fn receive<T: DeserializeOwned>(&mut self) -> anyhow::Result<T> {
        let mut line = vec![];
        (&mut self.0).take(MAX_LINE).read_until(b'\n', &mut line).await.map_err(broken)?;
        if line.last() != Some(&b'\n') {
            if line.len() as u64 == MAX_LINE {
                bail!("the other node said something of more than {MAX_LINE} bytes, which is the most that is taken");
            }
            bail!("the other node cut the connection");
        }
        serde_json::from_slice(&line).map_err(|_| anyhow::anyhow!("the other node said something that this version does not understand"))
    }

    pub async fn reply(&mut self, r: std::result::Result<Value, String>) -> anyhow::Result<()> {
        self.send(&match r {
            Ok(v) => json!({ "ok": v }),
            Err(e) => json!({ "error": e }),
        })
        .await
    }

    /// Outer error: the connection failed and the answer is unknown. Inner error: it refused.
    pub async fn try_ask(&mut self, q: &impl Serialize, limit: Duration) -> anyhow::Result<std::result::Result<Value, String>> {
        let answer = async {
            self.send(q).await?;
            self.receive::<Value>().await
        };
        let mut v = tokio::time::timeout(limit, answer).await.map_err(|_| anyhow::anyhow!("the other node did not answer in time"))??;
        Ok(match v.get("error").and_then(Value::as_str) {
            Some(e) => Err(e.into()),
            None => Ok(v["ok"].take()),
        })
    }

    pub async fn ask(&mut self, q: &impl Serialize, limit: Duration) -> anyhow::Result<Value> {
        self.try_ask(q, limit).await?.map_err(|e| anyhow::anyhow!(e))
    }
}

impl Nodes {
    pub fn load(data: &Path) -> anyhow::Result<Self> {
        let identity = data.join("node.pem");
        if !identity.exists() {
            let made = rcgen::generate_simple_self_signed(vec!["oxhive-node".into()])?;
            crate::tls::write_private(&identity, format!("{}{}", made.cert.pem(), made.signing_key.serialize_pem()).as_bytes())?;
        }
        let pem = std::fs::read(&identity)?;
        let damaged = || format!("damaged node identity: {}", identity.display());
        let cert = CertificateDer::from_pem_slice(&pem).with_context(damaged)?;
        let key = PrivateKeyDer::from_pem_slice(&pem).with_context(damaged)?;
        let file = data.join("nodes.json");
        let peers: Vec<Peer> = match std::fs::read(&file) {
            Ok(b) => serde_json::from_slice(&b).with_context(|| format!("damaged list of nodes: {}", file.display()))?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => vec![],
            Err(e) => return Err(e.into()),
        };
        Ok(Self { file, fingerprint: fingerprint(&cert), cert, key, peers: Arc::new(RwLock::new(peers)), door: Arc::new(Door::new(data)), remote: Arc::new(Remote::load(data)?), networks: Default::default() })
    }

    pub fn view(&self) -> Value {
        let node = |p: Peer| json!({ "name": p.name, "fingerprint": p.fingerprint, "address": p.address, "manage": self.remote.granted(&p.fingerprint) });
        json!({ "fingerprint": self.fingerprint, "listen": self.door.address(), "listening": self.door.view(), "nodes": self.peers().into_iter().map(node).collect::<Vec<_>>() })
    }

    pub fn peers(&self) -> Vec<Peer> {
        self.peers.read().unwrap().clone()
    }

    pub fn peer(&self, fingerprint: &str) -> Result<Peer> {
        let peers = self.peers.read().unwrap();
        peers.iter().find(|p| p.fingerprint == fingerprint).cloned().ok_or_else(|| Error::not_found("That node is not paired with this one"))
    }

    /// Its name, or what identifies it if it is no longer paired.
    pub fn name(&self, fingerprint: &str) -> String {
        self.peer(fingerprint).map_or_else(|_| fingerprint.chars().take(12).collect(), |p| p.name)
    }

    /// The same for the audit log, when it comes from outside.
    pub fn known(&self, fingerprint: &str) -> String {
        if is_fingerprint(fingerprint) { self.name(fingerprint) } else { NOT_KNOWN.into() }
    }

    fn change(&self, f: impl FnOnce(&mut Vec<Peer>)) -> Result<()> {
        let mut peers = self.peers.write().unwrap();
        let mut new = peers.clone();
        f(&mut new);
        write_atomic(&self.file, &serde_json::to_vec_pretty(&new)?)?;
        *peers = new;
        Ok(())
    }

    /// Pairs with a node, or changes its name and address.
    pub fn pair(&self, mut p: Peer) -> Result<()> {
        p.fingerprint = p.fingerprint.chars().filter(|c| !c.is_whitespace() && *c != ':').collect::<String>().to_ascii_lowercase();
        if p.fingerprint.len() != 64 || !p.fingerprint.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(Error::bad("The fingerprint has 64 hexadecimal digits"));
        }
        if p.fingerprint == self.fingerprint {
            return Err(Error::bad("That is the fingerprint of this very node: use the one shown by the other"));
        }
        if !is_safe_name(&p.name, 63) {
            return Err(Error::bad("Invalid name: up to 63 letters, digits, '.', '-' or '_', starting with a letter or digit"));
        }
        let port = |a: &str| a.rsplit_once(':').is_some_and(|(host, port)| !host.is_empty() && port.parse::<u16>().is_ok_and(|p| p > 0));
        p.address = p.address.map(|a| a.trim().to_string()).filter(|a| !a.is_empty());
        if p.address.as_deref().is_some_and(|a| a.len() > 255 || !port(a)) {
            return Err(Error::bad("Write the address as host:port"));
        }
        if self.peers.read().unwrap().iter().any(|o| o.name == p.name && o.fingerprint != p.fingerprint) {
            return Err(Error::conflict(format!("There is already a node called {}", p.name)));
        }
        let fingerprint = p.fingerprint.clone();
        self.change(|all| {
            all.retain(|o| o.fingerprint != p.fingerprint);
            all.push(p);
            all.sort_by(|a, b| a.name.cmp(&b.name));
        })?;
        self.remote.reconnect(&fingerprint);
        Ok(())
    }

    pub fn unpair(&self, fingerprint: &str) -> Result<()> {
        self.peer(fingerprint)?;
        self.remote.forget(fingerprint)?;
        self.change(|all| all.retain(|o| o.fingerprint != fingerprint))
    }

    pub async fn connect(&self, peer: &Peer) -> anyhow::Result<Link> {
        self.connect_as(peer, None).await
    }

    pub async fn connect_as(&self, peer: &Peer, protocol: Option<&[u8]>) -> anyhow::Result<Link> {
        let address = peer.address.as_deref().with_context(|| format!("The address of {} is not known", peer.name))?;
        let provider = Arc::new(provider::default_provider());
        let pinned = Pinned { accepted: Accepted::One(peer.fingerprint.clone()), provider: provider.clone() };
        let mut config = ClientConfig::builder_with_provider(provider)
            .with_protocol_versions(&[&TLS13])?
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(pinned))
            .with_client_auth_cert(vec![self.cert.clone()], self.key.clone_key())?;
        config.alpn_protocols = protocol.map(<[u8]>::to_vec).into_iter().collect();
        let open = async {
            let tcp = TcpStream::connect(address).await.map_err(broken)?;
            tcp.set_nodelay(true)?;
            anyhow::Ok(TlsConnector::from(Arc::new(config)).connect(ServerName::try_from("oxhive-node")?, tcp).await.map_err(broken)?)
        };
        let tls = tokio::time::timeout(CONNECT, open).await.unwrap_or_else(|_| Err(anyhow::anyhow!("it does not answer")));
        let tls = tls.with_context(|| format!("Cannot connect to {} at {address}", peer.name))?;
        Ok(Link(BufReader::with_capacity(1 << 18, tls.into())))
    }

    fn acceptor(&self) -> anyhow::Result<TlsAcceptor> {
        let provider = Arc::new(provider::default_provider());
        let pinned = Pinned { accepted: Accepted::Paired(self.peers.clone()), provider: provider.clone() };
        let mut config = ServerConfig::builder_with_provider(provider)
            .with_protocol_versions(&[&TLS13])?
            .with_client_cert_verifier(Arc::new(pinned))
            .with_single_cert(vec![self.cert.clone()], self.key.clone_key())?;
        // A resumed session would skip the certificate, and the node may no longer be paired.
        config.session_storage = Arc::new(NoServerSessionStorage {});
        config.send_tls13_tickets = 0;
        // Whoever offers none is moving machines; one with others is refused in the handshake.
        config.alpn_protocols = vec![PROTOCOL.to_vec(), crate::manager::shared::PROTOCOL.to_vec()];
        Ok(TlsAcceptor::from(Arc::new(config)))
    }

    /// Serves paired nodes; anybody else does not get past the handshake.
    pub async fn serve<F, W>(&self, listener: tokio::net::TcpListener, handle: F) -> anyhow::Result<()>
    where
        F: Fn(Peer, Link) -> W + Clone + Send + 'static,
        W: Future<Output = ()> + Send + 'static,
    {
        self.door.opened(listener.local_addr()?);
        let acceptor = self.acceptor()?;
        // Only for those who have not said yet who they are.
        let (room, places) = (Arc::new(tokio::sync::Semaphore::new(256)), Arc::new(Places::default()));
        loop {
            let place = room.clone().acquire_owned().await?;
            let Ok((tcp, _)) = listener.accept().await else {
                tokio::time::sleep(Duration::from_millis(100)).await;
                continue;
            };
            let (acceptor, handle, peers) = (acceptor.clone(), handle.clone(), self.peers.clone());
            let (remote, networks, door) = (self.remote.clone(), self.networks.clone(), self.door.clone());
            let places = places.clone();
            tokio::spawn(async move {
                let _ = tcp.set_nodelay(true);
                let Ok(Ok(tls)) = tokio::time::timeout(CONNECT, acceptor.accept(tcp)).await else { return };
                let seen = tls.get_ref().1.peer_certificates().and_then(|c| c.first()).map(|c| fingerprint(c));
                let peer = peers.read().unwrap().iter().find(|p| Some(&p.fingerprint) == seen.as_ref()).cloned();
                let Some(_taken) = seen.and_then(|s| places.take(&s)) else { return };
                drop(place);
                if peer.is_some() { door.arrived() }
                let other = tls.get_ref().1.alpn_protocol().map(|p| if p == PROTOCOL { &remote.attend } else { &*networks }).map(|a| a.get().cloned());
                if let (Some(peer), Some(attend)) = (peer.clone(), &other) {
                    if let Some(attend) = attend {
                        attend(peer, Link(BufReader::with_capacity(1 << 16, tls.into()))).await;
                    }
                } else if let Some(peer) = peer {
                    handle(peer, Link(BufReader::with_capacity(1 << 18, tls.into()))).await;
                }
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(name: &str) -> (Arc<Nodes>, PathBuf) {
        let dir = std::env::temp_dir().join(format!("oxhive-node-{name}-{}", crate::auth::random_hex(6).unwrap()));
        std::fs::create_dir_all(&dir).unwrap();
        (Arc::new(Nodes::load(&dir).unwrap()), dir)
    }

    async fn listen(n: &Arc<Nodes>) -> String {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = l.local_addr().unwrap().to_string();
        let n = n.clone();
        tokio::spawn(async move {
            n.serve(l, |peer: Peer, mut link: Link| async move {
                while let Ok(v) = link.receive::<Value>().await {
                    let _ = link.reply(Ok(json!([peer.name, v]))).await;
                }
            })
            .await
        });
        address
    }

    #[tokio::test]
    async fn a_node_with_many_connections_leaves_room_for_the_others() {
        let ((a, da), (b, db), (c, dc)) = (node("a"), node("b"), node("c"));
        let address = listen(&b).await;
        let to_b = Peer { name: "b".into(), fingerprint: b.fingerprint.clone(), address: Some(address) };
        for (n, name) in [(&a, "a"), (&c, "c")] {
            b.pair(Peer { name: name.into(), fingerprint: n.fingerprint.clone(), address: None }).unwrap();
        }
        let wait = Duration::from_secs(10);
        let mut all = vec![];
        for _ in 0..Places::EACH {
            let mut l = a.connect(&to_b).await.unwrap();
            l.ask(&json!(1), wait).await.unwrap();
            all.push(l);
        }
        assert!(match a.connect(&to_b).await { Ok(mut l) => l.ask(&json!(1), wait).await.is_err(), Err(_) => true });
        assert_eq!(c.connect(&to_b).await.unwrap().ask(&json!(2), wait).await.unwrap(), json!(["c", 2]));
        drop(all);
        for d in [da, db, dc] {
            let _ = std::fs::remove_dir_all(d);
        }
    }

    /// Whoever reads why it failed does not know what the libraries call it.
    #[tokio::test]
    async fn why_it_failed_is_said_in_plain_words() {
        let ((a, da), (b, db), (c, dc)) = (node("a"), node("b"), node("c"));
        let wait = Duration::from_secs(5);
        let to = |n: &Nodes, address: String| Peer { name: "b".into(), fingerprint: n.fingerprint.clone(), address: Some(address) };
        let says = |e: anyhow::Error, what: &str| {
            let text = format!("{e:#}");
            assert!(text.contains(what) && !["http", "os error", "TLS", "alert", "ertificate", "deadline", "column"].iter().any(|w| text.contains(w)), "{text}");
        };
        let address = listen(&b).await;
        says(a.connect(&to(&c, address.clone())).await.err().unwrap(), "not the node that was paired");
        // B does not know A.
        let refused = match a.connect(&to(&b, address)).await {
            Ok(mut l) => l.ask(&json!(1), wait).await.unwrap_err(),
            Err(e) => e,
        };
        says(refused, "the other node");
        b.pair(Peer { name: "a".into(), fingerprint: a.fingerprint.clone(), address: None }).unwrap();

        // One that leaves without a word, one that says something strange and one that says nothing.
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = l.local_addr().unwrap().to_string();
        let acceptor = b.acceptor().unwrap();
        tokio::spawn(async move {
            for answer in [None, Some("strange\n"), Some("")] {
                let mut s = acceptor.accept(l.accept().await.unwrap().0).await.unwrap();
                let mut q = [0; 2];
                s.read_exact(&mut q).await.unwrap();
                match answer {
                    None => drop(s),
                    Some(t) => {
                        s.write_all(t.as_bytes()).await.unwrap();
                        s.flush().await.unwrap();
                        std::mem::forget(s);
                    }
                }
            }
        });
        for what in ["cut the connection", "does not understand", "did not answer in time"] {
            let mut link = a.connect(&to(&b, address.clone())).await.unwrap();
            says(link.ask(&json!(1), Duration::from_secs(2)).await.unwrap_err(), what);
        }
        says(a.connect(&to(&b, address)).await.err().unwrap(), "nothing listens");
        for d in [da, db, dc] {
            let _ = std::fs::remove_dir_all(d);
        }
    }

    #[tokio::test]
    async fn only_paired_nodes_talk_to_each_other() {
        let ((a, da), (b, db), (c, dc)) = (node("a"), node("b"), node("c"));
        let address = listen(&b).await;
        let peer = |name: &str, n: &Nodes, address: Option<&String>| Peer { name: name.into(), fingerprint: n.fingerprint.clone(), address: address.cloned() };
        let wait = Duration::from_secs(5);
        a.pair(peer("b", &b, Some(&address))).unwrap();
        // A trusts B, but B does not know A yet.
        let mut denied = match a.connect(&a.peer(&b.fingerprint).unwrap()).await {
            Ok(l) => l,
            Err(e) => panic!("{e:#}"),
        };
        assert!(denied.ask(&json!(1), wait).await.is_err());
        b.pair(peer("a", &a, None)).unwrap();
        let mut link = a.connect(&a.peer(&b.fingerprint).unwrap()).await.unwrap();
        assert_eq!(link.ask(&json!(1), wait).await.unwrap(), json!(["a", 1]));
        // Somebody else answering at that address.
        assert!(a.connect(&peer("b", &c, Some(&address))).await.is_err());
        b.unpair(&a.fingerprint).unwrap();
        let again = a.connect(&a.peer(&b.fingerprint).unwrap()).await;
        assert!(match again { Ok(mut l) => l.ask(&json!(1), wait).await.is_err(), Err(_) => true }, "no longer paired");

        assert_eq!(Nodes::load(&da).unwrap().fingerprint, a.fingerprint, "the identity lasts");
        assert_eq!(Nodes::load(&da).unwrap().peer(&b.fingerprint).unwrap().name, "b");
        assert!(a.pair(peer("me", &a, None)).is_err());
        assert!(a.pair(peer("b", &c, None)).is_err(), "names do not repeat");
        assert!(a.pair(Peer { fingerprint: "12".into(), ..peer("x", &c, None) }).is_err());
        assert!(a.pair(peer("x", &c, Some(&"nowhere".to_string()))).is_err());
        for d in [da, db, dc] {
            let _ = std::fs::remove_dir_all(d);
        }
    }
}
