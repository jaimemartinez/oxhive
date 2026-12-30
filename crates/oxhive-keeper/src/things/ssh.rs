//! The way in for whoever looks after the node. What counts is what sshd says that it does, not what is in one file.

use super::{MARK, Plan, Step1, fixed, keys::{Says, ways_in}, ours, point, told, unknown};
use crate::host::Host;
use crate::proto::{Point, Verb};

/// sshd keeps the first value that it reads, so it has to be the first file.
const FILE: &str = "/etc/ssh/sshd_config.d/00-oxhive.conf";
const PASSWORD: [(&str, &str); 2] = [("PasswordAuthentication", "no"), ("KbdInteractiveAuthentication", "no")];
const ROOT: [(&str, &str); 1] = [("PermitRootLogin", "prohibit-password")];

fn lines(l: &[(&str, &str)]) -> String {
    l.iter().map(|(k, v)| format!("{k} {v}\n")).collect()
}

/// The service that has to read it again. With a socket, each connection reads it anew.
fn unit(h: &Host) -> Option<&'static str> {
    ["ssh.service", "sshd.service"].into_iter().find(|u| h.runs(u))
}

/// Parts for some people only that say the opposite: `sshd -T` does not tell of them.
fn exceptions(h: &Host, keys: &[&str]) -> Vec<String> {
    let mut files = h.list("/etc/ssh/sshd_config.d", &[".conf"]);
    files.push("/etc/ssh/sshd_config".into());
    let mut out = vec![];
    for f in files {
        let mut part = None;
        for l in h.text(&f).lines().map(str::trim) {
            let mut w = l.split(|c: char| c.is_whitespace() || c == '=').filter(|w| !w.is_empty());
            let (k, v) = (w.next().unwrap_or_default().to_ascii_lowercase(), w.next().unwrap_or_default().trim_matches('"').to_ascii_lowercase());
            if k == "match" {
                part = (v != "all").then(|| l.to_string());
            } else if let Some(p) = part.as_ref().filter(|_| keys.contains(&k.as_str()) && v == "yes") {
                out.push(format!("{f}, in \"{p}\""));
            }
        }
    }
    out.dedup();
    out
}

/// Why a change would leave the node without anybody who can look after it by SSH.
fn cut(h: &Host, with: &[(&str, &str)]) -> Option<String> {
    match (ways_in(h, &[]), ways_in(h, with)) {
        (Ok(now), Ok(then)) if !now.none() && then.none() => Some(format!("only {} can enter and look after the node, with a password, and there is no key that sshd would accept. Add one first, and enter with it", now.password.join(", "))),
        (Ok(_), Ok(_)) => None,
        (Err(e), _) | (_, Err(e)) => Some(e),
    }
}

pub fn look(h: &Host) -> Vec<Point> {
    let password = point("ssh.password", "Entering by SSH with a password", "Not possible: only with a key", "Passwords are tried day and night, against any node that can be reached. A key cannot be guessed.");
    let root = point("ssh.root", "Entering by SSH as root", "Only with a key, or not at all", "It is the one name that everybody knows, so it is the one that is tried.");
    if h.find("sshd").is_none() || unit(h).is_none() && !h.runs("ssh.socket") && !h.runs("sshd.socket") {
        return vec![told(password, "SSH is off: nobody enters by it", true), told(root, "SSH is off: nobody enters by it", true)];
    }
    let says = match h.ask("sshd", &["-T"]) {
        Ok(t) => Says::new(&t),
        Err(e) => return [password, root].into_iter().map(|p| unknown(p, e.clone())).collect(),
    };
    let is = |k: &str| says.one(k) == Some("yes");
    let judge = |p: Point, bad: bool, yes: &str, no: &str, keys: &[&str], why_not: Option<String>| {
        let except = exceptions(h, keys);
        let mut p = told(p, if bad { yes } else if except.is_empty() { no } else { "Not possible, but for some people it is" }, !bad && except.is_empty());
        p.notes.extend(except.iter().map(|e| format!("It is allowed for some people in {e}")));
        let by_hand = (!except.is_empty()).then(|| "somebody wrote an exception for some people, and Oxhive does not change the files of others".into());
        fixed(p, by_hand.or(why_not))
    };
    vec![
        judge(password, is("passwordauthentication") || is("kbdinteractiveauthentication"), "Possible", "Not possible: only with a key", &["passwordauthentication", "kbdinteractiveauthentication"], cut(h, &PASSWORD)),
        judge(root, is("permitrootlogin"), "With a password too", if says.one("permitrootlogin") == Some("no") { "Not possible" } else { "Only with a key" }, &["permitrootlogin"], cut(h, &ROOT)),
    ]
}

pub fn plan(h: &Host, points: &[String]) -> Step1<Plan> {
    let mut p = Plan { guarded: true, ..Plan::default() };
    let before = ours(h, FILE)?;
    let has = |id: &str, part: &[(&str, &str)]| points.iter().any(|p| p == id) || before.as_ref().is_some_and(|b| b.contains(&lines(part)));
    let mut set: Vec<(&str, &str)> = vec![];
    if has("ssh.password", &PASSWORD) { set.extend(PASSWORD) }
    if has("ssh.root", &ROOT) { set.extend(ROOT) }
    if let Some(why) = cut(h, &set) {
        return Err(why);
    }
    let ways = ways_in(h, &set)?;
    p.warnings.push(if ways.key.is_empty() { "Nobody who can become root has a key that sshd would accept.".into() } else { format!("With a key, and able to become root: {}.", ways.key.join(", ")) });
    if set.contains(&PASSWORD[0]) {
        p.warnings.push("Whoever enters with a password, also to copy files, does not enter any more.".into());
    }
    p.warnings.push("Whoever is connected stays connected. Before confirming, open another connection by SSH: the page cannot try it for you.".into());
    p.file(FILE, before, format!("# {MARK}\n{}", lines(&set)));
    p.wake.extend(unit(h).map(|u| (Verb::Reload, u.to_string())));
    Ok(p)
}

/// It reads all the files as they are, and does not start.
pub fn test(h: &Host) -> Step1<()> {
    h.ask("sshd", &["-t"]).map(drop).map_err(|e| format!("sshd does not accept it, so it was not told about it: {e}"))
}
