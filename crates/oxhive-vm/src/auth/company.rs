//! What the accounts of the company provider do to the users of this node.
//!
//! There are two kinds. A *managed* user was created by a rule: it has no password here, and its
//! access is that of its groups the last time it signed in. A *linked* one existed before: it
//! keeps its access and its password, and the company account is just another way in.

use super::*;
use crate::audit::{Actor, Audit, Draft, Open, Outcome, actions};
use crate::oidc::Config;
use crate::users::Company;
use axum::http::StatusCode;
use std::sync::Arc;

/// What the provider said, already checked.
pub struct Proven {
    pub who: Company,
    /// For the name of a new user.
    pub name: String,
    pub groups: Vec<String>,
}

pub enum Entered {
    /// The session, the name and whether the user has just been created.
    Ok(String, String, bool),
    /// Nothing has been granted: `enter_with_code` has to follow.
    NeedsCode(String),
    /// Disabled, or without a rule that gives them something. The name, if they are known.
    NoAccess(Option<String>),
}

/// Where the changes that nobody here asked for are written down.
pub struct Witness {
    pub audit: Arc<Audit>,
    pub from: Option<String>,
}

impl Witness {
    fn begin(&self, action: &str, name: &str, who: &Company, was: Option<&Access>, next: &Access) -> Open {
        let mut d = Draft { from: self.from.clone(), ..Draft::new(action, Actor::System) }.field("name", name);
        d = crate::audit_api::company(d, who);
        for (role, vms, a) in was.map(|a| ("was.role", "was.vms", a)).into_iter().chain([("access.role", "access.vms", next)]) {
            d = d.field(role, json!(a.role)).field(vms, json!(a.vms));
        }
        self.audit.begin_now(d, true)
    }
}

fn unrecorded() -> Error {
    Error { status: StatusCode::SERVICE_UNAVAILABLE, message: "It could not be recorded in the audit log".into() }
}

fn ended<T>(r: &Result<T>) -> Outcome {
    if r.is_ok() { Outcome::Ok } else { Outcome::Failed }
}

fn same(u: &User, who: &Company) -> bool {
    u.company.as_ref().is_some_and(|c| c.issuer == who.issuer && c.subject == who.subject)
}

/// Never the name of somebody else, which would look like them.
fn free_name(users: &Users, wanted: &str) -> String {
    let wanted = wanted.split('@').next().unwrap_or_default().to_lowercase();
    let base: String = wanted.chars().map(|c| if c.is_ascii_alphanumeric() || "._-".contains(c) { c } else { '-' }).take(24).collect();
    let base = base.trim_matches(|c: char| !c.is_ascii_alphanumeric());
    let base = if base.is_empty() { "user" } else { base };
    let mut names = std::iter::once(base.to_string()).chain((2..).map(|n| format!("{base}-{n}")));
    names.find(|n| users::check_name(n).is_ok() && !users.contains_key(n)).expect("there is always another number")
}

impl Auth {
    /// The same limit as for passwords: each try makes this server ask the provider.
    pub fn count_attempt(&self, ip: IpAddr) -> Result<()> {
        attempt(&mut self.state().failures, ip)
    }

    pub fn attempt_succeeded(&self, ip: IpAddr) {
        succeeded(&mut self.state().failures, &ip);
    }

    /// `revision` is that of the configuration the proof was checked against.
    pub fn enter(&self, p: &Proven, revision: u64, log: &Witness) -> Result<Entered> {
        let mut s = self.state();
        let config = self.oidc.current(revision)?;
        let access = config.access(&p.groups);
        let known = s.users.iter().find(|(_, u)| same(u, &p.who)).map(|(n, u)| (n.clone(), u.clone()));
        let (name, created) = match known {
            Some((name, u)) if u.disabled => return Ok(Entered::NoAccess(Some(name))),
            Some((name, u)) => {
                let next = if u.managed() { access.clone().unwrap_or_else(Access::nothing) } else { u.access.clone() };
                if u.access != next || u.company.as_ref() != Some(&p.who) {
                    let entry = (u.access != next).then(|| log.begin(actions::ACCESS_BY_RULE, &name, &p.who, Some(&u.access), &next));
                    // Without a record nothing is given, but what they lost is taken away.
                    if entry.as_ref().is_some_and(|e| e.seq.is_none()) && next.and(&u.access) != next {
                        return Err(unrecorded());
                    }
                    let done = s.edit(&self.file, |users| {
                        let u = user(users, &name)?;
                        (u.access, u.company) = (next, Some(p.who.clone()));
                        Ok(())
                    });
                    if let Some(e) = entry {
                        e.finish_now(ended(&done), None, None, Default::default());
                    }
                    done?;
                }
                if u.managed() && access.is_none() {
                    s.end_sessions(&name, None);
                    return Ok(Entered::NoAccess(Some(name)));
                }
                (name, false)
            }
            None => {
                let Some(access) = access else { return Ok(Entered::NoAccess(None)) };
                let name = free_name(&s.users, &p.name);
                let entry = log.begin(actions::BY_RULE, &name, &p.who, None, &access);
                if entry.seq.is_none() {
                    return Err(unrecorded());
                }
                let done = s.edit(&self.file, |users| {
                    users.insert(name.clone(), User { company: Some(p.who.clone()), ..User::new(String::new(), access) });
                    Ok(())
                });
                entry.finish_now(ended(&done), None, None, Default::default());
                done?;
                (name, true)
            }
        };
        Ok(match self.grant(&mut s, &name, "", config.session_secs(), true)? {
            Login::Ok(token) => Entered::Ok(token, name, created),
            Login::NeedsCode => Entered::NeedsCode(name),
        })
    }

    /// The provider replaces the password, not the second factor that somebody turned on here.
    pub fn enter_with_code(&self, name: &str, who: &Company, code: &str, revision: u64) -> Result<Login> {
        let mut s = self.state();
        let config = self.oidc.current(revision)?;
        // It may have been unlinked while they looked for the code.
        s.users.get(name).filter(|u| same(u, who)).ok_or_else(denied)?;
        self.grant(&mut s, name, code, config.session_secs(), true)
    }

    // ---- Linking an account that already existed ----

    /// The first half of the proof. Returns the password it matched.
    pub fn begin_link(&self, ip: IpAddr, me: &Identity, password: &str) -> Result<String> {
        let hash = self.confirm(ip, &me.user, password)?;
        if user(&mut self.state().users, &me.user)?.company.is_some() {
            return Err(Error::conflict("Your user is already linked to a company account"));
        }
        Ok(hash)
    }

    /// False if that company account is already of another user.
    pub fn link(&self, me: &Identity, hash: &str, who: &Company, revision: u64) -> Result<bool> {
        let mut s = self.state();
        self.oidc.current(revision)?;
        let open = me.session.as_ref().and_then(|k| s.sessions.get(k)).is_some_and(|x| x.user == me.user && x.expires > now());
        if !open {
            return Err(forbidden("The session that asked for it has ended"));
        }
        if s.users.values().any(|u| same(u, who)) {
            return Ok(false);
        }
        s.edit(&self.file, |users| {
            let u = user(users, &me.user)?;
            if u.disabled || u.hash != hash || u.company.is_some() {
                return Err(Error::conflict("Your user has changed in the meantime"));
            }
            u.company = Some(who.clone());
            Ok(())
        })?;
        Ok(true)
    }

    pub fn unlink_own(&self, ip: IpAddr, me: &Identity, password: &str) -> Result<()> {
        self.confirm(ip, &me.user, password)?;
        self.unlink(&me.user, me.session.as_deref())
    }

    pub fn unlink(&self, name: &str, except: Option<&str>) -> Result<()> {
        let mut s = self.state();
        s.edit(&self.file, |users| {
            let u = user(users, name)?;
            if u.managed() {
                return Err(Error::conflict("That user only exists through the company account: disable or delete it instead"));
            }
            u.company.take().map(drop).ok_or_else(|| Error::not_found("That user is not linked to a company account"))
        })?;
        s.end_sessions(name, except);
        Ok(())
    }

    // ---- The provider ----

    /// Whoever came through the previous rules has to come through the new ones, except whoever
    /// is changing them.
    pub fn set_company(&self, config: Option<Config>, by: &Identity) -> Result<()> {
        let mut s = self.state();
        self.oidc.save(config)?;
        s.sessions.retain(|k, x| !x.company || Some(k) == by.session.as_ref());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn its_sessions_end_sooner_if_asked_and_never_later() {
        let data = std::env::temp_dir().join(format!("oxhive-company-{}", random_hex(6).unwrap()));
        std::fs::create_dir_all(&data).unwrap();
        let (auth, _) = Auth::load(&data).unwrap();
        let by = Identity { user: "admin".into(), access: Access::nothing(), session: None, token: None };
        let log = Witness { audit: Audit::new(data.join("audit")), from: None };
        let who = Company { issuer: "https://idp".into(), subject: "1".into(), label: "ana".into() };
        for (hours, secs) in [(2, 2 * 3600), (12, SESSION_SECS), (99, SESSION_SECS)] {
            let config = serde_json::json!({ "enabled": true, "name": "x", "issuer": "https://idp", "client_id": "x", "address": "https://x", "claim": "groups",
                "rules": [{ "group": "staff", "access": { "role": "viewer", "vms": null } }], "session_hours": hours });
            auth.set_company(Some(serde_json::from_value(config).unwrap()), &by).unwrap();
            let p = Proven { who: who.clone(), name: "ana".into(), groups: vec!["staff".into()] };
            let revision = auth.oidc.revision();
            let Ok(Entered::Ok(token, ..)) = auth.enter(&p, revision, &log) else { panic!() };
            assert!(auth.by_session(&token).is_some());
            let key = digest(&token);
            let left = auth.state().sessions[&key].expires - now();
            assert!(left.abs_diff(secs) < 30, "{hours}: {left}");
            auth.state().sessions.get_mut(&key).unwrap().expires = now();
            assert!(auth.by_session(&token).is_none());
            assert!(auth.enter(&p, revision + 1, &log).is_err(), "checked against other settings");
        }
        std::fs::remove_dir_all(&data).unwrap();
    }

    #[test]
    fn a_new_name_is_valid_and_belongs_to_nobody() {
        let mut users = users::first("x".into());
        for (wanted, name) in [("ana@example.com", "ana"), ("Admin", "admin-2"), ("oxhive", "oxhive-2"), ("Ána Gómez", "na-g-mez"), ("@", "user"), ("", "user-2"), ("../../etc", "etc"), (&"a".repeat(80), &"a".repeat(24))] {
            let got = free_name(&users, wanted);
            assert_eq!(got, name);
            users::check_name(&got).unwrap();
            users.insert(got, User::new(String::new(), Access::nothing()));
        }
    }
}
