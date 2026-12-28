//! Signing in with a company account: OpenID Connect, authorization code flow with PKCE.
//!
//! Here is what is agreed with the provider and how its proof is checked. What that proof is
//! worth on this node is decided in `auth`, together with the passwords.

use crate::manager::careful::mark;
use crate::auth::{By, Identity, Proven, random_hex};
use crate::error::{Error, Result};
use crate::tasks::now;
use crate::tls::write_private;
use crate::users::{Access, Company};
use anyhow::{Context, anyhow, bail, ensure};
use axum::http::StatusCode;
use base64::Engine;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::io::ErrorKind;
use std::net::{IpAddr, Ipv6Addr};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};
use url::{Url, form_urlencoded};

pub(crate) mod fetch;
mod token;
use fetch::{Fetcher, Form, Reach, Reply};
use token::{Expected, Key, Verdict};

/// Where the provider sends people back to.
pub const CALLBACK: &str = "/api/login/company/callback";
/// To identify themselves there and come back.
pub const FLOW_SECS: u64 = 600;
/// What the provider publishes is asked for again after this: a key it withdrew must stop working.
const FRESH_SECS: u64 = 3600;
/// Before sending a browser there it has to have answered this recently, or people would end in a page of the browser that says nothing of what they can do.
const THERE_SECS: u64 = 10;
/// After a failure, so that many attempts to sign in are not as many requests.
const PAUSE_SECS: u64 = 10;
/// Times that an unknown key makes us ask again, in each window.
const KEY_RETRIES: (u32, u64) = (3, 300);
/// Attempts under way: for each address and in total. The oldest makes room.
const FLOWS: (usize, usize) = (32, 4096);
const MAX_RULES: usize = 200;
/// Longest difference between clocks that is not worth a warning.
const CLOCK_SECS: u64 = 60;
/// What people can often write themselves, or that is given to somebody else later.
const NOT_GROUPS: &[&str] = &["email", "name", "given_name", "family_name", "nickname", "preferred_username", "upn", "unique_name", "profile", "website"];

// ---- What an administrator decides ----

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rule {
    pub group: String,
    pub access: Access,
}

/// Without `Debug`: it has the secret.
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub enabled: bool,
    /// On the button to sign in.
    pub name: String,
    pub issuer: String,
    pub client_id: String,
    /// Empty for a client without one. From the browser, null keeps the one there was.
    #[serde(default)]
    client_secret: Option<String>,
    /// How browsers reach this server.
    pub address: String,
    /// Besides `openid`.
    #[serde(default)]
    pub scopes: String,
    /// Where the groups are.
    pub claim: String,
    /// The first one that matches counts; without any, there is no access.
    pub rules: Vec<Rule>,
    pub session_hours: u64,
    /// Certificates of the authority of the company, in PEM.
    #[serde(default)]
    pub ca: String,
}

pub(crate) fn plain(text: &str, max: usize) -> bool {
    !text.trim().is_empty() && text.len() <= max && !text.chars().any(char::is_control)
}

impl Config {
    pub fn session_secs(&self) -> u64 {
        self.session_hours * 3600
    }

    pub fn access(&self, groups: &[String]) -> Option<Access> {
        self.rules.iter().find(|r| groups.contains(&r.group)).map(|r| r.access.clone())
    }

    fn redirect(&self) -> String {
        format!("{}{CALLBACK}", self.address)
    }

    fn scope(&self) -> String {
        std::iter::once("openid").chain(self.scopes.split_whitespace().filter(|s| *s != "openid")).collect::<Vec<_>>().join(" ")
    }

    fn validate(&mut self) -> Result<()> {
        let bad = |m: &str| Err(Error::bad(m));
        if !plain(&self.name, 40) {
            return bad("Give the provider a name of up to 40 characters");
        }
        let issuer = fetch::check_url(&self.issuer).map_err(|e| Error::bad(format!("Address of the provider: {e}")))?;
        if issuer.query().is_some() {
            return bad("Address of the provider: it must not have a ? part");
        }
        let own = fetch::check_url(&self.address).map_err(|e| Error::bad(format!("Address of Oxhive: {e}")))?;
        if own.path() != "/" || own.query().is_some() {
            return bad("Address of Oxhive: only the name and the port, for example https://oxhive.example.com:8443");
        }
        self.address = own.origin().ascii_serialization();
        if !plain(&self.client_id, 300) {
            return bad("Enter the client ID that the provider gave you");
        }
        if self.client_secret.as_ref().is_some_and(|s| s.len() > 2000 || s.chars().any(char::is_control)) {
            return bad("The client secret is not valid");
        }
        if self.scopes.len() > 500 || !self.scopes.bytes().all(|b| b == b' ' || b.is_ascii_graphic() && !b"\"\\".contains(&b)) {
            return bad("The scopes are words separated by spaces");
        }
        if !plain(&self.claim, 200) {
            return bad("Enter the claim that has the groups");
        }
        if NOT_GROUPS.contains(&self.claim.as_str()) {
            return bad("That claim says what a person is called, not what they belong to, and many providers let people change it: use one with groups or roles");
        }
        if self.rules.len() > MAX_RULES || !self.rules.iter().all(|r| plain(&r.group, 300)) {
            return bad("Each rule needs a group, and there can be at most 200");
        }
        let mut seen = HashSet::new();
        if let Some(r) = self.rules.iter().find(|r| !seen.insert(&r.group)) {
            return Err(Error::bad(format!("There are two rules for {}", r.group)));
        }
        if !(1..=12).contains(&self.session_hours) {
            return bad("Sessions last between 1 and 12 hours");
        }
        if !self.ca.trim().is_empty() {
            if self.ca.len() > 64 << 10 {
                return bad("The certificate of the authority is too long");
            }
            fetch::check_ca(&self.ca).map_err(|e| Error::bad(e.to_string()))?;
        }
        Ok(())
    }
}

#[derive(Default)]
struct Current {
    config: Option<Arc<Config>>,
    /// Changes with every change, so that nothing checked against another one counts.
    revision: u64,
    damaged: bool,
}

// ---- Attempts under way ----

/// What for.
#[derive(Clone)]
pub enum Purpose {
    Enter,
    /// The session that asked, and the password it proved.
    Link(Arc<Identity>, String),
}

pub struct Flow {
    /// Of what the browser holds: whoever comes back must be who left.
    browser: String,
    nonce: String,
    verifier: String,
    from: IpAddr,
    until: u64,
    /// Many may begin in the same second.
    order: u64,
    pub purpose: Purpose,
    pub revision: u64,
    /// Page of the interface to go back to.
    pub to: String,
}

/// Proved by the provider, but the second factor is missing.
#[derive(Clone)]
pub struct Half {
    pub name: String,
    pub who: Company,
    pub to: String,
    pub revision: u64,
    pub until: u64,
}

#[derive(Default)]
struct Pending {
    flows: HashMap<String, Flow>,
    begun: u64,
    halves: HashMap<String, Half>,
}

/// What the provider adds to the address when it sends somebody back.
#[derive(Default, Deserialize)]
pub struct Answer {
    #[serde(default)]
    pub code: String,
    #[serde(default)]
    pub state: String,
    pub error: Option<String>,
    pub iss: Option<String>,
}

// ---- What the provider publishes ----

struct Discovery {
    authorization: Url,
    token: Url,
    keys: Url,
    /// The secret goes in the body instead of in a header.
    secret_in_body: bool,
    /// It promises to say who it is when it sends people back.
    names_itself: bool,
}

struct Live {
    fetcher: Fetcher,
    reach: Reach,
    doc: Discovery,
    keys: Vec<Key>,
    at: u64,
    revision: u64,
}

#[derive(Default)]
struct Cache {
    live: Option<Arc<Live>>,
    /// When it last failed, with which configuration and why.
    failed: Option<(u64, u64, String)>,
    /// Repeated questions because of unknown keys, and since when.
    retries: (u32, u64),
}

pub struct Oidc {
    file: PathBuf,
    current: RwLock<Current>,
    pending: Mutex<Pending>,
    /// Held while asking: the others wait for that answer instead of asking too.
    cache: tokio::sync::Mutex<Cache>,
    problem: Mutex<Option<(u64, String)>>,
}

fn hash(secret: &str) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(secret.as_bytes()))
}

/// What others wrote, to show it.
pub(crate) fn clip(text: &str, max: usize) -> String {
    text.chars().map(|c| if c.is_control() { ' ' } else { c }).take(max).collect()
}

/// Whoever has one IPv6 address has the whole network of 64 bits.
fn home(ip: IpAddr) -> IpAddr {
    match ip.to_canonical() {
        IpAddr::V6(a) => IpAddr::V6(Ipv6Addr::from_bits(a.to_bits() >> 64 << 64)),
        v4 => v4,
    }
}

/// Only a page of this interface, whatever somebody wrote in the link.
fn page(to: &str) -> String {
    let good = to.starts_with("#/") && to.len() <= 200 && !to.starts_with("#/signin") && to[2..].bytes().all(|b| b.is_ascii_alphanumeric() || b"/_-.".contains(&b));
    if good { to.into() } else { "#/".into() }
}

impl Oidc {
    /// A damaged file only closes this door: the passwords go on working.
    pub fn load(data: &Path) -> Self {
        let file = data.join("oidc.json");
        let read = match std::fs::read(&file) {
            Ok(b) => serde_json::from_slice::<Config>(&b).map(Some).map_err(|e| e.to_string()),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.to_string()),
        };
        let current = match read {
            Ok(config) => Current { config: config.map(Arc::new), ..Default::default() },
            Err(e) => {
                eprintln!("Warning: nobody can sign in with the company account, because {} cannot be read: {e}", file.display());
                Current { damaged: true, ..Default::default() }
            }
        };
        Self { file, current: RwLock::new(current), pending: Default::default(), cache: Default::default(), problem: Default::default() }
    }

    fn enabled(&self) -> Result<(Arc<Config>, u64)> {
        let c = self.current.read().unwrap();
        let config = c.config.clone().filter(|c| c.enabled).ok_or_else(|| Error::not_found("There is no company account to sign in with"))?;
        Ok((config, c.revision))
    }

    #[cfg(test)]
    pub fn revision(&self) -> u64 {
        self.current.read().unwrap().revision
    }

    /// The configuration, if it is still that one.
    pub fn current(&self, revision: u64) -> Result<Arc<Config>> {
        let (config, now) = self.enabled()?;
        if now != revision {
            return Err(Error::conflict("The settings of the company account have just changed: try again"));
        }
        Ok(config)
    }

    /// For the page to log in, open to anybody.
    pub fn public(&self) -> Value {
        self.enabled().map_or(Value::Null, |(c, _)| json!({ "name": c.name, "address": c.address }))
    }

    /// What its revision is made of: the settings without the secret, and when they were written, because the secret may be all that changed.
    pub fn shown(&self) -> Result<(Value, Option<std::time::SystemTime>)> {
        let c = self.current.read().unwrap();
        let mut config = serde_json::to_value(c.config.as_deref())?;
        if let Some(m) = config.as_object_mut() {
            let secret = m.remove("client_secret");
            m.insert("secret_set".into(), json!(secret.is_some_and(|s| s.as_str().is_some_and(|s| !s.is_empty()))));
            m.insert("redirect".into(), json!(c.config.as_ref().map(|c| c.redirect())));
        }
        Ok((config, std::fs::metadata(&self.file).and_then(|m| m.modified()).ok()))
    }

    /// For administrators. The secret never comes out.
    pub fn view(&self) -> Result<Value> {
        let shown = self.shown()?;
        let damaged = self.current.read().unwrap().damaged;
        let problem = self.problem.lock().unwrap().as_ref().map(|(at, text)| json!({ "at": at, "text": text }));
        Ok(json!({ "revision": mark(&shown), "config": shown.0, "damaged": damaged, "problem": problem }))
    }

    /// Checks what came from the browser and adds the secret that was not sent again.
    pub fn complete(&self, mut new: Config) -> Result<Config> {
        for text in [&mut new.name, &mut new.issuer, &mut new.client_id, &mut new.address, &mut new.scopes, &mut new.claim] {
            *text = text.trim().into();
        }
        new.validate()?;
        if new.client_secret.is_none() {
            let c = self.current.read().unwrap();
            // Otherwise it could be read by sending it somewhere else.
            let same = |o: &&Arc<Config>| (&o.issuer, &o.client_id, &o.ca) == (&new.issuer, &new.client_id, &new.ca);
            let old = c.config.as_ref().filter(same).ok_or_else(|| Error::bad("Enter the client secret again: it is only kept while the provider, the client ID and the authority stay the same"))?;
            new.client_secret = old.client_secret.clone();
        }
        Ok(new)
    }

    /// Only from `Auth::set_company`, which also ends the sessions.
    pub fn save(&self, config: Option<Config>) -> Result<()> {
        let mut c = self.current.write().unwrap();
        match &config {
            Some(config) => write_private(&self.file, &serde_json::to_vec_pretty(config)?)?,
            None => match std::fs::remove_file(&self.file) {
                Err(e) if e.kind() != ErrorKind::NotFound => return Err(e.into()),
                _ => {}
            },
        }
        *c = Current { config: config.map(Arc::new), revision: c.revision + 1, damaged: false };
        *self.pending.lock().unwrap() = Pending::default();
        *self.problem.lock().unwrap() = None;
        Ok(())
    }

    /// Rules that name a machine.
    pub fn listing(&self, vm: u32) -> usize {
        let c = self.current.read().unwrap();
        c.config.as_ref().map_or(0, |c| c.rules.iter().filter(|r| r.access.vms.as_ref().is_some_and(|l| l.contains(&vm))).count())
    }

    /// Ids are used again.
    pub fn forget_vm(&self, vm: u32) -> Result<()> {
        let mut c = self.current.write().unwrap();
        let Some(old) = &c.config else { return Ok(()) };
        if !old.rules.iter().any(|r| r.access.vms.as_ref().is_some_and(|l| l.contains(&vm))) {
            return Ok(());
        }
        let mut next = Config::clone(old);
        next.rules.iter_mut().for_each(|r| r.access.forget(vm));
        write_private(&self.file, &serde_json::to_vec_pretty(&next)?)?;
        c.config = Some(Arc::new(next));
        Ok(())
    }

    /// The person only learns that it failed; the reason is for the administrators.
    pub fn note(&self, e: &anyhow::Error) {
        *self.problem.lock().unwrap() = Some((now(), clip(&format!("{e:#}"), 500)));
    }

    // ---- There and back ----

    /// Returns where to send the browser, and what it has to bring back in a cookie.
    pub async fn begin(&self, from: IpAddr, purpose: Purpose, to: &str) -> Result<(String, String)> {
        let (config, revision) = self.enabled()?;
        let live = self.live(&config, revision, THERE_SECS, None).await.map_err(|e| {
            self.note(&e);
            Error { status: StatusCode::SERVICE_UNAVAILABLE, message: format!("{} is not available now. An administrator can see why in the settings of the company account", config.name) }
        })?;
        let (state, nonce, verifier, browser) = (random_hex(32)?, random_hex(32)?, random_hex(32)?, random_hex(32)?);
        let url = ask(&live.doc, &config, &state, &nonce, &verifier, false);
        let from = home(from);
        let Pending { flows, begun, .. } = &mut *self.pending.lock().unwrap();
        *begun += 1;
        let flow = Flow { browser: hash(&browser), nonce, verifier, from, until: now() + FLOW_SECS, order: *begun, purpose, revision, to: page(to) };
        flows.retain(|_, f| f.until > now());
        for (max, mine) in [(FLOWS.0, true), (FLOWS.1, false)] {
            let of = || flows.iter().filter(|(_, f)| !mine || f.from == from);
            if of().count() >= max
                && let Some(oldest) = of().min_by_key(|(_, f)| f.order).map(|(k, _)| k.clone())
            {
                flows.remove(&oldest);
            }
        }
        flows.insert(hash(&state), flow);
        Ok((url.into(), browser))
    }

    /// Each one works once, and only for the browser that began it.
    pub fn take(&self, state: &str, browser: &str) -> Option<Flow> {
        let (flows, state) = (&mut self.pending.lock().unwrap().flows, hash(state));
        flows.get(&state).filter(|f| f.browser == hash(browser) && f.until > now())?;
        flows.remove(&state)
    }

    pub fn wait_for_code(&self, browser: &str, half: Half) {
        let halves = &mut self.pending.lock().unwrap().halves;
        halves.retain(|_, h| h.until > now());
        halves.insert(hash(browser), half);
    }

    pub fn half(&self, browser: &str) -> Option<Half> {
        self.pending.lock().unwrap().halves.get(&hash(browser)).filter(|h| h.until > now()).cloned()
    }

    pub fn end_half(&self, browser: &str) {
        self.pending.lock().unwrap().halves.remove(&hash(browser));
    }

    /// Changes the code for the signed proof, and checks it.
    pub async fn prove(&self, flow: &Flow, answer: &Answer) -> anyhow::Result<Proven> {
        let config = self.current(flow.revision).map_err(|e| anyhow!(e.message))?;
        if let Some(e) = &answer.error {
            bail!("the provider refused: {}", clip(e, 100));
        }
        let mut live = self.live(&config, flow.revision, FRESH_SECS, None).await?;
        match &answer.iss {
            Some(iss) => ensure!(*iss == config.issuer, "the answer comes from another provider: {}", clip(iss, 200)),
            None => ensure!(!live.doc.names_itself, "the answer does not say which provider it comes from"),
        }
        ensure!(!answer.code.is_empty(), "the provider sent neither a code nor an error");
        let form = exchange(&live.doc, &config, &answer.code, &flow.verifier);
        let reply = live.fetcher.send(&live.doc.token, live.reach, Some(form)).await?;
        if let Some(e) = oauth_error(&reply) {
            bail!("the provider does not accept the code: {}", explain(&e));
        }
        let reply = reply.json("the provider")?;
        let token = reply["id_token"].as_str().context("the provider did not send a proof of who it is (an ID token)")?;
        let mut verdict = token::open(token, &live.keys)?;
        if matches!(verdict, Verdict::UnknownKey) {
            live = self.live(&config, flow.revision, FRESH_SECS, Some(live.at)).await?;
            verdict = token::open(token, &live.keys)?;
        }
        let Verdict::Good(claims) = verdict else { bail!("the proof is signed with a key that the provider does not publish") };
        let subject = token::check(&claims, &Expected { issuer: &config.issuer, client: &config.client_id, nonce: &flow.nonce, now: now() })?;
        let text = |names: &[&str]| names.iter().find_map(|n| claims[*n].as_str().filter(|t| !t.trim().is_empty())).unwrap_or(&subject);
        let who = Company { issuer: config.issuer.clone(), label: clip(text(&["email", "preferred_username", "name"]), 120), subject: subject.clone() };
        let groups = match &claims[config.claim.as_str()] {
            Value::String(g) => vec![g.clone()],
            Value::Array(l) => l.iter().filter_map(|g| g.as_str().map(Into::into)).collect(),
            _ => vec![],
        };
        Ok(Proven { by: By::Company, who, name: text(&["preferred_username", "email"]).into(), groups, order: 0 })
    }

    /// What the provider publishes, asked for by one at a time if it is older than `fresh`. `unknown` is when the list
    /// without the key was obtained.
    async fn live(&self, config: &Arc<Config>, revision: u64, fresh: u64, unknown: Option<u64>) -> anyhow::Result<Arc<Live>> {
        let mut c = self.cache.lock().await;
        let clock = now();
        if let Some(l) = c.live.clone().filter(|l| l.revision == revision && clock < l.at + fresh) {
            let (max, window) = KEY_RETRIES;
            if clock >= c.retries.1 + window {
                c.retries = (0, clock);
            }
            // Somebody else may have got the new list meanwhile.
            if unknown.is_none_or(|at| l.at > at) || c.retries.0 >= max {
                return Ok(l);
            }
            c.retries.0 += 1;
        }
        if let Some((at, of, why)) = &c.failed
            && *of == revision
            && clock < at + PAUSE_SECS
        {
            bail!("{why}");
        }
        // If whoever asks hangs up halfway, the next one also has to wait.
        c.failed = Some((clock, revision, "the provider has not answered yet".into()));
        match discover(config, revision).await {
            Ok((l, _)) => {
                let l = Arc::new(l);
                (c.live, c.failed) = (Some(l.clone()), None);
                Ok(l)
            }
            Err(e) => {
                c.failed = Some((now(), revision, format!("{e:#}")));
                Err(e)
            }
        }
    }
}

/// Also returns its clock.
async fn discover(config: &Config, revision: u64) -> anyhow::Result<(Live, Option<i64>)> {
    let ca = config.ca.trim().to_string();
    let fetcher = tokio::task::spawn_blocking(move || Fetcher::new(&ca)).await??;
    let issuer = fetch::check_url(&config.issuer)?;
    let url = Url::parse(&format!("{}/.well-known/openid-configuration", config.issuer.trim_end_matches('/')))?;
    // Its address is up to the administrator; from here on it says where to go.
    let reply = fetcher.send(&url, Reach::Loopback, None).await?;
    ensure!(reply.status != StatusCode::NOT_FOUND, "there is no OpenID Connect provider at {}: check the whole address, including what follows the name", config.issuer);
    let d = reply.json("the provider")?;
    let named = d["issuer"].as_str().unwrap_or_default();
    ensure!(named == config.issuer, "the provider calls itself {:?}: the address has to be exactly that one", clip(named, 200));
    let endpoint = |name: &str| fetch::check_endpoint(d[name].as_str().with_context(|| format!("the provider does not give its {name}"))?, &issuer).with_context(|| format!("the {name} of the provider is not valid"));
    let lists = |name: &str, value: &str| d[name].as_array().map(|l| l.iter().any(|v| v == value));
    ensure!(lists("response_types_supported", "code") != Some(false), "the provider does not support the authorization code flow");
    ensure!(lists("code_challenge_methods_supported", "S256") != Some(false), "the provider does not support PKCE with S256");
    let methods = "token_endpoint_auth_methods_supported";
    let doc = Discovery {
        authorization: endpoint("authorization_endpoint")?,
        token: endpoint("token_endpoint")?,
        keys: endpoint("jwks_uri")?,
        secret_in_body: lists(methods, "client_secret_basic") == Some(false) && lists(methods, "client_secret_post") == Some(true),
        names_itself: d["authorization_response_iss_parameter_supported"] == true,
    };
    let keys = token::keys(&fetcher.send(&doc.keys, reply.reach, None).await?.json("the list of keys of the provider")?);
    ensure!(!keys.is_empty(), "the provider does not publish any key that can be used");
    Ok((Live { fetcher, reach: reply.reach, doc, keys, at: now(), revision }, reply.date))
}

/// The page of the provider where people identify themselves.
fn ask(doc: &Discovery, config: &Config, state: &str, nonce: &str, verifier: &str, silent: bool) -> Url {
    let mut url = doc.authorization.clone();
    let mut q = url.query_pairs_mut();
    q.append_pair("response_type", "code").append_pair("client_id", &config.client_id).append_pair("redirect_uri", &config.redirect());
    q.append_pair("scope", &config.scope()).append_pair("state", state).append_pair("nonce", nonce);
    q.append_pair("code_challenge", &hash(verifier)).append_pair("code_challenge_method", "S256");
    if silent {
        q.append_pair("prompt", "none");
    }
    drop(q);
    url
}

fn exchange(doc: &Discovery, config: &Config, code: &str, verifier: &str) -> Form {
    let mut body = form_urlencoded::Serializer::new(String::new());
    body.append_pair("grant_type", "authorization_code").append_pair("code", code).append_pair("redirect_uri", &config.redirect()).append_pair("code_verifier", verifier);
    let secret = config.client_secret.as_deref().unwrap_or_default();
    let mut authorization = None;
    if secret.is_empty() || doc.secret_in_body {
        body.append_pair("client_id", &config.client_id);
        if !secret.is_empty() {
            body.append_pair("client_secret", secret);
        }
    } else {
        let part = |t: &str| form_urlencoded::byte_serialize(t.as_bytes()).collect::<String>();
        authorization = Some(format!("Basic {}", STANDARD.encode(format!("{}:{}", part(&config.client_id), part(secret)))));
    }
    Form { kind: "application/x-www-form-urlencoded", body: body.finish(), authorization }
}

fn oauth_error(r: &Reply) -> Option<String> {
    if r.status == StatusCode::OK || r.status.is_redirection() {
        return None;
    }
    let v: Value = serde_json::from_slice(&r.body).unwrap_or_default();
    Some(v["error"].as_str().map(|e| clip(e, 100)).unwrap_or_else(|| if r.status == StatusCode::UNAUTHORIZED { "invalid_client".into() } else { format!("error {}", r.status.as_u16()) }))
}

fn explain(error: &str) -> String {
    match error {
        "invalid_client" => "it does not know the client ID, or the client secret is wrong or has expired".into(),
        "unauthorized_client" => "this client is not allowed to use the authorization code flow there".into(),
        "invalid_grant" => "it was already used, it is too old or the redirect address is another one".into(),
        other => other.into(),
    }
}

// ---- The check button ----

/// In words, whatever is wrong. It signs nobody in.
pub async fn check(config: &Config) -> Vec<Value> {
    let mut steps = vec![];
    let mut say = |name: &str, state: &str, text: String| steps.push(json!({ "name": name, "state": state, "text": text }));
    let (live, date) = match discover(config, 0).await {
        Ok(l) => l,
        Err(e) => {
            say("Provider", "failed", format!("{e:#}"));
            return steps;
        }
    };
    say("Provider", "ok", "It answers, its certificate is good and it publishes its keys".into());
    let ahead = date.map(|d| d - now() as i64);
    match ahead {
        None => say("Clock", "warning", "The provider does not say what time it has".into()),
        Some(d) if d.unsigned_abs() > CLOCK_SECS => {
            let side = if d > 0 { "behind" } else { "ahead of" };
            say("Clock", "failed", format!("The clock of this server is {} seconds {side} that of the provider: valid proofs will be refused", d.unsigned_abs()));
        }
        Some(_) => say("Clock", "ok", "It agrees with that of the provider".into()),
    }
    // A code that does not exist: before refusing it, the provider looks at who asks.
    let form = exchange(&live.doc, config, "oxhive-check", &"0".repeat(64));
    match live.fetcher.send(&live.doc.token, live.reach, Some(form)).await {
        Err(e) => say("Client", "failed", format!("{e:#}")),
        Ok(r) => match oauth_error(&r).as_deref() {
            Some("invalid_grant") => say("Client", "ok", "The provider has nothing against the client ID and its secret".into()),
            Some(e @ ("invalid_client" | "unauthorized_client")) => say("Client", "failed", format!("The provider refuses: {}", explain(e))),
            e => say("Client", "warning", format!("The client ID and its secret could not be checked: the provider says {:?}", e.unwrap_or("nothing"))),
        },
    }
    let redirect = config.redirect();
    // Without asking anything of anybody, it has to send us back with an error.
    let url = ask(&live.doc, config, "oxhive-check", "oxhive-check", &"0".repeat(64), true);
    match live.fetcher.send(&url, live.reach, None).await {
        Err(e) => say("Redirect address", "failed", format!("{e:#}")),
        Ok(r) if r.location.as_ref().and_then(|l| l.strip_prefix(&redirect)).is_some_and(|rest| rest.starts_with(['?', '#'])) => {
            say("Redirect address", "ok", format!("The provider accepts {redirect}"));
        }
        Ok(r) if r.status.is_client_error() => say("Redirect address", "failed", format!("The provider refuses it. Add exactly this one to the client there: {redirect}")),
        Ok(_) => say("Redirect address", "warning", format!("It could not be checked without signing in. The client needs exactly this one there: {redirect}")),
    }
    if config.rules.is_empty() {
        say("Rules", "warning", "There are none, so nobody new can get in".into());
    }
    steps
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn afterwards_only_a_page_of_the_interface() {
        for good in ["#/", "#/vm/100", "#/backups/copy", "#/node/office.lan/vm/100"] {
            assert_eq!(page(good), good);
        }
        for bad in ["", "https://example.com", "//example.com", "/\\example.com", "#", "#//..\\x", "#/x?y", "#/\r\nSet-Cookie: a=b", "javascript:alert(1)", "#/signin/taken", "#/é"] {
            assert_eq!(page(bad), "#/", "{bad:?}");
        }
    }
}
