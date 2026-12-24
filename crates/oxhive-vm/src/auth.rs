//! Proves who is calling: passwords, second factor, sessions, tokens and attempt limits.

use crate::error::{Error, Result};
use crate::oidc::Oidc;
use crate::tasks::now;
use crate::users::{self, Access, Token, Totp, User, Users};
use crate::users_totp as totp;
use anyhow::anyhow;
use argon2::Argon2;
use argon2::password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString};
use axum::http::StatusCode;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::hash::Hash;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

mod company;
pub use company::{Entered, Proven, Witness};

pub const SESSION_SECS: u64 = 12 * 3600;
const MAX_FAILURES: u32 = 8;
const WINDOW_SECS: u64 = 300;
const ENROL_SECS: u64 = 600;
const RECOVERY_CODES: usize = 10;
const MAX_TOKENS: usize = 50;
/// Makes a leaked token easy to recognise.
const TOKEN_PREFIX: &str = "oxh_";
pub const WRONG_CODE: &str = "Wrong code, or already used";
const WRONG_CURRENT: &str = "That is not your current password";

type Attempts<K> = HashMap<K, (u32, u64)>;

pub struct Auth {
    file: PathBuf,
    pub oidc: Oidc,
    state: Mutex<State>,
}

struct State {
    users: Users,
    /// By the hash of what the browser holds.
    sessions: HashMap<String, Session>,
    failures: Attempts<IpAddr>,
    /// Wrong second factors by user: whoever gets this far already knows the password and could
    /// try from many addresses.
    code_failures: Attempts<String>,
    /// Secrets not confirmed yet, and until when.
    enrolling: HashMap<String, (String, u64)>,
}

struct Session {
    user: String,
    expires: u64,
    /// Opened with the company account.
    company: bool,
}

/// Who makes a request, with what they may do right now.
#[derive(Clone, Debug)]
pub struct Identity {
    pub user: String,
    pub access: Access,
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

pub enum Login {
    Ok(String),
    /// The password is right, but nothing has been granted: it must be sent again with the code.
    NeedsCode,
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

fn hash_password(password: &str) -> Result<String> {
    if password.chars().count() < 10 {
        return Err(Error::bad("The password must have at least 10 characters"));
    }
    let salt = SaltString::encode_b64(&random(16)?).map_err(|e| anyhow!("{e}"))?;
    Ok(Argon2::default().hash_password(password.as_bytes(), &salt).map_err(|e| anyhow!("{e}"))?.to_string())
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

fn user<'a>(users: &'a mut Users, name: &str) -> Result<&'a mut User> {
    users.get_mut(name).ok_or_else(|| Error::not_found("That user does not exist"))
}

/// Sets a password from the command line, with the server stopped.
pub fn set_password(data: &Path, name: &str, password: &str, drop_second_factor: bool) -> Result<()> {
    let hash = hash_password(password)?;
    let mut users = match users::load(data)? {
        Some(u) => u,
        None if name == users::FIRST => users::first(hash.clone()),
        None => return Err(Error::not_found("That user does not exist")),
    };
    let u = user(&mut users, name)?;
    if u.managed() {
        return Err(Error::conflict("That user signs in with the company account and has no password here"));
    }
    u.hash = hash;
    u.revoke();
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
        Ok(out)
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
                users::save(&file, &users).map_err(|e| anyhow!(e.message))?;
                (users, Some(p))
            }
        };
        let state = State { users, sessions: Default::default(), failures: Default::default(), code_failures: Default::default(), enrolling: Default::default() };
        Ok((Self { file, oidc: Oidc::load(data), state: Mutex::new(state) }, generated))
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap()
    }

    /// Returns the hash it matched, to notice later if it changed in the meantime.
    fn check_password(&self, ip: IpAddr, name: &str, password: &str) -> Result<Option<String>> {
        let (hash, known) = {
            let mut s = self.state();
            attempt(&mut s.failures, ip)?;
            match s.users.get(name).filter(|u| !u.disabled && !u.managed()) {
                Some(u) => (u.hash.clone(), true),
                // The same work as for a real one, so the time does not tell who exists.
                None => (s.users.values().find(|u| !u.managed()).map(|u| u.hash.clone()).unwrap_or_default(), false),
            }
        };
        let parsed = PasswordHash::new(&hash).map_err(|e| anyhow!("{e}"))?;
        let ok = Argon2::default().verify_password(password.as_bytes(), &parsed).is_ok();
        if !ok || !known {
            return Ok(None);
        }
        succeeded(&mut self.state().failures, &ip);
        Ok(Some(hash))
    }

    /// With a password. With the company account it is `enter`, and both end in `grant`.
    pub fn login(&self, ip: IpAddr, name: &str, password: &str, code: &str) -> Result<Login> {
        let hash = self.check_password(ip, name, password)?.ok_or_else(denied)?;
        let mut s = self.state();
        s.users.get(name).filter(|u| u.hash == hash).ok_or_else(denied)?;
        self.grant(&mut s, name, code, SESSION_SECS, false)
    }

    /// The only way to get a session, once it is proved who they are.
    fn grant(&self, s: &mut State, name: &str, code: &str, secs: u64, company: bool) -> Result<Login> {
        let u = s.users.get(name).filter(|u| !u.disabled).ok_or_else(denied)?;
        if u.totp.is_some() {
            if code.trim().is_empty() {
                return Ok(Login::NeedsCode);
            }
            if !s.second_factor(&self.file, name, code)? {
                return Err(Error { message: WRONG_CODE.into(), ..denied() });
            }
        }
        let token = random_hex(32)?;
        s.sessions.retain(|_, x| x.expires > now());
        s.sessions.insert(digest(&token), Session { user: name.into(), expires: now() + secs.min(SESSION_SECS), company });
        Ok(Login::Ok(token))
    }

    pub fn by_session(&self, token: &str) -> Option<Identity> {
        let (s, key) = (self.state(), digest(token));
        let name = &s.sessions.get(&key).filter(|x| x.expires > now())?.user;
        let u = s.users.get(name).filter(|u| !u.disabled)?;
        Some(Identity { user: name.clone(), access: u.access.clone(), session: Some(key), token: None })
    }

    pub fn by_token(&self, token: &str) -> Option<Identity> {
        let (s, hash) = (self.state(), digest(token));
        let (name, u, t) = s.users.iter().find_map(|(n, u)| Some((n, u, u.tokens.iter().find(|t| t.hash == hash)?)))?;
        if u.disabled || t.expires.is_some_and(|e| e <= now()) {
            return None;
        }
        Some(Identity { user: name.clone(), access: u.access.and(&t.access), session: None, token: Some(t.name.clone()) })
    }

    pub fn exists(&self, name: &str) -> bool {
        self.state().users.contains_key(name)
    }

    /// Whether they also come in with a company account, besides their password.
    pub fn linked(&self, name: &str) -> bool {
        self.state().users.get(name).is_some_and(|u| u.company.is_some() && !u.managed())
    }

    /// The users named in the access to a machine, by themselves or by a token, and how many rules.
    pub fn listing(&self, vm: u32) -> (Vec<String>, usize) {
        let listed = |a: &Access| a.vms.as_ref().is_some_and(|l| l.contains(&vm));
        let s = self.state();
        let users = s.users.iter().filter(|(_, u)| listed(&u.access) || u.tokens.iter().any(|t| listed(&t.access)));
        (users.map(|(n, _)| n.clone()).collect(), self.oidc.listing(vm))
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
        self.check_password(ip, name, password)?.ok_or_else(|| forbidden(WRONG_CURRENT))
    }

    pub fn me(&self, who: &Identity) -> Value {
        let s = self.state();
        let u = s.users.get(&who.user);
        json!({
            "user": who.user, "access": who.access, "token": who.session.is_none(),
            "company": u.and_then(|u| u.company.as_ref()).map(|c| &c.label), "managed": u.is_some_and(User::managed),
            "second_factor": u.is_some_and(|u| u.totp.is_some()), "recovery_left": u.map_or(0, |u| u.recovery.len()),
        })
    }

    pub fn change_password(&self, ip: IpAddr, who: &Identity, current: &str, new: &str) -> Result<()> {
        let old = self.confirm(ip, &who.user, current)?;
        let hash = hash_password(new)?;
        let mut s = self.state();
        s.edit(&self.file, |users| {
            let u = user(users, &who.user)?;
            if u.hash != old {
                return Err(forbidden(WRONG_CURRENT));
            }
            u.hash = hash;
            u.revoke();
            Ok(())
        })?;
        s.end_sessions(&who.user, who.session.as_deref());
        Ok(())
    }

    /// Returns the secret for the authenticator. Nothing changes until `enrol` gets a valid code.
    pub fn begin_enrol(&self, ip: IpAddr, who: &Identity, password: &str) -> Result<Value> {
        self.confirm(ip, &who.user, password)?;
        let mut s = self.state();
        if user(&mut s.users, &who.user)?.totp.is_some() {
            return Err(Error::conflict("The second factor is already on"));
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
        // 80 bits each, so a plain hash is enough.
        let codes = (0..RECOVERY_CODES).map(|_| Ok(totp::base32(&random(10)?))).collect::<Result<Vec<_>>>()?;
        s.edit(&self.file, |users| {
            let u = user(users, &who.user)?;
            u.totp = Some(Totp { secret, last });
            u.recovery = codes.iter().map(|c| digest(c)).collect();
            Ok(())
        })?;
        s.end_sessions(&who.user, who.session.as_deref());
        let grouped = |c: &String| [&c[..4], &c[4..8], &c[8..12], &c[12..]].join("-");
        Ok(codes.iter().map(grouped).collect())
    }

    pub fn end_second_factor(&self, ip: IpAddr, who: &Identity, password: &str, code: &str) -> Result<()> {
        self.confirm(ip, &who.user, password)?;
        let mut s = self.state();
        if !s.second_factor(&self.file, &who.user, code)? {
            return Err(forbidden(WRONG_CODE));
        }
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
        self.state().edit(&self.file, |users| {
            let u = user(users, &who.user)?;
            // Changed since we checked it: this must not outlive the old one.
            if u.hash != confirmed {
                return Err(forbidden(WRONG_CURRENT));
            }
            if u.access.and(&access) != access {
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
            json!({ "name": name, "access": u.access, "disabled": u.disabled, "second_factor": u.totp.is_some(), "tokens": u.tokens.len(),
                "company": u.company.as_ref().map(|c| &c.label), "managed": u.managed() })
        };
        s.users.iter().map(view).collect()
    }

    pub fn create_user(&self, name: &str, password: &str, access: Access) -> Result<()> {
        users::check_name(name)?;
        let hash = hash_password(password)?;
        self.state().edit(&self.file, |users| {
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
        let changed = s.edit(&self.file, |users| {
            let u = user(users, name)?;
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
        Ok(())
    }

    pub fn delete_user(&self, name: &str) -> Result<()> {
        let mut s = self.state();
        s.edit(&self.file, |users| user(users, name).map(drop).map(|_| users.remove(name)))?;
        s.end_sessions(name, None);
        s.code_failures.remove(name);
        Ok(())
    }

    /// For someone who lost the device and the recovery codes.
    pub fn reset_second_factor(&self, name: &str) -> Result<()> {
        let mut s = self.state();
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
        let mut s = self.state();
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
