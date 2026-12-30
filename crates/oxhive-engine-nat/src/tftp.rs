// Public: RFC 1350, RFC 2347, RFC 2348, RFC 2349, RFC 1123
//! Files for a guest that starts from the net. They are only read, from the folder that the administrator says and what is in it; a link there goes where it goes, because the administrator put it.
use std::ffi::OsStr;
use std::fs::File;
use std::net::SocketAddr;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{FileExt, OpenOptionsExt};
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, Instant};

const MANY: usize = 64;
/// The greatest that goes in a packet without being cut.
const MOST: u64 = 1428;
const WAIT: Duration = Duration::from_secs(1);
const TRIES: u8 = 6;

/// The guest, and the address that it asked.
pub type Who = (SocketAddr, SocketAddr);

struct Session {
    who: Who,
    file: File,
    size: usize,
    /// The one whose answer is waited for, and what was sent with it.
    block: u64,
    sent: Vec<u8>,
    last: bool,
    at: Instant,
    tries: u8,
}

#[derive(Default)]
pub struct Tftp(Vec<Session>);

fn error(code: u8, text: &str) -> Option<Vec<u8>> {
    Some([&[0, 5, 0, code][..], text.as_bytes(), &[0]].concat())
}
fn denied() -> Option<Vec<u8>> {
    error(2, "Access violation")
}
fn unread() -> Option<Vec<u8>> {
    error(0, "The file cannot be read")
}

/// The file inside of the folder. `None` for a name that would go out of it.
fn inside(root: &Path, name: &[u8]) -> Option<PathBuf> {
    let mut path = root.to_path_buf();
    let mut some = false;
    for part in Path::new(OsStr::from_bytes(name)).components() {
        match part {
            Component::Normal(p) => {
                path.push(p);
                some = true;
            }
            Component::RootDir | Component::CurDir => {}
            _ => return None,
        }
    }
    some.then_some(path)
}
/// Only a file: one that is something else could wait for ever.
fn open(path: &Path) -> Option<(File, u64)> {
    let file = File::options().read(true).custom_flags(rustix::fs::OFlags::NONBLOCK.bits() as i32).open(path).ok()?;
    let about = file.metadata().ok().filter(|m| m.is_file())?;
    Some((file, about.len()))
}

impl Session {
    fn next(&mut self, now: Instant) -> Option<Vec<u8>> {
        self.block += 1;
        let mut b = vec![0; 4 + self.size];
        b[1] = 3;
        // After 65535 it goes on with 0, as all do.
        b[2..4].copy_from_slice(&(self.block as u16).to_be_bytes());
        let (mut n, from) = (0, (self.block - 1) * self.size as u64);
        while n < self.size {
            match self.file.read_at(&mut b[4 + n..], from + n as u64) {
                Ok(0) => break,
                Ok(more) => n += more,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(_) => return None,
            }
        }
        b.truncate(4 + n);
        (self.last, self.at, self.tries) = (n < self.size, now + WAIT, 0);
        self.sent.clone_from(&b);
        Some(b)
    }
}

impl Tftp {
    /// The answer to what the guest says.
    pub fn hear(&mut self, root: Option<&Path>, who: Who, b: &[u8], now: Instant) -> Option<Vec<u8>> {
        let (op, rest) = b.split_at_checked(2)?;
        let mine = self.0.iter().position(|s| s.who == who);
        match op {
            [0, 1] => {
                if let Some(n) = mine {
                    self.0.remove(n);
                }
                self.begin(root, who, rest, now)
            }
            [0, 2] => denied(),
            [0, 4] => {
                let n = mine?;
                let s = &mut self.0[n];
                // One that is said twice is not answered twice: it would go on so to the end (RFC 1123, 4.2.3.1).
                if crate::wire::word(rest, 0)? != s.block as u16 {
                    return None;
                }
                if s.last {
                    self.0.remove(n);
                    return None;
                }
                s.next(now).or_else(|| {
                    self.0.remove(n);
                    unread()
                })
            }
            [0, 5] => {
                self.0.remove(mine?);
                None
            }
            _ => None,
        }
    }
    fn begin(&mut self, root: Option<&Path>, who: Who, b: &[u8], now: Instant) -> Option<Vec<u8>> {
        let mut words = b.split(|c| *c == 0);
        let (Some(name), Some(mode), Some(root)) = (words.next(), words.next(), root) else { return denied() };
        if b.last() != Some(&0) || name.len() > 511 {
            return denied();
        }
        if !mode.eq_ignore_ascii_case(b"octet") {
            return error(4, "Unsupported transfer mode");
        }
        let Some(path) = inside(root, name) else { return denied() };
        let Some((file, len)) = open(&path) else { return error(1, "File not found") };
        let mut s = Session { who, file, size: 512, block: 0, sent: Vec::new(), last: false, at: now + WAIT, tries: 0 };
        let (mut size, mut whole) = (None, false);
        // The last word is what is after the last zero: nothing.
        let mut words = words.take_while(|w| !w.is_empty());
        while let Some(option) = words.next() {
            let Some(value) = words.next() else { return denied() };
            match std::str::from_utf8(value).ok().and_then(|v| v.parse::<u64>().ok()) {
                Some(n @ 8..) if option.eq_ignore_ascii_case(b"blksize") => size = Some(n.min(MOST)),
                Some(_) if option.eq_ignore_ascii_case(b"tsize") => whole = true,
                _ => {}
            }
        }
        let out = if size.is_some() || whole {
            let mut said = vec![0, 6];
            for (name, n) in [("blksize", size), ("tsize", whole.then_some(len))] {
                if let Some(n) = n {
                    said.extend(format!("{name}\0{n}\0").as_bytes());
                }
            }
            s.size = size.unwrap_or(512) as usize;
            s.sent.clone_from(&said);
            said
        } else {
            let Some(first) = s.next(now) else { return unread() };
            first
        };
        if self.0.len() >= MANY {
            self.0.remove(0);
        }
        self.0.push(s);
        Some(out)
    }

    /// When somebody has to be told again.
    pub fn at(&self) -> Option<Instant> {
        self.0.iter().map(|s| s.at).min()
    }
    /// What did not have an answer goes again: whose it is, and what.
    pub fn late(&mut self, now: Instant) -> Vec<(Who, Vec<u8>)> {
        self.0.retain(|s| s.at > now || s.tries < TRIES);
        let mut out = Vec::new();
        for s in self.0.iter_mut().filter(|s| s.at <= now) {
            s.tries += 1;
            s.at = now + WAIT * (1 << s.tries.min(4));
            out.push((s.who, s.sent.clone()));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ask(words: &[&str]) -> Vec<u8> {
        words.iter().fold(vec![0, 1], |b, w| [&b[..], w.as_bytes(), &[0]].concat())
    }
    fn who(port: u16) -> Who {
        (([10, 0, 2, 15], port).into(), ([10, 0, 2, 2], 69).into())
    }

    #[test]
    fn a_file_whole_and_what_is_denied() {
        let root = std::env::temp_dir().join(format!("oxhive-tftp-{}", std::process::id()));
        std::fs::create_dir_all(root.join("sub")).unwrap();
        let data: Vec<u8> = (0..3000).map(|n| (n / 7) as u8).collect();
        std::fs::write(root.join("big"), &data).unwrap();
        std::fs::write(root.join("sub/exact"), &data[..512]).unwrap();
        let (mut t, now) = (Tftp::default(), Instant::now());
        let mut hear = |port, b: &[u8], now| t.hear(Some(&root), who(port), b, now);
        assert_eq!(hear(1, &ask(&["/big", "octet", "blksize", "1000", "tsize", "0", "other", "1"]), now).unwrap(), b"\0\x06blksize\x001000\0tsize\x003000\0");
        let mut got = Vec::new();
        for n in 0..4u16 {
            let ack = [&[0, 4][..], &n.to_be_bytes()].concat();
            let b = hear(1, &ack, now).unwrap();
            assert_eq!(b[..4], [0, 3, 0, n as u8 + 1]);
            assert_eq!(hear(1, &ack, now), None, "the same twice");
            got.extend(&b[4..]);
        }
        assert_eq!((got, hear(1, &[0, 4, 0, 4], now), hear(1, &[0, 4, 0, 4], now)), (data.clone(), None, None));
        // One that ends just so has an empty one after.
        assert_eq!(hear(2, &ask(&["sub/exact", "OCTET"]), now).unwrap().len(), 516);
        assert_eq!(hear(2, &[0, 4, 0, 1], now).unwrap(), [0, 3, 0, 2]);
        for (words, code) in [(&["../x", "octet"][..], 2), (&["sub/../../x", "octet"], 2), (&["", "octet"], 2), (&["none", "octet"], 1), (&["sub", "octet"], 1), (&["big", "netascii"], 4), (&["big", "octet", "blksize"], 2), (&["big"], 4)] {
            assert_eq!(hear(3, &ask(words), now).unwrap()[..4], [0, 5, 0, code], "{words:?}");
        }
        assert_eq!(hear(3, b"\0\x01big\0octet", now).unwrap()[3], 2);
        assert_eq!((hear(3, &[0], now), hear(3, &[0, 9, 1], now), hear(3, &[0, 4, 0, 0], now)), (None, None, None));
        // Without an answer it goes again, and not for ever.
        let first = hear(4, &ask(&["big", "octet"]), now).unwrap();
        assert_eq!(hear(2, &[0, 5, 0, 0], now), None);
        let (mut now, mut times) = (now, 0);
        while let Some(at) = t.at() {
            now = at;
            for (whose, b) in t.late(now) {
                assert_eq!((whose, &b), (who(4), &first));
                times += 1;
            }
        }
        assert_eq!(times, usize::from(TRIES));
        assert_eq!(t.hear(None, who(5), &ask(&["big", "octet"]), now).unwrap()[3], 2);
        std::fs::remove_dir_all(&root).unwrap();
    }
}
