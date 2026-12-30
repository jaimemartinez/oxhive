// Own
//! For the tests and for the fuzzer: any bytes from who debugs, with a machine that does not let itself be asked for what it has not.

use crate::packet::wrap;
use crate::xml::Description;
use crate::{Door, Kind, Machine, Move, Processor, Refused, Stop, Watched};

/// What `take` leaves in `out` at most, whatever comes: its own limit, and what one packet can add.
const MOST_OUT: usize = 3 << 20;
const PROCESSORS: usize = 4;

struct Strict {
    description: Description,
    running: bool,
    breaks: Vec<(Kind, u64, u64)>,
    /// Which one has gone, if any.
    gone: Option<usize>,
}

impl Strict {
    fn new() -> Self {
        let description = Description::of("i386:x86-64", &["i386-64bit.xml", "i386-64bit-linux.xml"]).unwrap();
        Self { description, running: true, breaks: Vec::new(), gone: None }
    }

    fn has(&self, processor: usize) {
        assert!(processor < PROCESSORS && self.gone != Some(processor), "it is not there");
        assert!(!self.running, "it is running");
    }

    fn register_is(&self, processor: usize, number: usize, len: usize) {
        self.has(processor);
        assert_eq!(self.description.register(number).map(|r| r.bytes), Some(len));
    }

    fn place_is(&self, processor: usize, at: u64, len: usize) {
        self.has(processor);
        assert!(len > 0 && len <= 4096 && at.checked_add(len as u64 - 1).is_some());
    }
}

impl Machine for Strict {
    fn processors(&self) -> Vec<Processor> {
        // Two processes with two each.
        let one = |n: usize| {
            let process = if self.gone == Some(n) { 0 } else { 1 + n as u32 / 2 };
            Processor { process, model: "m".into(), name: format!("n{n}"), halted: n == 1 }
        };
        (0..PROCESSORS).map(one).collect()
    }
    fn description(&self, processor: usize) -> &Description {
        self.has(processor);
        &self.description
    }
    fn register(&mut self, processor: usize, number: usize, into: &mut [u8]) -> bool {
        self.register_is(processor, number, into.len());
        into.fill(b'}');
        number % 5 != 4
    }
    fn set_register(&mut self, processor: usize, number: usize, from: &[u8]) -> bool {
        self.register_is(processor, number, from.len());
        number % 5 != 4
    }
    fn go_from(&mut self, processor: usize, _at: u64) {
        self.has(processor);
    }
    fn read(&mut self, processor: usize, _physical: bool, at: u64, into: &mut [u8]) -> bool {
        self.place_is(processor, at, into.len());
        at % 7 != 6
    }
    fn write(&mut self, processor: usize, _physical: bool, at: u64, from: &[u8]) -> bool {
        self.place_is(processor, at, from.len());
        at % 7 != 6
    }
    fn set_break(&mut self, processor: usize, kind: Kind, at: u64, len: u64) -> Result<(), Refused> {
        self.has(processor);
        assert!(!self.breaks.contains(&(kind, at, len)));
        match at % 7 {
            5 => Err(Refused::Unknown),
            6 => Err(Refused::Failed),
            _ => {
                self.breaks.push((kind, at, len));
                assert!(self.breaks.len() <= 4096);
                Ok(())
            }
        }
    }
    fn clear_break(&mut self, kind: Kind, at: u64, len: u64) -> Result<(), Refused> {
        assert!(!self.running);
        let there = self.breaks.iter().position(|b| *b == (kind, at, len));
        self.breaks.swap_remove(there.expect("it never was there"));
        Ok(())
    }
    fn clear_breaks(&mut self) {
        self.breaks.clear();
    }
    fn step_bits(&self) -> u8 {
        3
    }
    fn is_running(&self) -> bool {
        self.running
    }
    fn stop(&mut self) {
        self.running = false;
    }
    fn go(&mut self, moves: &[Move], how: u8) {
        assert!(!self.running && moves.len() == PROCESSORS && how & !3 == 0);
        self.running = true;
    }
    fn goes_back(&self) -> bool {
        true
    }
    fn back(&mut self, far: bool) -> bool {
        self.running = !far;
        !far
    }
    fn order(&mut self, text: &str) -> String {
        assert!(text.len() <= 4096);
        text.repeat(1000)
    }
    fn end(&mut self) {}
}

/// Each piece begins with a byte that says what it is and one with its length.
pub fn trial(mut bytes: &[u8]) {
    let mut m = Strict::new();
    let mut d = Door::new(&mut m);
    while let [what, len, rest @ ..] = bytes {
        let (piece, rest) = rest.split_at((*len as usize).min(rest.len()));
        bytes = rest;
        let wrapped = wrap(piece);
        let n = *len as usize % PROCESSORS;
        match what % 9 {
            0 => {
                let why = match len % 5 {
                    0 => Stop::Break(n),
                    1 => Stop::Watch(n, Watched::Access, u64::MAX),
                    2 => Stop::Asked,
                    3 => Stop::Moving,
                    _ => Stop::Saving,
                };
                m.running = false;
                d.stopped(why, &mut m);
            }
            1 => {
                d.file(String::from_utf8_lossy(piece).into_owned(), &mut m);
            }
            2 => drop(d.out()),
            3 => {
                d.take(piece, &mut m);
            }
            // Many times, and nobody hears what is answered.
            4 => {
                for _ in 0..64 {
                    d.take(&wrapped, &mut m);
                }
            }
            5 => m.gone = m.gone.or(Some(n)),
            _ => {
                d.take(&wrapped, &mut m);
            }
        }
        assert!(d.waiting() <= MOST_OUT, "{}", d.waiting());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whoever_asks_without_hearing_is_made_to_wait() {
        let (mut m, mut d) = begin();
        for what in [&b"g"[..], b"m0,800", b"qRcmd,68696869"] {
            let all = wrap(what).repeat(10_000);
            let (mut at, mut turns, mut said) = (0, 0, 0);
            while at < all.len() {
                let n = d.take(&all[at..], &mut m);
                assert!(d.waiting() <= MOST_OUT);
                let out = d.out().len();
                assert!(n > 0 || out > 0);
                (at, turns, said) = (at + n, turns + 1, said + out);
            }
            // Nothing is lost by waiting: all of them were answered.
            assert!(turns > 10 && said > 10_000 * 100, "{turns} {said}");
        }
    }

    fn begin() -> (Strict, Door) {
        let mut m = Strict::new();
        let d = Door::new(&mut m);
        (m, d)
    }

    #[test]
    fn what_has_no_end_or_is_not_there() {
        let (mut m, mut d) = begin();
        // A packet that never ends takes no more than one.
        d.take(b"$", &mut m);
        (0..1000).for_each(|_| assert_eq!(d.take(&[b'a'; 4096], &mut m), 4096));
        d.take(b"#00", &mut m);
        assert_eq!(d.out(), b"-");
        let most = "ffffffffffffffff";
        let mut all: Vec<_> = ["p", "Hg", "Hc", "T", "m0,", "vCont;c:", "vAttach;", "D;", "Qqemu.sstep="].map(|what| format!("{what}{most}")).into();
        all.extend([format!("Hgp{most}.{most}"), format!("m{most},{most}"), format!("m{most},2"), format!("M{most},2:0000")]);
        all.extend([format!("Z0,{most},{most}"), format!("qXfer:features:read:target.xml:{most},{most}")]);
        for what in all {
            d.take(&wrap(what.as_bytes()), &mut m);
            let said = d.out();
            assert!(said.starts_with(b"+$E"), "{what}: {}", String::from_utf8_lossy(&said));
        }
        // More registers than there are, and one that is not there, are left out as GDB expects.
        for what in [format!("G{}", "0".repeat(4090)), format!("P{most}=00")] {
            d.take(&wrap(what.as_bytes()), &mut m);
            assert_eq!(d.out(), b"+$OK#9a");
        }
        // The longest order that fits.
        d.take(&wrap(format!("qRcmd,{}", "61".repeat(2045)).as_bytes()), &mut m);
        assert!(d.out().starts_with(b"+$O6161"));
        // One more than fits is not even looked at.
        d.take(&wrap(&[b'1'; 4097]), &mut m);
        assert_eq!(d.out().last(), Some(&b'-'));
    }

    #[test]
    fn a_processor_that_goes_leaves_its_place_empty() {
        let (mut m, mut d) = begin();
        let mut ask = |m: &mut Strict, what: &str| {
            d.take(&wrap(what.as_bytes()), m);
            let said = String::from_utf8(d.out()).unwrap();
            d.take(b"+", m);
            said.trim_start_matches('+').split('#').next().unwrap().to_string()
        };
        assert_eq!(ask(&mut m, "Hg1"), "$OK");
        m.gone = Some(0);
        assert!(ask(&mut m, "p0").len() > 4);
        assert_eq!([ask(&mut m, "T1"), ask(&mut m, "T2"), ask(&mut m, "Hg1")], ["$E22", "$OK", "$E22"]);
        assert_eq!([ask(&mut m, "qfThreadInfo"), ask(&mut m, "qsThreadInfo"), ask(&mut m, "qC")], ["$m02", "$l", "$QC02"]);
        assert_eq!([ask(&mut m, "vAttach;0"), ask(&mut m, "vAttach;2")], ["$E22", "$T05thread:03;"]);
    }

    #[test]
    fn any_bytes_with_a_strict_machine() {
        let words = [
            "g", "G00", "p1", "P1=", "m0,10", "M0,1:00", "Z0,1,1", "z0,1,1", "vCont;c", "vCont;s:1;c", "D", "c", "?", "Hgp1.1", "Hg3", "vAttach;2", "qRcmd,68",
            "\u{3}", "bs", "bc", "+", "-", "qC", "qsThreadInfo",
        ];
        let mut x = 7u64;
        let mut next = || {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x
        };
        for _ in 0..5_000 {
            let mut all = Vec::new();
            for _ in 0..next() % 16 {
                let mut piece = words[(next() % words.len() as u64) as usize].as_bytes().to_vec();
                if next() % 4 == 0 {
                    let at = next() as usize % piece.len();
                    piece[at] = next() as u8;
                }
                all.extend([next() as u8, piece.len() as u8]);
                all.extend(piece);
            }
            trial(&all);
        }
    }
}
