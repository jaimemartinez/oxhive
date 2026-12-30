//! Passkeys of the users: a second factor and, if the device checks who is there, a way in alone.

use super::*;
use crate::passkeys::{Assertion, NewPasskey, Origin, Owner, Owners, Passkey};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as BASE64;
use hmac::{Hmac, KeyInit, Mac};

const CHALLENGE_SECS: u64 = 300;
const MAX_PASSKEYS: usize = 20;
const WRONG_PASSKEY: &str = "That passkey is not accepted here";
const NOT_HERE: &str = "Passkeys work only over HTTPS and at a name, not at an address like 192.0.2.1";

/// What comes after the password: a code, or a passkey.
#[derive(Default)]
pub struct Second {
    pub code: String,
    pub passkey: Option<Assertion>,
    pub at: Option<Origin>,
    /// What the browser keeps of having logged in before, for the password. See `guesses.rs`.
    pub browser: Option<String>,
}

impl Second {
    pub fn given(&self) -> bool {
        self.passkey.is_some() || !self.code.trim().is_empty()
    }
}

/// What a challenge is for: one is worth nothing for another thing nor for another person.
enum Aim<'a> {
    Enter,
    /// After the password of this user.
    Second(&'a str),
    /// With a session open.
    Prove(&'a Identity),
    /// The digest of the password goes too: if it changes in the meantime, nothing is added.
    Add(&'a Identity, &'a str),
}

impl Aim<'_> {
    fn text(&self) -> String {
        match self {
            Aim::Enter => json!(["enter"]),
            Aim::Second(user) => json!(["second", user]),
            Aim::Prove(me) => json!(["prove", me.user, me.session]),
            Aim::Add(me, password) => json!(["add", me.user, me.session, password]),
        }
        .to_string()
    }
}

/// Signed by this process, so asking for many takes no memory. Used ones are remembered.
fn seal(key: &[u8], aim: &Aim, head: &[u8]) -> Hmac<Sha256> {
    let mut mac = Hmac::<Sha256>::new_from_slice(key).expect("HMAC takes keys of any length");
    mac.update(head);
    mac.update(aim.text().as_bytes());
    mac
}

fn refused() -> Error {
    Error { message: WRONG_PASSKEY.into(), ..denied() }
}

/// Where they are, for what is only done from a page where passkeys work.
fn here(at: Option<&Origin>) -> Result<&Origin> {
    at.ok_or_else(|| Error::bad(NOT_HERE))
}

impl State {
    /// Those of this user, if they are still of the same one.
    pub(super) fn owner(&self, name: &str) -> Option<&Owner> {
        let u = self.users.get(name).filter(|u| !u.managed())?;
        self.owners.get(name).filter(|o| o.password == digest(&u.hash))
    }

    /// Whether the password is not enough.
    pub(super) fn needs_second(&self, name: &str) -> bool {
        let Some(u) = self.users.get(name) else { return false };
        // After changing the password with an earlier version the passkeys are worth nothing, but
        // the recovery codes still are.
        u.totp.is_some() || self.owners.get(name).is_some_and(|o| o.required && (self.owner(name).is_some() || !u.recovery.is_empty()))
    }

    pub(super) fn edit_owners<T>(&mut self, file: &Path, f: impl FnOnce(&mut Owners) -> Result<T>) -> Result<T> {
        let mut next = self.owners.clone();
        let out = f(&mut next)?;
        crate::manager::write_atomic(file, &serde_json::to_vec_pretty(&next)?)?;
        self.owners = next;
        Ok(out)
    }

    /// Before the name can be of somebody else.
    pub(super) fn forget_passkeys(&mut self, file: &Path, name: &str) -> Result<()> {
        if self.owners.contains_key(name) {
            self.edit_owners(file, |all| Ok(all.remove(name)))?;
        }
        Ok(())
    }

    /// With a password that somebody else has set. That a second factor is needed does not change:
    /// the recovery codes are left.
    pub(super) fn drop_passkeys(&mut self, file: &Path, name: &str) -> Result<()> {
        let Some(hash) = self.users.get(name).map(|u| u.hash.clone()).filter(|_| self.owners.contains_key(name)) else { return Ok(()) };
        self.edit_owners(file, |all| {
            all.entry(name.into()).and_modify(|o| replaced(o, &hash, &[]));
            Ok(())
        })
    }

    /// The passkeys of this user that work at this name.
    fn ids(&self, name: &str, at: &Origin) -> Vec<String> {
        self.owner(name).into_iter().flat_map(|o| &o.keys).filter(|k| k.at == at.name).map(|k| k.id.clone()).collect()
    }
}

/// With a new password only the ones in `keep` are left.
pub(super) fn replaced(o: &mut Owner, hash: &str, keep: &[String]) {
    o.keys.retain(|k| keep.contains(&k.id));
    o.password = digest(hash);
}

impl Auth {
    fn challenge(&self, aim: &Aim) -> Result<String> {
        let mut out = random(16)?;
        out.extend((now() + CHALLENGE_SECS).to_be_bytes());
        let mac = seal(&self.seal, aim, &out).finalize().into_bytes();
        out.extend_from_slice(&mac);
        Ok(BASE64.encode(out))
    }

    /// Whether it is one of ours, for this and not used yet.
    fn answers(&self, s: &State, challenge: &[u8], aim: &Aim) -> bool {
        let Some((head, mac)) = challenge.split_at_checked(24) else { return false };
        let until = u64::from_be_bytes(head[16..].try_into().expect("they are 8"));
        seal(&self.seal, aim, head).verify_slice(mac).is_ok() && until > now() && !s.spent.contains_key(challenge)
    }

    fn spend(s: &mut State, challenge: Vec<u8>) {
        s.spent.retain(|_, until| *until > now());
        s.spent.insert(challenge, now() + CHALLENGE_SECS);
    }

    /// What the page needs to ask for one of their passkeys, if there is any that works there.
    fn ask(&self, s: &State, name: &str, at: Option<&Origin>, aim: &Aim) -> Result<Option<Value>> {
        let Some(at) = at else { return Ok(None) };
        let ids = s.ids(name, at);
        if ids.is_empty() {
            return Ok(None);
        }
        Ok(Some(json!({ "challenge": self.challenge(aim)?, "at": at.name, "ids": ids })))
    }

    pub(super) fn ask_second(&self, s: &State, name: &str, at: Option<&Origin>) -> Result<Option<Value>> {
        self.ask(s, name, at, &Aim::Second(name))
    }

    /// Checks one and writes down that it was used. Returns of whom it is. `None` for anybody.
    fn passkey(&self, s: &mut State, a: &Assertion, at: Option<&Origin>, aim: &Aim, of: Option<&str>) -> Result<String> {
        let at = here(at)?;
        let found = s.owners.iter().filter(|(n, _)| of.is_none_or(|of| of == *n)).find_map(|(n, _)| {
            let o = s.owner(n)?;
            Some((n.clone(), o.handle.clone(), o.keys.iter().find(|k| k.id == a.id)?.clone()))
        });
        let (name, handle, key) = found.ok_or_else(refused)?;
        let (challenge, checked, count) = a.check(&key, at).map_err(|why| {
            eprintln!("Warning: a passkey of {name} was refused: {why}");
            refused()
        })?;
        if !self.answers(s, &challenge, aim) || a.user_handle.as_ref().is_some_and(|h| *h != handle) {
            return Err(refused());
        }
        if of.is_none() && !checked {
            return Err(Error { message: "This passkey does not check who uses it: write your password, and then use it".into(), ..denied() });
        }
        Self::spend(s, challenge);
        s.edit_owners(&self.owners_file, |all| {
            let k = all.get_mut(&name).and_then(|o| o.keys.iter_mut().find(|k| k.id == key.id)).ok_or_else(refused)?;
            (k.count, k.used) = (count, Some(now()));
            Ok(())
        })?;
        Ok(name)
    }

    /// Spends a code or uses a passkey, of whoever has given the password already.
    fn second(&self, s: &mut State, name: &str, given: &Second, aim: &Aim) -> Result<bool> {
        let Some(a) = &given.passkey else { return s.second_factor(&self.file, name, &given.code) };
        attempt(&mut s.code_failures, name.to_string())?;
        match self.passkey(s, a, given.at.as_ref(), aim, Some(name)) {
            Ok(_) => succeeded(&mut s.code_failures, &name.to_string()),
            Err(e) if e.status == StatusCode::UNAUTHORIZED => return Ok(false),
            Err(e) => return Err(e),
        }
        Ok(true)
    }

    pub(super) fn second_to_enter(&self, s: &mut State, name: &str, given: &Second) -> Result<bool> {
        self.second(s, name, given, &Aim::Second(name))
    }

    // ---- With a passkey alone ----

    /// Open to anybody, so it says nothing of who has one: the browser shows the ones there are.
    pub fn begin_passkey(&self, at: Option<&Origin>) -> Result<Value> {
        let at = here(at)?;
        Ok(json!({ "challenge": self.challenge(&Aim::Enter)?, "at": at.name, "ids": [] }))
    }

    /// The device proves two things: that it is there, and who has it in the hand. Returns the session and the name.
    pub fn enter_with_passkey(&self, ip: IpAddr, a: &Assertion, at: Option<&Origin>) -> Result<(String, String)> {
        let mut s = self.state();
        attempt(&mut s.failures, home(ip))?;
        let name = self.passkey(&mut s, a, at, &Aim::Enter, None)?;
        let token = Self::open_session(&mut s, &name, u64::MAX, None)?;
        succeeded(&mut s.failures, &home(ip));
        Ok((token, name))
    }

    // ---- My account ----

    /// The password and, if there is one, the second factor: what is needed to change how to get in.
    /// Returns the password it matched.
    pub(super) fn prove(&self, ip: IpAddr, who: &Identity, password: &str, given: &Second) -> Result<String> {
        let hash = self.confirm(ip, &who.user, password)?;
        let mut s = self.state();
        if s.needs_second(&who.user) && !(given.given() && self.second(&mut s, &who.user, given, &Aim::Prove(who))?) {
            return Err(forbidden(WRONG_CODE));
        }
        Ok(hash)
    }

    /// For what is not trusted to a password alone, whoever it is.
    pub fn prove_with_second(&self, ip: IpAddr, who: &Identity, password: &str, given: &Second) -> Result<()> {
        let managed = self.state().users.get(&who.user).is_some_and(User::managed);
        if managed {
            return Err(forbidden("This node cannot know whether your company account has a second factor: an administrator with a password and a second factor here has to do it"));
        }
        if !self.state().needs_second(&who.user) {
            return Err(forbidden("This needs a second factor: turn it on in your account first"));
        }
        self.prove(ip, who, password, given).map(drop)
    }

    /// For what can shut people out of the node: a session left open is not enough for whoever has a second factor.
    pub fn prove_second(&self, who: &Identity, given: &Second) -> Result<()> {
        let mut s = self.state();
        if s.needs_second(&who.user) && !(given.given() && self.second(&mut s, &who.user, given, &Aim::Prove(who))?) {
            return Err(forbidden(WRONG_CODE));
        }
        Ok(())
    }

    /// To prove it with a passkey. Null if there is none that works here.
    pub fn begin_proof(&self, who: &Identity, at: Option<&Origin>) -> Result<Value> {
        Ok(json!(self.ask(&self.state(), &who.user, at, &Aim::Prove(who))?))
    }

    pub fn passkeys(&self, who: &Identity, at: Option<&Origin>) -> Value {
        let s = self.state();
        let view = |k: &Passkey| json!({ "id": k.id, "name": k.name, "at": k.at, "here": at.is_some_and(|a| a.name == k.at), "created": k.created, "used": k.used });
        json!({ "possible": at.is_some(), "items": s.owner(&who.user).map(|o| o.keys.iter().map(view).collect::<Vec<_>>()).unwrap_or_default() })
    }

    /// Whoever only found the session open, or only knows the password, does not leave a way in of their own.
    pub fn begin_add_passkey(&self, ip: IpAddr, who: &Identity, password: &str, given: &Second) -> Result<Value> {
        let at = here(given.at.as_ref())?;
        let hash = self.prove(ip, who, password, given)?;
        let mut s = self.state();
        user(&mut s.users, &who.user)?;
        let known = s.owner(&who.user).map(|o| o.handle.clone());
        let handle = match known {
            Some(h) => h,
            None => {
                let handle = BASE64.encode(random(32)?);
                let required = s.needs_second(&who.user) && s.owners.get(&who.user).is_some_and(|o| o.required);
                let owner = Owner { password: digest(&hash), handle: handle.clone(), required, keys: vec![] };
                s.edit_owners(&self.owners_file, |all| Ok(all.insert(who.user.clone(), owner)))?;
                handle
            }
        };
        let ids = s.ids(&who.user, at);
        Ok(json!({ "challenge": self.challenge(&Aim::Add(who, &digest(&hash)))?, "at": at.name, "user": { "id": handle, "name": who.user }, "ids": ids }))
    }

    pub fn add_passkey(&self, who: &Identity, new: NewPasskey, at: Option<&Origin>) -> Result<()> {
        let at = here(at)?;
        if new.name.trim().is_empty() || new.name.chars().count() > 40 || new.name.chars().any(char::is_control) {
            return Err(Error::bad("Name the passkey, with up to 40 characters"));
        }
        let mut s = self.state();
        let password = digest(&user(&mut s.users, &who.user)?.hash);
        let (key, challenge) = new.read(at, now()).map_err(|why| Error::bad(format!("The passkey was not added: {why}")))?;
        if !self.answers(&s, &challenge, &Aim::Add(who, &password)) {
            return Err(Error::conflict("Start again: the time to add it ran out, or your password has changed"));
        }
        if s.owners.values().any(|o| o.keys.iter().any(|k| k.id == key.id)) {
            return Err(Error::conflict("That passkey is already here"));
        }
        s.edit_owners(&self.owners_file, |all| {
            let o = all.get_mut(&who.user).filter(|o| o.password == password).ok_or_else(|| Error::conflict("Start again: your user has changed"))?;
            if o.keys.iter().any(|k| k.name == key.name) {
                return Err(Error::conflict("You already have a passkey with that name"));
            }
            if o.keys.len() >= MAX_PASSKEYS {
                return Err(Error::conflict(format!("At most {MAX_PASSKEYS} passkeys: remove one first")));
            }
            o.keys.push(key);
            Ok(())
        })?;
        Self::spend(&mut s, challenge);
        Ok(())
    }

    /// Returns its name.
    pub fn remove_passkey(&self, ip: IpAddr, who: &Identity, password: &str, id: &str) -> Result<String> {
        self.confirm(ip, &who.user, password)?;
        let mut s = self.state();
        let app = user(&mut s.users, &who.user)?.totp.is_some();
        s.edit_owners(&self.owners_file, |all| {
            let missing = || Error::not_found("That passkey does not exist");
            let o = all.get_mut(&who.user).ok_or_else(missing)?;
            let at = o.keys.iter().position(|k| k.id == id).ok_or_else(missing)?;
            if o.required && !app && o.keys.len() == 1 {
                return Err(Error::conflict("It is your second factor: turn that off first, or add another passkey"));
            }
            Ok(o.keys.remove(at).name)
        })
    }

    /// From now on the password asks for one of them. It has to be used now, which proves that it
    /// works. Returns the recovery codes: this is the only time they are known.
    pub fn require_passkeys(&self, ip: IpAddr, who: &Identity, password: &str, given: &Second) -> Result<Vec<String>> {
        let hash = self.confirm(ip, &who.user, password)?;
        let mut s = self.state();
        if s.needs_second(&who.user) {
            return Err(Error::conflict("The second factor is already on"));
        }
        if given.passkey.is_none() || !self.second(&mut s, &who.user, given, &Aim::Prove(who))? {
            return Err(forbidden(WRONG_PASSKEY));
        }
        let codes = recovery_codes()?;
        s.edit(&self.file, |users| {
            let u = user(users, &who.user)?;
            if u.hash != hash {
                return Err(forbidden(WRONG_CURRENT));
            }
            u.recovery = hashed(&codes);
            Ok(())
        })?;
        s.edit_owners(&self.owners_file, |all| all.get_mut(&who.user).map(|o| o.required = true).ok_or_else(|| forbidden(WRONG_PASSKEY)))?;
        s.end_sessions(&who.user, who.session.as_deref());
        Ok(grouped(&codes))
    }
}
