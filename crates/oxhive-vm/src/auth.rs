//! Proves who is calling: passwords, second factor, sessions, tokens and attempt limits.

use crate::manager::careful::{mark as mark_of, still};
use crate::access::{Rights, Table};
use crate::error::{Error, Result};
use crate::directory::Directory;
use crate::oidc::Oidc;
use crate::passkeys::{self as keys, Owners};
use crate::tasks::now;
use crate::users::{self, Access, Company, Token, Totp, User, Users};
use crate::users_totp as totp;
use anyhow::anyhow;
use argon2::Argon2;
use argon2::password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString};
use axum::http::StatusCode;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::hash::Hash;
use std::net::{IpAddr, Ipv6Addr};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};

mod company;
mod vpn;
mod grants;
pub mod guesses;
mod holders;
mod later;
mod passkeys;
pub mod signing;
pub use grants::{Change, GroupChange, Lost, PersonChange, Project, ProjectChange, RoleChange};
pub use company::{By, Entered, Proven, Witness};
pub use passkeys::Second;
pub use holders::{Holder, Holders, sealed};

/// Until an administrator chooses another one.
pub const SESSION_SECS: u64 = 12 * 3600;
const MAX_FAILURES: u32 = 8;
const WINDOW_SECS: u64 = 300;
/// Passwords that are checked at the same time, and how many may wait for their turn: each one takes 19 MiB and a
/// processor, and whoever sends it has not proved anything yet.
const CHECKS: (usize, usize) = (4, 32);
pub const BUSY: &str = "Too many people are signing in right now: try again in a moment";
const ENROL_SECS: u64 = 600;
const RECOVERY_CODES: usize = 10;
const MAX_TOKENS: usize = 50;
/// Makes a leaked token easy to recognise.
const TOKEN_PREFIX: &str = "oxh_";
pub const WRONG_CODE: &str = "Wrong code, or already used";
const WRONG_CURRENT: &str = "That is not your current password";

type Attempts<K> = HashMap<K, (u32, u64)>;

pub struct Auth {
    data: PathBuf,
    file: PathBuf,
    table_file: PathBuf,
    owners_file: PathBuf,
    /// Signs the challenges of the passkeys. Each start has its own.
    seal: Vec<u8>,
    /// Signs what a browser keeps of who logged in with it.
    known: Vec<u8>,
    pub oidc: Oidc,
    pub directory: Directory,
    gate: crate::vpn::Gate,
    state: Mutex<State>,
    checks: Checks,
    /// By the tag of each project.
    turns: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
}

struct State {
    users: Users,
    /// What is given besides. None if its file is damaged: then it gives nothing, and it is not changed.
    table: Option<Table>,
    signing: signing::Rules,
    /// By the hash of what the browser holds.
    sessions: HashMap<String, Session>,
    /// By `home`.
    failures: Attempts<IpAddr>,
    /// Wrong second factors by user: whoever gets this far already knows the password and could
    /// try from many addresses.
    code_failures: Attempts<String>,
    /// Wrong passwords by person, from browsers that are not known.
    guesses: HashMap<String, guesses::Guess>,
    /// The ones of each browser that is.
    browsers: Attempts<String>,
    /// Secrets not confirmed yet, and until when.
    enrolling: HashMap<String, (String, u64)>,
    /// The passkeys of each user.
    owners: Owners,
    /// Challenges already used, and until when they would be good.
    spent: HashMap<Vec<u8>, u64>,
    /// The newest answer of the directory about each person: one that began before must not undo it.
    looked: HashMap<String, u64>,
    devices: crate::vpn::Devices,
    /// What else is of a person, and has to stop being it before their name can be of another.
    on_gone: Option<Gone>,
}

struct Session {
    user: String,
    expires: u64,
    /// Who said who they are, if it was not a password of here.
    by: Option<By>,
    /// When it was last known to be true. Only the directory is asked again.
    confirmed: u64,
    began: u64,
    /// The last time that it was used, by a person or by what they left going, and the last time by a person.
    used: u64,
    touched: u64,
    /// Held by each download and upload that began in it.
    going: Arc<()>,
}

/// Who makes a request, with what they may do right now.
#[derive(Clone, Debug)]
pub struct Identity {
    pub user: String,
    pub access: Rights,
    /// `None` when it came with a token.
    pub session: Option<String>,
    /// Name of that token.
    pub token: Option<String>,
}

impl Identity {
    /// From another node, as `user@node`: no user of this one can have that name.
    pub fn is_remote(&self) -> bool {
        self.user.contains('@')
    }
}

/// What somebody may do now, for what goes on without them.
pub enum Standing {
    Gone,
    Disabled,
    Has(Rights),
}

type Gone = Box<dyn Fn(&str) -> Result<()> + Send + Sync>;

pub enum Login {
    Ok(String),
    /// The password is right, but nothing has been granted: it must be sent again with the code or
    /// with a passkey. What the page needs to ask for one, if they have any there.
    NeedsCode(Option<Value>),
}

fn random(bytes: usize) -> anyhow::Result<Vec<u8>> {
    let mut b = vec![0u8; bytes];
    getrandom::fill(&mut b).map_err(|e| anyhow!("no system randomness: {e}"))?;
    Ok(b)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|x| format!("{x:02x}")).collect()
}

pub fn random_hex(bytes: usize) -> anyhow::Result<String> {
    Ok(hex(&random(bytes)?))
}

/// Only for long random secrets; passwords need Argon2.
fn digest(secret: &str) -> String {
    hex(&Sha256::digest(secret.as_bytes()))
}

/// What is kept of a password. The installer of a node takes it in a file, where a password would be read by anybody.
pub fn hash_password(password: &str) -> Result<String> {
    if password.chars().count() < 10 {
        return Err(Error::bad("The password must have at least 10 characters"));
    }
    let salt = SaltString::encode_b64(&random(16)?).map_err(|e| anyhow!("{e}"))?;
    Ok(Argon2::default().hash_password(password.as_bytes(), &salt).map_err(|e| anyhow!("{e}"))?.to_string())
}

/// Whose attempts count together: whoever has one IPv6 address has the whole network of 64 bits, and one of IPv4
/// is the same however it is written.
pub(crate) fn home(ip: IpAddr) -> IpAddr {
    match ip.to_canonical() {
        IpAddr::V6(a) => IpAddr::V6(Ipv6Addr::from_bits(a.to_bits() >> 64 << 64)),
        v4 => v4,
    }
}

/// Counts the attempt before it is checked, so that parallel requests cannot bypass the limit.
fn attempt<K: Eq + Hash>(list: &mut Attempts<K>, key: K) -> Result<()> {
    list.retain(|_, (_, since)| now() < *since + WINDOW_SECS);
    let e = list.entry(key).or_insert((0, now()));
    if e.0 >= MAX_FAILURES {
        return Err(Error { status: StatusCode::TOO_MANY_REQUESTS, message: "Too many attempts; wait a few minutes".into() });
    }
    e.0 += 1;
    Ok(())
}

/// The passwords that are being checked, and those that wait.
#[derive(Default)]
struct Checks {
    now: Mutex<(usize, usize)>,
    free: Condvar,
}

struct Turn<'a>(&'a Checks);

impl Checks {
    /// Waits for its turn; nothing if there are too many before.
    fn turn(&self) -> Option<Turn<'_>> {
        let mut now = self.now.lock().unwrap();
        if now.0 >= CHECKS.0 {
            if now.1 >= CHECKS.1 {
                return None;
            }
            now.1 += 1;
            now = self.free.wait_while(now, |n| n.0 >= CHECKS.0).unwrap();
            now.1 -= 1;
        }
        now.0 += 1;
        Some(Turn(self))
    }
}

impl Drop for Turn<'_> {
    fn drop(&mut self) {
        self.0.now.lock().unwrap().0 -= 1;
        self.0.free.notify_one();
    }
}

/// Takes back only the attempt that succeeded: with a full reset, anyone with an account could
/// log in between guesses at someone else's password.
fn succeeded<K: Eq + Hash>(list: &mut Attempts<K>, key: &K) {
    if let Some(e) = list.get_mut(key) {
        e.0 = e.0.saturating_sub(1);
    }
}

fn denied() -> Error {
    Error { status: StatusCode::UNAUTHORIZED, message: "Wrong user or password".into() }
}

/// Not a 401, which would look like an expired session.
fn forbidden(m: &str) -> Error {
    Error { status: StatusCode::FORBIDDEN, message: m.into() }
}

fn from_directory(c: &Company) -> bool {
    c.issuer.starts_with(crate::directory::ISSUER)
}

fn user<'a>(users: &'a mut Users, name: &str) -> Result<&'a mut User> {
    users.get_mut(name).ok_or_else(|| Error::not_found("That user does not exist"))
}

/// 80 bits each, so a plain hash is enough.
fn recovery_codes() -> Result<Vec<String>> {
    (0..RECOVERY_CODES).map(|_| Ok(totp::base32(&random(10)?))).collect()
}

fn hashed(codes: &[String]) -> Vec<String> {
    codes.iter().map(|c| digest(c)).collect()
}

fn grouped(codes: &[String]) -> Vec<String> {
    codes.iter().map(|c| [&c[..4], &c[4..8], &c[8..12], &c[12..]].join("-")).collect()
}

/// Sets a password from the command line, with the server stopped.
pub fn set_password(data: &Path, name: &str, password: &str, drop_second_factor: bool) -> Result<()> {
    set_hash(data, name, &hash_password(password)?, drop_second_factor)
}

/// The same with what `hash_password` gave.
pub fn set_hash(data: &Path, name: &str, hash: &str, drop_second_factor: bool) -> Result<()> {
    if !PasswordHash::new(hash).is_ok_and(|h| h.algorithm.as_str() == "argon2id" && h.salt.is_some() && h.hash.is_some()) {
        return Err(Error::bad("That is not the hash of a password: make it with oxhive-vm hash-password"));
    }
    let hash = hash.to_string();
    let mut users = match users::load(data)? {
        Some(u) => u,
        None if name == users::FIRST => {
            signing::begin(data)?;
            users::first(hash.clone())
        }
        None => return Err(Error::not_found("That user does not exist")),
    };
    let u = user(&mut users, name)?;
    if u.managed() {
        return Err(Error::conflict("That user signs in with the company account and has no password here"));
    }
    u.hash = hash;
    u.revoke();
    let mut owners = keys::load(data)?;
    if let Some(o) = owners.get_mut(name) {
        passkeys::replaced(o, &u.hash, &[]);
        o.required &= !drop_second_factor;
        crate::manager::write_atomic(&keys::file(data), &serde_json::to_vec_pretty(&owners)?)?;
    }
    if drop_second_factor {
        (u.totp, u.recovery) = (None, vec![]);
    }
    users::save(&users::file(data), &users)
}

impl State {
    /// Either the change is on disk or it did not happen.
    fn edit<T>(&mut self, file: &Path, f: impl FnOnce(&mut Users) -> Result<T>) -> Result<T> {
        let mut next = self.users.clone();
        let out = f(&mut next)?;
        users::save(file, &next)?;
        self.users = next;
        self.devices.changed.notify_one();
        Ok(out)
    }

    /// Of a session that is good.
    fn identity(&self, key: &str) -> Option<Identity> {
        let name = &self.sessions.get(key)?.user;
        let u = self.users.get(name).filter(|u| !u.disabled)?;
        Some(Identity { user: name.clone(), access: self.rights(name, u), session: Some(key.into()), token: None })
    }

    fn end_sessions(&mut self, user: &str, except: Option<&str>) {
        self.sessions.retain(|k, s| s.user != user || Some(k.as_str()) == except);
        self.enrolling.remove(user);
    }

    /// Spends a code of the authenticator or a recovery one.
    fn second_factor(&mut self, file: &Path, name: &str, given: &str) -> Result<bool> {
        attempt(&mut self.code_failures, name.to_string())?;
        let given: String = given.chars().filter(|c| !c.is_whitespace() && *c != '-').collect::<String>().to_uppercase();
        let Some(u) = self.users.get(name) else { return Ok(false) };
        let step = u.totp.as_ref().and_then(|t| totp::matching(&t.secret, &given, now(), t.last));
        let hash = digest(&given);
        if step.is_none() && !u.recovery.contains(&hash) {
            return Ok(false);
        }
        self.edit(file, |users| {
            let u = user(users, name)?;
            match (step, &mut u.totp) {
                (Some(step), Some(t)) => t.last = step,
                _ => u.recovery.retain(|h| *h != hash),
            }
            Ok(())
        })?;
        succeeded(&mut self.code_failures, &name.to_string());
        Ok(true)
    }
}

/// Everything that takes a password is expensive on purpose (Argon2), and changes wait for the
/// disk: call it from `spawn_blocking`.
impl Auth {
    /// On first start, generates a password and returns it so it can be shown.
    pub fn load(data: &Path) -> anyhow::Result<(Self, Option<String>)> {
        let file = users::file(data);
        let (users, generated) = match users::load(data)? {
            Some(u) => (u, None),
            None => {
                let p = random_hex(10)?;
                let users = users::first(hash_password(&p).map_err(|e| anyhow!(e.message))?);
                signing::begin(data).map_err(|e| anyhow!(e.message))?;
                users::save(&file, &users).map_err(|e| anyhow!(e.message))?;
                (users, Some(p))
            }
        };
        let table_file = data.join("access.json");
        let state = State { table: grants::load(&table_file, &users), users, signing: signing::Rules::load(data), sessions: Default::default(), failures: Default::default(), code_failures: Default::default(), guesses: Default::default(), browsers: Default::default(), enrolling: Default::default(), owners: keys::load(data)?, spent: Default::default(), looked: Default::default(), devices: crate::vpn::Devices::load(data)?, on_gone: None };
        Ok((Self { data: data.into(), file, table_file, owners_file: keys::file(data), seal: random(32)?, known: guesses::key(data).map_err(|e| anyhow!(e.message))?, oidc: Oidc::load(data), directory: Directory::load(data), gate: Default::default(), state: Mutex::new(state), checks: Default::default(), turns: Default::default() }, generated))
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap()
    }

    /// Returns the hash it matched, to notice later if it changed in the meantime.
    fn check_password(&self, ip: IpAddr, name: &str, password: &str, at: guesses::At) -> Result<Option<String>> {
        let (counted, (hash, known)) = {
            let mut s = self.state();
            let counted = self.count_password(&mut s, ip, name, false, at)?;
            (counted, match s.users.get(name).filter(|u| !u.disabled && !u.managed()) {
                Some(u) => (u.hash.clone(), true),
                // The same work as for a real one, so the time does not tell who exists.
                None => (s.users.values().find(|u| !u.managed()).map(|u| u.hash.clone()).unwrap_or_default(), false),
            })
        };
        let parsed = PasswordHash::new(&hash).map_err(|e| anyhow!("{e}"))?;
        let Some(turn) = self.checks.turn() else {
            // Nothing was looked at, so it is no attempt.
            self.state().guessed_right(ip, counted);
            return Err(Error { status: StatusCode::SERVICE_UNAVAILABLE, message: BUSY.into() });
        };
        let ok = Argon2::default().verify_password(password.as_bytes(), &parsed).is_ok();
        drop(turn);
        if !ok || !known {
            return Ok(None);
        }
        self.state().guessed_right(ip, counted);
        Ok(Some(hash))
    }

    /// With a password. With the company account it is `enter`, and both end in `grant`.
    pub fn login(&self, ip: IpAddr, name: &str, password: &str, second: &Second) -> Result<Login> {
        let hash = self.check_password(ip, name, password, guesses::At::Login(second.browser.as_deref()))?.ok_or_else(denied)?;
        let mut s = self.state();
        s.users.get(name).filter(|u| u.hash == hash).ok_or_else(denied)?;
        self.grant(&mut s, name, second, u64::MAX, None)
    }

    /// Once the password or the provider have said who they are.
    fn grant(&self, s: &mut State, name: &str, second: &Second, secs: u64, by: Option<By>) -> Result<Login> {
        s.users.get(name).filter(|u| !u.disabled).ok_or_else(denied)?;
        if s.needs_second(name) {
            if !second.given() {
                return Ok(Login::NeedsCode(self.ask_second(s, name, second.at.as_ref())?));
            }
            if !self.second_to_enter(s, name, second)? {
                return Err(Error { message: WRONG_CODE.into(), ..denied() });
            }
        }
        Self::open_session(s, name, secs, by).map(Login::Ok)
    }

    /// The only way to get a session, once everything is proved.
    fn open_session(s: &mut State, name: &str, secs: u64, by: Option<By>) -> Result<String> {
        s.users.get(name).filter(|u| !u.disabled).ok_or_else(denied)?;
        let token = random_hex(32)?;
        s.sessions.retain(|_, x| x.kept(&s.signing));
        let (now, secs) = (now(), secs.min(s.signing.longest()));
        s.sessions.insert(digest(&token), Session { user: name.into(), expires: now + secs, by, confirmed: now, began: now, used: now, touched: now, going: Default::default() });
        s.devices.touch(name, |o| o.entered = now);
        Ok(token)
    }

    pub fn by_session(&self, token: &str) -> Option<Identity> {
        let (s, key) = (self.state(), digest(token));
        s.sessions.get(&key).filter(|x| x.open(&s.signing))?;
        s.identity(&key)
    }

    pub fn by_token(&self, token: &str) -> Option<Identity> {
        let (s, hash) = (self.state(), digest(token));
        let (name, u, t) = s.users.iter().find_map(|(n, u)| Some((n, u, u.tokens.iter().find(|t| t.hash == hash)?)))?;
        if u.disabled || t.expires.is_some_and(|e| e <= now()) {
            return None;
        }
        Some(Identity { user: name.clone(), access: s.rights(name, u).within(&t.access), session: None, token: Some(t.name.clone()) })
    }

    pub fn standing(&self, name: &str) -> Standing {
        let s = self.state();
        match s.users.get(name) {
            None => Standing::Gone,
            Some(u) if u.disabled => Standing::Disabled,
            Some(u) => Standing::Has(s.rights(name, u)),
        }
    }

    /// Issuer and subject of their company account, if they have one.
    pub fn company_of(&self, name: &str) -> Option<(String, String)> {
        self.state().users.get(name)?.company.as_ref().map(|c| (c.issuer.clone(), c.subject.clone()))
    }

    pub fn known_as(&self, issuer: &str, subject: &str) -> Option<String> {
        self.state().users.iter().find(|(_, u)| u.company.as_ref().is_some_and(|c| c.issuer == issuer && c.subject == subject)).map(|(n, _)| n.clone())
    }

    /// It is called with the users held: it must not ask for anything of them.
    pub fn on_gone(&self, f: Gone) {
        self.state().on_gone = Some(f);
    }

    pub fn exists(&self, name: &str) -> bool {
        self.state().users.contains_key(name)
    }

    /// Whether they also come in with a company account, besides their password.
    pub fn linked(&self, name: &str) -> bool {
        self.state().users.get(name).is_some_and(|u| u.company.is_some() && !u.managed())
    }

    /// Those who may do that, by what they have now.
    pub fn who(&self, may: impl Fn(&Rights) -> bool) -> Vec<String> {
        let s = self.state();
        s.users.iter().filter(|(n, u)| !u.disabled && may(&s.rights(n, u))).map(|(n, _)| n.clone()).collect()
    }

    /// The users named in the access to a machine, by themselves or by a token, and how many rules.
    pub fn listing(&self, vm: u32) -> (Vec<String>, usize) {
        let listed = |a: &Access| a.vms.as_ref().is_some_and(|l| l.contains(&vm));
        let s = self.state();
        let users = s.users.iter().filter(|(_, u)| listed(&u.access) || u.tokens.iter().any(|t| listed(&t.access)));
        let given = s.table.iter().flat_map(|t| t.who_names_vm(vm));
        (users.map(|(n, _)| n.clone()).chain(given).collect::<BTreeSet<_>>().into_iter().collect(), self.oidc.listing(vm) + self.directory.listing(vm))
    }

    pub fn logout(&self, token: &str) {
        self.state().sessions.remove(&digest(token));
    }

    // ---- My account ----

    /// A session left open is not enough for what outlives it.
    fn confirm(&self, ip: IpAddr, name: &str, password: &str) -> Result<String> {
        if self.state().users.get(name).is_some_and(User::managed) {
            return Err(forbidden("Your account has no password here: it depends on the company account"));
        }
        self.check_password(ip, name, password, guesses::At::Session)?.ok_or_else(|| forbidden(WRONG_CURRENT))
    }

    pub fn me(&self, who: &Identity) -> Value {
        let s = self.state();
        let u = s.users.get(&who.user);
        json!({
            "user": who.user, "access": who.access.summary(), "rights": who.access.view(), "rules": who.access.rules(), "token": who.session.is_none(),
            "company": u.and_then(|u| u.company.as_ref()).map(|c| &c.label), "managed": u.is_some_and(User::managed), "directory": u.and_then(|u| u.company.as_ref()).is_some_and(from_directory),
            "second_factor": s.needs_second(&who.user), "authenticator": u.is_some_and(|u| u.totp.is_some()), "recovery_left": u.map_or(0, |u| u.recovery.len()),
            "must_set_up": who.session.is_some() && s.lacks_second(&who.user), "idle_secs": s.idle_secs(),
        })
    }

    /// Of the passkeys only those in `keep` are left: whoever knew the password could have added one.
    pub fn change_password(&self, ip: IpAddr, who: &Identity, current: &str, new: &str, keep: &[String]) -> Result<()> {
        let old = self.confirm(ip, &who.user, current)?;
        let hash = hash_password(new)?;
        let mut s = self.state();
        let app = user(&mut s.users, &who.user)?.totp.is_some();
        // Not of an owner that a version without passkeys left behind.
        let mine = s.owner(&who.user).cloned();
        if mine.as_ref().is_some_and(|o| o.required && !app && !o.keys.iter().any(|k| keep.contains(&k.id))) {
            return Err(Error::conflict("Your passkeys are your second factor: keep one, or turn that off first"));
        }
        s.edit(&self.file, |users| {
            let u = user(users, &who.user)?;
            if u.hash != old {
                return Err(forbidden(WRONG_CURRENT));
            }
            u.hash = hash.clone();
            u.revoke();
            Ok(())
        })?;
        s.end_sessions(&who.user, who.session.as_deref());
        // Whoever knew the old one could have added one of theirs.
        s.devices.forget(&who.user)?;
        // Until this is written they are of the old password, and worth nothing.
        if let Some(mut o) = mine {
            passkeys::replaced(&mut o, &hash, keep);
            s.edit_owners(&self.owners_file, |all| Ok(all.insert(who.user.clone(), o)))?;
        }
        Ok(())
    }

    /// Returns the secret for the authenticator. Nothing changes until `enrol` gets a valid code.
    pub fn begin_enrol(&self, ip: IpAddr, who: &Identity, password: &str, second: &Second) -> Result<Value> {
        let ask = {
            let mut s = self.state();
            user(&mut s.users, &who.user)?.totp.is_none() && !s.may_begin(who)
        };
        if ask {
            self.prove(ip, who, password, second)?;
        }
        let mut s = self.state();
        if user(&mut s.users, &who.user)?.totp.is_some() {
            return Err(Error::conflict("The authenticator is already on"));
        }
        let secret = totp::base32(&random(20)?);
        s.enrolling.insert(who.user.clone(), (secret.clone(), now() + ENROL_SECS));
        let uri = format!("otpauth://totp/Oxhive:{}?secret={secret}&issuer=Oxhive", who.user);
        Ok(json!({ "secret": secret, "uri": uri }))
    }

    /// Returns the recovery codes: this is the only time they are known.
    pub fn enrol(&self, who: &Identity, code: &str) -> Result<Vec<String>> {
        let mut s = self.state();
        let pending = s.enrolling.get(&who.user).filter(|(_, until)| *until > now());
        let (secret, _) = pending.cloned().ok_or_else(|| Error::conflict("Start again: the time to confirm ran out"))?;
        let last = totp::matching(&secret, code.trim(), now(), 0).ok_or_else(|| Error::bad("Wrong code: check the clock of your device"))?;
        let codes = recovery_codes()?;
        s.edit(&self.file, |users| {
            let u = user(users, &who.user)?;
            u.totp = Some(Totp { secret, last });
            u.recovery = hashed(&codes);
            Ok(())
        })?;
        s.end_sessions(&who.user, who.session.as_deref());
        Ok(grouped(&codes))
    }

    /// The passkeys stay, as a way in alone.
    pub fn end_second_factor(&self, ip: IpAddr, who: &Identity, password: &str, second: &Second) -> Result<()> {
        self.state().may_do_without(&who.user)?;
        self.prove(ip, who, password, second)?;
        let mut s = self.state();
        if !s.needs_second(&who.user) {
            return Err(Error::conflict("The second factor is already off"));
        }
        s.edit_owners(&self.owners_file, |all| {
            all.entry(who.user.clone()).and_modify(|o| o.required = false);
            Ok(())
        })?;
        s.edit(&self.file, |users| {
            let u = user(users, &who.user)?;
            (u.totp, u.recovery) = (None, vec![]);
            Ok(())
        })
    }

    pub fn tokens(&self, name: &str) -> Vec<Value> {
        let s = self.state();
        let view = |t: &Token| json!({ "id": t.id, "name": t.name, "created": t.created, "expires": t.expires, "access": t.access });
        s.users.get(name).map(|u| u.tokens.iter().map(view).collect()).unwrap_or_default()
    }

    /// Returns the token: only its hash is kept.
    pub fn create_token(&self, ip: IpAddr, who: &Identity, password: &str, name: &str, days: Option<u32>, access: Access) -> Result<String> {
        if !crate::model::is_safe_name(name, 40) {
            return Err(Error::bad("Invalid token name: up to 40 letters, digits, '.', '-' or '_'"));
        }
        if days.is_some_and(|d| !(1..=3650).contains(&d)) {
            return Err(Error::bad("A token lasts between 1 and 3650 days"));
        }
        let confirmed = self.confirm(ip, &who.user, password)?;
        let token = format!("{TOKEN_PREFIX}{}", random_hex(32)?);
        let (id, hash) = (random_hex(6)?, digest(&token));
        let mut s = self.state();
        let table = s.table.clone().unwrap_or_default();
        s.edit(&self.file, |users| {
            let u = user(users, &who.user)?;
            // Changed since we checked it: this must not outlive the old one.
            if u.hash != confirmed {
                return Err(forbidden(WRONG_CURRENT));
            }
            if !table.rights(&who.user, &u.access).reaches(&access) {
                return Err(forbidden("A token cannot have more access than you"));
            }
            if u.tokens.iter().any(|t| t.name == name) {
                return Err(Error::conflict("You already have a token with that name"));
            }
            if u.tokens.len() >= MAX_TOKENS {
                return Err(Error::conflict(format!("At most {MAX_TOKENS} tokens: revoke one first")));
            }
            let expires = days.map(|d| now() + d as u64 * 86400);
            u.tokens.push(Token { id, name: name.into(), hash, created: now(), expires, access });
            Ok(())
        })?;
        Ok(token)
    }

    /// Returns its name.
    pub fn revoke_token(&self, name: &str, id: &str) -> Result<String> {
        self.state().edit(&self.file, |users| {
            let list = &mut user(users, name)?.tokens;
            let at = list.iter().position(|t| t.id == id).ok_or_else(|| Error::not_found("That token does not exist"))?;
            Ok(list.remove(at).name)
        })
    }

    // ---- Other users ----

    pub fn users(&self) -> Vec<Value> {
        let s = self.state();
        let view = |(name, u): (&String, &User)| {
            json!({ "name": name, "revision": mark_of(&(&u.access, u.disabled)), "access": u.access, "disabled": u.disabled, "second_factor": s.needs_second(name), "passkeys": s.owner(name).map_or(0, |o| o.keys.len()), "tokens": u.tokens.len(),
                "company": u.company.as_ref().map(|c| &c.label), "managed": u.managed(), "directory": u.company.as_ref().is_some_and(from_directory) })
        };
        s.users.iter().map(view).collect()
    }

    pub fn create_user(&self, name: &str, password: &str, access: Access) -> Result<()> {
        users::check_name(name)?;
        let hash = hash_password(password)?;
        let mut s = self.state();
        // Whoever had this name before was somebody else.
        if !s.users.contains_key(name) {
            s.forget_person(&self.table_file, name)?;
            s.forget_passkeys(&self.owners_file, name)?;
            s.devices.forget(name)?;
        }
        s.edit(&self.file, |users| {
            if users.contains_key(name) {
                return Err(Error::conflict("That user already exists"));
            }
            users.insert(name.into(), User::new(hash, access));
            Ok(())
        })
    }

    /// Sessions end if anything changes. Tokens end with a new password or when disabled; with
    /// another role they shrink by themselves.
    pub fn update_user(&self, name: &str, access: Access, disabled: bool, password: Option<&str>) -> Result<()> {
        let hash = password.map(hash_password).transpose()?;
        let mut s = self.state();
        let ends = hash.is_some() || disabled;
        let changed = s.edit(&self.file, |users| {
            let u = user(users, name)?;
            still(&(&u.access, u.disabled))?;
            if u.managed() && (hash.is_some() || u.access != access) {
                return Err(Error::conflict("The access of this user comes from the groups of the company account, and there is no password here"));
            }
            let changed = hash.is_some() || u.access != access || u.disabled != disabled;
            if hash.is_some() || disabled {
                u.revoke();
            }
            (u.access, u.disabled) = (access, disabled);
            u.hash = hash.unwrap_or_else(|| u.hash.clone());
            Ok(changed)
        })?;
        if changed {
            s.end_sessions(name, None);
        }
        if ends {
            s.devices.forget(name)?;
            s.drop_passkeys(&self.owners_file, name)?;
        }
        Ok(())
    }

    pub fn delete_user(&self, name: &str) -> Result<()> {
        let mut s = self.state();
        // Checked before anything is taken from them, and done after.
        let mut left = s.users.clone();
        left.remove(name).ok_or_else(|| Error::not_found("That user does not exist"))?;
        users::check_left(&left)?;
        s.forget_person(&self.table_file, name)?;
        s.forget_passkeys(&self.owners_file, name)?;
        s.devices.forget(name)?;
        s.edit(&self.file, |users| Ok(users.remove(name)))?;
        s.end_sessions(name, None);
        s.code_failures.remove(name);
        Ok(())
    }

    /// For someone who lost the device and the recovery codes: whoever finds it does not get in either.
    pub fn reset_second_factor(&self, name: &str) -> Result<()> {
        let mut s = self.state();
        s.forget_passkeys(&self.owners_file, name)?;
        s.devices.forget(name)?;
        s.edit(&self.file, |users| {
            let u = user(users, name)?;
            (u.totp, u.recovery) = (None, vec![]);
            Ok(())
        })?;
        s.end_sessions(name, None);
        Ok(())
    }

    /// Ids are used again: whoever had the deleted machine must not get the next one.
    pub fn forget_vm(&self, vm: u32) -> Result<()> {
        self.oidc.forget_vm(vm)?;
        self.directory.forget_vm(vm)?;
        let mut s = self.state();
        if s.table.as_ref().is_some_and(|t| t.names_vm(vm)) {
            s.edit_table(&self.table_file, |t, _| {
                t.forget_vm(vm);
                Ok(())
            })?;
        }
        let listed = |a: &Access| a.vms.as_ref().is_some_and(|l| l.contains(&vm));
        if !s.users.values().any(|u| listed(&u.access) || u.tokens.iter().any(|t| listed(&t.access))) {
            return Ok(());
        }
        s.edit(&self.file, |users| {
            users::forget_vm(users, vm);
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(super) fn lab() -> (Auth, String, PathBuf) {
        let data = std::env::temp_dir().join(format!("oxhive-auth-{}", random_hex(6).unwrap()));
        std::fs::create_dir_all(&data).unwrap();
        let (auth, password) = Auth::load(&data).unwrap();
        (auth, password.unwrap(), data)
    }

    #[test]
    fn only_some_passwords_are_checked_at_once() {
        let (auth, password, data) = lab();
        let auth = Arc::new(auth);
        let enter = move |auth: &Auth| auth.login([192, 0, 2, 1].into(), "admin", &password, &Second::default()).map(drop).map_err(|e| e.status.as_u16());
        let mut held: Vec<_> = (0..CHECKS.0).map(|_| auth.checks.turn().unwrap()).collect();
        let waits: Vec<_> = (0..CHECKS.1).map(|_| {
            let auth = auth.clone();
            std::thread::spawn(move || drop(auth.checks.turn().unwrap()))
        }).collect();
        while auth.checks.now.lock().unwrap().1 < CHECKS.1 {
            std::thread::yield_now();
        }
        for _ in 0..2 * MAX_FAILURES {
            assert_eq!(enter(&auth), Err(503));
        }
        held.pop();
        waits.into_iter().for_each(|w| w.join().unwrap());
        assert_eq!(enter(&auth), Ok(()), "those that were not looked at do not count");
        held.clear();
        assert_eq!(*auth.checks.now.lock().unwrap(), (0, 0));
        std::fs::remove_dir_all(&data).unwrap();
    }

    #[test]
    fn attempts_from_one_network_count_together() {
        let (auth, password, data) = lab();
        let enter = |ip: &str, password: &str| auth.login(ip.parse().unwrap(), "admin", password, &Second::default()).map(drop).map_err(|e| e.status.as_u16());
        for n in 0..MAX_FAILURES {
            assert_eq!(enter(&format!("2001:db8:1:2::{n:x}"), "wrong"), Err(401));
        }
        assert_eq!(enter("2001:db8:1:2:ffff::1", &password), Err(429));
        assert_eq!(enter("2001:db8:1:3::1", &password), Ok(()), "the network beside it");
        // Not to be told apart by the person.
        auth.state().guesses.clear();
        for n in 0..MAX_FAILURES {
            assert_eq!(enter(if n % 2 == 0 { "192.0.2.1" } else { "::ffff:192.0.2.1" }, "wrong"), Err(401));
        }
        assert_eq!(enter("192.0.2.1", &password), Err(429));
        assert_eq!(enter("192.0.2.2", &password), Ok(()));
        assert_eq!(auth.state().failures.len(), 4, "one for each network");
        std::fs::remove_dir_all(&data).unwrap();
    }
}
