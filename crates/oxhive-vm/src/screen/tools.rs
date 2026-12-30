//! The tools that Linux and Windows guests already have for this (spice-vdagent), over a port of
//! their own. QEMU has an agent for them that does not let the machine move to another node, so
//! their messages are read and written here.
//!
//! What comes is from the guest: a text is only taken when somebody asked for it, and nothing
//! larger than what is expected is kept.

use anyhow::{Result, ensure};
use tokio::io::{AsyncRead, AsyncReadExt};

/// Name of its connection in QEMU.
pub const CHARDEV: &str = "tools";
pub const MAX_TEXT: usize = 1 << 20;
/// Of a file, in each message.
pub const MAX_PIECE: usize = 64 << 10;
/// Files that are said of an Android.
const MAX_LIST: usize = 200;
const MAX_CHUNK: usize = 2048;
const HEAD: usize = 20;
/// Of each chunk that the guest sends.
pub const MAX_SAID: usize = 64 << 10;

const MONITORS: u32 = 2;
const CLIPBOARD: u32 = 4;
const ANNOUNCE: u32 = 6;
const GRAB: u32 = 7;
const REQUEST: u32 = 8;
const RELEASE: u32 = 9;
const FILE_START: u32 = 10;
const FILE_STATUS: u32 = 11;
const FILE_DATA: u32 = 12;
const GONE: u32 = 13;
const MAX_CLIPBOARD: u32 = 14;
/// Only with the hands of an Android, which are ours (packaging/phone).
const BUTTON: u32 = 1001;
const WRITE: u32 = 1002;
const TURN: u32 = 1003;
const OFF: u32 = 1004;
const TOUCH: u32 = 1005;
const SCROLL: u32 = 1006;
const FILES: u32 = 1007;
const PIECE: u32 = 1008;
const TURNED: u32 = 1010;
const THERE: u32 = 1011;
const HERE: u32 = 1012;

const TEXT: u32 = 1;
/// Monitors, replies, clipboard on demand, choice of clipboard and its largest size.
const OURS: u32 = 1 << 1 | 1 << 2 | 1 << 5 | 1 << 6 | 1 << 10;

#[derive(Debug, PartialEq)]
pub enum Heard {
    /// It is there. `asks` if it wants to know what we can do.
    Here { caps: Caps, asks: bool },
    /// Something was copied inside, and whether it is text.
    Copied(bool),
    /// It lost what it had.
    Emptied,
    /// Somebody pastes inside, and wants what we have.
    Pastes { text: bool },
    Text(String),
    /// About the file that is being sent to it.
    File { id: u32, now: FileNow },
    /// How many quarters of a turn an Android is drawn with.
    Turned(u8),
    /// The files that an Android has in its downloads: name and size.
    Files(Vec<(String, u64)>),
    /// A piece of one of them, if it is still there.
    Piece(Option<Piece>),
}

/// How long the whole file is, where this begins, and what it has.
#[derive(Debug, PartialEq)]
pub struct Piece {
    pub size: u64,
    pub at: u64,
    pub data: Vec<u8>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum FileNow {
    Wanted,
    Saved,
    Refused(&'static str),
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Caps {
    selection: bool,
    crlf: bool,
    pub monitors: bool,
    /// It takes files.
    pub files: bool,
}

impl Caps {
    fn read(b: &[u8]) -> Self {
        let w = b.get(..4).map_or(0, word);
        Self { selection: w >> 6 & 1 == 1, crlf: w >> 9 & 1 == 1, monitors: w >> 1 & 1 == 1, files: b.len() >= 4 && w >> 13 & 1 == 0 }
    }
}

fn word(b: &[u8]) -> u32 {
    u32::from_le_bytes([b[0], b[1], b[2], b[3]])
}

/// Puts together the messages, which come in chunks from two ports at once.
pub struct Reader<R> {
    io: R,
    parts: [Part; 2],
    caps: Caps,
}

#[derive(Default)]
struct Part {
    data: Vec<u8>,
    /// What there is still to come of a message of no interest.
    skip: usize,
}

impl<R: AsyncRead + Unpin> Reader<R> {
    pub fn new(io: R) -> Self {
        Self { io, parts: Default::default(), caps: Caps::default() }
    }

    /// Not to be cancelled halfway.
    pub async fn next(&mut self) -> Result<Option<Heard>> {
        let (port, size) = (self.io.read_u32_le().await?, self.io.read_u32_le().await? as usize);
        ensure!((1..=2).contains(&port) && size <= MAX_SAID, "the tools of the guest say something that is not understood");
        let mut chunk = vec![0; size];
        self.io.read_exact(&mut chunk).await?;
        let p = &mut self.parts[port as usize - 1];
        let gone = p.skip.min(chunk.len());
        p.skip -= gone;
        p.data.extend(&chunk[gone..]);
        if p.data.len() < HEAD {
            return Ok(None);
        }
        let (protocol, kind, length) = (word(&p.data), word(&p.data[4..]), word(&p.data[16..]) as usize);
        ensure!(protocol == 1, "the tools of the guest speak another protocol");
        let known = matches!(kind, CLIPBOARD | ANNOUNCE | GRAB | REQUEST | RELEASE | FILE_STATUS | TURNED | THERE | HERE);
        if !known || length > MAX_TEXT + 8 {
            let here = p.data.len() - HEAD;
            // A message ends where its chunk does.
            p.skip = length.saturating_sub(here);
            p.data = vec![];
            return Ok(None);
        }
        if p.data.len() < HEAD + length {
            return Ok(None);
        }
        let all = std::mem::take(&mut p.data);
        Ok(self.understand(kind, &all[HEAD..HEAD + length]))
    }

    fn understand(&mut self, kind: u32, b: &[u8]) -> Option<Heard> {
        if kind == ANNOUNCE {
            self.caps = Caps::read(b.get(4..)?);
            return Some(Heard::Here { caps: self.caps, asks: word(b) != 0 });
        }
        if kind == TURNED {
            return Some(Heard::Turned((word(b.get(..4)?) & 3) as u8));
        }
        if kind == THERE {
            let all = String::from_utf8_lossy(b);
            // As with those that arrive, no name is taken as it comes.
            let one = |l: &str| l.split_once(' ').and_then(|(size, name)| Some((file_name(name).filter(|n| n == name)?, size.parse().ok()?)));
            return Some(Heard::Files(all.lines().take(MAX_LIST).filter_map(one).collect()));
        }
        if kind == HERE {
            let long = |i: usize| b.get(i..i + 8).map(|b| u64::from_le_bytes(b.try_into().unwrap_or_default()));
            let (size, at) = (long(0)?, long(8)?);
            let data = &b[16..];
            let good = at.checked_add(data.len() as u64).is_some_and(|end| end <= size) && data.len() <= MAX_PIECE && size <= i64::MAX as u64;
            return Some(Heard::Piece(good.then(|| Piece { size, at, data: data.into() })));
        }
        if kind == FILE_STATUS {
            let now = match word(b.get(4..8)?) {
                0 => FileNow::Wanted,
                3 => FileNow::Saved,
                1 => FileNow::Refused("It was cancelled inside"),
                4 => FileNow::Refused("There is no room for it inside"),
                5 => FileNow::Refused("The session inside is locked: unlock it first"),
                6 => FileNow::Refused("Nobody is logged in inside"),
                7 => FileNow::Refused("Its system does not accept files"),
                100 => FileNow::Refused("Android did not install it: it only has code for ARM, and this machine has another processor"),
                101 => FileNow::Refused("Android did not install it: the file is damaged, or is not an application"),
                102 => FileNow::Refused("Android did not install it: a newer version of it is installed"),
                103 => FileNow::Refused("Android did not install it: one with the same name and another signature is installed. Remove that one first"),
                104 => FileNow::Refused("Android did not install it: it is for a newer Android"),
                105 => FileNow::Refused("Android did not install it: it is only one part of an application that comes in several"),
                _ => FileNow::Refused("It could not be written inside"),
            };
            return Some(Heard::File { id: word(b), now });
        }
        let b = if self.caps.selection {
            // The others are what is selected with the mouse, which nobody copied.
            if *b.first()? != 0 {
                return None;
            }
            b.get(4..)?
        } else {
            b
        };
        match kind {
            GRAB => Some(Heard::Copied(b.as_chunks::<4>().0.iter().take(64).any(|t| word(t) == TEXT))),
            RELEASE => Some(Heard::Emptied),
            REQUEST => Some(Heard::Pastes { text: b.len() >= 4 && word(b) == TEXT }),
            _ => {
                let text = (b.len() >= 4 && word(b) == TEXT).then(|| String::from_utf8_lossy(&b[4..]).replace('\0', ""))?;
                Some(Heard::Text(if self.caps.crlf { text.replace("\r\n", "\n") } else { text }))
            }
        }
    }
}

fn message(kind: u32, body: &[u8]) -> Vec<u8> {
    let mut all = Vec::with_capacity(HEAD + body.len());
    all.extend(1u32.to_le_bytes());
    all.extend(kind.to_le_bytes());
    all.extend([0; 8]);
    all.extend((body.len() as u32).to_le_bytes());
    all.extend(body);
    chunks(&all)
}

fn chunks(all: &[u8]) -> Vec<u8> {
    all.chunks(MAX_CHUNK).flat_map(|c| [&1u32.to_le_bytes()[..], &(c.len() as u32).to_le_bytes(), c].concat()).collect()
}

/// The first thing that is said to them.
pub fn announce(ask: bool) -> Vec<u8> {
    let mut m = message(ANNOUNCE, &[(ask as u32).to_le_bytes(), OURS.to_le_bytes()].concat());
    m.extend(message(MAX_CLIPBOARD, &(MAX_TEXT as u32).to_le_bytes()));
    m
}

impl Caps {
    fn clip(self, kind: u32, body: &[u8]) -> Vec<u8> {
        let which: &[u8] = if self.selection { &[0; 4] } else { &[] };
        message(kind, &[which, body].concat())
    }

    /// We have a text for whoever pastes.
    pub fn offer(self) -> Vec<u8> {
        self.clip(GRAB, &TEXT.to_le_bytes())
    }

    /// Asks for what was copied inside.
    pub fn fetch(self) -> Vec<u8> {
        self.clip(REQUEST, &TEXT.to_le_bytes())
    }

    /// `None` when there is not what it wants: without an answer it would wait.
    pub fn give(self, text: Option<&str>) -> Vec<u8> {
        let mut b = (text.is_some() as u32).to_le_bytes().to_vec();
        if let Some(t) = text {
            b.extend(if self.crlf { t.replace("\r\n", "\n").replace('\n', "\r\n") } else { t.into() }.bytes());
        }
        self.clip(CLIPBOARD, &b)
    }
}

/// A name without folders, nor what would write another line in the message.
pub fn file_name(name: &str) -> Option<String> {
    let last = name.rsplit(['/', '\\']).next()?;
    let clean: String = last.chars().filter(|c| !c.is_control() && !"<>:\"|?*".contains(*c)).take(120).collect();
    let clean = clean.trim_matches([' ', '.']);
    (!clean.is_empty()).then(|| clean.into())
}

pub fn file_start(id: u32, name: &str, size: u64) -> Vec<u8> {
    message(FILE_START, &[&id.to_le_bytes()[..], format!("[vdagent-file-xfer]\nname={name}\nsize={size}\n\0").as_bytes()].concat())
}

pub fn file_piece(id: u32, b: &[u8]) -> Vec<u8> {
    message(FILE_DATA, &[&id.to_le_bytes()[..], &(b.len() as u64).to_le_bytes(), b].concat())
}

pub fn file_stop(id: u32) -> Vec<u8> {
    message(FILE_STATUS, &[id.to_le_bytes(), 1u32.to_le_bytes()].concat())
}

/// The number that Android gives to a button.
pub fn button(code: u32) -> Vec<u8> {
    message(BUTTON, &code.to_le_bytes())
}

/// Typed as it is, whatever keyboard it believes to have.
pub fn write(text: &str) -> Vec<u8> {
    message(WRITE, text.as_bytes())
}

/// Quarters of a turn.
pub fn turn(to: u8) -> Vec<u8> {
    message(TURN, &u32::from(to & 3).to_le_bytes())
}

/// All the fingers that are on the screen: how many, and of each one its number and where it is, from 0 to 65535 on
/// each side of the screen as it is seen. Before them, when it was, in milliseconds of a clock of ours. With no fingers, not even
/// how many, it only says that clock.
pub fn touch(at: i64, fingers: &[u8]) -> Vec<u8> {
    message(TOUCH, &[&at.to_le_bytes()[..], fingers].concat())
}

/// The wheel: where, and how much to the right and up, in parts of 256 of a notch.
pub fn scroll(x: u16, y: u16, right: i16, up: i16) -> Vec<u8> {
    message(SCROLL, &[x.to_le_bytes(), y.to_le_bytes(), right.to_le_bytes(), up.to_le_bytes()].concat())
}

/// Asks which files there are in its downloads.
pub fn files() -> Vec<u8> {
    message(FILES, &[])
}

/// Asks for a piece of one of them. The next one is asked for when it has come: what it says is lost if nobody reads it.
pub fn piece(name: &str, at: u64) -> Vec<u8> {
    message(PIECE, &[&at.to_le_bytes()[..], name.as_bytes()].concat())
}

pub fn off() -> Vec<u8> {
    message(OFF, &[])
}

/// For desktops that do not follow the video card by themselves.
pub fn monitors(w: u16, h: u16) -> Vec<u8> {
    message(MONITORS, &[1, 0, h as u32, w as u32, 32, 0, 0].iter().flat_map(|v: &u32| v.to_le_bytes()).collect::<Vec<_>>())
}

/// Nobody looks any more: what we offered is no longer there.
pub fn goodbye() -> Vec<u8> {
    message(GONE, &[])
}

/// Of the message that begins there, with its header.
pub fn length(begins: &[u8]) -> usize {
    begins.get(16..HEAD).map_or(0, |b| HEAD + word(b) as usize)
}

/// Whether the guest begins to say what it can do. Each time that somebody asks, it does.
pub fn is_greeting(chunk: &[u8]) -> bool {
    chunk.len() > HEAD && word(chunk) == 1 && word(&chunk[4..]) == ANNOUNCE && length(chunk) == chunk.len()
}

/// For a message that was left halfway: this much of nothing.
pub fn filler(left: usize) -> Vec<u8> {
    chunks(&vec![0; left])
}

#[cfg(test)]
pub mod tests {
    use super::*;

    pub fn caps() -> Caps {
        Caps { selection: true, ..Default::default() }
    }

    pub fn here(selection: bool, crlf: bool) -> Vec<u8> {
        message(ANNOUNCE, &[1u32.to_le_bytes(), (1 << 1 | (selection as u32) << 6 | (crlf as u32) << 9).to_le_bytes()].concat())
    }

    pub fn status(id: u32, result: u32) -> Vec<u8> {
        message(FILE_STATUS, &[id.to_le_bytes(), result.to_le_bytes()].concat())
    }

    pub fn there(text: &str) -> Vec<u8> {
        message(THERE, text.as_bytes())
    }

    pub fn here_is(size: u64, at: u64, data: &[u8]) -> Vec<u8> {
        message(HERE, &[&size.to_le_bytes()[..], &at.to_le_bytes(), data].concat())
    }

    #[tokio::test]
    async fn what_an_android_says_of_its_files_is_not_believed() {
        let said = [there("12 a.txt\n5 ../b\nx c\n7 letra ñ.bin\n"), here_is(10, 4, b"abc"), here_is(6, 4, b"abc"), here_is(u64::MAX, u64::MAX, b"a"), here_is(u64::MAX, 0, b"")].concat();
        let (heard, _) = all(&said).await;
        let good = Piece { size: 10, at: 4, data: b"abc".to_vec() };
        assert_eq!(heard, [Heard::Files(vec![("a.txt".into(), 12), ("letra ñ.bin".into(), 7)]), Heard::Piece(Some(good)), Heard::Piece(None), Heard::Piece(None), Heard::Piece(None)]);
    }

    pub fn turned(to: u32) -> Vec<u8> {
        message(TURNED, &to.to_le_bytes())
    }

    async fn all(b: &[u8]) -> (Vec<Heard>, String) {
        let (mut r, mut out) = (Reader::new(b), vec![]);
        loop {
            match r.next().await {
                Ok(h) => out.extend(h),
                Err(e) => return (out, e.to_string()),
            }
        }
    }

    #[tokio::test]
    async fn a_text_goes_and_comes_whole() {
        let long = "añ€\n".repeat(5000);
        for (selection, crlf) in [(true, false), (true, true), (false, false)] {
            let caps = Caps { selection, crlf, monitors: true, files: true };
            let mut b = here(selection, crlf);
            b.extend([caps.offer(), caps.fetch(), caps.give(Some(&long)), caps.give(None), caps.clip(RELEASE, &[])].concat());
            let (heard, _) = all(&b).await;
            assert_eq!(heard, [Heard::Here { caps, asks: true }, Heard::Copied(true), Heard::Pastes { text: true }, Heard::Text(long.clone()), Heard::Emptied]);
        }
        let caps = Caps { crlf: true, ..Default::default() };
        assert!(caps.give(Some("a\nb\r\nc")).ends_with(b"a\r\nb\r\nc"));
    }

    #[tokio::test]
    async fn names_of_files_lead_nowhere() {
        assert_eq!(file_name("C:\\x\\..\\a b.txt").as_deref(), Some("a b.txt"));
        assert_eq!(file_name("../../.bashrc").as_deref(), Some("bashrc"));
        assert_eq!(file_name("a\nsize=9\0.sh").as_deref(), Some("asize=9.sh"));
        assert_eq!((file_name(".."), file_name("x/"), file_name("\n")), (None, None, None));
        let mut b = here(true, false);
        b.extend(message(FILE_STATUS, &[7u32.to_le_bytes(), 0u32.to_le_bytes()].concat()));
        b.extend(message(FILE_STATUS, &[7u32.to_le_bytes(), 4u32.to_le_bytes(), 9u32.to_le_bytes()].concat()));
        let (heard, _) = all(&b).await;
        assert_eq!(heard[1], Heard::File { id: 7, now: FileNow::Wanted });
        assert!(matches!(heard[2], Heard::File { id: 7, now: FileNow::Refused(_) }));
    }

    #[tokio::test]
    async fn what_is_selected_with_the_mouse_is_not_copied() {
        let mut b = here(true, false);
        b.extend(message(GRAB, &[1, 0, 0, 0, 1, 0, 0, 0]));
        b.extend(message(GRAB, &[0, 0, 0, 0, 2, 0, 0, 0]));
        assert_eq!(all(&b).await.0[1..], [Heard::Copied(false)]);
    }

    #[tokio::test]
    async fn what_is_too_long_or_unknown_is_not_kept() {
        let mut b = message(CLIPBOARD, &vec![b'x'; MAX_TEXT + 100]);
        b.extend(message(99, &[7; 5000]));
        b.extend(here(true, true));
        let (heard, _) = all(&b).await;
        assert_eq!(heard.len(), 1);
        // It says 4 GiB and sends little.
        let mut b = message(CLIPBOARD, &[1; 100]);
        b[24..28].copy_from_slice(&u32::MAX.to_le_bytes());
        let mut r = Reader::new(&b[..]);
        assert_eq!(r.next().await.unwrap(), None);
        assert_eq!(r.parts[0].data.capacity(), 0);
        for bad in [[3u32, 4], [0, 4], [1, 1 << 20]] {
            let b: Vec<u8> = bad.iter().flat_map(|v| v.to_le_bytes()).chain([0; 64]).collect();
            assert!(all(&b).await.1.contains("not understood"));
        }
    }

    #[tokio::test]
    async fn survives_noise() {
        let caps = Caps { selection: true, crlf: true, monitors: true, files: true };
        let good = [here(true, true), caps.offer(), caps.give(Some("hello")), caps.fetch()].concat();
        let mut x = 7u32;
        let mut next = move || { x ^= x << 13; x ^= x >> 17; x ^= x << 5; x };
        for _ in 0..20_000 {
            let mut b = good.clone();
            for _ in 0..next() % 6 {
                let at = next() as usize % b.len();
                b[at] = next() as u8;
            }
            b.truncate(next() as usize % (b.len() + 1));
            all(&b).await;
        }
    }
}
