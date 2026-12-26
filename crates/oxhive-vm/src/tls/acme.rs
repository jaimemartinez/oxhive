//! Certificates from an authority that gives them by itself (ACME, RFC 8555), renewed before they end.
//!
//! It asks this node to prove that the names lead here: with a certificate made for that, on the
//! same port as HTTPS (RFC 8737), or with a text without encryption. Whatever fails, the certificate
//! there was stays in use, and it is tried again later and later: authorities refuse whoever insists.

use super::{Certs, Pair, parse, provider, write_private};
use crate::manager::write_atomic;
use crate::oidc::fetch::{self, AbortOnDrop, Fetcher, Form, NotAllowed, Reach, Reply};
use crate::oidc::clip;
use crate::tasks::now;
use anyhow::{Context, Result, anyhow, bail, ensure};
use aws_lc_rs::rand::SystemRandom;
use aws_lc_rs::signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair, KeyPair as _};
use axum::{Router, extract, http::StatusCode, routing::get};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use rcgen::{CertificateParams, CustomExtension, DistinguishedName, KeyPair};
use rustls::pki_types::PrivateKeyDer;
use rustls::server::ClientHello;
use rustls::sign::CertifiedKey;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::io::ErrorKind;
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use url::Url;

/// What the authority speaks when it comes to check a name.
pub(super) const CHECK: &[u8] = b"acme-tls/1";
const HOUR: i64 = 3600;
/// Between failures: 5 minutes, 20, 80... up to this.
const MOST: i64 = 12 * HOUR;
/// Between two tries that somebody asks for.
const BY_HAND: i64 = 60;
/// Of a whole order.
const TOTAL: Duration = Duration::from_secs(300);
const MAX_NAMES: usize = 20;

#[cfg(test)]
mod tests;

/// Where to answer without encryption: an address, or a socket in a folder where nobody else can write,
/// for whoever has port 80 to pass it on.
#[derive(Clone, Debug, PartialEq)]
pub enum Place {
    Port(SocketAddr),
    Socket(PathBuf),
}

impl std::str::FromStr for Place {
    type Err = String;
    fn from_str(s: &str) -> std::result::Result<Self, String> {
        if cfg!(unix) && s.starts_with('/') {
            return Ok(Self::Socket(s.into()));
        }
        s.parse().map(Self::Port).map_err(|_| "it must be ADDRESS:PORT or the whole path of a socket".into())
    }
}

impl std::fmt::Display for Place {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Port(a) => a.fmt(f),
            Self::Socket(p) => p.display().fmt(f),
        }
    }
}

/// What whoever starts the server decides.
#[derive(Debug)]
pub struct Authority {
    directory: Url,
    agreed: bool,
    mail: Option<String>,
    ca: String,
    /// Where to answer without encryption, if it is not on the port of HTTPS.
    plain: Option<Place>,
    names: Vec<String>,
}

impl Authority {
    pub fn new(directory: &str, agreed: bool, mail: Option<String>, ca: Option<&Path>, plain: Option<Place>, names: &[String]) -> Result<Self> {
        let mut names: Vec<String> = names.iter().map(|n| n.to_ascii_lowercase()).collect();
        names.sort();
        names.dedup();
        ensure!((1..=MAX_NAMES).contains(&names.len()), "--https-acme needs between 1 and {MAX_NAMES} names in --https-name");
        for n in &names {
            ensure!(!n.contains('*') && n.parse::<IpAddr>().is_err(), "{n}: the authority can only be asked here for whole names, neither with * nor addresses");
        }
        ensure!(mail.as_ref().is_none_or(|m| m.len() <= 200 && m.contains('@') && m.bytes().all(|b| b.is_ascii_graphic() && !b"?,".contains(&b))), "--https-acme-mail is not an e-mail address");
        let ca = ca.map(|p| std::fs::read_to_string(p).with_context(|| format!("cannot read {}", p.display()))).transpose()?.unwrap_or_default();
        if !ca.is_empty() {
            fetch::check_ca(&ca)?;
        }
        Ok(Self { directory: address(directory).context("--https-acme")?, agreed, mail, ca, plain, names })
    }

    /// Changes with whatever could make it work after failing.
    fn mark(&self) -> String {
        hex(format!("{self:?}").as_bytes())
    }
}

fn hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().take(8).map(|b| format!("{b:02x}")).collect()
}

/// Always encrypted, also on this computer.
fn address(text: &str) -> Result<Url> {
    let url = fetch::check_url(text)?;
    ensure!(url.scheme() == "https", "{} must start with https://", clip(text, 200));
    Ok(url)
}

pub(super) fn is_check(hello: &ClientHello<'_>) -> bool {
    hello.alpn().is_some_and(|mut l| l.next() == Some(CHECK) && l.next().is_none())
}

/// When to ask again, also after a restart: a service that starts over and over must not use up
/// what the authority allows.
#[derive(Clone, Default, Serialize, Deserialize)]
struct Plan {
    mark: String,
    failures: u32,
    next: i64,
    /// When it was last asked, and until when the authority wants to hear nothing.
    #[serde(default)]
    tried: i64,
    #[serde(default)]
    hold: i64,
    /// Why the last try failed.
    #[serde(default)]
    error: Option<Failure>,
}

#[derive(Clone, Serialize, Deserialize)]
struct Failure {
    step: String,
    text: String,
}

/// How far an order got, and the last time that the authority asked to wait, in seconds.
#[derive(Default)]
struct Told {
    step: &'static str,
    wait: i64,
}

/// Only one order at a time.
#[derive(Debug)]
struct Turn(Arc<AtomicBool>);

impl Turn {
    fn take(busy: &Arc<AtomicBool>) -> Option<Self> {
        (!busy.swap(true, SeqCst)).then(|| Self(busy.clone()))
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        self.0.store(false, SeqCst);
    }
}

#[derive(Debug)]
pub(super) struct Acme {
    authority: Authority,
    folder: PathBuf,
    /// For each name that is being checked.
    proofs: Mutex<HashMap<String, Arc<CertifiedKey>>>,
    busy: Arc<AtomicBool>,
}

fn third(p: &Pair) -> i64 {
    (p.ends - p.starts) / 3
}

/// A third of its life or less is left, or there is none of an authority.
fn due(current: Option<&Pair>, clock: i64) -> bool {
    current.is_none_or(|p| p.self_signed || p.ends - clock <= third(p))
}

/// Because somebody asks for it: it does not wait for the next try, but it does for what the authority
/// said. It answers at once whether it may; the rest is for a task. Failing does not make the tries of
/// this node rarer.
pub(super) fn ask_now(certs: Arc<Certs>, clock: i64) -> crate::error::Result<impl Future<Output = crate::error::Result<()>> + Send + 'static> {
    let refuse = |text: String| crate::error::Error::conflict(text);
    let acme = certs.acme.as_ref().ok_or_else(|| refuse("This node asks no authority for its certificate".into()))?;
    let turn = Turn::take(&acme.busy).ok_or_else(|| refuse("It is already being asked for".into()))?;
    if !due(certs.current().as_deref(), clock) {
        return Err(refuse("The certificate is still good. It is renewed by itself, and authorities limit how many they give".into()));
    }
    let plan = acme.plan(clock);
    let left = plan.hold.max(plan.tried + BY_HAND) - clock;
    if left > 0 {
        let why = if plan.hold > clock { "The authority asks to wait" } else { "It was asked for a moment ago" };
        return Err(refuse(format!("{why}. Try again in {}", if left > 90 { format!("{} minutes", left / 60 + 1) } else { format!("{left} seconds") })));
    }
    Ok(async move {
        let _turn = turn;
        let acme = certs.acme.as_ref().expect("it was there before");
        let failures = plan.failures.max(1);
        Ok(acme.attempt(&certs, clock, plan, failures).await?)
    })
}

/// For as long as the server runs, if there is an authority.
pub(super) async fn follow(certs: Arc<Certs>) {
    let Some(acme) = &certs.acme else { return };
    loop {
        acme.step(&certs, now() as i64).await;
        tokio::time::sleep(super::CHECK).await;
    }
}

impl Acme {
    pub(super) fn new(authority: Authority, folder: PathBuf) -> Self {
        Self { authority, folder, proofs: Default::default(), busy: Default::default() }
    }

    pub(super) fn proof(&self, name: &str) -> Option<Arc<CertifiedKey>> {
        self.proofs.lock().unwrap().get(&name.to_ascii_lowercase()).cloned()
    }

    /// The one that the authority gave, if it still counts. The key and the certificates are in one
    /// file, so they are always of each other.
    pub(super) fn pair(&self, now: i64) -> Option<Pair> {
        let both = std::fs::read(self.folder.join("pair.pem")).ok()?;
        parse(&both, &both).ok().filter(|p| p.valid(now) && self.covers(p))
    }

    fn covers(&self, p: &Pair) -> bool {
        self.authority.names.iter().all(|n| p.names.contains(n))
    }

    fn file(&self) -> PathBuf {
        self.folder.join("plan.json")
    }

    fn plan(&self, clock: i64) -> Plan {
        let mark = self.authority.mark();
        let read = std::fs::read(self.file()).ok().and_then(|b| serde_json::from_slice::<Plan>(&b).ok()).filter(|p| p.mark == mark);
        let mut p = read.unwrap_or_else(|| Plan { mark, ..Plan::default() });
        // Those that are too far come from a clock that was wrong.
        for t in [&mut p.next, &mut p.tried, &mut p.hold] {
            if *t > clock + 2 * MOST {
                *t = 0;
            }
        }
        p
    }

    fn keep(&self, plan: &Plan) -> Result<()> {
        std::fs::create_dir_all(&self.folder)?;
        write_atomic(&self.file(), &serde_json::to_vec(plan)?)
    }

    /// Asks for another one if it is time to.
    async fn step(&self, certs: &Arc<Certs>, clock: i64) {
        if !due(certs.current().as_deref(), clock) {
            return;
        }
        let Some(_turn) = Turn::take(&self.busy) else { return };
        let old = self.plan(clock);
        if clock >= old.next {
            let failures = old.failures.saturating_add(1);
            // The log has said why.
            let _ = self.attempt(certs, clock, old, failures).await;
        }
    }

    /// `failures` is what it counts if this one fails too.
    async fn attempt(&self, certs: &Arc<Certs>, clock: i64, old: Plan, failures: u32) -> Result<()> {
        let wait = (300_i64 << (2 * failures.saturating_sub(1).min(8))).min(MOST);
        // Before asking, in case the server does not live to tell.
        let mut plan = Plan { failures, next: clock + wait, tried: clock, hold: 0, ..old };
        if let Err(e) = self.keep(&plan) {
            let e = e.context(format!("no certificate is asked for, because {} cannot be written", self.file().display()));
            eprintln!("Warning: {e:#}");
            return Err(e);
        }
        let mut told = Told::default();
        let done = match self.get(&mut told).await {
            Ok(()) => certs.reload().await.context("the certificate that came cannot be used"),
            Err(e) => Err(e),
        };
        match done {
            Ok(_) => {
                // Also so that one that lasts almost nothing is not asked for without end.
                (plan.failures, plan.next, plan.error) = (0, clock + HOUR, None);
                let _ = self.keep(&plan);
                println!("New HTTPS {}", certs.describe());
                Ok(())
            }
            Err(e) => {
                let hold = told.wait.min(2 * MOST);
                (plan.next, plan.hold) = (clock + wait.max(hold), clock + hold);
                plan.error = Some(Failure { step: told.step.into(), text: format!("{e:#}") });
                let _ = self.keep(&plan);
                eprintln!("Warning: the authority gave no certificate: {e:#}. The previous one is still in use; trying again in {} minutes", wait.max(hold) / 60);
                Err(e)
            }
        }
    }

    /// For the page. Nothing in it is secret.
    pub(super) fn view(&self, current: Option<&Pair>, clock: i64) -> Value {
        let (a, plan, due) = (&self.authority, self.plan(clock), due(current, clock));
        let renewal = current.filter(|_| !due).map_or(0, |p| p.ends - third(p));
        json!({
            "address": a.directory.as_str(),
            "names": a.names,
            "place": a.plain.as_ref().map(Place::to_string),
            "encrypted": a.plain.is_none(),
            "asking": self.busy.load(SeqCst),
            "due": due,
            "next": Some(renewal.max(plan.next)).filter(|t| *t > clock),
            "failures": plan.failures,
            "tried": Some(plan.tried).filter(|t| *t > 0),
            "error": plan.error,
        })
    }

    /// Nothing is left open or answering when it ends, whatever way it does.
    async fn get(&self, told: &mut Told) -> Result<()> {
        struct Forget<'a>(&'a Acme);
        impl Drop for Forget<'_> {
            fn drop(&mut self) {
                self.0.proofs.lock().unwrap().clear();
            }
        }
        let _forget = Forget(self);
        tokio::time::timeout(TOTAL, self.order(told)).await.unwrap_or_else(|_| Err(anyhow!("it takes too long")))
    }

    /// Who we are for this authority: another one never learns that it is the same node.
    fn key(&self) -> Result<EcdsaKeyPair> {
        let file = self.folder.join(format!("account-{}.key", hex(self.authority.directory.as_str().as_bytes())));
        let algorithm = &ECDSA_P256_SHA256_FIXED_SIGNING;
        let bytes = match std::fs::read(&file) {
            Ok(b) => b,
            Err(e) if e.kind() == ErrorKind::NotFound => {
                let new = EcdsaKeyPair::generate_pkcs8(algorithm, &SystemRandom::new()).map_err(|_| anyhow!("no key could be made"))?;
                std::fs::create_dir_all(&self.folder)?;
                write_private(&file, new.as_ref())?;
                new.as_ref().to_vec()
            }
            Err(e) => return Err(e).with_context(|| format!("cannot read {}", file.display())),
        };
        EcdsaKeyPair::from_pkcs8(algorithm, &bytes).map_err(|_| anyhow!("{} is damaged: delete it to begin with another account", file.display()))
    }

    async fn order(&self, told: &mut Told) -> Result<()> {
        told.step = "reach";
        let (a, key) = (&self.authority, self.key()?);
        let ca = a.ca.clone();
        let fetcher = tokio::task::spawn_blocking(move || Fetcher::new(&ca)).await??;
        let first = fetcher.send(&a.directory, Reach::Loopback, None).await.inspect_err(|e| {
            if e.is::<NotAllowed>() {
                told.step = "address";
            }
        })?;
        let places = first.json("the authority")?;
        told.step = "account";
        let meta = &places["meta"];
        if let Some(terms) = meta["termsOfService"].as_str().filter(|_| !a.agreed) {
            bail!("read its terms at {} and, if you accept them, add --https-acme-agree", clip(terms, 300));
        }
        ensure!(meta["externalAccountRequired"] != true, "it needs an account made beforehand, which is not supported");
        // It may not send us further inside than where it is.
        let mut talk = Talk { fetcher: &fetcher, limit: first.reach, key: &key, places: &places, account: None, nonce: None, wait: &mut told.wait };

        // The same key always gets the same account.
        let mut who = json!({ "termsOfServiceAgreed": a.agreed });
        if let Some(m) = &a.mail {
            who["contact"] = json!([format!("mailto:{m}")]);
        }
        let place = talk.place("newAccount")?;
        talk.account = Some(talk.post(place, Some(&who)).await?.location.context("it does not say which account it gave")?);

        told.step = "order";
        let names: Vec<_> = a.names.iter().map(|n| json!({ "type": "dns", "value": n })).collect();
        let place = talk.place("newOrder")?;
        let made = talk.post(place, Some(&json!({ "identifiers": names }))).await?;
        let at = made.location.clone().context("it does not say where the order is")?;
        let order = object(&made)?;

        told.step = "listen";
        let texts = Arc::new(Mutex::new(HashMap::new()));
        let _plain = match &a.plain {
            Some(place) => Some(answer(place, texts.clone()).await?),
            None => None,
        };
        told.step = "proof";
        let kind = if a.plain.is_some() { "http-01" } else { "tls-alpn-01" };
        for url in order["authorizations"].as_array().context("it does not say what has to be proved")? {
            let url = url.as_str().unwrap_or_default();
            let needed = object(&talk.post(url, None).await?)?;
            if needed["status"] == "valid" {
                continue;
            }
            let name = needed["identifier"]["value"].as_str().filter(|n| a.names.iter().any(|m| m == n)).context("it asks for a name that was not in the order")?;
            let challenge = needed["challenges"].as_array().and_then(|l| l.iter().find(|c| c["type"] == kind)).with_context(|| format!("it does not offer {kind} for {name}"))?;
            let token = challenge["token"].as_str().filter(|t| !t.is_empty() && t.len() <= 200 && t.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))).context("it asks for something that is not valid")?;
            let text = format!("{token}.{}", thumbprint(&key));
            if a.plain.is_some() {
                texts.lock().unwrap().insert(token.to_string(), text);
            } else {
                self.proofs.lock().unwrap().insert(name.into(), Arc::new(prove(name, &text)?));
            }
            talk.post(challenge["url"].as_str().unwrap_or_default(), Some(&json!({}))).await?;
            talk.until(url, &["valid"]).await.with_context(|| format!("{name} was not proved"))?;
        }

        told.step = "issue";
        talk.until(&at, &["ready", "valid"]).await?;
        let mut asked = CertificateParams::new(a.names.clone())?;
        asked.distinguished_name = DistinguishedName::new();
        let own = KeyPair::generate()?;
        let request = asked.serialize_request(&own)?;
        talk.post(order["finalize"].as_str().unwrap_or_default(), Some(&json!({ "csr": URL_SAFE_NO_PAD.encode(request.der()) }))).await?;
        let done = talk.until(&at, &["valid"]).await?;
        let chain = talk.post(done["certificate"].as_str().unwrap_or_default(), None).await?.body;

        // Ours goes first, so it is the one that counts whatever came.
        let both = [own.serialize_pem().as_bytes(), &chain].concat();
        let pair = parse(&both, &both)?;
        ensure!(self.covers(&pair), "the certificate that came is for other names");
        ensure!(pair.valid(now() as i64), "the certificate that came is not valid now: check the clock of this server");
        write_private(&self.folder.join("pair.pem"), &both)
    }
}

/// The certificate that only the owner of the account can make for that name.
fn prove(name: &str, text: &str) -> Result<CertifiedKey> {
    let mut p = CertificateParams::new(vec![name.to_string()])?;
    p.custom_extensions = vec![CustomExtension::new_acme_identifier(&Sha256::digest(text))];
    let key = KeyPair::generate()?;
    let cert = p.self_signed(&key)?.der().clone();
    // Not `from_der`, which reads the certificate to compare its key and does not know what makes it a proof.
    Ok(CertifiedKey::new(vec![cert], provider().key_provider.load_private_key(PrivateKeyDer::Pkcs8(key.serialize_der().into()))?))
}

type Texts = Arc<Mutex<HashMap<String, String>>>;

/// Open until it is dropped.
struct Door {
    _task: AbortOnDrop<std::io::Result<()>>,
    #[cfg(unix)]
    _socket: Option<Socket>,
}

/// Its file goes with it.
#[cfg(unix)]
struct Socket(PathBuf);

#[cfg(unix)]
impl Drop for Socket {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// One that was left there by a server that died is taken away; anything else is not ours.
#[cfg(unix)]
fn socket(at: &Path) -> std::io::Result<tokio::net::UnixListener> {
    use std::os::unix::fs::FileTypeExt;
    if std::fs::symlink_metadata(at).is_ok_and(|m| m.file_type().is_socket()) {
        std::fs::remove_file(at)?;
    }
    tokio::net::UnixListener::bind(at)
}

async fn answer(at: &Place, texts: Texts) -> Result<Door> {
    let one = move |extract::Path(token): extract::Path<String>| std::future::ready(texts.lock().unwrap().get(&token).cloned().ok_or(StatusCode::NOT_FOUND));
    let app = Router::new().route("/.well-known/acme-challenge/{token}", get(one));
    let cannot = || format!("cannot listen on {at} for the authority");
    match at {
        Place::Port(address) => {
            let listener = tokio::net::TcpListener::bind(address).await.with_context(cannot)?;
            let task = tokio::spawn(async move { axum::serve(listener, app).await });
            Ok(Door {
                _task: AbortOnDrop(task),
                #[cfg(unix)]
                _socket: None,
            })
        }
        #[cfg(unix)]
        Place::Socket(path) => {
            let listener = socket(path).with_context(cannot)?;
            let task = tokio::spawn(async move { axum::serve(listener, app).await });
            Ok(Door { _task: AbortOnDrop(task), _socket: Some(Socket(path.clone())) })
        }
        #[cfg(not(unix))]
        Place::Socket(_) => bail!(cannot()),
    }
}

// ---- Talking to it ----

/// The public key, written the only way that has one thumbprint (RFC 7638).
fn public(key: &EcdsaKeyPair) -> String {
    // A byte that says that both numbers follow, and both numbers.
    let (x, y) = key.public_key().as_ref()[1..].split_at(32);
    format!(r#"{{"crv":"P-256","kty":"EC","x":"{}","y":"{}"}}"#, URL_SAFE_NO_PAD.encode(x), URL_SAFE_NO_PAD.encode(y))
}

fn thumbprint(key: &EcdsaKeyPair) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(public(key)))
}

fn object(r: &Reply) -> Result<Value> {
    serde_json::from_slice(&r.body).ok().filter(Value::is_object).context("it does not answer with valid JSON")
}

/// Its own words, which may have anything.
fn problem(p: &Value) -> Option<String> {
    let more = p["subproblems"].as_array().into_iter().flatten().filter_map(|s| s["detail"].as_str());
    let all: Vec<_> = p["detail"].as_str().into_iter().chain(more).collect();
    (!all.is_empty()).then(|| clip(&all.join("; "), 400))
}

struct Talk<'a> {
    fetcher: &'a Fetcher,
    limit: Reach,
    key: &'a EcdsaKeyPair,
    places: &'a Value,
    account: Option<String>,
    nonce: Option<String>,
    /// The last time that it asked to wait, in seconds.
    wait: &'a mut i64,
}

impl<'a> Talk<'a> {
    fn place(&self, name: &str) -> Result<&'a str> {
        self.places[name].as_str().with_context(|| format!("it does not say its {name}"))
    }

    /// Everything goes signed, also what only reads (without `payload`).
    async fn post(&mut self, url: &str, payload: Option<&Value>) -> Result<Reply> {
        let at = address(url).context("it gives an address that is not valid")?;
        for _ in 0..5 {
            let nonce = match self.nonce.take() {
                Some(n) => n,
                None => self.fetcher.send(&address(self.place("newNonce")?)?, self.limit, None).await?.nonce.context("it gives no number to begin")?,
            };
            let mut head = json!({ "alg": "ES256", "nonce": nonce, "url": url });
            match &self.account {
                Some(a) => head["kid"] = json!(a),
                None => head["jwk"] = serde_json::from_str(&public(self.key))?,
            }
            let (head, payload) = (URL_SAFE_NO_PAD.encode(head.to_string()), payload.map(|p| URL_SAFE_NO_PAD.encode(p.to_string())).unwrap_or_default());
            let signature = self.key.sign(&SystemRandom::new(), format!("{head}.{payload}").as_bytes()).map_err(|_| anyhow!("the request could not be signed"))?;
            let body = json!({ "protected": head, "payload": payload, "signature": URL_SAFE_NO_PAD.encode(signature) }).to_string();
            let r = self.fetcher.send(&at, self.limit, Some(Form { kind: "application/jose+json", body, authorization: None })).await?;
            self.nonce = r.nonce.clone();
            *self.wait = r.wait.unwrap_or(0).max(0);
            if r.status.is_success() {
                return Ok(r);
            }
            let p = object(&r).unwrap_or_default();
            // Any number may stop being good, and with this answer comes another one.
            if p["type"] != "urn:ietf:params:acme:error:badNonce" {
                bail!("it answers with error {}: {}", r.status.as_u16(), problem(&p).unwrap_or_else(|| "it does not say why".into()));
            }
        }
        bail!("it refuses every number that it gives")
    }

    /// Asks until it is in one of those states. The whole order has a limit of time.
    async fn until(&mut self, url: &str, states: &[&str]) -> Result<Value> {
        let mut pause = Duration::from_millis(250);
        loop {
            let v = object(&self.post(url, None).await?)?;
            match v["status"].as_str().unwrap_or_default() {
                s if states.contains(&s) => return Ok(v),
                "pending" | "processing" | "ready" => {}
                s => {
                    let tries = v["challenges"].as_array().into_iter().flatten().map(|c| &c["error"]);
                    let why = std::iter::once(&v["error"]).chain(tries).find_map(problem);
                    bail!("it is {}: {}", clip(s, 40), why.unwrap_or_else(|| "it does not say why".into()));
                }
            }
            tokio::time::sleep(pause.max(Duration::from_secs((*self.wait).min(30) as u64))).await;
            pause = (pause * 2).min(Duration::from_secs(5));
        }
    }
}
