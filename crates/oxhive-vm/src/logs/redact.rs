//! What must not be seen. Secrets, never, not even on the page. For a report, also whatever says whose it
//! is: names and addresses are replaced by others that are the same in the whole text, so that it can
//! still be followed.

use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

const HIDDEN: &str = "(hidden)";
/// Whatever ends like this, also in plural, announces a secret.
const KEYS: [&str; 17] = ["password", "passphrase", "passwd", "passcode", "pwd", "secret", "token", "authorization", "cookie", "credential", "apikey", "api_key", "api-key", "private_key", "private-key", "access_key", "access-key"];

/// The words of a text and what separates them, in order.
fn pieces(text: &str, inside: impl Fn(char) -> bool) -> Vec<(&str, bool)> {
    let (mut out, mut from, mut word) = (vec![], 0, None);
    for (at, c) in text.char_indices() {
        let now = inside(c);
        if word.is_some_and(|w| w != now) {
            out.push((&text[from..at], word == Some(true)));
            from = at;
        }
        word = Some(now);
    }
    if let Some(w) = word {
        out.push((&text[from..], w));
    }
    out
}

/// Long and without meaning: a key, a hash or a token.
fn is_random(w: &str) -> bool {
    let count = |f: fn(&u8) -> bool| w.bytes().filter(f).count();
    let (digits, upper, lower) = (count(u8::is_ascii_digit), count(u8::is_ascii_uppercase), count(u8::is_ascii_lowercase));
    let hex = w.len() >= 32 && w.bytes().all(|b| b.is_ascii_hexdigit());
    let base64 = w.len() >= 40 && w.bytes().all(|b| b.is_ascii_alphanumeric() || b"+/=_-".contains(&b));
    // A path is long too, but its folders are words.
    hex || w.contains("oxh_") || base64 && digits >= 3 && upper + lower >= 4 && (upper >= 4 && lower >= 4 || !w.contains(['/', '-', '_']))
}

/// Where the value that begins `text` ends. When in doubt, with the line: hiding too much only costs reading less.
fn value_ends(text: &str, whole: bool) -> usize {
    let slashes = text.bytes().take_while(|b| *b == b'\\').count();
    if let Some(quote) = text[slashes..].chars().next().filter(|c| ['"', '\'', '`'].contains(c)) {
        // One with more slashes before it than the first is part of the value.
        let from = slashes + 1;
        let closes = |at: usize| text[..at].bytes().rev().take_while(|b| *b == b'\\').count() <= slashes;
        return text[from..].match_indices(quote).map(|(i, _)| from + i).find(|i| closes(*i)).map_or(text.len(), |i| i + 1);
    }
    let end = text.find(|c: char| c.is_whitespace() || ",;&}])".contains(c)).unwrap_or(text.len());
    if whole || text[..end].contains(['(', '[', '{', '"', '\'', '\\']) { text.len() } else { end }
}

/// After a word that announces a secret: where its value begins and ends, if there is one.
fn value_after(rest: &str, option: bool, key: &str) -> Option<(usize, usize)> {
    // What closes the name in JSON, also inside another text.
    let quoted = rest.trim_start_matches(['\\', '"', '\'', '`', ']']);
    let spaced = quoted.trim_start();
    let separator = spaced.chars().next().filter(|c| [':', '='].contains(c));
    let value = spaced.trim_start_matches([':', '=', '>']).trim_start();
    let begin = rest.len() - value.len();
    if value.is_empty() {
        return None;
    }
    let line = ["authorization", "cookie"].iter().any(|k| key.contains(k));
    match separator {
        Some(c) => Some((begin, begin + value_ends(value, line || c == ':' && key.contains("pass")))),
        // In a sentence it announces nothing, unless what follows does not look like a word.
        None => {
            let end = value_ends(value, false);
            let strange = value.starts_with(['"', '\'', '`', '\\']) || value[..end].bytes().any(|b| b.is_ascii_digit());
            (begin > 0 && (option || strange)).then_some((begin, begin + end))
        }
    }
}

/// Who and with what, in the address of a URL: `://user:password@`.
fn who_ends(rest: &str) -> Option<usize> {
    let end = rest.find(|c: char| c.is_whitespace() || "\"'`<>".contains(c)).unwrap_or(rest.len());
    let last = rest[..end].rfind('@')?;
    let host = &rest[..rest[..end].find(['/', '?', '#']).unwrap_or(end)];
    // A password can have a slash. What goes after the colon of a host is its port.
    let odd = host.split_once(':').is_some_and(|(_, port)| !host.starts_with('[') && !port.bytes().all(|b| b.is_ascii_digit()));
    if host.contains('@') || odd { Some(if odd && !host.contains('@') { last } else { host.rfind('@').unwrap_or(last) }) } else { None }
}

/// One line without passwords, tokens or keys. When in doubt it hides too much.
pub fn secrets(line: &str) -> String {
    if line.contains("-----BEGIN") || line.to_ascii_uppercase().contains("PRIVATE KEY-") {
        return HIDDEN.into();
    }
    let is_word = |c: char| c.is_alphanumeric() || c == '_' || c == '-';
    let mut out = String::with_capacity(line.len());
    let mut at = 0;
    while at < line.len() {
        let rest = &line[at..];
        if rest.starts_with("://") {
            out += "://";
            at += 3;
            if let Some(end) = who_ends(&line[at..]) {
                out += HIDDEN;
                at += end;
            }
            continue;
        }
        let len = rest.find(|c| !is_word(c)).unwrap_or(rest.len());
        if len == 0 {
            let c = rest.chars().next().expect("there is something left");
            out.push(c);
            at += c.len_utf8();
            continue;
        }
        let (word, rest) = rest.split_at(len);
        at += len;
        let lower = word.to_ascii_lowercase();
        let key = lower.trim_end_matches('s');
        if KEYS.iter().any(|k| key.ends_with(k)) {
            out += word;
            if let Some((begin, end)) = value_after(rest, word.starts_with('-'), key) {
                let (value, quote) = (&rest[begin..end], |c: Option<char>| c.is_some_and(|c| "\"'`".contains(c)));
                out += &rest[..begin];
                // The quotes stay, so that it can still be read as JSON.
                let kept = value.bytes().take_while(|b| *b == b'\\').count() + 1;
                let whole = quote(value.chars().nth(kept - 1)) && value.len() >= 2 * kept && value.ends_with(&value[..kept]);
                out += &if whole { format!("{0}{HIDDEN}{0}", &value[..kept]) } else { HIDDEN.into() };
                at += end;
            }
            continue;
        }
        let next = rest.trim_start();
        let end = value_ends(next, false);
        // The scheme is no secret: what follows is.
        let scheme = lower == "bearer" || lower == "basic" && (next[..end].len() >= 8 && next[..end].contains(|c: char| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '='));
        if scheme && next.len() < rest.len() && !next.is_empty() {
            out += &format!("{word} {HIDDEN}");
            at += rest.len() - next.len() + end;
            continue;
        }
        // With what a key can have inside, and the rest of its word.
        let long = line[at - len..].find(|c: char| !is_word(c) && !"+/=".contains(c)).unwrap_or(line.len() + len - at);
        let long = &line[at - len..at - len + long];
        // One that began before this word was already looked at.
        if is_random(long) || is_random(word) {
            out += HIDDEN;
            at = at - len + if is_random(long) { long.len() } else { len };
            continue;
        }
        out += word;
    }
    out
}

/// Of consecutive lines, where a key can take several.
#[derive(Default)]
pub struct Lines(bool);

impl Lines {
    /// `None` for what is in the middle of a key.
    pub fn next(&mut self, line: &str) -> Option<String> {
        let (begins, ends) = (line.rfind("-----BEGIN"), line.rfind("-----END"));
        let was = self.0;
        self.0 = match (begins, ends) {
            (Some(b), Some(e)) => b > e,
            (Some(_), None) => true,
            (None, Some(_)) => false,
            (None, None) => was,
        };
        if was && begins.is_none() { None } else { Some(secrets(line)) }
    }
}

/// The names that are known to be somebody's, and what goes in their place.
#[derive(Default)]
pub struct Names {
    known: HashMap<String, String>,
    count: BTreeMap<&'static str, usize>,
}

impl Names {
    fn next(&mut self, kind: &'static str) -> String {
        let n = self.count.entry(kind).or_default();
        *n += 1;
        format!("{kind}-{n}")
    }

    pub fn add(&mut self, kind: &'static str, names: impl IntoIterator<Item = String>) {
        for n in names {
            let n = n.trim().to_lowercase();
            // Those of Oxhive itself say nothing of anybody.
            if n.len() < 2 || ["admin", "oxhive", "root", "localhost", "system"].contains(&n.as_str()) || self.known.contains_key(&n) {
                continue;
            }
            let alias = self.next(kind);
            self.known.insert(n, alias);
        }
    }

    /// The number of a machine says nothing, and it is what the rest of the log uses.
    pub fn add_numbered(&mut self, kind: &str, names: impl IntoIterator<Item = (u32, String)>) {
        for (id, n) in names {
            let n = n.trim().to_lowercase();
            if n.len() >= 2 { self.known.entry(n).or_insert(format!("{kind}-{id}")); }
        }
    }

    fn alias(&mut self, kind: &'static str, what: &str) -> String {
        let key = what.to_lowercase();
        if let Some(a) = self.known.get(&key) {
            return a.clone();
        }
        let a = self.next(kind);
        self.known.insert(key, a.clone());
        a
    }

    fn address(&mut self, w: &str) -> Option<String> {
        let shared = |ip: IpAddr| ip.is_loopback() || ip.is_unspecified() || ip == IpAddr::V4(Ipv4Addr::BROADCAST);
        // With a port, a mask or an interface.
        let v4 = || {
            let end = w.find([':', '/', '%']).unwrap_or(w.len());
            Some((IpAddr::V4(w[..end].parse::<Ipv4Addr>().ok()?), w[end..].to_string()))
        };
        let v6 = || {
            let end = w.find(['/', '%']).unwrap_or(w.len());
            Some((IpAddr::V6(w[..end].parse::<Ipv6Addr>().ok()?), w[end..].to_string()))
        };
        if let Some((ip, rest)) = v4().or_else(v6) {
            return Some(if shared(ip) { w.into() } else { format!("{}{rest}", self.alias("address", &ip.to_string())) });
        }
        let part = |n: usize, sep: char| w.split(sep).count() == n && w.split(sep).all(|p| p.len() == 2 && p.bytes().all(|b| b.is_ascii_hexdigit()));
        (part(6, ':') || part(6, '-')).then(|| self.alias("mac", w))
    }

    /// The text without what says whose it is, and how many of each kind there were.
    pub fn hide(mut self, text: &str) -> (String, Value) {
        let mut out = String::with_capacity(text.len());
        let mut lines = Lines::default();
        let text: String = text.lines().filter_map(|l| lines.next(l)).map(|l| l + "\n").collect();
        // First what has punctuation inside.
        for (w, is_word) in pieces(&text, |c| !c.is_whitespace() && !"\"'`,;()[]{}<>=|".contains(c)) {
            if !is_word {
                out += w;
                continue;
            }
            let bare = w.trim_end_matches(['.', ':']);
            let end = &w[bare.len()..];
            let hidden = self.address(bare).or_else(|| self.host(bare)).or_else(|| self.known.get(&bare.to_lowercase()).cloned()).or_else(|| {
                let (who, host) = bare.split_once('@')?;
                (!who.is_empty() && host.contains('.') && !bare.contains('/')).then(|| self.alias("mail", bare))
            }).or_else(|| {
                let dashes = bare.len() == 36 && bare.split('-').map(str::len).eq([8, 4, 4, 4, 12]);
                dashes.then(|| self.alias("id", bare))
            });
            match hidden {
                Some(h) => out += &format!("{h}{end}"),
                None => out += &self.words(w),
            }
        }
        (out, json!(self.count))
    }

    /// Of a computer that is nobody's in the lists, such as the one of the mail: with dots and without looking like a file.
    fn host(&mut self, w: &str) -> Option<String> {
        const FILES: &str = " bin conf deb device dll efi exe fd gz img iso jpg js json jsonl lock log minisig mount ova part pid png pub py qcow2 raw rs scope service sh slice so sock socket target tar tmp times timer toml txt vars vhd vhdx vmdk xml yaml yml zst ";
        let (name, port) = w.split_once(':').map_or((w, None), |(n, p)| (n, Some(p)));
        if port.is_some_and(|p| p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit())) { return None }
        let alias = if let Some(a) = self.known.get(&name.to_lowercase()) { a.clone() } else {
            let parts: Vec<&str> = name.split('.').collect();
            let good = parts.len() > 1 && parts.iter().all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'));
            let last = parts[parts.len() - 1].to_lowercase();
            if !good || last.len() < 2 || !last.bytes().all(|b| b.is_ascii_alphabetic()) || FILES.contains(&format!(" {last} ")) { return None }
            self.alias("host", name)
        };
        Some(port.map_or(alias.clone(), |p| format!("{alias}:{p}")))
    }

    /// Addresses of a URL, folders of people and names inside a longer word.
    fn words(&mut self, w: &str) -> String {
        let mut out = String::new();
        let mut before = [String::new(), String::new()];
        for (p, is_word) in pieces(w, |c| !"/\\@".contains(c)) {
            if !is_word {
                out += p;
                continue;
            }
            let lower = p.to_lowercase();
            let home = ["home", "users"].contains(&before[1].as_str()) && !["", "oxhive"].contains(&lower.as_str());
            out += &if home {
                self.alias("user", p)
            } else if let Some(a) = self.address(p).or_else(|| self.host(p.trim_end_matches(':'))).or_else(|| self.known.get(&lower).cloned()) {
                a
            } else {
                let known = &self.known;
                pieces(p, |c| c.is_alphanumeric() || c == '-' || c == '_').into_iter().map(|(x, _)| known.get(&x.to_lowercase()).cloned().unwrap_or_else(|| {
                    pieces(x, char::is_alphanumeric).into_iter().map(|(y, _)| known.get(&y.to_lowercase()).map_or(y, String::as_str)).collect()
                })).collect::<String>()
            };
            before = [std::mem::take(&mut before[1]), lower];
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_secret_is_ever_shown() {
        for (line, want) in [
            ("First start. User: admin  Password: Xy7kPq2m", "First start. User: admin  Password: (hidden)"),
            ("password=abc next", "password=(hidden) next"),
            (r#"{"token": "abc", "name": "x"}"#, r#"{"token": "(hidden)", "name": "x"}"#),
            (r#"{"token":"abc","name":"x"}"#, r#"{"token":"(hidden)","name":"x"}"#),
            (r#"{"token" : "abc" , "name": "x"}"#, r#"{"token" : "(hidden)" , "name": "x"}"#),
            (r#"{"token": 12345, "name": "x"}"#, r#"{"token": (hidden), "name": "x"}"#),
            (r#"said {\"token\": \"a b\", \"name\": \"x\"}"#, r#"said {\"token\": \"(hidden)\", \"name\": \"x\"}"#),
            (r#"{"a_secret":"1","access_token":"2","apiKey":"3","n":4}"#, r#"{"a_secret":"(hidden)","access_token":"(hidden)","apiKey":"(hidden)","n":4}"#),
            ("sent with bearer abcdef", "sent with bearer (hidden)"),
            ("https://ana:pw@example.com/x failed", "https://(hidden)@example.com/x failed"),
            ("https://example.com/a?token=abc&n=1", "https://example.com/a?token=(hidden)&n=1"),
            ("token:abc", "token:(hidden)"),
            ("run --password hunter --name x", "run --password (hidden) --name x"),
            ("oxh_12345 was refused", "(hidden) was refused"),
            ("key 0123456789abcdef0123456789abcdef.", "key (hidden)."),
            ("-----BEGIN PRIVATE KEY-----", "(hidden)"),
        ] {
            assert_eq!(secrets(line), want);
        }
        // What only talks about them stays, or the log could not be read.
        for same in ["Password changed; the API tokens of ana are revoked.", "the token of the alerts module is damaged", "Warning: machine 100: no space", "/var/lib/oxhive/vms/100/disk-0.qcow2", "a  b\tc",
            "http://127.0.0.1:8080/a@b", "the basic settings", "-machine q35,accel=kvm -device virtio-net-pci,netdev=net0", "Token:", "ñ password"] {
            assert_eq!(secrets(same), same);
        }
    }

    /// Every way of writing it, with a value that cannot be mistaken for anything else.
    #[test]
    fn whatever_the_way_it_is_written() {
        let names = ["password", "Passphrase", "PASSWD", "client_secret", "x-api-key", "access_token", "tokens", "Set-Cookie", "Authorization", "private_key", "smtpPassword", "credentials"];
        let ways = ["K=V", "K = V", "K:V", "K: V", "K : V", "K :\tV", "K => V", "K='V'", "K: \"V", "K: 'V", "K=\"V", r#"{"K":"V"}"#, r#"{"K" : "V"}"#, r#"{"K": ["x", "V"]}"#, r#"{"K": {"a": "V"}}"#, r#"{\"K\":\"V\"}"#, r#"{\\\"K\\\": \\\"V\\\"}"#,
            r#"{"K": "a\"V"}"#, r#"{"K": "a\\\"V"}"#, r#"{"K": "a, V"}"#, r#"K: Some("V")"#, r#"K: Some("a V")"#, "[\"K\"]=V", "--K V1", "--K=V", "K \"V\"", "K 'V'", "a K=x K=V b", "{'K': 'V'}", "&K=V&", "`K`: `V`", "é K: V", "K: ñV"];
        for way in ways {
            for name in names {
                let line = way.replace('K', name).replace('V', "hunter");
                assert!(!secrets(&line).contains("hunter"), "{line} is shown as {}", secrets(&line));
                // Cut at any place, as a long line is.
                for (end, _) in line.char_indices() {
                    let cut = &line[..end];
                    if cut.contains("hunt") { assert!(!secrets(cut).contains("hunt"), "{cut} is shown as {}", secrets(cut)) }
                }
            }
        }
        for line in ["Authorization: Bearer hunter", "authorization: Basic aHVudGVy hunter", "curl -H \"Authorization: Bearer hunter\" x", "Cookie: a=1; session=hunter", "Password: one two hunter", "bearer \"hunter\"",
            "https://ana:hunter@example.com", "https://hunter@example.com/a@b", "postgres://ana:a/hunter@example.com/db", "https://ana:a@hunter@example.com", "\"smtp://ana:hunter@mail.example.com:25\"", "https://example.com/?access_token=hunter"] {
            assert!(!secrets(line).contains("hunter"), "{line} is shown as {}", secrets(line));
        }
        for random in ["dGhpcyBpcyBhIGtleSB0aGF0IG5vYm9keSBzaG91bGQgc2VlIDEyMzQ=", "b3Bl/bnNzaC1rZXktdjEAAAAABG5vbmUAAAAEbm9uZQAAAAAAAAABAAAAMwAA+c3NoLW", "oxh_abc", "0123456789abcdef0123456789abcdef"] {
            for line in [random.to_string(), format!("got {random}, no"), format!("\"{random}\""), format!("x={random}")] {
                assert!(!secrets(&line).contains(random), "{line} is shown as {}", secrets(&line));
            }
        }
    }

    #[test]
    fn no_line_breaks_it() {
        // Pieces of what it looks for, in every order of three.
        let parts = ["token", ":", "=", " ", "\"", "\\", "://", "@", "ñ", "'", "bearer", "-----BEGIN", "[", "a1"];
        for a in parts {
            for b in parts {
                for c in parts {
                    for d in ["", "\\\"", "é", "password: "] {
                        secrets(&format!("{a}{b}{c}{d}"));
                        secrets(&format!("{d}{a}{b}{c}"));
                    }
                }
            }
        }
    }

    fn names() -> Names {
        let mut n = Names::default();
        n.add("node", ["hive1".to_string(), "hive1.example.com".into()]);
        n.add("user", ["ana".to_string(), "admin".into()]);
        n.add_numbered("machine", [(100, "web".to_string()), (101, "data base".into())]);
        n
    }

    #[test]
    fn a_report_does_not_say_whose_it_is() {
        let text = "ana: start (machine 100), done\nAna@hive1 from 192.0.2.7:51000 and 192.0.2.7, not 192.0.2.8/24\n[2001:db8::1]:443 or fe80::1%eth0\nMAC 52:54:00:AA:bb:01 again 52:54:00:aa:BB:01\n\
            mail to eve.long@example.com.\n/home/eve/x C:\\Users\\Eve\\y /home/oxhive/z\nhttps://hive1.example.com:8443/a http://127.0.0.1:8080 0.0.0.0:80\nmail.other.example.net:25 and nas.example.org. in vm.log\nid 01234567-89ab-cdef-0123-456789abcdef\nweb: website oxhive-web admin";
        let (out, count) = names().hide(text);
        for private in ["ana", "Ana", "hive1", "192.0.2", "2001", "fe80", "52:54", "eve", "Eve", "example.com", "89ab", "example", "web:", "oxhive-web"] {
            assert!(!out.contains(private), "{private} in\n{out}");
        }
        // The same thing has the same name, and what is of nobody stays.
        let lines: Vec<&str> = out.lines().collect();
        assert_eq!(lines[0], "user-1: start (machine 100), done");
        assert_eq!(lines[1], "user-1@node-1 from address-1:51000 and address-1, not address-2/24");
        assert_eq!(lines[3], "MAC mac-1 again mac-1");
        assert_eq!(lines[5], "/home/user-2/x C:\\Users\\user-2\\y /home/oxhive/z");
        assert!(lines[6].contains("127.0.0.1:8080 0.0.0.0:80"), "{}", lines[6]);
        assert!(lines[6].starts_with("https://node-2:8443/a "), "{}", lines[6]);
        assert_eq!(lines[7], "host-1:25 and host-2. in vm.log");
        assert_eq!(lines[9], "machine-100: website oxhive-machine-100 admin");
        assert_eq!(count["address"], 4);
    }

    #[test]
    fn a_key_of_several_lines_is_hidden_whole() {
        let (out, _) = names().hide("a\n-----BEGIN X-----\nabc\ndef\n-----END X-----\nb");
        assert_eq!(out, "a\n(hidden)\nb\n");
    }
}
