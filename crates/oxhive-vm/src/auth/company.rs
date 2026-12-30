//! What the accounts of the company do to the users of this node, whether a provider or its
//! directory says who they are.
//!
//! There are two kinds. A *managed* user was created by a rule: it has no password here, and its
//! access is that of its groups the last time they were looked at. A *linked* one existed before: it
//! keeps its access and its password, and the company account is just another way in.

use super::*;
use crate::manager::careful::still;
use crate::audit::{Actor, Audit, Draft, Open, Outcome, actions};
use crate::vpn::Kin;
use crate::directory::{DirectorySettings, Look};
use crate::oidc::Config;
use crate::oidc::fetch::AbortOnDrop;
use axum::http::StatusCode;
use std::time::Duration;

/// The directory is asked again about whoever has a session, this often.
pub const LOOK_SECS: u64 = 300;
/// If it cannot be asked, their sessions are worth nothing after this.
pub(super) const STALE_SECS: u64 = 900;

/// Who said who they are.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum By {
    /// The provider of the company account.
    Company,
    Directory,
}

/// What the provider or the directory said, already checked.
pub struct Proven {
    pub by: By,
    pub who: Company,
    /// For the name of a new user.
    pub name: String,
    pub groups: Vec<String>,
    /// Which answer of the directory it is. The provider gives each one only once.
    pub order: u64,
}

pub enum Entered {
    /// The session, the name and whether the user has just been created.
    Ok(String, String, bool),
    /// Nothing has been granted: `enter_with_code` has to follow.
    NeedsCode(String, Option<Value>),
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

impl State {
    /// Whether nothing newer is known of them. From then on, nothing older counts.
    fn newest(&mut self, who: &Company, order: u64) -> bool {
        let last = self.looked.entry(format!("{} {}", who.issuer, who.subject)).or_default();
        let newer = order > *last;
        *last = order.max(*last);
        newer
    }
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
        attempt(&mut self.state().failures, home(ip))
    }

    pub fn attempt_succeeded(&self, ip: IpAddr) {
        succeeded(&mut self.state().failures, &home(ip));
    }

    /// What the groups give, and for how long, if the settings are still those.
    fn given(&self, by: By, revision: u64, groups: &[String]) -> Result<(Option<Access>, u64)> {
        Ok(match by {
            By::Company => self.oidc.current(revision).map(|c| (c.access(groups), c.session_secs()))?,
            By::Directory => self.directory.current(revision).map(|c| (c.access(groups), c.session_secs()))?,
        })
    }

    /// Writes down what somebody known has now. A managed user without anything loses the sessions.
    fn follow(&self, s: &mut State, name: &str, who: &Company, access: Option<&Access>, log: &Witness) -> Result<()> {
        let u = user(&mut s.users, name)?.clone();
        if u.managed() && access.is_none() {
            s.end_sessions(name, None);
        }
        let next = if u.managed() { access.cloned().unwrap_or_else(Access::nothing) } else { u.access.clone() };
        if u.access == next && u.company.as_ref() == Some(who) {
            return Ok(());
        }
        let entry = (u.access != next).then(|| log.begin(actions::ACCESS_BY_RULE, name, who, Some(&u.access), &next));
        // Without a record nothing is given, but what they lost is taken away.
        if entry.as_ref().is_some_and(|e| e.seq.is_none()) && next.and(&u.access) != next {
            return Err(unrecorded());
        }
        let done = s.edit(&self.file, |users| {
            let u = user(users, name)?;
            (u.access, u.company) = (next, Some(who.clone()));
            Ok(())
        });
        if let Some(e) = entry {
            e.finish_now(ended(&done), None, None, Default::default());
        }
        done
    }

    /// `revision` is that of the settings the proof was checked against. `second` is what came with
    /// the password; whoever comes from the provider sends it later.
    pub fn enter(&self, p: &Proven, second: &Second, revision: u64, log: &Witness) -> Result<Entered> {
        let mut s = self.state();
        let (access, secs) = self.given(p.by, revision, &p.groups)?;
        if p.by == By::Directory && !s.newest(&p.who, p.order) {
            return Err(Error::conflict("Your account has just been looked at again: try once more"));
        }
        let known = s.users.iter().find(|(_, u)| same(u, &p.who)).map(|(n, u)| (n.clone(), u.clone()));
        let (name, created) = match known {
            Some((name, u)) if u.disabled => return Ok(Entered::NoAccess(Some(name))),
            Some((name, u)) => {
                self.follow(&mut s, &name, &p.who, access.as_ref(), log)?;
                if u.managed() && access.is_none() {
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
                // Whoever had this name before was somebody else.
                let done = s.forget_person(&self.table_file, &name).and_then(|_| s.forget_passkeys(&self.owners_file, &name)).and_then(|_| s.devices.forget(&name)).and_then(|_| s.edit(&self.file, |users| {
                    users.insert(name.clone(), User { company: Some(p.who.clone()), ..User::new(String::new(), access) });
                    Ok(())
                }));
                entry.finish_now(ended(&done), None, None, Default::default());
                done?;
                (name, true)
            }
        };
        if p.by == By::Directory {
            s.devices.touch(&name, |o| o.confirmed = now());
        }
        Ok(match self.grant(&mut s, &name, second, secs, Some(p.by))? {
            Login::Ok(token) => Entered::Ok(token, name, created),
            Login::NeedsCode(passkey) => Entered::NeedsCode(name, passkey),
        })
    }

    /// The provider replaces the password, not the second factor that somebody turned on here.
    pub fn enter_with_code(&self, name: &str, who: &Company, second: &Second, revision: u64) -> Result<Login> {
        let mut s = self.state();
        let config = self.oidc.current(revision)?;
        // It may have been unlinked while they looked for the code.
        s.users.get(name).filter(|u| same(u, who)).ok_or_else(denied)?;
        self.grant(&mut s, name, second, config.session_secs(), Some(By::Company))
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
        let open = me.session.as_ref().and_then(|k| s.sessions.get(k)).is_some_and(|x| x.user == me.user && x.open(&s.signing));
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
        still(&self.oidc.shown()?)?;
        self.oidc.save(config)?;
        s.sessions.retain(|k, x| x.by != Some(By::Company) || Some(k) == by.session.as_ref());
        s.doubt(Kin::Provider);
        Ok(())
    }

    // ---- The directory ----

    /// The same as with the provider.
    pub fn set_directory(&self, config: Option<DirectorySettings>, by: &Identity) -> Result<()> {
        let mut s = self.state();
        still(&self.directory.shown()?)?;
        self.directory.save(config)?;
        s.sessions.retain(|k, x| x.by != Some(By::Directory) || Some(k) == by.session.as_ref());
        s.doubt(Kin::Directory);
        Ok(())
    }

    /// Whoever has a session from the directory, or a device that depends on it.
    fn with_directory(&self) -> Vec<(String, Company)> {
        let s = &mut *self.state();
        s.sessions.retain(|_, x| x.kept(&s.signing));
        let names: BTreeSet<&String> = s.sessions.values().filter(|x| x.by == Some(By::Directory)).map(|x| &x.user).chain(s.in_directory()).collect();
        names.into_iter().filter_map(|n| Some((n.clone(), s.users.get(n)?.company.clone()?))).collect()
    }

    /// Asks the directory again about everybody who came in with it. Whoever is not there any more,
    /// is disabled or has no rule left loses the sessions; the others have what their groups give now.
    pub async fn look_again(self: &Arc<Self>, audit: &Arc<Audit>) -> anyhow::Result<()> {
        let people = self.with_directory();
        if people.is_empty() {
            return Ok(());
        }
        let Some(mut visit) = self.directory.visit().await? else { return Ok(()) };
        let mut failed = Ok(());
        for (name, who) in people {
            let began = now();
            let look = match visit.look(&who).await {
                Ok(l) => l,
                Err(e) => {
                    // The next one may be known. If nobody is, their sessions end by themselves.
                    failed = Err(e.context(name));
                    continue;
                }
            };
            let (auth, revision) = (self.clone(), visit.revision);
            let log = Witness { audit: audit.clone(), from: None };
            let done = tokio::task::spawn_blocking(move || auth.confirm_look(&name, &who, &look, began, revision, &log)).await?;
            failed = done.map_err(|e| anyhow!(e.message)).and(failed);
        }
        failed
    }

    fn confirm_look(&self, name: &str, who: &Company, look: &Look, began: u64, revision: u64, log: &Witness) -> Result<()> {
        let s = &mut *self.state();
        let access = match &look.groups {
            Some(groups) => self.given(By::Directory, revision, groups)?.0,
            None => self.given(By::Directory, revision, &[]).map(|_| None)?,
        };
        // Deleted, and perhaps created again for somebody else, or known better meanwhile.
        if !s.users.get(name).is_some_and(|u| same(u, who)) || !s.newest(who, look.order) {
            return Ok(());
        }
        self.follow(s, name, who, access.as_ref(), log)?;
        for x in s.sessions.values_mut().filter(|x| x.user == name && x.by == Some(By::Directory) && x.kept(&s.signing)) {
            x.confirmed = x.confirmed.max(began);
        }
        if access.is_some() {
            s.devices.touch(name, |o| o.confirmed = o.confirmed.max(began));
        }
        Ok(())
    }

    /// For as long as the server runs.
    pub async fn follow_directory(self: Arc<Self>, audit: Arc<Audit>) {
        loop {
            tokio::time::sleep(Duration::from_secs(LOOK_SECS)).await;
            let all = Duration::from_secs(STALE_SECS - LOOK_SECS);
            // On its own: an answer that breaks it must not be the last time that it is asked.
            let (auth, audit) = (self.clone(), audit.clone());
            let mut round = AbortOnDrop(tokio::spawn(async move { auth.look_again(&audit).await }));
            let done = match tokio::time::timeout(all, &mut round.0).await {
                Ok(r) => r.unwrap_or_else(|_| Err(anyhow!("the answer was not understood"))),
                Err(_) => Err(anyhow!("it takes too long to answer")),
            };
            if let Err(e) = done {
                self.directory.note(&format!("Looking again at who has a session: {e:#}"));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::users::Role;

    #[test]
    fn its_sessions_end_sooner_if_asked_and_never_later() {
        let data = std::env::temp_dir().join(format!("oxhive-company-{}", random_hex(6).unwrap()));
        std::fs::create_dir_all(&data).unwrap();
        let (auth, _) = Auth::load(&data).unwrap();
        let by = Identity { user: "admin".into(), access: Access::nothing().into(), session: None, token: None };
        let log = Witness { audit: Audit::new(data.join("audit")), from: None };
        let who = Company { issuer: "https://idp".into(), subject: "1".into(), label: "ana".into() };
        for (hours, secs) in [(2, 2 * 3600), (12, SESSION_SECS), (99, SESSION_SECS)] {
            let config = serde_json::json!({ "enabled": true, "name": "x", "issuer": "https://idp", "client_id": "x", "address": "https://x", "claim": "groups",
                "rules": [{ "group": "staff", "access": { "role": "viewer", "vms": null } }], "session_hours": hours });
            auth.set_company(Some(serde_json::from_value(config).unwrap()), &by).unwrap();
            let p = Proven { by: By::Company, who: who.clone(), name: "ana".into(), groups: vec!["staff".into()], order: 0 };
            let revision = auth.oidc.revision();
            let Ok(Entered::Ok(token, ..)) = auth.enter(&p, &Second::default(), revision, &log) else { panic!() };
            assert!(auth.by_session(&token).is_some());
            let key = digest(&token);
            let left = auth.state().sessions[&key].expires - now();
            assert!(left.abs_diff(secs) < 30, "{hours}: {left}");
            auth.state().sessions.get_mut(&key).unwrap().expires = now();
            assert!(auth.by_session(&token).is_none());
            assert!(auth.enter(&p, &Second::default(), revision + 1, &log).is_err(), "checked against other settings");
        }
        std::fs::remove_dir_all(&data).unwrap();
    }

    /// The answers are given here, as if the directory had sent them in any order.
    #[test]
    fn what_the_directory_said_last_is_what_counts() {
        let data = std::env::temp_dir().join(format!("oxhive-directory-{}", random_hex(6).unwrap()));
        std::fs::create_dir_all(&data).unwrap();
        let (auth, _) = Auth::load(&data).unwrap();
        let by = Identity { user: "admin".into(), access: Access::nothing().into(), session: None, token: None };
        let log = Witness { audit: Audit::new(data.join("audit")), from: None };
        let rule = |g: &str, role: &str| json!({ "group": format!("cn={g},dc=x"), "access": { "role": role, "vms": null } });
        let config = json!({ "enabled": true, "name": "x", "kind": "other", "servers": ["ldaps://dc1.example.com"], "account": "cn=reader", "secret": "x", "base": "dc=x", "login": "uid", "id": "entryUUID",
            "rules": [rule("ops", "operator"), rule("staff", "viewer")], "session_hours": 12 });
        auth.set_directory(Some(serde_json::from_value(config).unwrap()), &by).unwrap();
        let who = Company { issuer: "ldap:dc=x".into(), subject: "1".into(), label: "ana".into() };
        let groups = |g: &[&str]| g.iter().map(|g| format!("CN={g}, DC=x")).collect::<Vec<_>>();
        let enter = |g: &[&str], order| auth.enter(&Proven { by: By::Directory, who: who.clone(), name: "ana".into(), groups: groups(g), order }, &Second::default(), 1, &log);
        let look = |g: Option<&[&str]>, order, began| auth.confirm_look("ana", &who, &Look { order, groups: g.map(groups) }, began, 1, &log);
        let role = |token: &str| auth.by_session(token).map(|_| auth.state().users["ana"].access.role);

        let Ok(Entered::Ok(token, ..)) = enter(&["ops"], 1) else { panic!() };
        assert_eq!(role(&token), Some(Role::Operator));
        look(Some(&["staff"]), 3, now()).unwrap();
        assert_eq!(role(&token), Some(Role::Viewer), "without signing in again");
        look(Some(&["ops"]), 2, now()).unwrap();
        assert_eq!(role(&token), Some(Role::Viewer), "that answer was older");
        assert!(enter(&["ops"], 2).is_err(), "and so was this one");
        // Nothing older than the question counts as confirmed.
        let key = digest(&token);
        auth.state().sessions.get_mut(&key).unwrap().confirmed = now() - STALE_SECS + 60;
        look(Some(&["staff"]), 4, now() - 600).unwrap();
        assert!(auth.state().sessions[&key].confirmed <= now() - 600);
        assert!(role(&token).is_some());
        // Without an answer in time the session is worth nothing, and an answer later does not bring it back.
        auth.state().sessions.get_mut(&key).unwrap().confirmed = now() - STALE_SECS;
        assert_eq!(role(&token), None);
        look(Some(&["staff"]), 5, now()).unwrap();
        assert_eq!(role(&token), None);
        assert!(auth.with_directory().is_empty());

        let Ok(Entered::Ok(token, ..)) = enter(&["staff"], 6) else { panic!() };
        assert!(auth.confirm_look("ana", &who, &Look { order: 7, groups: None }, now(), 0, &log).is_err(), "asked with other settings");
        assert!(role(&token).is_some());
        let other = Company { subject: "2".into(), ..who.clone() };
        auth.confirm_look("ana", &other, &Look { order: 8, groups: None }, now(), 1, &log).unwrap();
        assert!(role(&token).is_some(), "that was about somebody else");
        look(None, 9, now()).unwrap();
        assert_eq!(role(&token), None);
        assert_eq!(auth.state().users["ana"].access, Access::nothing());
        // Everybody it brought leaves when it is removed.
        let Ok(Entered::Ok(token, ..)) = enter(&["staff"], 10) else { panic!() };
        auth.set_directory(None, &by).unwrap();
        assert_eq!(role(&token), None);
        assert!(users::load(&data).unwrap().unwrap().contains_key("admin"));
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
