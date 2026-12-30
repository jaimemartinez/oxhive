// Spec: docs/engine-specs/power-small.md
//! The memory controller of a 40p: six sockets, with 8 or 32 MiB in each one, and where each one ends.
//!
//! The memory is in [`Setup::space`], one socket after another, and is seen in `Space::MEMORY` where the guest says.
use oxhive_engine_base::*;

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<Rs6000Mc>();

/// Its areas and the port of each one.
pub const PORTS: [u64; 3] = [0x803, 0x820, 0x841];
const PRESENT: u16 = 0;
const ENDS: u16 = 1;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Setup {
    pub memory: u64,
    pub space: Space,
}

state! {
    pub struct Rs6000McState: "rs6000-mc", version 1 {
        /// Which of the ends is read next.
        next: u8,
        /// Which sockets the guest has placed. The others are one after another from 0, as if there were no ends.
        placed: u8,
        /// Where each one ends, in pieces of 8 MiB, as the guest said. The first one and the last one are of no socket.
        ends: [u8; 8],
    }
}

const MIB: u64 = 1 << 20;
const PIECE: u64 = 8 * MIB;

const FRESH: Rs6000McState = Rs6000McState { next: 0, placed: 0, ends: [0; 8] };

pub struct Rs6000Mc {
    sockets: [u64; 6],
    space: Space,
    s: Rs6000McState,
}

/// What there is in each socket, that are filled by pairs.
fn sockets(memory: u64) -> Result<[u64; 6], Refused> {
    let mut left = memory;
    let mut all = [0; 6];
    for pair in all.as_chunks_mut::<2>().0 {
        let one = if left >= 64 * MIB {
            32 * MIB
        } else if left >= 16 * MIB {
            8 * MIB
        } else {
            break;
        };
        *pair = [one; 2];
        left -= 2 * one;
    }
    if left != 0 {
        return Err(Refused::new(format!("RAM size incompatible with this board. Try again with something else, like {} MB", (memory - left) / MIB)));
    }
    Ok(all)
}

impl Rs6000Mc {
    fn places(&self, cx: &mut Cx) {
        let mut from = 0;
        for (n, len) in (0..).zip(self.sockets) {
            let [begins, ends] = [n, n + 1].map(|n: usize| u64::from(self.s.ends.get(n).copied().unwrap_or(0) & 0x1f) * PIECE);
            // The first end is of nobody: a guest may have written there.
            let begins = if n == 0 { 0 } else { begins };
            let (begins, ends) = if self.s.placed >> n & 1 == 0 { (from, from + len) } else { (begins, ends) };
            // It never shows more than it has.
            let shown = ends.saturating_sub(begins).min(len);
            let window = Window { space: Space::MEMORY, at: begins, len: shown, rank: n as i32, shows: (self.space, from), read_only: false, written: None };
            cx.window(n as u16, (shown != 0).then_some(window));
            from += len;
        }
    }
}

impl Device for Rs6000Mc {
    const NAME: &'static str = "rs6000-mc";
    type Setup = Setup;
    type State = Rs6000McState;

    fn setup(_: &Options) -> Result<Setup, Refused> {
        Err(Refused::new("only its board makes one"))
    }
    fn new(setup: Setup) -> Result<Self, Refused> {
        let sockets = sockets(setup.memory)?;
        Ok(Rs6000Mc { sockets, space: setup.space, s: FRESH })
    }
    fn shape(&self) -> Shape {
        let area = |size| Area::new("rs6000mc", size).works(Size::One, Size::One);
        Shape { areas: vec![area(2), area(1), area(1)], lines_in: vec![], lines_out: vec![] }
    }
    fn state(&mut self) -> &mut Rs6000McState {
        &mut self.s
    }
    fn check(&self, s: &Rs6000McState) -> Result<(), Refused> {
        if s.next > 7 || s.placed > 0x3f || s.ends.iter().any(|e| *e > 0x1f) { Err(Refused::new("it is as it cannot be")) } else { Ok(()) }
    }
    fn resume(&mut self, cx: &mut Cx) {
        self.places(cx);
    }
    fn reset(&mut self, _: Reset, cx: &mut Cx) {
        self.s = FRESH;
        self.resume(cx);
    }
    fn read(&mut self, place: Place, _: Size, _: &mut Cx) -> u64 {
        let which = |is: fn(u64) -> bool| (0..).zip(self.sockets).filter(|(_, len)| is(*len)).fold(0u8, |all, (n, _)| all | 1 << n);
        u64::from(match (place.area, place.at) {
            (PRESENT, 0) => which(|len| len == 32 * MIB),
            (PRESENT, _) => {
                self.s.next = 0;
                !which(|len| len != 0)
            }
            (ENDS, _) => {
                let n = self.s.next % 8;
                self.s.next = (n + 1) % 8;
                self.s.ends[usize::from(n)]
            }
            // No fault of parity.
            _ => 1,
        })
    }
    fn write(&mut self, place: Place, _: Size, value: u64, cx: &mut Cx) {
        if place.area == ENDS {
            let (value, which) = (value as u8, value as u8 >> 5);
            self.s.ends[usize::from(which)] = value & 0x1f;
            if let 1..=6 = which {
                self.s.placed |= 1 << (which - 1);
            }
            self.places(cx);
        }
    }
}
