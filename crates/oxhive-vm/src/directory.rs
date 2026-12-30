//! Signing in with the password of the company directory: LDAP and Active Directory.
//!
//! Here is how the directory is asked and what its answers mean. What they are worth on this node
//! is decided in `auth`, together with the company accounts. Nothing is asked without encryption
//! and a good certificate, and the password of a person is only ever sent to the directory.

use crate::manager::careful::mark;
use crate::auth::{By, Proven, random_hex};
use crate::error::{Error, Result};
use crate::oidc::fetch::{self, AbortOnDrop, Reach};
use crate::oidc::{Rule, clip, plain};
use crate::tasks::now;
use crate::tls::write_private;
use crate::users::{Access, Company};
use anyhow::{Context, anyhow, bail, ensure};
use futures_util::FutureExt;
use ldap3::{LdapConnAsync, LdapConnSettings, LdapError, LdapResult, Scope, SearchEntry, SearchOptions, SearchResult, StdStream, ldap_escape};
use rustls::ClientConfig;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::HashSet;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;
use tokio::sync::Semaphore;
use url::Url;

/// Of a sign-in, or of looking at one person again.
const TOTAL: Duration = Duration::from_secs(10);
/// At the same time, whoever asks.
const PARALLEL: usize = 8;
const MAX_SERVERS: usize = 4;
const MAX_RULES: usize = 200;
/// More groups than this for one person is an error, not a list cut short.
const MAX_GROUPS: i32 = 900;
/// Where the unique number of each account starts, for those that a directory keeps.
pub const ISSUER: &str = "ldap:";
/// Groups inside groups, as Active Directory follows them.
const NESTED: &str = "1.2.840.113556.1.4.1941";
/// What `pwdAccountLockedTime` says of an account that an administrator closed.
const CLOSED: &[u8] = b"000001010000Z";

// ---- What an administrator decides ----

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DirectoryKind {
    /// Active Directory, or Samba in its place.
    Active,
    /// Any other LDAP server.
    Other,
}

/// Without `Debug`: it has the secret.
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DirectorySettings {
    pub enabled: bool,
    /// On the page to sign in.
    pub name: String,
    pub kind: DirectoryKind,
    /// `ldaps://`, or `ldap://` to begin the encryption with StartTLS. The next one is only used if one does not answer.
    pub servers: Vec<String>,
    /// The account that looks for people, by its distinguished name.
    pub account: String,
    /// From the browser, null keeps the one there was.
    #[serde(default)]
    secret: Option<String>,
    /// Where people are.
    pub base: String,
    /// Where the groups are, if it is another place.
    #[serde(default)]
    pub groups_base: String,
    /// The attribute with the name that people type.
    pub login: String,
    /// The attribute that never changes nor is given to somebody else. Not asked for with Active Directory.
    #[serde(default)]
    pub id: String,
    /// Besides, whoever does not match this LDAP filter does not exist.
    #[serde(default)]
    pub filter: String,
    /// By the distinguished name of the group. The first one that matches counts; without any, there is no access.
    pub rules: Vec<Rule>,
    pub session_hours: u64,
    /// Certificates of the authority of the company, in PEM.
    #[serde(default)]
    pub ca: String,
}

/// What to try, before saving it.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DirectoryTrial {
    pub settings: DirectorySettings,
    /// Somebody to look for, without their password.
    #[serde(default)]
    pub person: String,
}

/// The same distinguished name always written the same way. Two different ones never end up equal:
/// what is not understood stays as it is, and then no rule matches.
fn fold(dn: &str) -> String {
    if dn.contains('"') {
        return dn.to_ascii_lowercase();
    }
    let (mut out, mut spaces, mut kind, mut begun) = (String::new(), 0, true, false);
    let mut chars = dn.chars();
    while let Some(c) = chars.next() {
        let cuts = c == ',' || c == '+' || c == '=' && kind;
        if c == ' ' {
            // Counted only if something follows it that is not the end of the part.
            spaces += usize::from(begun);
            continue;
        }
        if !cuts {
            out.extend(std::iter::repeat_n(' ', spaces));
        }
        spaces = 0;
        out.push(c.to_ascii_lowercase());
        if c == '\\' {
            out.extend(chars.next().map(|c| c.to_ascii_lowercase()));
        }
        if cuts {
            kind = c != '=';
        }
        begun = !cuts;
    }
    out
}

/// The address of a server, complete.
fn server(text: &str) -> anyhow::Result<String> {
    let url = Url::parse(text).map_err(|e| anyhow!("it is not a valid address: {e}"))?;
    let default = match url.scheme() {
        "ldaps" => 636,
        "ldap" => 389,
        _ => bail!("it must start with ldaps://, or with ldap:// to use StartTLS"),
    };
    let host = url.host_str().unwrap_or_default().to_ascii_lowercase();
    ensure!(!host.is_empty() && host.len() <= 253 && host.bytes().all(|b| b.is_ascii_alphanumeric() || b".-".contains(&b)), "it needs the name of the server, as its certificate has it");
    ensure!(url.username().is_empty() && url.password().is_none(), "it must not include a user or a password");
    ensure!(matches!(url.path(), "" | "/") && url.query().is_none() && url.fragment().is_none(), "only the name and the port, for example ldaps://dc1.example.com");
    Ok(format!("{}://{host}:{}", url.scheme(), url.port().unwrap_or(default)))
}

fn attribute(name: &str) -> bool {
    name.len() <= 60 && name.starts_with(|c: char| c.is_ascii_alphabetic()) && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

impl DirectorySettings {
    pub fn session_secs(&self) -> u64 {
        self.session_hours * 3600
    }

    pub fn access(&self, groups: &[String]) -> Option<Access> {
        let groups: HashSet<String> = groups.iter().map(|g| fold(g)).collect();
        self.rules.iter().find(|r| groups.contains(&fold(&r.group))).map(|r| r.access.clone())
    }

    /// Who keeps the people. It is not the address, which changes with each server.
    fn issuer(&self) -> String {
        format!("{ISSUER}{}", fold(&self.base))
    }

    fn id(&self) -> &str {
        if self.kind == DirectoryKind::Active { "objectGUID" } else { &self.id }
    }

    fn groups_base(&self) -> &str {
        if self.groups_base.is_empty() { &self.base } else { &self.groups_base }
    }

    fn validate(&mut self) -> Result<()> {
        let bad = |m: &str| Err(Error::bad(m));
        if !plain(&self.name, 40) {
            return bad("Give the directory a name of up to 40 characters");
        }
        if self.servers.is_empty() || self.servers.len() > MAX_SERVERS {
            return bad("Enter between 1 and 4 servers");
        }
        for s in &mut self.servers {
            *s = server(s).map_err(|e| Error::bad(format!("Server {}: {e}", clip(s, 100))))?;
        }
        if !plain(&self.account, 500) {
            return bad("Enter the account that looks for people");
        }
        if self.secret.as_ref().is_some_and(|s| s.is_empty() || s.len() > 1000 || s.contains('\0')) {
            return bad("Enter the password of that account: a directory without one would show everybody to anybody");
        }
        let dn = |t: &str| plain(t, 500) && t.contains('=');
        if !dn(&self.base) || !self.groups_base.is_empty() && !dn(&self.groups_base) {
            return bad("Where to look is a distinguished name, for example ou=staff,dc=example,dc=com");
        }
        if !attribute(&self.login) || !attribute(self.id()) {
            return bad("The name of an attribute only has letters, digits and hyphens");
        }
        if !self.filter.is_empty() && (self.filter.len() > 1000 || !self.filter.starts_with('(') || ldap3::parse_filter(&self.filter).is_err()) {
            return bad("The filter is not a valid LDAP filter, for example (employeeType=staff)");
        }
        if self.rules.len() > MAX_RULES || !self.rules.iter().all(|r| plain(&r.group, 1000) && r.group.contains('=')) {
            return bad("Each rule needs the distinguished name of a group, for example cn=admins,ou=groups,dc=example,dc=com, and there can be at most 200");
        }
        let mut seen = HashSet::new();
        if let Some(r) = self.rules.iter().find(|r| !seen.insert(fold(&r.group))) {
            return Err(Error::bad(format!("There are two rules for {}", r.group)));
        }
        if !(1..=12).contains(&self.session_hours) {
            return bad("Sessions last between 1 and 12 hours");
        }
        if self.ca.len() > 64 << 10 {
            return bad("The certificate of the authority is too long");
        }
        if !self.ca.is_empty() {
            fetch::check_ca(&self.ca).map_err(|e| Error::bad(e.to_string()))?;
        }
        Ok(())
    }

    /// Whoever typed this name. What they typed never becomes part of the question.
    fn named(&self, typed: &str) -> String {
        let (login, more) = (&self.login, &self.filter);
        match self.kind {
            DirectoryKind::Active => {
                // DOMAIN\name is how they are used to it.
                let name = ldap_escape(typed.rsplit('\\').next().unwrap_or_default());
                format!("(&(objectCategory=person)(objectClass=user)(|({login}={name})(userPrincipalName={name})){more})")
            }
            DirectoryKind::Other => format!("(&({login}={}){more})", ldap_escape(typed)),
        }
    }

    fn numbered(&self, subject: &str) -> anyhow::Result<String> {
        let value = match self.kind {
            DirectoryKind::Active => {
                ensure!(subject.len() == 32 && subject.bytes().all(|b| b.is_ascii_hexdigit()), "that is not the number of an account");
                (0..16).map(|i| format!("\\{}", &subject[2 * i..2 * i + 2])).collect()
            }
            DirectoryKind::Other => ldap_escape(subject).into_owned(),
        };
        Ok(format!("(&({}={value}){})", self.id(), self.filter))
    }
}

// ---- Talking to it ----

/// A connection, always encrypted and with its certificate checked.
struct Line {
    ldap: ldap3::Ldap,
    server: String,
    _driver: AbortOnDrop<ldap3::result::Result<()>>,
}

fn host(server: &str) -> &str {
    server.split("://").last().unwrap_or(server)
}

/// Never with what was sent, which could have a password.
fn refusal(r: &LdapResult) -> String {
    let what = match r.rc {
        10 => "another server has that part",
        32 => "it does not exist there",
        34 => "it is not a valid distinguished name",
        49 => "wrong account or password",
        50 => "that account is not allowed to",
        8 | 13 => "it asks for more protection",
        _ => "",
    };
    let more = clip(&r.text, 200);
    match (what, more.trim()) {
        ("", "") => format!("error {}", r.rc),
        ("", more) => format!("error {}: {more}", r.rc),
        (what, _) => what.into(),
    }
}

struct Found {
    dn: String,
    subject: String,
    label: String,
    /// Why this account may not come in, whatever its password.
    closed: Option<&'static str>,
}

fn values<'a>(e: &'a SearchEntry, name: &str) -> Vec<&'a [u8]> {
    let texts = e.attrs.iter().filter(|(k, _)| k.eq_ignore_ascii_case(name)).flat_map(|(_, v)| v.iter().map(|v| v.as_bytes()));
    let bytes = e.bin_attrs.iter().filter(|(k, _)| k.eq_ignore_ascii_case(name)).flat_map(|(_, v)| v.iter().map(Vec::as_slice));
    texts.chain(bytes).collect()
}

fn text(e: &SearchEntry, name: &str) -> Option<String> {
    std::str::from_utf8(values(e, name).first()?).ok().map(Into::into)
}

/// Whether the directory itself says that it is closed.
fn closed(kind: DirectoryKind, e: &SearchEntry) -> anyhow::Result<Option<&'static str>> {
    if kind == DirectoryKind::Other {
        let locked = values(e, "nsAccountLock").iter().any(|v| v.eq_ignore_ascii_case(b"true")) || values(e, "pwdAccountLockedTime").contains(&CLOSED);
        return Ok(locked.then_some("the account is disabled there"));
    }
    let number = |name| text(e, name).and_then(|t| t.parse::<i64>().ok());
    let flags = number("userAccountControl").with_context(|| format!("the directory does not say whether {} is disabled: the account that looks for people has to be able to read userAccountControl", clip(&e.dn, 200)))?;
    if flags & 2 != 0 {
        return Ok(Some("the account is disabled there"));
    }
    // In tenths of a microsecond since 1601. Both of these mean never.
    let ends = number("accountExpires").filter(|t| ![0, i64::MAX].contains(t));
    Ok(ends.is_some_and(|t| t / 10_000_000 - 11_644_473_600 <= now() as i64).then_some("the account has expired there"))
}

impl Line {
    async fn open(server: &str, tls: &Arc<ClientConfig>) -> anyhow::Result<Self> {
        let url = Url::parse(server)?;
        let (name, port) = (url.host_str().context("no name")?, url.port().context("no port")?);
        let good = fetch::resolve(name, port, Reach::Loopback).await?;
        let (tcp, _) = fetch::dial(name, port, good).await?;
        let how = LdapConnSettings::new().set_config(tls.clone()).set_starttls(url.scheme() == "ldap").set_std_stream(StdStream::Tcp(tcp.into_std()?));
        let (connection, ldap) = LdapConnAsync::from_url_with_settings(how, &url).await.map_err(|e| match e {
            LdapError::Io { source } => anyhow!(fetch::certificate(name, &source)),
            LdapError::LdapResult { result } => anyhow!("{name} does not accept StartTLS: {}", refusal(&result)),
            _ => anyhow!("{name} does not answer like an LDAP server"),
        })?;
        Ok(Self { ldap, server: server.into(), _driver: AbortOnDrop(tokio::spawn(connection.drive())) })
    }

    async fn bind(&mut self, dn: &str, password: &str) -> anyhow::Result<LdapResult> {
        // A server takes a name without a password for a visit of nobody, and says yes.
        ensure!(!dn.is_empty() && !password.is_empty(), "a name and a password are needed");
        self.ldap.simple_bind(dn, password).await.map_err(|_| anyhow!("{} stopped answering", host(&self.server)))
    }

    /// The first one that answers, already as the account that looks for people.
    async fn first(config: &DirectorySettings) -> anyhow::Result<(Self, Arc<ClientConfig>)> {
        let ca = config.ca.clone();
        let tls = Arc::new(tokio::task::spawn_blocking(move || fetch::trust(&ca)).await??);
        let (each, mut why) = (TOTAL / 2, vec![]);
        for s in &config.servers {
            match tokio::time::timeout(each, Self::open(s, &tls)).await.unwrap_or_else(|_| Err(anyhow!("{} takes too long to answer", host(s)))) {
                Ok(mut line) => {
                    line.serve(config).await?;
                    return Ok((line, tls));
                }
                Err(e) => why.push(format!("{e:#}")),
            }
        }
        bail!("{}", why.join("; "))
    }

    /// If it is refused no other server is tried: each try counts to lock the account.
    async fn serve(&mut self, config: &DirectorySettings) -> anyhow::Result<()> {
        let r = self.bind(&config.account, config.secret.as_deref().unwrap_or_default()).await?;
        ensure!(r.rc == 0, "{} does not accept the account that looks for people: {}", host(&self.server), refusal(&r));
        Ok(())
    }

    /// Also whether there were more. A server that sends us to another one is not followed.
    async fn search(&mut self, base: &str, scope: Scope, filter: &str, attributes: &[&str], most: i32) -> anyhow::Result<(Vec<SearchEntry>, bool)> {
        self.ldap.with_search_options(SearchOptions::new().sizelimit(most));
        let SearchResult(list, end) = self.ldap.search(base, scope, filter, attributes).await.map_err(|_| anyhow!("{} stopped answering", host(&self.server)))?;
        ensure!(matches!(end.rc, 0 | 4), "{} does not let us look at {}: {}", host(&self.server), clip(base, 200), refusal(&end));
        let list: Vec<_> = list.into_iter().filter(|e| !e.is_ref() && !e.is_intermediate()).map(SearchEntry::construct).collect();
        let more = end.rc == 4 || list.len() > most as usize;
        Ok((list, more))
    }

    async fn person(&mut self, config: &DirectorySettings, filter: &str) -> anyhow::Result<Option<Found>> {
        let wanted = [&config.login, config.id(), "userAccountControl", "accountExpires", "nsAccountLock", "pwdAccountLockedTime"];
        let (mut list, more) = self.search(&config.base, Scope::Subtree, filter, &wanted, 2).await?;
        ensure!(!more && list.len() < 2, "several accounts match the same name: use an attribute that is unique, or a filter");
        let Some(e) = list.pop() else { return Ok(None) };
        ensure!(!e.dn.is_empty(), "the directory gives a person without a name");
        let id = values(&e, config.id());
        let subject = match (config.kind, &id[..]) {
            (DirectoryKind::Active, [id]) if id.len() == 16 => id.iter().map(|b| format!("{b:02x}")).collect(),
            (DirectoryKind::Other, [id]) if !id.is_empty() && id.len() <= 200 => std::str::from_utf8(id).context("the attribute that never changes is not text")?.to_string(),
            _ => bail!("the directory does not give one {} for {}", config.id(), clip(&e.dn, 200)),
        };
        let label = text(&e, &config.login).unwrap_or_else(|| subject.clone());
        Ok(Some(Found { subject, label, closed: closed(config.kind, &e)?, dn: e.dn }))
    }

    /// By their distinguished names. It is asked of the groups, which people cannot write.
    async fn groups(&mut self, config: &DirectorySettings, who: &Found) -> anyhow::Result<Vec<String>> {
        let dn = ldap_escape(who.dn.as_str());
        let filter = match config.kind {
            DirectoryKind::Active => format!("(&(objectClass=group)(member:{NESTED}:={dn}))"),
            DirectoryKind::Other => format!("(|(member={dn})(uniqueMember={dn})(&(objectClass=posixGroup)(memberUid={})))", ldap_escape(who.label.as_str())),
        };
        let (list, more) = self.search(config.groups_base(), Scope::Subtree, &filter, &["1.1"], MAX_GROUPS).await?;
        ensure!(!more, "{} belongs to too many groups to be sure of their access", clip(&who.label, 100));
        Ok(list.into_iter().map(|e| e.dn).collect())
    }
}

/// What the administrators may want to know of a password that was not accepted.
fn hint(r: &LdapResult) -> Option<&'static str> {
    // Active Directory says it like this, in hexadecimal.
    let code = r.text.split("data ").nth(1)?.split(|c: char| !c.is_ascii_hexdigit()).next()?;
    Some(match code {
        "530" | "531" => "the directory does not let them sign in now, or from here",
        "532" => "their password has expired there",
        "533" => "the account is disabled there",
        "701" => "the account has expired there",
        "773" => "they have to change their password there first",
        "775" => "the account is locked there",
        _ => return None,
    })
}

/// Everything that is asked goes through here: the library panics with an answer of another shape,
/// and that must be an error like any other.
async fn limited<T>(work: impl Future<Output = anyhow::Result<T>>) -> anyhow::Result<T> {
    let work = std::panic::AssertUnwindSafe(work).catch_unwind();
    let done = tokio::time::timeout(TOTAL, work).await.map_err(|_| anyhow!("the directory takes too long to answer"))?;
    done.unwrap_or_else(|_| Err(anyhow!("the directory does not answer like an LDAP server")))
}

// ---- What is kept ----

#[derive(Default)]
struct Current {
    config: Option<Arc<DirectorySettings>>,
    /// Changes with every change, so that nothing checked against another one counts.
    revision: u64,
    damaged: bool,
}

pub struct Directory {
    file: PathBuf,
    current: RwLock<Current>,
    room: Semaphore,
    /// Of each time that somebody is looked for, to know which answer is newer.
    looks: AtomicU64,
    problem: Mutex<Option<(u64, String)>>,
}

/// What the directory says now of somebody who was already here.
pub struct Look {
    pub order: u64,
    /// `None` if they are not there any more, or may not come in.
    pub groups: Option<Vec<String>>,
}

/// To look at everybody through one connection.
pub struct Visit<'a> {
    of: &'a Directory,
    config: Arc<DirectorySettings>,
    line: Line,
    pub revision: u64,
}

impl Visit<'_> {
    pub async fn look(&mut self, who: &Company) -> anyhow::Result<Look> {
        let order = self.of.order();
        ensure!(who.issuer == self.config.issuer(), "that person is of another directory");
        let (config, line) = (&self.config, &mut self.line);
        limited(async {
            let found = line.person(config, &config.numbered(&who.subject)?).await?.filter(|f| f.closed.is_none());
            let groups = match &found {
                Some(f) => Some(line.groups(config, f).await?),
                None => None,
            };
            Ok(Look { order, groups })
        })
        .await
    }
}

impl Directory {
    /// A damaged file only closes this door: the passwords go on working.
    pub fn load(data: &Path) -> Self {
        let file = data.join("directory.json");
        let read = match std::fs::read(&file) {
            Ok(b) => serde_json::from_slice::<DirectorySettings>(&b).map(Some).map_err(|e| e.to_string()),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.to_string()),
        };
        let current = match read {
            Ok(config) => Current { config: config.map(Arc::new), ..Default::default() },
            Err(e) => {
                eprintln!("Warning: nobody can sign in with the directory, because {} cannot be read: {e}", file.display());
                Current { damaged: true, ..Default::default() }
            }
        };
        Self { file, current: RwLock::new(current), room: Semaphore::new(PARALLEL), looks: AtomicU64::new(1), problem: Default::default() }
    }

    fn enabled(&self) -> Result<(Arc<DirectorySettings>, u64)> {
        let c = self.current.read().unwrap();
        let config = c.config.clone().filter(|c| c.enabled).ok_or_else(|| Error::not_found("There is no directory to sign in with"))?;
        Ok((config, c.revision))
    }

    /// The configuration, if it is still that one.
    pub fn current(&self, revision: u64) -> Result<Arc<DirectorySettings>> {
        let (config, now) = self.enabled()?;
        if now != revision {
            return Err(Error::conflict("The settings of the directory have just changed: try again"));
        }
        Ok(config)
    }

    /// For the page to log in, open to anybody.
    pub fn public(&self) -> Value {
        self.enabled().map_or(Value::Null, |(c, _)| json!({ "name": c.name }))
    }

    /// What its revision is made of: the settings without the secret, and when they were written, because the secret may be all that changed.
    pub fn shown(&self) -> Result<(Value, Option<std::time::SystemTime>)> {
        let c = self.current.read().unwrap();
        let mut config = serde_json::to_value(c.config.as_deref())?;
        if let Some(m) = config.as_object_mut() {
            let secret = m.remove("secret");
            m.insert("secret_set".into(), json!(secret.is_some_and(|s| s.is_string())));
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
    pub fn complete(&self, mut new: DirectorySettings) -> Result<DirectorySettings> {
        for text in [&mut new.name, &mut new.account, &mut new.base, &mut new.groups_base, &mut new.login, &mut new.id, &mut new.filter, &mut new.ca] {
            *text = text.trim().into();
        }
        new.servers.iter_mut().for_each(|s| *s = s.trim().into());
        new.rules.iter_mut().for_each(|r| r.group = r.group.trim().into());
        new.validate()?;
        if new.secret.is_none() {
            let c = self.current.read().unwrap();
            // Otherwise it could be read by sending it somewhere else.
            let same = |o: &&Arc<DirectorySettings>| (&o.account, &o.ca) == (&new.account, &new.ca) && new.servers.iter().all(|s| o.servers.contains(s));
            let old = c.config.as_ref().filter(same).ok_or_else(|| Error::bad("Enter the password of the account again: it is only kept while the servers, the account and the authority stay the same"))?;
            new.secret = old.secret.clone();
        }
        Ok(new)
    }

    /// Only from `Auth::set_directory`, which also ends the sessions.
    pub fn save(&self, config: Option<DirectorySettings>) -> Result<()> {
        let mut c = self.current.write().unwrap();
        match &config {
            Some(config) => write_private(&self.file, &serde_json::to_vec_pretty(config)?)?,
            None => match std::fs::remove_file(&self.file) {
                Err(e) if e.kind() != ErrorKind::NotFound => return Err(e.into()),
                _ => {}
            },
        }
        *c = Current { config: config.map(Arc::new), revision: c.revision + 1, damaged: false };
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
        if self.listing(vm) == 0 {
            return Ok(());
        }
        let mut c = self.current.write().unwrap();
        let Some(mut next) = c.config.as_deref().cloned() else { return Ok(()) };
        next.rules.iter_mut().for_each(|r| r.access.forget(vm));
        write_private(&self.file, &serde_json::to_vec_pretty(&next)?)?;
        c.config = Some(Arc::new(next));
        Ok(())
    }

    /// The person only learns that it failed; the reason is for the administrators.
    pub fn note(&self, text: &str) {
        *self.problem.lock().unwrap() = Some((now(), clip(text, 500)));
    }

    fn order(&self) -> u64 {
        self.looks.fetch_add(1, Ordering::SeqCst)
    }

    /// Asks the directory whether that is their password. `None` if it is not; an error if it could
    /// not be asked. The revision is that of the settings it was asked with.
    pub async fn prove(&self, typed: &str, password: &str) -> anyhow::Result<Option<(Proven, u64)>> {
        let (config, revision) = self.enabled().map_err(|e| anyhow!(e.message))?;
        let typed = typed.trim();
        if !plain(typed, 256) || password.is_empty() || password.len() > 1000 || password.contains('\0') {
            return Ok(None);
        }
        limited(async {
            let _place = self.room.acquire().await?;
            let order = self.order();
            let (mut line, tls) = Line::first(&config).await?;
            let found = line.person(&config, &config.named(typed)).await?;
            // Somebody who does not exist takes as long as somebody who does.
            let dn = match &found {
                Some(f) => f.dn.clone(),
                None => format!("cn={},{}", random_hex(8)?, config.base),
            };
            // Through another connection: the first one goes on being of the account that looks.
            let answer = Line::open(&line.server, &tls).await?.bind(&dn, password).await?;
            let Some(found) = found else { return Ok(None) };
            if answer.rc != 0 {
                ensure!(matches!(answer.rc, 19 | 49 | 53), "the directory does not say whether the password is right: {}", refusal(&answer));
                if let Some(why) = hint(&answer) {
                    self.note(&format!("{}: {why}", clip(&found.label, 100)));
                }
                return Ok(None);
            }
            if let Some(why) = found.closed {
                self.note(&format!("{}: {why}", clip(&found.label, 100)));
                return Ok(None);
            }
            let groups = line.groups(&config, &found).await?;
            let who = Company { issuer: config.issuer(), subject: found.subject, label: clip(&found.label, 120) };
            Ok(Some((Proven { by: By::Directory, who, name: found.label, groups, order }, revision)))
        })
        .await
    }

    /// `None` if there is no directory now.
    pub async fn visit(&self) -> anyhow::Result<Option<Visit<'_>>> {
        let Ok((config, revision)) = self.enabled() else { return Ok(None) };
        let (line, _) = limited(Line::first(&config)).await?;
        Ok(Some(Visit { of: self, config, line, revision }))
    }
}

// ---- The check button ----

/// In words, whatever is wrong, and what somebody would get. It signs nobody in.
pub async fn check(config: &DirectorySettings, person: &str) -> Value {
    let mut steps = vec![];
    let mut say = |name: &str, state: &str, text: String| steps.push(json!({ "name": name, "state": state, "text": text }));
    // Each one by itself: the others only matter the day that the first one fails.
    let one = |s: &String| DirectorySettings { servers: vec![s.clone()], ..config.clone() };
    let tries = futures_util::future::join_all(config.servers.iter().map(|s| async move { limited(Line::first(&one(s))).await })).await;
    let mut good = None;
    for (s, r) in config.servers.iter().zip(tries) {
        match r {
            Ok((line, _)) => {
                say(host(s), "ok", "It answers, its certificate is good and it accepts the account".into());
                good = good.or(Some(line));
            }
            Err(e) => say(host(s), "failed", format!("{e:#}")),
        }
    }
    let (mut groups, mut access) = (None, None);
    if let Some(mut line) = good {
        let mut places = vec![("People", &config.base)];
        if !config.groups_base.is_empty() {
            places.push(("Groups", &config.groups_base));
        }
        for (what, base) in places {
            match limited(line.search(base, Scope::Base, "(objectClass=*)", &["1.1"], 1)).await {
                Ok((list, _)) if !list.is_empty() => say(what, "ok", format!("{} exists", clip(base, 200))),
                Ok(_) => say(what, "failed", format!("The account does not see {}", clip(base, 200))),
                Err(e) => say(what, "failed", format!("{e:#}")),
            }
        }
        if plain(person, 256) {
            let look = limited(async {
                let Some(f) = line.person(config, &config.named(person.trim())).await? else { return Ok(None) };
                let groups = line.groups(config, &f).await?;
                Ok(Some((f, groups)))
            });
            match look.await {
                Err(e) => say("Person", "failed", format!("{e:#}")),
                Ok(None) => say("Person", "failed", "Nobody there has that name, or the filter leaves them out".into()),
                Ok(Some((f, list))) => {
                    let dn = clip(&f.dn, 300);
                    match f.closed {
                        Some(why) => say("Person", "warning", format!("{dn}: {why}, so they cannot come in")),
                        None => say("Person", "ok", dn),
                    }
                    access = config.access(&list);
                    match &access {
                        Some(_) => say("Access", "ok", "One of the rules gives them access".into()),
                        None => say("Access", "warning", "No rule matches their groups, so they cannot come in".into()),
                    }
                    groups = Some(list);
                }
            }
        }
    }
    if config.rules.is_empty() {
        say("Rules", "warning", "There are none, so nobody can get in".into());
    }
    json!({ "steps": steps, "groups": groups, "access": access })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(kind: &str) -> DirectorySettings {
        serde_json::from_value(json!({ "enabled": true, "name": "Example", "kind": kind, "servers": ["ldaps://dc1.example.com"], "account": "cn=reader,dc=example,dc=com", "secret": "x",
            "base": "dc=example,dc=com", "login": "uid", "id": "entryUUID", "rules": [], "session_hours": 8 }))
        .unwrap()
    }

    #[test]
    fn equal_names_of_groups_and_no_others() {
        for same in ["cn=Admins,ou=Groups,dc=example,dc=com", "CN=admins, OU=groups , DC = example,DC=com", " cn =admins,ou=groups,dc=example,dc=com "] {
            assert_eq!(fold(same), "cn=admins,ou=groups,dc=example,dc=com");
        }
        for (a, b) in [
            // Each is the name of another group.
            (r"cn=a\, b,dc=x", r"cn=a\,b,dc=x"),
            (r"cn=a\,ou=b,dc=x", "cn=a,ou=b,dc=x"),
            (r"cn=a\ ,dc=x", "cn=a,dc=x"),
            (r"cn=\ a,dc=x", "cn=a,dc=x"),
            ("cn=a= b,dc=x", "cn=a=b,dc=x"),
            ("cn=a  b,dc=x", "cn=a b,dc=x"),
            (r#"cn="a, b",dc=x"#, r#"cn="a,b",dc=x"#),
            ("cn=\u{212a}ings,dc=x", "cn=kings,dc=x"),
            (r"cn=a\\,dc=x", r"cn=a\,dc=x"),
        ] {
            assert_ne!(fold(a), fold(b), "{a} {b}");
        }
    }

    #[test]
    fn what_somebody_types_stays_a_name() {
        let (active, other) = (settings("active"), settings("other"));
        assert_eq!(other.named("ana"), "(&(uid=ana))");
        assert_eq!(other.named("*"), r"(&(uid=\2a))");
        assert_eq!(other.named("ana)(uid=*"), r"(&(uid=ana\29\28uid=\2a))");
        assert_eq!(other.named(r"a\2a"), r"(&(uid=a\5c2a))");
        assert_eq!(active.named(r"EXAMPLE\ana"), "(&(objectCategory=person)(objectClass=user)(|(uid=ana)(userPrincipalName=ana)))");
        for typed in ["ana", "*", "ana)(uid=*", r"\", "é", "a\u{1f980}", "(((", r"x\00"] {
            for s in [&active, &other] {
                assert!(ldap3::parse_filter(s.named(typed)).is_ok(), "{typed}");
            }
        }
        let id = "00ff10".to_string() + &"2a".repeat(13);
        assert!(active.numbered(&id).unwrap().starts_with(r"(&(objectGUID=\00\ff\10\2a\2a"));
        assert!(active.numbered("*").is_err() && active.numbered(&"é".repeat(16)).is_err());
        assert_eq!(other.numbered("*)(uid=*").unwrap(), r"(&(entryUUID=\2a\29\28uid=\2a))");
        assert!(ldap3::parse_filter(format!("(&(objectClass=group)(member:{NESTED}:=cn=a,dc=x))")).is_ok());
    }

    #[test]
    fn only_servers_that_can_be_encrypted() {
        assert_eq!(server("ldaps://DC1.example.com").unwrap(), "ldaps://dc1.example.com:636");
        assert_eq!(server("ldap://dc1.example.com/").unwrap(), "ldap://dc1.example.com:389");
        assert_eq!(server("ldaps://198.51.100.7:1636").unwrap(), "ldaps://198.51.100.7:1636");
        for bad in ["", "dc1.example.com", "http://dc1.example.com", "ldapi://x", "ldaps://", "ldaps://a:b@dc1.example.com", "ldaps://dc1.example.com/dc=x", "ldaps://dc1.example.com?x", "ldaps://[::1]", "ldaps://a b", "ldaps://a%2fb"] {
            assert!(server(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn settings_that_are_not_good_are_refused() {
        settings("active").validate().unwrap();
        settings("other").validate().unwrap();
        let rule = |g: &str| Rule { group: g.into(), access: Access::nothing() };
        type Change = Box<dyn Fn(&mut DirectorySettings)>;
        let cases: Vec<Change> = vec![
            Box::new(|s| s.servers.clear()),
            Box::new(|s| s.secret = Some(String::new())),
            Box::new(|s| s.base = "example.com".into()),
            Box::new(|s| s.login = "uid=*)(x".into()),
            Box::new(|s| s.id = String::new()),
            // Good only once it is inside the other one.
            Box::new(|s| s.filter = "(a=b))(|(c=d)".into()),
            Box::new(|s| s.filter = "a=b".into()),
            Box::new(move |s| s.rules = vec![rule("admins")]),
            Box::new(move |s| s.rules = vec![rule("cn=a,dc=x"), rule("CN=A, dc=x")]),
            Box::new(|s| s.session_hours = 13),
            Box::new(|s| s.ca = "x".into()),
        ];
        for (i, change) in cases.iter().enumerate() {
            let mut s = settings("other");
            change(&mut s);
            assert!(s.validate().is_err(), "{i}");
        }
    }

    #[test]
    fn an_account_that_is_closed_there() {
        let entry = |list: &[(&str, &str)]| SearchEntry { dn: "cn=ana".into(), attrs: list.iter().map(|(k, v)| (k.to_string(), vec![v.to_string()])).collect(), bin_attrs: Default::default() };
        let active = |list: &[(&str, &str)]| closed(DirectoryKind::Active, &entry(list));
        assert!(active(&[]).is_err(), "not knowing is not a yes");
        assert_eq!(active(&[("userAccountControl", "512")]).unwrap(), None);
        assert_eq!(active(&[("useraccountcontrol", "66050")]).unwrap(), Some("the account is disabled there"));
        for (ends, over) in [("0", false), ("9223372036854775807", false), ("133000000000000000", true), ("253000000000000000", false)] {
            assert_eq!(active(&[("userAccountControl", "512"), ("accountExpires", ends)]).unwrap().is_some(), over, "{ends}");
        }
        let other = |list: &[(&str, &str)]| closed(DirectoryKind::Other, &entry(list)).unwrap().is_some();
        assert!(!other(&[]) && other(&[("nsAccountLock", "TRUE")]) && other(&[("pwdAccountLockedTime", "000001010000Z")]) && !other(&[("pwdAccountLockedTime", "20261224000000Z")]));
    }

    #[test]
    fn what_active_directory_says_of_a_password() {
        let r = |text: &str| LdapResult { rc: 49, matched: String::new(), text: text.into(), refs: vec![], ctrls: vec![] };
        assert_eq!(hint(&r("80090308: LdapErr: DSID-0C09041C, comment: AcceptSecurityContext error, data 773, v4563")), Some("they have to change their password there first"));
        assert_eq!(hint(&r("80090308: LdapErr: DSID-0C09041C, comment: AcceptSecurityContext error, data 52e, v4563")), None);
        assert_eq!(hint(&r("")), None);
    }
}
