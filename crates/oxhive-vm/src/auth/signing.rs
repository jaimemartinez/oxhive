//! What the administrator asks of everybody to sign in: a second factor, and how long a session lasts.
//!
//! In a file of its own, `signing.json`. Without it nothing more is asked than before there was one. What cannot be read
//! asks for more and not for less: whoever has no second factor sets one up when they sign in, so nobody is left out.

use super::*;
use serde::{Deserialize, Serialize};

const FILE: &str = "signing.json";
const HOUR: u64 = 3600;
/// For how long somebody may look at a console without touching anything.
const WATCHED: u64 = 4 * HOUR;

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Require {
    #[default]
    Nobody,
    /// Whoever may do something that only administrators do, even if it is on one machine.
    Administrators,
    Everybody,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Rules {
    pub second_factor: Require,
    /// Without anybody using it. Null for never.
    #[serde(deserialize_with = "Option::deserialize")]
    pub idle_minutes: Option<u64>,
    pub longest_hours: u64,
}

impl Default for Rules {
    fn default() -> Self {
        Self { second_factor: Require::Nobody, idle_minutes: None, longest_hours: SESSION_SECS / HOUR }
    }
}

impl Rules {
    /// The ones of a new node: an hour and less than a day are what NIST SP 800-63B asks for with two factors.
    fn fresh() -> Self {
        Self { idle_minutes: Some(60), ..Self::default() }
    }

    fn check(&self) -> Result<()> {
        if self.idle_minutes.is_some_and(|m| !(5..=1440).contains(&m)) {
            return Err(Error::bad("A session that nobody uses can end after 5 to 1440 minutes, or never"));
        }
        if !(1..=24).contains(&self.longest_hours) {
            return Err(Error::bad("A session can last from 1 to 24 hours"));
        }
        Ok(())
    }

    pub(super) fn longest(&self) -> u64 {
        self.longest_hours * HOUR
    }

    fn save(&self, data: &Path) -> Result<()> {
        Ok(crate::manager::write_atomic(&data.join(FILE), &serde_json::to_vec_pretty(self)?)?)
    }

    pub(super) fn load(data: &Path) -> Self {
        let read = || -> Result<Option<Self>> {
            let text = match std::fs::read(data.join(FILE)) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
                r => r?,
            };
            let rules: Self = serde_json::from_slice(&text)?;
            rules.check().map(|()| Some(rules))
        };
        read().map(Option::unwrap_or_default).unwrap_or_else(|e| {
            eprintln!("Warning: {FILE} cannot be read, so everybody needs a second factor until an administrator writes it again: {}", e.message);
            Self { second_factor: Require::Everybody, ..Self::fresh() }
        })
    }
}

/// For a node that has no users yet.
pub(super) fn begin(data: &Path) -> Result<()> {
    if data.join(FILE).exists() { Ok(()) } else { Rules::fresh().save(data) }
}

/// From the command line, with the server stopped.
pub fn forget(data: &Path) -> Result<()> {
    match std::fs::remove_file(data.join(FILE)) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
        _ => Ok(()),
    }
}

/// What goes on without new requests.
#[derive(Clone, Copy, PartialEq)]
pub enum Lasting {
    Console,
    /// A download or an upload. It ends what it began even if the session gets too old: it can do nothing else.
    Transfer,
}

impl Session {
    /// Who they are is still known.
    fn sure(&self) -> bool {
        !(self.by == Some(By::Directory) && now() >= self.confirmed + company::STALE_SECS)
    }

    pub(super) fn open(&self, r: &Rules) -> bool {
        self.sure() && now() < self.expires.min(self.began + r.longest()) && r.idle_minutes.is_none_or(|m| now() < self.used + m * 60)
    }

    /// Whether it has to be remembered.
    pub(super) fn kept(&self, r: &Rules) -> bool {
        self.open(r) || Arc::strong_count(&self.going) > 1
    }
}

impl State {
    /// Whether these rules ask this person for one. Of an account of the company the provider asks for it.
    fn asks_second(&self, name: &str) -> bool {
        let Some(u) = self.users.get(name) else { return false };
        if u.managed() && !u.company.as_ref().is_some_and(from_directory) {
            return false;
        }
        match self.signing.second_factor {
            Require::Nobody => false,
            Require::Administrators => self.rights(name, u).administers(),
            Require::Everybody => true,
        }
    }

    pub(super) fn lacks_second(&self, name: &str) -> bool {
        self.asks_second(name) && !self.needs_second(name)
    }

    /// Somebody of the directory, who has no password here: they have just given it, and this session does nothing else.
    pub(super) fn may_begin(&self, who: &Identity) -> bool {
        let by = who.session.as_ref().and_then(|k| self.sessions.get(k)).and_then(|x| x.by);
        by == Some(By::Directory) && self.users.get(&who.user).is_some_and(User::managed) && self.lacks_second(&who.user)
    }

    pub(super) fn may_do_without(&self, name: &str) -> Result<()> {
        if self.asks_second(name) { Err(Error::conflict("A second factor is required here. To use another one, add it first")) } else { Ok(()) }
    }

    pub(super) fn idle_secs(&self) -> Option<u64> {
        self.signing.idle_minutes.map(|m| m * 60)
    }
}

impl Auth {
    /// Whether they have to set up a second factor before anything else.
    pub fn must_set_up(&self, who: &Identity) -> bool {
        who.session.is_some() && self.state().lacks_second(&who.user)
    }

    pub fn longest(&self) -> u64 {
        self.state().signing.longest()
    }

    pub fn signing(&self) -> Rules {
        self.state().signing
    }

    /// Whoever turns it on has one that works, so somebody can always turn it off again.
    pub fn set_signing(&self, who: &Identity, next: Rules) -> Result<()> {
        next.check()?;
        let mut s = self.state();
        if next.second_factor != Require::Nobody && next.second_factor != s.signing.second_factor && !s.needs_second(&who.user) {
            return Err(Error::conflict("Turn on your own second factor first, in your account: whoever asks others for one has to have it here"));
        }
        next.save(&self.data)?;
        s.signing = next;
        Ok(())
    }

    /// Somebody did something `ago` seconds ago in this session.
    pub fn used(&self, session: &str, ago: u64) {
        let mut s = self.state();
        if let Some(x) = s.sessions.get_mut(session) {
            x.touched = x.touched.max(now().saturating_sub(ago));
            x.used = x.used.max(x.touched);
        }
    }

    /// While it is held, the session is not forgotten.
    pub fn going(&self, session: &str) -> Option<Arc<()>> {
        self.state().sessions.get(session).map(|x| x.going.clone())
    }

    /// Who has this session, for what was begun in it. That it goes on is using it; a console, only for some time.
    pub fn goes_on(&self, session: &str, what: Lasting) -> Option<Identity> {
        let s = &mut *self.state();
        let x = s.sessions.get_mut(session)?;
        let open = x.open(&s.signing);
        if open && (what == Lasting::Transfer || now() < x.touched + WATCHED) {
            x.used = now();
        }
        if !(open || what == Lasting::Transfer && x.sure()) {
            return None;
        }
        s.identity(session)
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::lab;
    use super::*;
    use crate::users::Role;

    fn enter(auth: &Auth, name: &str, password: &str) -> Identity {
        let Ok(Login::Ok(token)) = auth.login([192, 0, 2, 1].into(), name, password, &Second::default()) else { panic!("{name}") };
        auth.by_session(&token).unwrap()
    }

    /// As if that time had gone by since the last thing anybody did.
    fn pass(auth: &Auth, secs: u64) {
        for x in auth.state().sessions.values_mut() {
            (x.began, x.expires, x.used, x.touched) = (x.began - secs, x.expires - secs, x.used - secs, x.touched - secs);
        }
    }

    fn open(auth: &Auth, who: &Identity) -> bool {
        let s = auth.state();
        s.sessions[who.session.as_ref().unwrap()].open(&s.signing)
    }

    #[test]
    fn one_that_nobody_uses_ends_and_work_under_way_does_not() {
        let (auth, password, data) = lab();
        assert_eq!(auth.signing(), Rules { second_factor: Require::Nobody, idle_minutes: Some(60), longest_hours: 12 }, "a new node");
        let me = enter(&auth, "admin", &password);
        let key = me.session.clone().unwrap();
        pass(&auth, 3500);
        auth.used(&key, 3500);
        pass(&auth, 200);
        assert!(!open(&auth, &me), "a page that refreshes itself");
        assert!(auth.goes_on(&key, Lasting::Console).is_none());

        let me = enter(&auth, "admin", &password);
        let key = me.session.clone().unwrap();
        pass(&auth, 3500);
        auth.used(&key, 0);
        pass(&auth, 3500);
        assert!(open(&auth, &me));
        // A console that somebody only looks at, for some hours.
        for _ in 0..3 {
            assert!(auth.goes_on(&key, Lasting::Console).is_some());
            pass(&auth, 3500);
        }
        assert!(auth.goes_on(&key, Lasting::Console).is_some(), "still within the last hour");
        pass(&auth, 3700);
        assert!(auth.goes_on(&key, Lasting::Console).is_none());

        // A download that is going goes on when the session is too old, and nothing else does.
        let me = enter(&auth, "admin", &password);
        let key = me.session.clone().unwrap();
        let held = auth.going(&key).unwrap();
        for _ in 0..13 {
            assert!(auth.goes_on(&key, Lasting::Transfer).is_some());
            pass(&auth, 3500);
        }
        assert!(!open(&auth, &me));
        enter(&auth, "admin", &password);
        assert!(auth.goes_on(&key, Lasting::Transfer).is_some() && auth.goes_on(&key, Lasting::Console).is_none());
        drop(held);
        enter(&auth, "admin", &password);
        assert!(auth.goes_on(&key, Lasting::Transfer).is_none(), "nobody remembers it any more");
        std::fs::remove_dir_all(&data).unwrap();
    }

    #[test]
    fn a_shorter_life_is_also_for_the_ones_that_are_open() {
        let (auth, password, data) = lab();
        let me = enter(&auth, "admin", &password);
        for bad in [Rules { longest_hours: 0, ..Rules::default() }, Rules { longest_hours: 25, ..Rules::default() }, Rules { idle_minutes: Some(1), ..Rules::default() }] {
            assert!(auth.set_signing(&me, bad).is_err());
        }
        auth.set_signing(&me, Rules { longest_hours: 24, ..Rules::default() }).unwrap();
        pass(&auth, 11 * HOUR);
        assert!(open(&auth, &me), "without a limit for not using it");
        auth.set_signing(&me, Rules { longest_hours: 10, ..Rules::default() }).unwrap();
        assert!(!open(&auth, &me));
        std::fs::remove_dir_all(&data).unwrap();
    }

    #[test]
    fn whoever_has_to_have_a_second_factor_is_told() {
        let (auth, password, data) = lab();
        auth.create_user("ana", "a password for tests", Access { role: Role::Viewer, vms: None }).unwrap();
        auth.create_user("leo", "a password for tests", Access { role: Role::Administrator, vms: Some([100].into()) }).unwrap();
        let (me, ana, leo) = (enter(&auth, "admin", &password), enter(&auth, "ana", "a password for tests"), enter(&auth, "leo", "a password for tests"));
        let ask = |second_factor| Rules { second_factor, ..Rules::default() };
        assert_eq!(auth.set_signing(&me, ask(Require::Everybody)).unwrap_err().status, StatusCode::CONFLICT, "nobody could turn it off again");
        let set_up = |who: &Identity, password: &str| {
            let secret = auth.begin_enrol([192, 0, 2, 1].into(), who, password, &Second::default()).unwrap()["secret"].as_str().unwrap().to_string();
            auth.enrol(who, &totp::code(&secret, totp::step(now())).unwrap()).unwrap()
        };
        let codes = set_up(&me, &password);
        auth.set_signing(&me, ask(Require::Administrators)).unwrap();
        assert_eq!([&me, &ana, &leo].map(|w| auth.must_set_up(w)), [false, false, true]);
        auth.set_signing(&me, ask(Require::Everybody)).unwrap();
        assert!(auth.must_set_up(&ana));
        assert!(!auth.must_set_up(&Identity { session: None, token: Some("script".into()), ..ana.clone() }), "tokens go on");
        set_up(&ana, "a password for tests");
        assert!(!auth.must_set_up(&ana));
        // Nobody goes back to only a password while it is asked for.
        let off = |code: &str| auth.end_second_factor([192, 0, 2, 1].into(), &me, &password, &Second { code: code.into(), ..Default::default() });
        assert_eq!(off(&codes[0]).unwrap_err().status, StatusCode::CONFLICT);
        // It is written, and damaged it asks for more.
        assert_eq!(Rules::load(&data), ask(Require::Everybody));
        std::fs::write(data.join(FILE), "{").unwrap();
        assert_eq!(Rules::load(&data).second_factor, Require::Everybody);
        // Without the file, as before there was one.
        forget(&data).unwrap();
        assert_eq!(Rules::load(&data), Rules::default());
        std::fs::remove_dir_all(&data).unwrap();
    }

    #[test]
    fn an_account_of_the_directory_sets_up_a_code_and_one_of_the_provider_does_not() {
        let (auth, password, data) = lab();
        let me = enter(&auth, "admin", &password);
        let managed = |issuer: &str| User { company: Some(Company { issuer: issuer.into(), subject: "1".into(), label: "x".into() }), ..User::new(String::new(), Access { role: Role::Viewer, vms: None }) };
        {
            let mut s = auth.state();
            s.signing.second_factor = Require::Everybody;
            s.users.insert("dora".into(), managed(crate::directory::ISSUER));
            s.users.insert("ciro".into(), managed("https://idp"));
        }
        let open = |name: &str, by| {
            let token = Auth::open_session(&mut auth.state(), name, HOUR, by).unwrap();
            auth.by_session(&token).unwrap()
        };
        let (dora, ciro) = (open("dora", Some(By::Directory)), open("ciro", Some(By::Company)));
        assert!(auth.must_set_up(&dora) && !auth.must_set_up(&ciro) && auth.must_set_up(&me));
        let begin = |who: &Identity| auth.begin_enrol([192, 0, 2, 1].into(), who, "", &Second::default());
        assert!(begin(&ciro).is_err() && begin(&me).is_err(), "whoever has a password here gives it");
        let secret = begin(&dora).unwrap()["secret"].as_str().unwrap().to_string();
        auth.enrol(&dora, &totp::code(&secret, totp::step(now())).unwrap()).unwrap();
        assert!(!auth.must_set_up(&dora) && auth.state().needs_second("dora"));
        std::fs::remove_dir_all(&data).unwrap();
    }
}
