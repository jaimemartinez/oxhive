//! Wrong passwords for one person, wherever they come from: after some of them each one has to wait, and longer each time.
//!
//! That alone would let anybody keep the owner out, so a browser where somebody logged in keeps a cookie that says it, and
//! what comes with it is counted apart. It is no session: without the password it is worth nothing. The idea is that of the device
//! cookies of OWASP. The waits are in memory, and a name that does not exist waits like the others.

use super::*;
use crate::tls::Secured;
use axum::http::HeaderMap;
use hmac::{Hmac, KeyInit, Mac};
use subtle::ConstantTimeEq;

/// Without a wait.
pub(super) const FREE: u32 = 10;
/// The first wait and the longest one. Each one is twice the one before.
const WAIT: (u64, u64) = (30, 3600);
/// Since the last wrong one.
const FORGET: u64 = 86400;
/// People who are remembered at once. Beyond them, the ones with fewer guesses go.
const MOST: usize = if cfg!(test) { 200 } else { 10_000 };
pub const DEVICE_SECS: u64 = 365 * 86400;
const KEY: &str = "known-browsers.key";

#[derive(Clone, Copy, Default)]
pub(super) struct Guess {
    pub count: u32,
    last: u64,
    until: u64,
}

/// Where an attempt was counted, to take it back if it was right.
pub(super) enum Counted {
    Browser(String),
    /// The wait that there was, and the one that it left.
    Anybody { who: String, before: u64, left: u64 },
    /// Of somebody with a session, who is not kept waiting for what others do.
    Session,
}

/// Where the password is asked for.
pub(super) enum At<'a> {
    Login(Option<&'a str>),
    Session,
}

/// What is told apart is who types what: what was typed may be a password, and only its hash is kept.
fn who(name: &str, directory: bool) -> String {
    digest(&format!("{}\n{}", if directory { "directory" } else { "here" }, if directory { name.trim().to_lowercase() } else { name.into() }))
}

fn cookie(name: &str, directory: bool, secure: Secured) -> String {
    format!("{}oxhive_known_{}", if secure.0 { "__Host-" } else { "" }, &who(name, directory)[..16])
}

/// What this browser says that it knows of that person.
pub fn sent(h: &HeaderMap, name: &str, directory: bool, secure: Secured) -> Option<String> {
    let cookie = cookie(name, directory, secure);
    crate::users_api::cookie(h, &cookie).filter(|v| v.len() < 200).map(str::to_string)
}

pub(super) fn key(data: &Path) -> Result<Vec<u8>> {
    let file = data.join(KEY);
    if let Ok(k) = std::fs::read(&file)
        && k.len() == 32
    {
        return Ok(k);
    }
    let k = random(32)?;
    if let Err(e) = crate::tls::write_private(&file, &k) {
        eprintln!("Warning: {KEY} cannot be written, so after a restart no browser is known: {e:#}");
    }
    Ok(k)
}

impl State {
    fn guess(&mut self, name: &str, directory: bool) -> Result<Counted> {
        self.guesses.retain(|_, g| now() < g.last + FORGET);
        let who = who(name, directory);
        if !self.guesses.contains_key(&who) && self.guesses.len() >= MOST {
            let least = self.guesses.iter().min_by_key(|(_, g)| (g.count, g.last)).map(|(k, _)| k.clone());
            least.and_then(|k| self.guesses.remove(&k));
        }
        let g = self.guesses.entry(who.clone()).or_default();
        let (now, before) = (now(), g.until);
        if before > now {
            let minutes = (before - now).div_ceil(60);
            let wait = if minutes == 1 { "a minute".into() } else { format!("{minutes} minutes") };
            let message = format!("Too many wrong passwords for this user. Wait {wait}, use a passkey, or log in from a browser where you did it before");
            return Err(Error { status: StatusCode::TOO_MANY_REQUESTS, message });
        }
        // Counted before it is checked, so that asking for many at once wins nothing.
        (g.count, g.last) = (g.count.saturating_add(1), now);
        if let Some(over) = g.count.checked_sub(FREE + 1) {
            g.until = now + (WAIT.0 << over.min(10)).min(WAIT.1);
        }
        Ok(Counted::Anybody { who, before, left: g.until })
    }

    /// Only this attempt: the ones of others stay.
    pub(super) fn guessed_right(&mut self, ip: IpAddr, c: Counted) {
        match c {
            Counted::Browser(nonce) => return succeeded(&mut self.browsers, &nonce),
            Counted::Anybody { who, before, left } => {
                if let Some(g) = self.guesses.get_mut(&who) {
                    g.count = g.count.saturating_sub(1);
                    if g.until == left {
                        g.until = before;
                    }
                }
            }
            Counted::Session => {}
        }
        succeeded(&mut self.failures, &home(ip));
    }
}

impl Auth {
    fn mark(&self, name: &str, directory: bool, password: &str, head: &str) -> Hmac<Sha256> {
        let mut mac = Hmac::<Sha256>::new_from_slice(&self.known).expect("HMAC takes keys of any length");
        mac.update(json!([who(name, directory), digest(password), head]).to_string().as_bytes());
        mac
    }

    /// With another password no browser is known any more. The one of the directory is not here.
    fn password_of(s: &State, name: &str, directory: bool) -> Option<String> {
        if directory { Some(String::new()) } else { s.users.get(name).filter(|u| !u.disabled && !u.managed()).map(|u| u.hash.clone()) }
    }

    /// The cookie for a browser where somebody has just logged in.
    pub fn know_browser(&self, name: &str, directory: bool, secure: Secured) -> Option<String> {
        let password = Self::password_of(&self.state(), name, directory)?;
        let head = format!("{:x}.{}", now(), random_hex(16).ok()?);
        let mark = hex(&self.mark(name, directory, &password, &head).finalize().into_bytes());
        let end = if secure.0 { "; Secure" } else { "" };
        Some(format!("{}={head}.{mark}; HttpOnly; SameSite=Strict; Path=/; Max-Age={DEVICE_SECS}{end}", cookie(name, directory, secure)))
    }

    /// Which one it is, if it is good.
    fn browser(&self, s: &State, name: &str, directory: bool, sent: &str) -> Option<String> {
        let (head, mark) = sent.rsplit_once('.')?;
        let (since, nonce) = head.split_once('.')?;
        let good = hex(&self.mark(name, directory, &Self::password_of(s, name, directory)?, head).finalize().into_bytes());
        let fresh = u64::from_str_radix(since, 16).is_ok_and(|t| now() < t.saturating_add(DEVICE_SECS));
        (fresh && bool::from(good.as_bytes().ct_eq(mark.as_bytes()))).then(|| nonce.into())
    }

    /// An attempt with a password, before it is checked.
    pub(super) fn count_password(&self, s: &mut State, ip: IpAddr, name: &str, directory: bool, at: At) -> Result<Counted> {
        let At::Login(sent) = at else {
            attempt(&mut s.failures, home(ip))?;
            return Ok(Counted::Session);
        };
        // Once it has used up its own, it is like any other.
        if let Some(nonce) = sent.and_then(|v| self.browser(s, name, directory, v))
            && attempt(&mut s.browsers, nonce.clone()).is_ok()
        {
            return Ok(Counted::Browser(nonce));
        }
        attempt(&mut s.failures, home(ip))?;
        s.guess(name, directory).inspect_err(|_| succeeded(&mut s.failures, &home(ip)))
    }

    /// Before the directory is asked, which may lock the account there after some wrong ones.
    pub fn count_directory(&self, ip: IpAddr, typed: &str, browser: Option<&str>) -> Result<Tried> {
        self.count_password(&mut self.state(), ip, typed, true, At::Login(browser)).map(Tried)
    }

    pub fn directory_right(&self, ip: IpAddr, t: Tried) {
        self.state().guessed_right(ip, t.0);
    }
}

pub struct Tried(Counted);

#[cfg(test)]
mod tests {
    use super::super::tests::lab;
    use super::*;

    fn enter(auth: &Auth, net: u32, name: &str, password: &str, browser: Option<&str>) -> std::result::Result<(), u16> {
        let ip = Ipv6Addr::from((0x2001_0db8u128 << 96) | (u128::from(net) << 64));
        let second = Second { browser: browser.map(str::to_string), ..Default::default() };
        auth.login(ip.into(), name, password, &second).map(drop).map_err(|e| e.status.as_u16())
    }

    fn known(auth: &Auth, name: &str) -> String {
        auth.know_browser(name, false, Secured(false)).unwrap().split_once('=').unwrap().1.split_once(';').unwrap().0.into()
    }

    /// As if that time had gone by.
    fn pass(auth: &Auth, secs: u64) {
        auth.state().guesses.values_mut().for_each(|g| (g.last, g.until) = (g.last - secs, g.until.saturating_sub(secs)));
    }

    #[test]
    fn guesses_from_many_networks_wait_longer_each_time() {
        let (auth, password, data) = lab();
        for (name, net) in [("admin", 300), ("nobody", 400)] {
            (0..FREE).for_each(|n| assert_eq!(enter(&auth, n, name, "wrong", None), Err(401)));
            for (i, wait) in (0..).zip([30, 60, 120, 240, 480, 960, 1920, 3600, 3600]) {
                assert_eq!(enter(&auth, net + i, name, "wrong", None), Err(401));
                assert_eq!(enter(&auth, 101, name, &password, None), Err(429), "not even with the right one");
                pass(&auth, wait - 2);
                assert_eq!(enter(&auth, 102, name, "wrong", None), Err(429), "{wait}");
                pass(&auth, 3);
            }
        }
        assert!(auth.state().failures.values().all(|f| f.0 < MAX_FAILURES), "what was not looked at does not count for the network");
        // Between two waits the right one gets in, and gives nothing back to the others.
        let count = |auth: &Auth| auth.state().guesses.get(&who("admin", false)).unwrap().count;
        let before = count(&auth);
        assert_eq!(enter(&auth, 200, "admin", &password, None), Ok(()));
        assert_eq!(enter(&auth, 200, "admin", &password, None), Ok(()), "nor does it leave a wait");
        assert_eq!(count(&auth), before);
        pass(&auth, FORGET);
        assert_eq!(enter(&auth, 201, "admin", "wrong", None), Err(401));
        assert_eq!(auth.state().guesses.len(), 1, "a day later nothing is left");
        std::fs::remove_dir_all(&data).unwrap();
    }

    #[test]
    fn a_browser_that_is_known_does_not_wait_for_what_others_do() {
        let (auth, password, data) = lab();
        let mine = known(&auth, "admin");
        (0..=FREE).for_each(|n| assert_eq!(enter(&auth, n, "admin", "wrong", None), Err(401)));
        assert_eq!(enter(&auth, 50, "admin", &password, None), Err(429));
        assert_eq!(enter(&auth, 50, "admin", &password, Some(&mine)), Ok(()));
        // It has its own limit, which does not depend on where it is.
        (0..MAX_FAILURES).for_each(|n| assert_eq!(enter(&auth, 60 + n, "admin", "wrong", Some(&mine)), Err(401)));
        assert_eq!(enter(&auth, 80, "admin", &password, Some(&mine)), Err(429));
        // It says nothing of other people, and it cannot be made up or changed.
        auth.create_user("ana", "a password for tests", Access { role: users::Role::Viewer, vms: None }).unwrap();
        auth.state().browsers.clear();
        for bad in [known(&auth, "ana"), mine.replacen('.', ".0", 1), format!("{mine}0"), "..".into(), String::new()] {
            assert_eq!(enter(&auth, 81, "admin", &password, Some(&bad)), Err(429), "{bad}");
        }
        // It outlives a restart, and not another password.
        drop(auth);
        let (auth, _) = Auth::load(&data).unwrap();
        (0..=FREE).for_each(|n| assert_eq!(enter(&auth, n, "admin", "wrong", None), Err(401)));
        assert_eq!(enter(&auth, 50, "admin", &password, Some(&mine)), Ok(()));
        auth.update_user("ana", Access { role: users::Role::Viewer, vms: None }, false, None).unwrap();
        let hers = known(&auth, "ana");
        auth.update_user("ana", Access { role: users::Role::Viewer, vms: None }, false, Some("another password for tests")).unwrap();
        assert!(auth.browser(&auth.state(), "ana", false, &hers).is_none());
        std::fs::remove_dir_all(&data).unwrap();
    }

    #[test]
    fn many_names_do_not_fill_the_memory() {
        let (auth, _, data) = lab();
        let mut s = auth.state();
        (0..3).for_each(|_| drop(s.guess("ana", false)));
        (0..MOST + 50).for_each(|n| drop(s.guess(&n.to_string(), false)));
        assert!(s.guesses.len() <= MOST && s.guesses.contains_key(&who("ana", false)));
        drop(s);
        std::fs::remove_dir_all(&data).unwrap();
    }
}
