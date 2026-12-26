//! Who would still get in without passwords: a key that sshd really reads, of somebody who can then
//! become root. When in doubt, a key does not count.

use super::Step1;
use crate::host::Host;
use std::collections::{BTreeMap, BTreeSet};
use std::os::unix::fs::MetadataExt;

pub struct Person {
    pub name: String,
    pub uid: u32,
    gid: u32,
    home: String,
    /// What is kept of it. It never leaves this service.
    pub(super) password: String,
    /// Their shell is one that lets them in.
    pub enters: bool,
}

impl Person {
    fn has_password(&self) -> bool {
        !self.password.is_empty() && !self.password.starts_with(['!', '*'])
    }
}

pub struct People {
    pub all: Vec<Person>,
    /// Each group with its number and its people.
    groups: BTreeMap<String, (u32, BTreeSet<String>)>,
    /// Whom sudo lets do everything: a user or `%group`, and whether it asks for no password.
    rules: Vec<(String, bool)>,
    su: bool,
}

/// Only the plain form of a rule. Aliases and exceptions are not followed, so they give nothing.
fn rule(line: &str) -> Option<(String, bool)> {
    let line = line.split('#').next()?.trim();
    let (who, rest) = line.split_once(char::is_whitespace)?;
    let (_, what) = rest.split_once('=')?;
    let mut what = what.trim();
    if let Some(r) = what.strip_prefix('(') {
        let (as_whom, after) = r.split_once(')')?;
        if !matches!(as_whom.split(':').next()?.trim(), "ALL" | "root") { return None }
        what = after.trim();
    }
    let free = what.strip_prefix("NOPASSWD:").map(str::trim);
    (free.unwrap_or(what) == "ALL" && !who.ends_with("_Alias") && !who.starts_with("Defaults")).then(|| (who.to_string(), free.is_some()))
}

impl People {
    pub fn read(h: &Host) -> Step1<Self> {
        let need = |p: &str| h.read(p)?.ok_or_else(|| format!("there is no {p}"));
        let shadow: BTreeMap<String, String> = need("/etc/shadow")?.lines().filter_map(|l| { let mut f = l.split(':'); Some((f.next()?.to_string(), f.next()?.to_string())) }).collect();
        let all = need("/etc/passwd")?.lines().filter_map(|l| {
            let f: Vec<&str> = l.split(':').collect();
            let [name, x, uid, gid, _, home, shell] = f[..] else { return None };
            let password = if x == "x" { shadow.get(name).cloned().unwrap_or_else(|| "!".into()) } else { x.into() };
            Some(Person { name: name.into(), uid: uid.parse().ok()?, gid: gid.parse().ok()?, home: home.into(), password, enters: !["nologin", "false", "sync", "halt", "shutdown"].contains(&shell.rsplit('/').next().unwrap_or_default()) })
        }).collect();
        let groups = h.text("/etc/group").lines().filter_map(|l| {
            let f: Vec<&str> = l.split(':').collect();
            Some((f.first()?.to_string(), (f.get(2)?.parse().ok()?, f.get(3)?.split(',').filter(|n| !n.is_empty()).map(String::from).collect())))
        }).collect();
        let mut rules = vec![];
        if h.exists("/usr/bin/sudo") {
            let more = h.list("/etc/sudoers.d", &[""]).into_iter().filter(|p| !p.trim_start_matches("/etc/sudoers.d/").contains('.') && !p.ends_with('~'));
            for f in std::iter::once("/etc/sudoers".to_string()).chain(more) {
                rules.extend(h.text(&f).replace("\\\n", " ").lines().filter_map(rule));
            }
        }
        Ok(Self { all, groups, rules, su: h.exists("/usr/bin/su") || h.exists("/bin/su") })
    }

    fn groups_of(&self, p: &Person) -> Vec<&str> {
        self.groups.iter().filter(|(_, (gid, who))| *gid == p.gid || who.contains(&p.name)).map(|(n, _)| n.as_str()).collect()
    }

    /// Whether sudo lets them do everything; with `free`, without a password.
    fn sudo(&self, p: &Person, free: bool) -> bool {
        let groups = self.groups_of(p);
        self.rules.iter().any(|(who, f)| (*f || !free) && (*who == p.name || who.strip_prefix('%').is_some_and(|g| groups.contains(&g))))
    }

    pub fn commands(&self, p: &Person) -> bool {
        self.sudo(p, false)
    }

    fn becomes_root(&self, p: &Person) -> bool {
        let root = self.all.iter().any(|r| r.name == "root" && r.has_password());
        p.uid == 0 || self.sudo(p, true) || self.sudo(p, false) && p.has_password() || self.su && root
    }
}

/// `*` and `?`, as sshd understands them.
fn fits(pattern: &str, name: &str) -> bool {
    match pattern.chars().next() {
        None => name.is_empty(),
        Some('*') => (0..=name.len()).filter(|i| name.is_char_boundary(*i)).any(|i| fits(&pattern[1..], &name[i..])),
        Some(c) => name.chars().next().is_some_and(|n| (c == '?' || c == n) && fits(&pattern[c.len_utf8()..], &name[n.len_utf8()..])),
    }
}

/// What sshd says of its settings: each key can come several times.
pub struct Says(BTreeMap<String, Vec<String>>);

impl Says {
    pub fn new(text: &str) -> Self {
        let mut out: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for l in text.lines() {
            let (k, v) = l.trim().split_once(' ').unwrap_or((l.trim(), ""));
            out.entry(k.to_ascii_lowercase()).or_default().push(v.trim().into());
        }
        Self(out)
    }

    pub fn one(&self, key: &str) -> Option<&str> {
        self.0.get(key)?.first().map(String::as_str)
    }

    fn words(&self, key: &str) -> Vec<&str> {
        self.0.get(key).into_iter().flatten().flat_map(|v| v.split_whitespace()).collect()
    }

    /// The lists of who may come in. A pattern with an address or an exception only counts against.
    fn lets(&self, name: &str, groups: &[&str]) -> bool {
        let bad = |w: &&str, n: &str| fits(w.split('@').next().unwrap_or_default().trim_start_matches('!'), n);
        let good = |w: &&str, n: &str| !w.contains(['@', '!']) && fits(w, n);
        let (au, ag) = (self.words("allowusers"), self.words("allowgroups"));
        !self.words("denyusers").iter().any(|w| bad(w, name))
            && !self.words("denygroups").iter().any(|w| groups.iter().any(|g| bad(w, g)))
            && !au.iter().chain(&ag).any(|w| w.starts_with('!'))
            && (au.is_empty() || au.iter().any(|w| good(w, name)))
            && (ag.is_empty() || ag.iter().any(|w| groups.iter().any(|g| good(w, g))))
    }

    fn method(&self, name: &str) -> bool {
        let methods = self.words("authenticationmethods");
        methods.is_empty() || methods.iter().any(|m| *m == "any" || *m == name)
    }

    fn key_is_enough(&self, name: &str) -> bool {
        let root = name != "root" || matches!(self.one("permitrootlogin"), Some("yes" | "without-password" | "prohibit-password"));
        root && self.one("pubkeyauthentication") == Some("yes") && self.method("publickey")
    }

    fn password_is_enough(&self, name: &str) -> bool {
        let on = |k: &str, m: &str| self.one(k) == Some("yes") && self.method(m);
        (name != "root" || self.one("permitrootlogin") == Some("yes")) && (on("passwordauthentication", "password") || on("kbdinteractiveauthentication", "keyboard-interactive"))
    }
}

/// A key that opens a terminal. One with limits may only be for copies or for a tunnel.
fn is_key(line: &str) -> bool {
    const KINDS: [&str; 7] = ["ssh-ed25519", "ssh-rsa", "ecdsa-sha2-nistp256", "ecdsa-sha2-nistp384", "ecdsa-sha2-nistp521", "sk-ssh-ed25519@openssh.com", "sk-ecdsa-sha2-nistp256@openssh.com"];
    let mut w = line.split_whitespace();
    let kind = w.next().unwrap_or_default();
    KINDS.contains(&kind) && w.next().is_some_and(|k| k.len() > 40 && k.starts_with("AAAA") && k.bytes().all(|b| b.is_ascii_alphanumeric() || b"+/=".contains(&b)))
}

/// sshd passes over a file that others could write, or that is in a folder where they could.
fn is_safe(h: &Host, file: &str, p: &Person) -> bool {
    let (mut at, home) = (std::path::Path::new(file), std::path::Path::new(&p.home));
    // In the tests there is only one user, and it is not root.
    let me = if h.tools.is_some() { rustix::process::geteuid().as_raw() } else { 0 };
    loop {
        let Ok(m) = h.at(&at.to_string_lossy()).metadata() else { return false };
        if !(m.uid() == p.uid || m.uid() == 0 || m.uid() == me) || m.mode() & 0o022 != 0 {
            return false;
        }
        if at == home { return true }
        match at.parent() {
            Some(up) if up != std::path::Path::new("/") => at = up,
            _ => return true,
        }
    }
}

fn has_key(h: &Host, says: &Says, p: &Person) -> bool {
    says.words("authorizedkeysfile").into_iter().filter(|f| *f != "none").any(|f| {
        let f = f.replace("%h", &p.home).replace("%u", &p.name).replace("%U", &p.uid.to_string()).replace("%%", "%");
        let f = if f.starts_with('/') { f } else { format!("{}/{f}", p.home.trim_end_matches('/')) };
        (says.one("strictmodes") == Some("no") || is_safe(h, &f, p)) && h.text(&f).lines().any(is_key)
    })
}

/// Who gets in and becomes root.
#[derive(Debug, Default, PartialEq)]
pub struct Ways {
    pub key: Vec<String>,
    pub password: Vec<String>,
}

impl Ways {
    pub fn none(&self) -> bool {
        self.key.is_empty() && self.password.is_empty()
    }
}

/// With the settings that there would be: `with` are those of a change. It asks sshd for each
/// person, because some parts are only for some people.
pub fn ways_in(h: &Host, with: &[(&str, &str)]) -> Step1<Ways> {
    let people = People::read(h)?;
    let options: Vec<String> = with.iter().map(|(k, v)| format!("{k}={v}")).collect();
    let mut out = Ways::default();
    for p in people.all.iter().filter(|p| p.enters && people.becomes_root(p)) {
        let who = format!("user={},host=localhost,addr=127.0.0.1", p.name);
        let mut args = vec!["-T"];
        options.iter().for_each(|o| args.extend(["-o", o]));
        args.extend(["-C", &who]);
        let says = Says::new(&h.ask("sshd", &args)?);
        if !says.lets(&p.name, &people.groups_of(p)) { continue }
        if says.key_is_enough(&p.name) && has_key(h, &says, p) {
            out.key.push(p.name.clone());
        }
        if says.password_is_enough(&p.name) && p.has_password() {
            out.password.push(p.name.clone());
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_plain_rule_of_sudo_counts() {
        assert_eq!(rule("ana ALL=(ALL:ALL) ALL"), Some(("ana".into(), false)));
        assert_eq!(rule("%sudo\tALL=(ALL:ALL) NOPASSWD: ALL"), Some(("%sudo".into(), true)));
        for no in ["# ana ALL=(ALL) ALL", "ana ALL=(www-data) ALL", "ana ALL=(ALL) /usr/bin/apt", "ana ALL=(ALL) ALL, !/usr/bin/su", "Defaults env_reset", "User_Alias A = ana", "ana"] {
            assert_eq!(rule(no), None, "{no}");
        }
    }

    #[test]
    fn a_doubt_about_who_may_enter_is_a_no() {
        let lets = |t: &str| Says::new(t).lets("ana", &["ana", "staff"]);
        for yes in ["", "allowusers ana", "allowusers bo\nallowusers an?", "allowgroups st*", "denyusers bo"] {
            assert!(lets(yes), "{yes}");
        }
        for no in ["allowusers bo", "allowusers ana@192.0.2.1", "allowusers * !ana", "denyusers ana@192.0.2.*", "denyusers a*", "allowgroups sudo", "denygroups staff", "allowusers ana\nallowgroups sudo"] {
            assert!(!lets(no), "{no}");
        }
        let enough = |t: &str, who: &str| Says::new(&format!("pubkeyauthentication yes\n{t}")).key_is_enough(who);
        assert!(enough("permitrootlogin no", "ana") && !enough("permitrootlogin no", "root") && enough("permitrootlogin without-password", "root"));
        assert!(!enough("authenticationmethods publickey,password", "ana") && enough("authenticationmethods publickey,password publickey", "ana"));
        assert!(!enough("permitrootlogin forced-commands-only", "root"));
    }

    #[test]
    fn a_key_with_limits_is_not_a_way_in() {
        let k = format!("ssh-ed25519 AAAA{}", "x".repeat(60));
        assert!(is_key(&k) && is_key(&format!("  {k} ana@example")));
        for no in [format!("command=\"rsync\" {k}"), format!("restrict {k}"), format!("# {k}"), "ssh-ed25519".into(), "ssh-ed25519 short".into(), format!("cert-authority {k}"), k.replace("ssh-ed25519", "ssh-dss")] {
            assert!(!is_key(&no), "{no}");
        }
    }
}
