// Spec: docs/engine-specs/migration.md
//! What goes from one computer to the other when a machine moves: its memory while it runs, what changed meanwhile, again and again, and at the end, stopped, the rest and the state of all it has.
//!
//! It is a stream in one direction, of records: a kind, how long it is, what it has, and a sum of all that with the number of the record. So a piece that is lost, repeated or changed on its way is noticed, and whoever
//! receives does not go on with a memory that is not the one that was sent. The numbers go with the lowest byte first.
//!
//! Whoever receives trusts nothing: it writes only in memory that its own machine has, keeps no more than what came, and refuses what it does not know.
use oxhive_engine_base::{Memory, Refused};
use std::io::{self, Read, Write};
use zeroize::{Zeroize, Zeroizing};

const BEGINS: &[u8; 8] = b"OXHMOVE\x01";
const PAGE: usize = 4096;
const NOTHING: &[u8] = &[0; PAGE];
/// How many pages go in one record.
const TOGETHER: usize = 64;
/// The biggest state of one device, and of all of them.
const STATE: usize = 64 << 20;
const STATES: usize = 512 << 20;
/// And of something that is secret.
const SECRET: usize = 1 << 20;
/// What is gathered before it goes, and what is asked for at once.
const GATHERED: usize = 1 << 18;

mod kind {
    pub const ABOUT: u8 = 1;
    pub const PAGES: u8 = 2;
    pub const ZEROS: u8 = 3;
    pub const ROUND: u8 = 4;
    pub const STATE: u8 = 5;
    pub const END: u8 = 6;
    /// As a state, of what is not of a device and nobody may see. It is not left in any memory of this program.
    pub const SECRET: u8 = 7;
}

/// What a machine is: a name and what it is worth.
pub type About = Vec<(String, String)>;

/// From which address on, and a bit for each page.
pub type Pages = (u64, Vec<u64>);

/// Where the memory of a machine is, whatever the places are where the guest sees it. The number says which one it is, the same in both computers.
pub type Memories = Vec<(u16, Memory)>;

/// Who writes down what changes.
pub trait Changes {
    /// For each memory, in their order, what changed since it was forgotten.
    fn changed(&self, of: &Memories) -> Result<Vec<Vec<Pages>>, Refused>;
    /// Whoever copies them does it after this.
    fn forget(&self, of: &Memory, pages: &Pages) -> Result<(), Refused>;
}

/// A sum that notices any single change, and any other with next to no doubt. It is no protection against somebody who wants to deceive: that is of the way by which it goes.
fn sum(number: u64, head: &[u8], bytes: &[u8]) -> u64 {
    const BY: u64 = 0x9e37_79b9_7f4a_7c15;
    let mix = |s: u64, w: u64| (s ^ w).wrapping_mul(BY).rotate_left(29);
    let word = |b: &[u8]| {
        let mut w = [0; 8];
        w[..b.len()].copy_from_slice(b);
        u64::from_le_bytes(w)
    };
    let mut four = [number, !number, BY, 1];
    for b in head.chunks(8) {
        four[0] = mix(four[0], word(b));
    }
    let (lines, rest) = bytes.as_chunks::<32>();
    for line in lines {
        for (s, b) in four.iter_mut().zip(line.as_chunks::<8>().0) {
            *s = mix(*s, u64::from_le_bytes(*b));
        }
    }
    for b in rest.chunks(8) {
        four[1] = mix(four[1], word(b));
    }
    four.into_iter().fold(bytes.len() as u64, mix)
}

fn failed(e: std::io::Error) -> Refused {
    Refused::new(format!("the way to the other computer: {e}"))
}

/// The one that sends.
pub struct Out<W: Write> {
    to: W,
    number: u64,
    /// The head and what the record has.
    record: Zeroizing<Vec<u8>>,
    /// Several small ones go together. It never grows, so nothing of it is left in another place.
    gathered: Zeroizing<Vec<u8>>,
    /// How many bytes went.
    pub sent: u64,
}

const HEAD: usize = 5;
/// Of which memory, from where on and how many pages.
const PLACE: usize = 14;

impl<W: Write> Out<W> {
    /// `about` is what has to be the same in both machines: a name and what it is worth.
    pub fn new(to: W, about: &[(String, String)]) -> Result<Out<W>, Refused> {
        let mut out = Out { to, number: 0, record: Zeroizing::default(), gathered: Zeroizing::new(Vec::with_capacity(GATHERED)), sent: 0 };
        out.gathered.extend(BEGINS);
        out.sent = BEGINS.len() as u64;
        out.begin();
        for text in about.iter().flat_map(|(name, is)| [name, is]) {
            let len = u16::try_from(text.len()).map_err(|_| Refused::new("something of the machine has too long a name"))?;
            out.record.extend(len.to_le_bytes());
            out.record.extend(text.as_bytes());
        }
        out.send(kind::ABOUT)?;
        Ok(out)
    }
    fn begin(&mut self) {
        self.record.clear();
        self.record.resize(HEAD, 0);
    }
    fn send(&mut self, kind: u8) -> Result<(), Refused> {
        let len = u32::try_from(self.record.len() - HEAD).map_err(|_| Refused::new("something is too big to be sent"))?;
        self.record[0] = kind;
        self.record[1..HEAD].copy_from_slice(&len.to_le_bytes());
        let sum = sum(self.number, &self.record[..HEAD], &self.record[HEAD..]);
        self.record.extend(sum.to_le_bytes());
        if self.gathered.len() + self.record.len() > GATHERED {
            self.goes()?;
        }
        if self.record.len() > GATHERED { self.to.write_all(&self.record).map_err(failed)? } else { self.gathered.extend(&self.record[..]) }
        self.sent += self.record.len() as u64;
        self.number += 1;
        Ok(())
    }
    fn goes(&mut self) -> Result<(), Refused> {
        self.to.write_all(&self.gathered).map_err(failed)?;
        self.gathered.clear();
        Ok(())
    }

    /// Those pages of a memory. The ones that are all zeros go without what they have.
    pub fn pages(&mut self, which: u16, of: &Memory, (start, bits): &Pages) -> Result<(), Refused> {
        let end = of.pieces().find(|(s, ..)| s == start).map(|(s, lent, _)| s + lent.len() as u64);
        let Some(end) = end else { return Err(Refused::new("what changed is of a memory that there is not")) };
        let mut page = [0; PAGE];
        // Of the same kind and one after the other: from where on, how many, and whether they are zeros.
        let (mut from, mut n, mut zeros) = (0, 0u32, false);
        self.begin();
        for (w, word) in bits.iter().enumerate() {
            let mut word = *word;
            while word != 0 {
                let at = start + (w as u64 * 64 + u64::from(word.trailing_zeros())) * PAGE as u64;
                word &= word - 1;
                if at >= end {
                    break;
                }
                of.read(at, &mut page).map_err(|_| Refused::new(format!("the page at {at:#x} is not all of it memory")))?;
                let nothing = page == *NOTHING;
                if n > 0 && (nothing != zeros || at != from + u64::from(n) * PAGE as u64 || (!zeros && n as usize == TOGETHER)) {
                    self.run(which, from, n, zeros)?;
                    n = 0;
                }
                if n == 0 {
                    (from, zeros) = (at, nothing);
                    self.record.resize(HEAD + PLACE, 0);
                }
                n += 1;
                if !nothing {
                    self.record.extend(page);
                }
            }
        }
        if n > 0 { self.run(which, from, n, zeros) } else { Ok(()) }
    }
    fn run(&mut self, which: u16, from: u64, n: u32, zeros: bool) -> Result<(), Refused> {
        self.record[HEAD..HEAD + 2].copy_from_slice(&which.to_le_bytes());
        self.record[HEAD + 2..HEAD + 10].copy_from_slice(&from.to_le_bytes());
        self.record[HEAD + 10..HEAD + PLACE].copy_from_slice(&n.to_le_bytes());
        self.send(if zeros { kind::ZEROS } else { kind::PAGES })?;
        self.begin();
        Ok(())
    }

    /// The memory of a machine that runs, until `enough` says so: it is asked before each round, with its number and how many bytes would go in it. What it gives is for `rest`.
    pub fn rounds(&mut self, of: &Memories, changes: &impl Changes, mut enough: impl FnMut(u32, u64) -> bool) -> Result<Left, Refused> {
        let mut round = 0u32;
        loop {
            let changed = changes.changed(of)?;
            if enough(round, bytes_of(&changed)) {
                return Ok(Left(changed));
            }
            for ((which, of), changed) in of.iter().zip(&changed) {
                for pages in changed {
                    changes.forget(of, pages)?;
                    self.pages(*which, of, pages)?;
                }
            }
            self.begin();
            self.record.extend(round.to_le_bytes());
            self.send(kind::ROUND)?;
            self.goes()?;
            round = round.saturating_add(1);
        }
    }
    /// What is left of the memory, with the machine stopped.
    pub fn rest(&mut self, of: &Memories, changes: &impl Changes, left: Left) -> Result<(), Refused> {
        // What the devices wrote is told only once, so what was told before stopping goes too.
        for (((which, of), now), before) in of.iter().zip(changes.changed(of)?).zip(left.0) {
            for (mut pages, (_, before)) in now.into_iter().zip(before) {
                pages.1.iter_mut().zip(before).for_each(|(a, b)| *a |= b);
                self.pages(*which, of, &pages)?;
            }
        }
        Ok(())
    }
    pub fn state(&mut self, name: &str, bytes: &[u8]) -> Result<(), Refused> {
        if bytes.len() > STATE {
            return Err(Refused::new(format!("the state of {name} has {} bytes, and at the most {STATE} can go", bytes.len())));
        }
        self.begin();
        self.named(name, bytes)?;
        self.send(kind::STATE)
    }
    /// What nobody may see.
    pub fn secret(&mut self, name: &str, bytes: &[u8]) -> Result<(), Refused> {
        if bytes.len() > SECRET {
            return Err(Refused::new(format!("what the {name} has is of {} bytes, and at the most {SECRET} can go", bytes.len())));
        }
        // All its room from the beginning: if it grew what it had would be left behind.
        self.record = Zeroizing::new(Vec::with_capacity(HEAD + 2 + name.len() + bytes.len() + 8));
        self.begin();
        self.named(name, bytes)?;
        self.send(kind::SECRET)?;
        self.record.zeroize();
        Ok(())
    }
    fn named(&mut self, name: &str, bytes: &[u8]) -> Result<(), Refused> {
        let len = u16::try_from(name.len()).map_err(|_| Refused::new("the name of a state is too long"))?;
        self.record.extend(len.to_le_bytes());
        self.record.extend(name.as_bytes());
        self.record.extend(bytes);
        Ok(())
    }
    /// All of it went. Whoever received it answers by its own way.
    pub fn end(mut self) -> Result<u64, Refused> {
        self.begin();
        self.send(kind::END)?;
        self.goes()?;
        self.to.flush().map_err(failed)?;
        Ok(self.sent)
    }
}

/// What had changed when it was enough.
pub struct Left(Vec<Vec<Pages>>);

fn bytes_of(changed: &[Vec<Pages>]) -> u64 {
    changed.iter().flatten().flat_map(|p| &p.1).map(|w| u64::from(w.count_ones())).sum::<u64>() * PAGE as u64
}

/// What is read from the way, by big pieces. As `std::io::BufReader`, but nothing of it is left when it goes away.
struct Gathers<R: Read> {
    from: R,
    has: Zeroizing<Vec<u8>>,
    /// What is not taken yet.
    left: std::ops::Range<usize>,
}
impl<R: Read> Read for Gathers<R> {
    fn read(&mut self, to: &mut [u8]) -> io::Result<usize> {
        if self.left.is_empty() {
            if to.len() >= self.has.len() {
                return self.from.read(to);
            }
            self.left = 0..self.from.read(&mut self.has)?;
        }
        let n = self.left.len().min(to.len());
        to[..n].copy_from_slice(&self.has[self.left.start..][..n]);
        self.left.start += n;
        Ok(n)
    }
}

/// The one that receives.
pub struct In<R: Read> {
    from: Gathers<R>,
    number: u64,
    record: Zeroizing<Vec<u8>>,
    states: usize,
}

/// What came. The memory is already in its place.
#[cfg_attr(test, derive(Debug, PartialEq))]
pub enum Came {
    Memory,
    /// The end of a round.
    Round(u32),
    State(String, Vec<u8>),
    Secret(String, Zeroizing<Vec<u8>>),
    End,
}

impl<R: Read> In<R> {
    /// And what the other machine is.
    pub fn new(from: R) -> Result<(In<R>, About), Refused> {
        let mut from = Gathers { from, has: Zeroizing::new(vec![0; GATHERED]), left: 0..0 };
        let mut begins = [0; 8];
        from.read_exact(&mut begins).map_err(failed)?;
        if begins != *BEGINS {
            return Err(Refused::new("what comes is not a machine of this engine, or it is of a newer one"));
        }
        let mut this = In { from, number: 0, record: Zeroizing::default(), states: 0 };
        if this.next()? != kind::ABOUT {
            return Err(Refused::new("the machine that comes does not say what it is"));
        }
        let mut words = Vec::new();
        let mut rest = &this.record[..];
        while !rest.is_empty() {
            let word = rest.split_first_chunk::<2>().and_then(|(len, more)| more.split_at_checked(u16::from_le_bytes(*len).into()));
            let bad = || Refused::new("what the machine that comes says of itself cannot be read");
            let (text, more) = word.ok_or_else(bad)?;
            words.push(std::str::from_utf8(text).map_err(|_| bad())?.to_string());
            rest = more;
        }
        let mut about = Vec::new();
        let mut words = words.into_iter();
        while let Some(name) = words.next() {
            about.push((name, words.next().ok_or_else(|| Refused::new("the machine that comes says something of itself without its value"))?));
        }
        Ok((this, about))
    }
    fn next(&mut self) -> Result<u8, Refused> {
        let mut head = [0; HEAD];
        self.from.read_exact(&mut head).map_err(failed)?;
        let [kind, len @ ..] = head;
        let len = u32::from_le_bytes(len) as usize;
        let most = match kind {
            kind::ABOUT => 1 << 20,
            kind::PAGES => PLACE + TOGETHER * PAGE,
            kind::ZEROS => PLACE,
            kind::ROUND => 4,
            kind::STATE => 2 + usize::from(u16::MAX) + STATE,
            kind::END => 0,
            kind::SECRET => 2 + usize::from(u16::MAX) + SECRET,
            _ => return Err(Refused::new(format!("there came something of a kind ({kind}) that this engine does not know"))),
        };
        if len > most {
            return Err(Refused::new(format!("there came {len} bytes where {most} are the most")));
        }
        // Only what comes is kept, whatever the length says.
        self.record.clear();
        if kind == kind::SECRET {
            // As above: it may not grow. What reads it wants some room behind.
            self.record.reserve(len + 64);
        }
        let came = self.from.by_ref().take(len as u64).read_to_end(&mut self.record).map_err(failed)?;
        if came < len {
            return Err(failed(std::io::ErrorKind::UnexpectedEof.into()));
        }
        let mut told = [0; 8];
        self.from.read_exact(&mut told).map_err(failed)?;
        if u64::from_le_bytes(told) != sum(self.number, &head, &self.record) {
            return Err(Refused::new("what came is not what was sent"));
        }
        self.number += 1;
        Ok(kind)
    }
    /// The next thing. The memory goes to `to`.
    pub fn take(&mut self, to: &Memories) -> Result<Came, Refused> {
        let short = || Refused::new("a piece of what came is too short");
        match self.next()? {
            kind @ (kind::PAGES | kind::ZEROS) => {
                let (which, rest) = self.record.split_first_chunk::<2>().ok_or_else(short)?;
                let which = u16::from_le_bytes(*which);
                let (at, rest) = rest.split_first_chunk::<8>().ok_or_else(short)?;
                let (n, bytes) = rest.split_first_chunk::<4>().ok_or_else(short)?;
                let (at, n) = (u64::from_le_bytes(*at), u64::from(u32::from_le_bytes(*n)));
                let beyond = || Refused::new(format!("there came {n} pages for {at:#x} of the memory {which}, that are not in it"));
                // Before anything is written, all of it has to be there.
                let of = to.iter().find(|(w, _)| *w == which).map(|(_, m)| m);
                let of = of.filter(|m| at % PAGE as u64 == 0 && m.inside(at, n * PAGE as u64, false)).ok_or_else(beyond)?;
                let zeros = kind == kind::ZEROS;
                if bytes.len() as u64 != if zeros { 0 } else { n * PAGE as u64 } {
                    return Err(short());
                }
                let mut was = [0; PAGE];
                for i in 0..n {
                    let new = if zeros { NOTHING } else { &bytes[i as usize * PAGE..][..PAGE] };
                    let at = at + i * PAGE as u64;
                    of.read(at, &mut was).map_err(|_| beyond())?;
                    // One that is the same is not touched: a page of zeros that nobody wrote takes no memory.
                    if was != *new {
                        // What is only to read has to be the same in both.
                        of.write(at, new).map_err(|_| Refused::new(format!("the page {at:#x} of the memory {which} cannot be written, and it is not the same in both computers")))?;
                    }
                }
                Ok(Came::Memory)
            }
            kind::ROUND => Ok(Came::Round(u32::from_le_bytes(self.record[..].try_into().map_err(|_| short())?))),
            kind @ (kind::STATE | kind::SECRET) => {
                let (len, rest) = self.record.split_first_chunk::<2>().ok_or_else(short)?;
                let (name, bytes) = rest.split_at_checked(u16::from_le_bytes(*len).into()).ok_or_else(short)?;
                let name = std::str::from_utf8(name).map_err(|_| Refused::new("the name of a state is not text"))?;
                self.states += self.record.len();
                if self.states > STATES {
                    return Err(Refused::new("the states that came are too big"));
                }
                let (name, bytes) = (name.to_string(), bytes.to_vec());
                if kind == kind::STATE {
                    return Ok(Came::State(name, bytes));
                }
                let bytes = Zeroizing::new(bytes);
                self.record.zeroize();
                Ok(Came::Secret(name, bytes))
            }
            kind::END => Ok(Came::End),
            _ => Err(Refused::new("the machine that comes says twice what it is")),
        }
    }
}

/// What is not the same in both machines, for a person.
pub fn differs(ours: &[(String, String)], theirs: &[(String, String)]) -> Option<String> {
    let of = |all: &[(String, String)], name: &str| all.iter().find(|(n, _)| n == name).map(|(_, is)| is.clone());
    let or_none = |is: Option<String>| is.unwrap_or_else(|| "nothing".into());
    let mut all = ours.iter().chain(theirs).map(|(name, _)| (name, of(ours, name), of(theirs, name)));
    all.find(|(_, a, b)| a != b).map(|(name, a, b)| format!("{name}: the machine that comes has {}, and this one has {}", or_none(b), or_none(a)))
}

/// What an enemy sends, for the fuzzer and for the tests. The first byte says how the rest is read: as it is, or as records with a good sum, so that what is behind the sum is tried too.
#[cfg_attr(not(test), allow(dead_code))]
pub fn trial(bytes: &[u8]) {
    use oxhive_engine_base::Part;
    let part = |start, len, read_only| Part { start, len, file: None, read_only };
    let to = vec![(0, Memory::new(vec![part(0, 0x1_0000, false), part(0x10_0000, 0x8000, false)]).unwrap()), (0x8001, Memory::new(vec![part(0, 0x4000, true)]).unwrap())];
    let Some((how, mut rest)) = bytes.split_first() else { return };
    let mut stream = Vec::new();
    if how % 8 == 0 {
        stream.extend(rest);
    } else {
        stream.extend(BEGINS);
        let mut number = 0;
        let mut record = |kind: u8, own: &[u8], more: usize| {
            let mut head = [kind; HEAD];
            head[1..].copy_from_slice(&((own.len() + more) as u32).to_le_bytes());
            let all = [own, &vec![more as u8; more]].concat();
            stream.extend(head);
            stream.extend(&all);
            stream.extend(sum(number, &head, &all).to_le_bytes());
            number += 1;
        };
        if how % 8 != 1 {
            record(kind::ABOUT, &[], 0);
        }
        // Its kind, how many whole pages go behind, how many bytes of its own, and those.
        while let Some(([kind, pages, len], more)) = rest.split_first_chunk() {
            let (own, more) = more.split_at(more.len().min((*len).into()));
            record(*kind, own, usize::from(*pages) % (TOGETHER + 4) * PAGE);
            rest = more;
        }
    }
    let Ok((mut come, _)) = In::new(&stream[..]) else { return };
    let mut states = 0;
    while let Ok(came) = come.take(&to) {
        match came {
            Came::State(name, bytes) => states += name.len() + bytes.len(),
            Came::Secret(name, bytes) => states += name.len() + bytes.len(),
            Came::End => break,
            Came::Memory | Came::Round(_) => {}
        }
    }
    assert!(states <= stream.len(), "it has more than what came");
    let mut closed = [1; 0x4000];
    to[1].1.read(0, &mut closed).unwrap();
    assert!(closed == [0; 0x4000], "it wrote in what is only to read");
}

#[cfg(test)]
mod tests {
    use super::*;
    use oxhive_engine_base::Part;
    use std::cell::RefCell;

    const LEN: u64 = 200 * PAGE as u64;
    type Next<'a> = &'a dyn Fn(&Memories) -> Vec<Vec<Pages>>;

    fn memory(parts: &[(u64, u64)]) -> Memory {
        Memory::new(parts.iter().map(|(start, len)| Part { start: *start, len: *len, file: None, read_only: false }).collect()).unwrap()
    }
    fn both() -> Memories {
        vec![(1, memory(&[(0, LEN), (0x1_0000_0000, 0x3000)])), (7, memory(&[(0, 0x2000)]))]
    }
    fn about() -> About {
        vec![("machine".into(), "q35".into()), ("processors".into(), "2".into())]
    }

    /// What it tells each time, the last one first.
    struct Told<'a>(RefCell<Vec<Next<'a>>>);
    impl Changes for Told<'_> {
        fn changed(&self, of: &Memories) -> Result<Vec<Vec<Pages>>, Refused> {
            let next = self.0.borrow_mut().pop().ok_or_else(|| Refused::new("it was asked too many times"))?;
            Ok(next(of))
        }
        fn forget(&self, _: &Memory, _: &Pages) -> Result<(), Refused> {
            Ok(())
        }
    }
    fn none(of: &Memories) -> Vec<Vec<Pages>> {
        of.iter().map(|(_, m)| m.pieces().map(|(s, l, _)| (s, vec![0; l.len().div_ceil(PAGE * 64)])).collect()).collect()
    }
    fn all(of: &Memories) -> Vec<Vec<Pages>> {
        // Also the bits that are behind the end.
        let mut all = none(of);
        all.iter_mut().flatten().for_each(|p| p.1.fill(u64::MAX));
        all
    }

    fn sent(of: &Memories) -> Vec<u8> {
        let mut bytes = Vec::new();
        let mut out = Out::new(&mut bytes, &about()).unwrap();
        let second = |of: &Memories| {
            of[0].1.write(5 * PAGE as u64 + 3, b"second").unwrap();
            of[1].1.write(0x1000, b"flash").unwrap();
            let mut p = none(of);
            (p[0][0].1[0], p[1][0].1[0]) = (1 << 5, 1 << 1);
            p
        };
        let third = |of: &Memories| {
            // A device wrote it just before stopping, and it is told only here.
            of[0].1.write(0x1_0000_2000, b"third").unwrap();
            let mut p = none(of);
            p[0][1].1[0] = 1 << 2;
            p
        };
        let last = |of: &Memories| {
            of[0].1.write(9 * PAGE as u64, NOTHING).unwrap();
            let mut p = none(of);
            p[0][0].1[0] = 1 << 9;
            p
        };
        let list: Vec<Next> = vec![&last, &third, &second, &all];
        let told = Told(RefCell::new(list));
        let mut asked = Vec::new();
        let left = out
            .rounds(of, &told, |n, bytes| {
                asked.push((n, bytes));
                n == 2
            })
            .unwrap();
        assert_eq!(asked[1..], [(1, 2 * PAGE as u64), (2, PAGE as u64)]);
        out.rest(of, &told, left).unwrap();
        out.state("uart", b"\x01\x02").unwrap();
        out.state("cpu0", &[7; 5000]).unwrap();
        out.secret("tpm", b"a key").unwrap();
        let n = out.end().unwrap();
        assert_eq!(n, bytes.len() as u64);
        bytes
    }
    fn received(bytes: &[u8], to: &Memories) -> Result<Vec<Came>, Refused> {
        let (mut come, what) = In::new(bytes)?;
        assert_eq!(what, about());
        let mut all = Vec::new();
        loop {
            match come.take(to)? {
                Came::Memory => {}
                Came::End => return Ok(all),
                other => all.push(other),
            }
        }
    }
    fn filled() -> Memories {
        let of = both();
        for page in (0..LEN / PAGE as u64).filter(|p| p % 7 != 3) {
            of[0].1.write(page * PAGE as u64, &(page + 1).to_le_bytes()).unwrap();
        }
        of
    }
    fn same(a: &Memories, b: &Memories) -> bool {
        a.iter().zip(b).all(|((_, a), (_, b))| {
            a.pieces().all(|(s, l, _)| {
                let (mut x, mut y) = (vec![0; l.len()], vec![1; l.len()]);
                a.read(s, &mut x).unwrap();
                b.read(s, &mut y).unwrap();
                x == y
            })
        })
    }

    #[test]
    fn all_of_it_comes() {
        let of = filled();
        let bytes = sent(&of);
        let to = both();
        // What was there of before is not left behind.
        to[0].1.write(3 * PAGE as u64, b"of before").unwrap();
        let came = received(&bytes, &to).unwrap();
        assert!(same(&of, &to));
        assert_eq!(came, [Came::Round(0), Came::Round(1), Came::State("uart".into(), vec![1, 2]), Came::State("cpu0".into(), vec![7; 5000]), Came::Secret("tpm".into(), Zeroizing::new(b"a key".to_vec()))]);
        // The zeros go without what they have.
        assert!((bytes.len() as u64) < (LEN / PAGE as u64 - 20) * PAGE as u64);
    }

    #[test]
    fn what_is_cut_or_changed_on_its_way_is_refused() {
        let bytes = sent(&filled());
        let to = both();
        for n in (0..bytes.len()).step_by(20011).chain(bytes.len() - 40..bytes.len()) {
            assert!(received(&bytes[..n], &to).is_err(), "cut at {n}");
        }
        let mut other = bytes.clone();
        for at in (0..bytes.len()).step_by(19997).chain(0..60).chain(bytes.len() - 30..bytes.len()) {
            other[at] ^= 1 << (at % 8);
            assert!(received(&other, &to).is_err(), "changed at {at}");
            other[at] = bytes[at];
        }
        assert!(received(&other, &to).is_ok());
    }

    /// Records with a good sum, from somebody who wants to do harm.
    #[test]
    fn nothing_is_written_out_of_its_memory() {
        let record = |kind: u8, bytes: &[u8]| {
            let mut all = Vec::new();
            let mut out = Out::new(&mut all, &about()).unwrap();
            out.begin();
            out.record.extend(bytes);
            out.send(kind).unwrap();
            out.goes().unwrap();
            all
        };
        let pages = |which: u16, at: u64, n: u32, bytes: usize| [&which.to_le_bytes()[..], &at.to_le_bytes(), &n.to_le_bytes(), &vec![0xee; bytes]].concat();
        let to = both();
        let page = PAGE as u64;
        for (n, bad) in [
            record(kind::PAGES, &pages(1, LEN, 1, PAGE)),
            record(kind::PAGES, &pages(1, LEN - page, 2, 2 * PAGE)),
            record(kind::PAGES, &pages(1, u64::MAX - page + 1, 1, PAGE)),
            record(kind::PAGES, &pages(1, u64::MAX - page + 1, 2, 2 * PAGE)),
            record(kind::PAGES, &pages(1, 1, 1, PAGE)),
            record(kind::PAGES, &pages(2, 0, 1, PAGE)),
            record(kind::PAGES, &pages(1, 0, 2, PAGE)),
            record(kind::PAGES, &pages(1, 0, 1, 2 * PAGE)),
            record(kind::PAGES, &pages(1, 0, 65, 65 * PAGE)),
            record(kind::ZEROS, &pages(1, 0, u32::MAX, 0)),
            record(kind::ZEROS, &pages(1, u64::MAX - page + 1, u32::MAX, 0)),
            record(kind::PAGES, &[1]),
            record(kind::PAGES, &[1, 0, 0]),
            record(kind::ROUND, &[1, 0]),
            record(kind::STATE, &[1]),
            record(kind::STATE, &[9, 0, b'a']),
            record(kind::STATE, &[1, 0, 0xff]),
            record(kind::END, &[0]),
            record(kind::SECRET, &[1]),
            record(kind::SECRET, &[9, 0, b'a']),
            record(kind::ABOUT, &[]),
            record(0, &[]),
            record(200, &[]),
        ]
        .into_iter()
        .enumerate()
        {
            let why = received(&bad, &to).unwrap_err().to_string();
            assert!(!why.contains("the way to the other computer"), "the record {n} was taken: {why}");
        }
        assert!(same(&to, &both()), "and none of them wrote anything");
        // A length that is not true takes no memory.
        let mut long = BEGINS.to_vec();
        long.extend([kind::ABOUT, 0xff, 0xff, 0xff, 0xff]);
        assert!(In::new(&long[..]).is_err());
    }

    /// The same that the fuzzer looks for, with what chance gives.
    #[test]
    fn whatever_comes() {
        let mut chance = 7u64;
        let mut next = |of: u64| {
            chance = chance.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            (chance >> 33) % of
        };
        for _ in 0..3000 {
            let mut bytes = vec![next(8) as u8];
            for _ in 0..next(8) {
                let own: Vec<u8> = if next(4) == 0 {
                    (0..next(40)).map(|_| next(256) as u8).collect()
                } else {
                    // Near the ends of what there is.
                    let which = [0u16, 0x8001, 1][next(3) as usize];
                    let at = [0u64, 0xf000, 0x1_0000, 0x10_0000, 0x10_7000, 0x3000, u64::MAX - 0xfff][next(7) as usize].saturating_add(next(2) * 0x1000);
                    [&which.to_le_bytes()[..], &at.to_le_bytes(), &(next(5) as u32).to_le_bytes()].concat()
                };
                bytes.extend([next(9) as u8, next(5) as u8, own.len() as u8]);
                bytes.extend(own);
            }
            trial(&bytes);
        }
    }

    #[test]
    fn what_is_not_the_same_is_said() {
        let mut other = about();
        assert_eq!(differs(&about(), &other), None);
        other[1].1 = "4".into();
        assert_eq!(differs(&about(), &other).unwrap(), "processors: the machine that comes has 4, and this one has 2");
        other.remove(1);
        assert_eq!(differs(&about(), &other).unwrap(), "processors: the machine that comes has nothing, and this one has 2");
        assert_eq!(differs(&other, &about()).unwrap(), "processors: the machine that comes has 2, and this one has nothing");
    }
}
