// Own
//! What each command says, understood but not done: nothing here touches a disk.

use super::getopt::Options;
use super::number::{plain, size};
use super::table::{Entry, find};
use crate::file::Cache;
use crate::node::Preallocation;

/// The largest request: 2^31 bytes less one sector.
pub const LARGEST: u64 = (1 << 31) - 512;
const SECTOR: u64 = 512;
/// What is written when nothing is said.
const PATTERN: u8 = 0xcd;

/// How a transfer is told.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Tell {
    /// One line for a program to read.
    pub compact: bool,
    pub quiet: bool,
    /// Also what was read.
    pub dump: bool,
}

/// All those bytes of what was read have to be `byte`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Expect {
    pub byte: u8,
    pub from: u64,
    pub len: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Read {
    pub at: u64,
    pub len: u64,
    pub expect: Option<Expect>,
    /// The state of the machine and not the disk.
    pub state: bool,
    /// In pieces, which only changes how a failure is told.
    pub pieces: bool,
    pub tell: Tell,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum What {
    Byte(u8),
    /// What that file has, again and again.
    File(String),
    Zeros { unmap: bool, fast: bool },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Write {
    pub at: u64,
    pub len: u64,
    pub what: What,
    /// On the drive when it is answered.
    pub kept: bool,
    pub compressed: bool,
    pub state: bool,
    pub pieces: bool,
    pub tell: Tell,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Discard {
    pub at: u64,
    pub len: u64,
    pub tell: Tell,
}

/// How a disk is to be opened, from the options of the program or of `open`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Opening {
    pub name: Option<String>,
    pub format: Option<String>,
    /// Lists of options, one after another.
    pub options: Vec<String>,
    pub read_only: bool,
    pub snapshot: bool,
    pub copy_on_read: bool,
    pub share: bool,
    pub native: bool,
    pub cache: Cache,
    pub unmap: bool,
}

impl Default for Opening {
    fn default() -> Self {
        Self {
            name: None,
            format: None,
            options: vec![],
            read_only: false,
            snapshot: false,
            copy_on_read: false,
            share: false,
            native: false,
            cache: Cache::Writethrough,
            unmap: true,
        }
    }
}

impl Opening {
    /// An option that the program and `open` share. No: it is none of them.
    pub fn take(&mut self, letter: char, value: &str) -> Result<bool, Refusal> {
        let invalid = |what| Refusal::Error(format!("Invalid {what} option: {value}"));
        match letter {
            'r' => self.read_only = true,
            's' => self.snapshot = true,
            'C' => self.copy_on_read = true,
            'U' => self.share = true,
            'k' => self.native = true,
            'n' => self.cache = Cache::None,
            't' => self.cache = Cache::parse(value).ok_or_else(|| invalid("cache"))?,
            'i' => match value {
                "threads" | "io_uring" => self.native = false,
                "native" => self.native = true,
                _ => return Err(invalid("aio")),
            },
            'd' => match value {
                "ignore" | "off" => self.unmap = false,
                "unmap" | "on" => self.unmap = true,
                _ => return Err(invalid("discard")),
            },
            _ => return Ok(false),
        }
        Ok(true)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Change {
    pub write: Option<bool>,
    pub cache: Option<Cache>,
    pub options: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Zone {
    Open,
    Close,
    Finish,
    Reset,
}

impl Zone {
    pub fn name(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Close => "close",
            Self::Finish => "finish",
            Self::Reset => "reset",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    Abort,
    /// Waits for what was sent.
    Settle,
    SendRead(Read),
    SendWrite(Write),
    SendDiscard(Discard),
    /// Only counts in the statistics.
    Inject(&'static str),
    Allocated { at: u64, len: u64 },
    Break { event: String, tag: String },
    WaitBreak(String),
    Resume(String),
    RemoveBreak(String),
    Close,
    Discard(Discard),
    Flush,
    Help(Option<String>),
    Info,
    Length,
    Map,
    Open(Opening),
    Quit,
    Read(Read),
    Reopen(Change),
    Signal(i32),
    Sleep(u64),
    Truncate { len: u64, preallocation: Preallocation },
    Write(Write),
    ZoneReport { at: u64, zones: u64 },
    Zone { what: Zone, at: u64, len: u64 },
    ZoneAppend { at: u64, len: u64, tell: bool },
}

/// Why a command is not done, and where it is said.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// On standard output.
    Said(String),
    /// On standard error, as it is.
    Plain(String),
    /// On standard error, with the name of the program.
    Error(String),
    /// Its line of use on standard output, perhaps with what the reader of options complained of on standard error.
    Use(Option<String>),
}

pub type Understood = Result<Command, Refusal>;

/// Gives each option to `take`, and leaves the other words.
fn options<'a>(entry: &Entry, words: &'a [&'a str], mut take: impl FnMut(char, &'a str) -> Result<(), Refusal>) -> Result<Vec<&'a str>, Refusal> {
    let mut options = Options::new(words, entry.letters, &[]);
    while let Some(option) = options.next() {
        let (letter, value) = option.map_err(|e| Refusal::Use(Some(e)))?;
        take(letter, value)?;
    }
    Ok(options.others())
}

fn said<T>(text: impl Into<String>) -> Result<T, Refusal> {
    Err(Refusal::Said(text.into()))
}

fn number(text: &str) -> Result<u64, Refusal> {
    size(text).map_err(|wrong| Refusal::Said(wrong.say(text)))
}

fn pattern(text: &str) -> Result<u8, Refusal> {
    plain(text).and_then(|n| u8::try_from(n).ok()).ok_or_else(|| Refusal::Said(format!("{text} is not a valid pattern byte")))
}

/// The place and the only length.
fn place<'a>(words: &[&'a str]) -> Result<(u64, u64, &'a str), Refusal> {
    let &[at, len] = words else { return Err(Refusal::Use(None)) };
    Ok((number(at)?, number(len)?, len))
}

fn sectors(at: u64, len: u64) -> Result<(), Refusal> {
    for (value, name) in [(at, "offset"), (len, "count")] {
        if value % SECTOR != 0 {
            return said(format!("{value} is not a sector-aligned value for '{name}'"));
        }
    }
    Ok(())
}

/// The sum of the lengths of the pieces.
fn pieces(words: &[&str]) -> Result<u64, Refusal> {
    let mut sum = 0;
    for word in words {
        let len = number(word)?;
        if len > LARGEST {
            return said(format!("Argument '{word}' exceeds maximum size {LARGEST}"));
        }
        sum += len;
        if sum > LARGEST {
            return said(format!("The total number of bytes exceed the maximum size {LARGEST}"));
        }
    }
    Ok(sum)
}

pub fn read(entry: &Entry, words: &[&str]) -> Understood {
    let (mut tell, mut state, mut memory) = (Tell::default(), false, false);
    let (mut byte, mut from, mut count) = (None, None, None);
    let words = options(entry, words, |letter, value| {
        match letter {
            'b' => state = true,
            'C' => tell.compact = true,
            'l' => count = Some(number(value)?),
            'P' => byte = Some(pattern(value)?),
            'q' => tell.quiet = true,
            'r' => memory = true,
            's' => from = Some(number(value)?),
            'v' => tell.dump = true,
            _ => {}
        }
        Ok(())
    })?;
    if words.len() != 2 || (byte.is_none() && (from.is_some() || count.is_some())) {
        return Err(Refusal::Use(None));
    }
    let (at, len, text) = place(&words)?;
    if len > LARGEST {
        return said(format!("length cannot exceed {LARGEST}, given {text}"));
    }
    let from = from.unwrap_or(0);
    let count = count.unwrap_or(len.saturating_sub(from));
    if from > len || count > len - from {
        return said("pattern verification range exceeds end of read data");
    }
    if state {
        sectors(at, len)?;
        if memory {
            return said("I/O buffer registration is not supported when reading from vmstate");
        }
    }
    let expect = byte.map(|byte| Expect { byte, from, len: count });
    Ok(Command::Read(Read { at, len, expect, state, pieces: false, tell }))
}

/// `readv` and `aio_read`.
pub fn read_pieces(entry: &Entry, words: &[&str]) -> Understood {
    let (mut tell, mut byte, mut inject) = (Tell::default(), None, false);
    let words = options(entry, words, |letter, value| {
        match letter {
            'C' => tell.compact = true,
            'P' => byte = Some(pattern(value)?),
            'q' => tell.quiet = true,
            'v' => tell.dump = true,
            // Nothing after it is looked at.
            'i' => {
                inject = true;
                return Err(Refusal::Use(None));
            }
            _ => {}
        }
        Ok(())
    });
    if inject {
        return Ok(Command::Inject("read"));
    }
    let words = words?;
    let [at, lens @ ..] = &words[..] else { return Err(Refusal::Use(None)) };
    if lens.is_empty() {
        return Err(Refusal::Use(None));
    }
    let (at, len) = (number(at)?, pieces(lens)?);
    let read = Read { at, len, expect: byte.map(|byte| Expect { byte, from: 0, len }), state: false, pieces: true, tell };
    Ok(if entry.name == "aio_read" { Command::SendRead(read) } else { Command::Read(read) })
}

pub fn write(entry: &Entry, words: &[&str]) -> Understood {
    let (mut tell, mut state, mut compressed, mut kept, mut memory) = (Tell::default(), false, false, false, false);
    let (mut zeros, mut unmap, mut fast, mut byte, mut file) = (false, false, false, None, None);
    let words = options(entry, words, |letter, value| {
        match letter {
            'b' => state = true,
            'c' => compressed = true,
            'C' => tell.compact = true,
            'f' => kept = true,
            'n' => fast = true,
            'P' => byte = Some(pattern(value)?),
            'q' => tell.quiet = true,
            'r' => memory = true,
            's' => file = Some(value),
            'u' => unmap = true,
            'z' => zeros = true,
            _ => {}
        }
        Ok(())
    })?;
    if words.len() != 2 {
        return Err(Refusal::Use(None));
    }
    let wrong = [
        (state && zeros, "-b and -z cannot be specified at the same time"),
        (kept && (state || compressed), "-f and -b or -c cannot be specified at the same time"),
        (fast && !zeros, "-n requires -z to be specified"),
        (unmap && !zeros, "-u requires -z to be specified"),
        ([zeros, byte.is_some(), file.is_some()].iter().filter(|&&given| given).count() > 1, "Only one of -z, -P, and -s can be specified at the same time"),
    ];
    if let Some((_, text)) = wrong.iter().find(|(wrong, _)| *wrong) {
        return said(*text);
    }
    let (at, len, text) = place(&words)?;
    if len > LARGEST && !fast {
        return said(format!("length cannot exceed {LARGEST} without -n, given {text}"));
    }
    if state || compressed {
        sectors(at, len)?;
    }
    if zeros && memory {
        return said("cannot combine zero write with registered I/O buffer");
    }
    let what = match (zeros, file) {
        (true, _) => What::Zeros { unmap, fast },
        (_, Some(file)) => What::File(file.into()),
        _ => What::Byte(byte.unwrap_or(PATTERN)),
    };
    Ok(Command::Write(Write { at, len, what, kept, compressed, state, pieces: false, tell }))
}

/// `writev` and `aio_write`.
pub fn write_pieces(entry: &Entry, words: &[&str]) -> Understood {
    let (mut tell, mut kept, mut memory, mut inject) = (Tell::default(), false, false, false);
    let (mut zeros, mut unmap, mut byte) = (false, false, None);
    let words = options(entry, words, |letter, value| {
        match letter {
            'C' => tell.compact = true,
            'f' => kept = true,
            'P' => byte = Some(pattern(value)?),
            'q' => tell.quiet = true,
            'r' => memory = true,
            'u' => unmap = true,
            'z' => zeros = true,
            'i' => {
                inject = true;
                return Err(Refusal::Use(None));
            }
            _ => {}
        }
        Ok(())
    });
    if inject {
        return Ok(Command::Inject("write"));
    }
    let words = words?;
    let [at, lens @ ..] = &words[..] else { return Err(Refusal::Use(None)) };
    if lens.is_empty() {
        return Err(Refusal::Use(None));
    }
    let wrong = [
        (zeros && lens.len() > 1, "-z supports only a single length parameter"),
        (unmap && !zeros, "-u requires -z to be specified"),
        (zeros && memory, "cannot combine zero write with registered I/O buffer"),
        (zeros && byte.is_some(), "-z and -P cannot be specified at the same time"),
    ];
    if let Some((_, text)) = wrong.iter().find(|(wrong, _)| *wrong) {
        return said(*text);
    }
    let at = number(at)?;
    let len = if zeros { number(lens[0])? } else { pieces(lens)? };
    let what = if zeros { What::Zeros { unmap, fast: false } } else { What::Byte(byte.unwrap_or(PATTERN)) };
    let write = Write { at, len, what, kept, compressed: false, state: false, pieces: true, tell };
    Ok(if entry.name == "aio_write" { Command::SendWrite(write) } else { Command::Write(write) })
}

/// `discard` and `aio_discard`.
pub fn discard(entry: &Entry, words: &[&str]) -> Understood {
    let sent = entry.name == "aio_discard";
    let mut tell = Tell::default();
    let words = options(entry, words, |letter, _| {
        if letter == 'C' { tell.compact = true } else { tell.quiet = true }
        Ok(())
    })?;
    let (at, len, text) = place(&words)?;
    if !sent && len > LARGEST {
        return said(format!("length cannot exceed {LARGEST}, given {text}"));
    }
    let discard = Discard { at, len, tell };
    Ok(if sent { Command::SendDiscard(discard) } else { Command::Discard(discard) })
}

pub fn allocated(_: &Entry, words: &[&str]) -> Understood {
    let at = number(words[0])?;
    let len = words.get(1).map_or(Ok(SECTOR), |w| number(w))?;
    Ok(Command::Allocated { at, len })
}

pub fn open(entry: &Entry, words: &[&str]) -> Understood {
    let mut opening = Opening::default();
    let words = options(entry, words, |letter, value| {
        if !opening.take(letter, value)? {
            opening.options.push(value.into());
        }
        Ok(())
    })?;
    match words[..] {
        [] if !opening.options.is_empty() => {}
        [name] => opening.name = Some(name.into()),
        _ => return Err(Refusal::Use(None)),
    }
    Ok(Command::Open(opening))
}

pub fn reopen(entry: &Entry, words: &[&str]) -> Understood {
    let mut change = Change::default();
    let words = options(entry, words, |letter, value| {
        match letter {
            'c' => change.cache = Some(Cache::parse(value).ok_or_else(|| Refusal::Error(format!("Invalid cache option: {value}")))?),
            'o' => change.options.push(value.into()),
            _ if change.write.is_some() => return Err(Refusal::Error("Only one -r/-w option may be given".into())),
            _ => change.write = Some(letter == 'w'),
        }
        Ok(())
    })?;
    if words.is_empty() { Ok(Command::Reopen(change)) } else { Err(Refusal::Use(None)) }
}

pub fn signal(_: &Entry, words: &[&str]) -> Understood {
    match number(words[0])? {
        n @ 0..=64 => Ok(Command::Signal(n as i32)),
        _ => said(format!("signal argument '{}' is too large to be a valid signal", words[0])),
    }
}

pub fn sleep(_: &Entry, words: &[&str]) -> Understood {
    plain(words[0]).map(Command::Sleep).ok_or_else(|| Refusal::Said(format!("{} is not a valid number", words[0])))
}

pub fn truncate(entry: &Entry, words: &[&str]) -> Understood {
    let mut preallocation = Preallocation::Off;
    let words = options(entry, words, |_, value| {
        preallocation = Preallocation::parse(value).ok_or_else(|| Refusal::Error(format!("Invalid preallocation mode '{value}'")))?;
        Ok(())
    })?;
    let Some(len) = words.first() else { return said("truncate: the size is missing") };
    Ok(Command::Truncate { len: number(len)?, preallocation })
}

pub fn zone(entry: &Entry, words: &[&str]) -> Understood {
    let what = match entry.name {
        "zone_open" => Zone::Open,
        "zone_close" => Zone::Close,
        "zone_finish" => Zone::Finish,
        _ => Zone::Reset,
    };
    Ok(Command::Zone { what, at: number(words[0])?, len: number(words[1])? })
}

pub fn zone_report(_: &Entry, words: &[&str]) -> Understood {
    let (at, zones) = (number(words[0])?, number(words[1])?);
    if zones > u64::from(u32::MAX) {
        return said("Number of zones must be less than 2^32");
    }
    Ok(Command::ZoneReport { at, zones })
}

pub fn zone_append(entry: &Entry, words: &[&str]) -> Understood {
    let mut tell = false;
    let words = options(entry, words, |_, _| {
        tell = true;
        Ok(())
    })?;
    match &words[..] {
        [at, lens @ ..] if !lens.is_empty() => Ok(Command::ZoneAppend { at: number(at)?, len: pieces(lens)?, tell }),
        _ => Err(Refusal::Use(None)),
    }
}

/// The words of a line. There are no quotes: a space always separates.
pub fn words(line: &str) -> Vec<&str> {
    line.split(' ').filter(|w| !w.is_empty()).collect()
}

/// All that is done with a line before a disk is needed: for the tests, and for whoever throws anything at it.
pub fn understand(line: &str) -> Result<Option<Command>, Refusal> {
    let words = words(line);
    let Some((name, arguments)) = words.split_first() else { return Ok(None) };
    let entry = find(name).ok_or_else(|| Refusal::Plain(format!("command \"{name}\" not found")))?;
    entry.count(name, arguments.len())?;
    (entry.read)(entry, arguments).map(Some)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(line: &str) -> String {
        match understand(line) {
            Ok(c) => format!("{c:?}"),
            Err(Refusal::Said(t)) => t,
            Err(Refusal::Plain(t)) => format!("plain: {t}"),
            Err(Refusal::Error(t)) => format!("error: {t}"),
            Err(Refusal::Use(t)) => format!("use: {}", t.unwrap_or_default()),
        }
    }

    #[test]
    fn how_many_arguments() {
        assert_eq!(text("read"), "plain: bad argument count 0 to read, expected at least 2 arguments");
        assert_eq!(text("zc 1"), "plain: bad argument count 1 to zc, expected 2 arguments");
        assert_eq!(text("alloc 1 2 3"), "plain: bad argument count 3 to alloc, expected between 1 and 2 arguments");
        assert_eq!(text(" nope "), "plain: command \"nope\" not found");
        assert_eq!(text("   "), "None");
        assert_eq!(text("q 1 2 3"), "Some(Quit)");
    }

    #[test]
    fn reads() {
        let Ok(Some(Command::Read(r))) = understand("r 1k 4k -qvP 0x10 -s 1k") else { panic!() };
        assert_eq!((r.at, r.len, r.expect), (1024, 4096, Some(Expect { byte: 16, from: 1024, len: 3072 })));
        assert_eq!(r.tell, Tell { quiet: true, dump: true, compact: false });
        for (line, wanted) in [
            ("read 0 1 2", "use: "),
            ("read -s 1 0 4k", "use: "),
            ("read -x 0 4k", "use: invalid option -- 'x'"),
            ("read -P x -s x 0 4k", "x is not a valid pattern byte"),
            ("read x y", "Parsing error: non-numeric argument, or extraneous/unrecognized suffix -- x"),
            ("read 0 2147483137", "length cannot exceed 2147483136, given 2147483137"),
            ("read -P 1 -s 5k 0 4k", "pattern verification range exceeds end of read data"),
            ("read -P 1 -s 1k -l 9223372036854775807 0 4k", "pattern verification range exceeds end of read data"),
            ("read -b 100 100", "100 is not a sector-aligned value for 'offset'"),
            ("read -br 0 512", "I/O buffer registration is not supported when reading from vmstate"),
            ("readv 0 512 2g", "Argument '2g' exceeds maximum size 2147483136"),
            ("readv 0 512 2147483136", "The total number of bytes exceed the maximum size 2147483136"),
            ("readv 0 -q", "use: "),
            ("aio_read -i x y", "Some(Inject(\"read\"))"),
            ("aio_read -x -i 0 1", "use: invalid option -- 'x'"),
        ] {
            assert_eq!(text(line), wanted, "{line}");
        }
    }

    #[test]
    fn writes() {
        let Ok(Some(Command::Write(w))) = understand("write -znu 512 3g") else { panic!() };
        assert_eq!((w.at, w.len, w.what), (512, 3 << 30, What::Zeros { unmap: true, fast: true }));
        let Ok(Some(Command::SendWrite(w))) = understand("aio_write -f 0 1k 2k") else { panic!() };
        assert_eq!((w.len, w.what, w.kept), (3072, What::Byte(0xcd), true));
        for (line, wanted) in [
            ("write -bznfu 0", "use: "),
            ("write -bzf x y", "-b and -z cannot be specified at the same time"),
            ("write -cfn x y", "-f and -b or -c cannot be specified at the same time"),
            ("write -nu x y", "-n requires -z to be specified"),
            ("write -u -P 1 -s f x y", "-u requires -z to be specified"),
            ("write -P 1 -s f x y", "Only one of -z, -P, and -s can be specified at the same time"),
            ("write -zr 0 3g", "length cannot exceed 2147483136 without -n, given 3g"),
            ("write -c 0 100", "100 is not a sector-aligned value for 'count'"),
            ("write -zr 0 1", "cannot combine zero write with registered I/O buffer"),
            ("aio_write -z 0 1 2", "-z supports only a single length parameter"),
            ("aio_write -ur 0 1", "-u requires -z to be specified"),
            ("aio_write -zP 1 0 1", "-z and -P cannot be specified at the same time"),
        ] {
            assert_eq!(text(line), wanted, "{line}");
        }
    }

    #[test]
    fn the_rest() {
        for (line, wanted) in [
            ("discard 0 3g", "length cannot exceed 2147483136, given 3g"),
            ("alloc 1m", "Some(Allocated { at: 1048576, len: 512 })"),
            ("truncate -m x 1", "error: Invalid preallocation mode 'x'"),
            ("truncate -m full", "truncate: the size is missing"),
            ("sigraise 65", "signal argument '65' is too large to be a valid signal"),
            ("sleep 1k", "1k is not a valid number"),
            ("zone_report 0 1t", "Number of zones must be less than 2^32"),
            ("zf 0 1", "Some(Zone { what: Finish, at: 0, len: 1 })"),
            ("reopen -rw", "error: Only one -r/-w option may be given"),
            ("reopen x", "use: "),
            ("open -t x", "error: Invalid cache option: x"),
            ("open -r", "use: "),
        ] {
            assert_eq!(text(line), wanted, "{line}");
        }
        assert!(matches!(understand("aio_discard 0 3g"), Ok(Some(Command::SendDiscard(_)))));
        let Ok(Some(Command::Open(o))) = understand("open -rU -o a=1 -t none -o b=2") else { panic!() };
        assert_eq!((o.options, o.read_only, o.share, o.cache, o.name), (vec!["a=1".into(), "b=2".into()], true, true, Cache::None, None));
    }
}
