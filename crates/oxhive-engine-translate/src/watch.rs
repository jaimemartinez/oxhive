// Own
//! For whoever wants to know what the guest executes: each block is told to it when it is translated, and it says what has to be done each time that the block runs. What it asks for is written as operations like the others; who asks for nothing pays nothing.
use crate::ir::*;

/// Registers of the state that no architecture has: the datum of an access, and the number of the processor.
pub const DATUM: u8 = 61;
pub const PROCESSOR: u8 = 63;

/// Something to do.
#[derive(Clone, Copy)]
pub enum Act {
    /// `f(state, a, b, c)`. For an access, `b` is its address and `c` what [`Info`] says, and the datum is in the registers [`DATUM`].
    Call { f: Helper, a: u64, b: u64 },
    /// The number of 64 bits of this processor, that is at `at + number * step`: `n` is added to it, or takes its place.
    Add { at: u64, step: u64, n: u64 },
    Put { at: u64, step: u64, n: u64 },
}

/// What an access is: the size in the bits 0 to 3 (by its logarithm), its sign in the bit 4, whether it writes in the bit 5.
pub type Info = u32;
pub const SIGN: Info = 16;
pub const WRITES: Info = 32;

/// An instruction of a block.
#[derive(Default)]
pub struct One {
    pub pc: u64,
    pub bytes: Vec<u8>,
    pub before: Vec<Act>,
    /// For each access: whether it is for those that read (1), for those that write (2) or for both.
    pub access: Vec<(u8, Act)>,
}

pub struct Seen {
    pub pc: u64,
    pub ones: Vec<One>,
    pub before: Vec<Act>,
}

pub trait Watcher: Send + Sync {
    fn block(&self, seen: &mut Seen);
}

fn act(b: &mut Build, a: Act, access: Option<(Val, Info)>) {
    match a {
        Act::Call { f, a, b: more } => {
            let (y, z) = access.map_or((Val::C(more), ZERO), |(at, i)| (at, Val::C(i as u64)));
            b.put(Op::Call { f, d: None, a: [Val::C(a), y, z], flags: false, leaves: false });
        }
        Act::Add { at, step, n } | Act::Put { at, step, n } => {
            let g = b.tmp();
            b.put(Op::Get { d: g, g: PROCESSOR });
            let k = b.bin(Bin::Mul, B8, Val::T(g), Val::C(step));
            let there = b.tmp();
            // An address of 64 bits does not fit in an operand.
            let at = b.bin(Bin::Add, B8, k, Val::C(at));
            let m = Mem::at(at);
            if matches!(a, Act::Add { .. }) {
                b.put(Op::Load { d: there, m, size: B8, sign: false, half: false });
                let v = b.bin(Bin::Add, B8, Val::T(there), Val::C(n));
                b.store(m, v, B8);
            } else {
                b.store(m, Val::C(n), B8);
            }
        }
    }
}

/// The memory that an operation touches: where, the size, and whether it reads (1), writes (2) or both.
fn touches(op: &Op) -> Option<(Mem, Size, bool, u8)> {
    Some(match *op {
        Op::Load { m, size, sign, .. } => (m, size, sign, 1),
        Op::LoadV { m, size, .. } => (m, size, false, 1),
        Op::LoadA { m, .. } => (m, B16, false, 1),
        Op::Store { m, size, .. } | Op::StoreV { m, size, .. } => (m, size, false, 2),
        Op::StoreA { m, .. } => (m, B16, false, 2),
        Op::Change { m, size, .. } | Op::Fetch { m, size, .. } | Op::Swap { m, size, .. } => (m, size, false, 3),
        Op::Swap2 { m, .. } => (m, B16, false, 3),
        Op::Raw { op, len, reg, m: Some(m), .. } => {
            let (size, way) = match op {
                [_, 0, n] if len == 1 => x87(n, reg & 7),
                // `ldmxcsr` and `stmxcsr`.
                [_, _, 0xae] => (B4, if reg & 7 == 3 { 2 } else { 1 }),
                _ => (B8, 1),
            };
            (m, size, false, way)
        }
        _ => return None,
    })
}

/// Those of the x87, by its first byte and the /r of the manual. One of ten bytes is told as one of eight.
fn x87(op: u8, r: u8) -> (Size, u8) {
    let way = if op & 1 != 0 && matches!(r, 1 | 2 | 3 | 6 | 7) { 2 } else { 1 };
    match (op, r) {
        (0xd9, 5 | 7) => (B2, way),
        (0xd8..=0xdb, 0..=4) => (B4, way),
        (0xdf, 0..=3) | (0xde, _) => (B2, way),
        _ => (B8, way),
    }
}

/// Reads again what is there, to the registers of the datum.
fn datum(b: &mut Build, m: Mem, size: Size) {
    if size < B16 {
        let v = b.load(m, size, false, false);
        b.put(Op::Set { g: DATUM, a: v });
        b.put(Op::Set { g: DATUM + 1, a: ZERO });
    } else {
        for i in 0..2 {
            let v = b.load(m.plus(8 * i), B8, false, false);
            b.put(Op::Set { g: DATUM + i as u8, a: v });
        }
    }
}

fn tell(b: &mut Build, one: &One, way: u8, at: Val, info: Info) {
    for (which, a) in &one.access {
        if which & way != 0 {
            act(b, *a, Some((at, info)));
        }
    }
}

/// Puts what was asked for in its place.
pub(crate) fn weave(b: &mut Build, seen: &Seen) {
    if seen.before.is_empty() && seen.ones.iter().all(|o| o.before.is_empty() && o.access.is_empty()) {
        return;
    }
    let ops = std::mem::take(&mut b.ops);
    let mut ones = seen.ones.iter();
    let mut one = None;
    let mut first = true;
    for op in ops {
        if let Op::At { .. } = op {
            b.put(op);
            one = ones.next();
            if std::mem::take(&mut first) {
                seen.before.iter().for_each(|a| act(b, *a, None));
            }
            one.iter().flat_map(|o| &o.before).for_each(|a| act(b, *a, None));
            continue;
        }
        let looks = |o: &&One| o.access.iter().any(|a| matches!(a.1, Act::Call { .. }));
        let Some((o, (m, size, sign, way))) = one.filter(|o| !o.access.is_empty()).zip(touches(&op)) else {
            b.put(op);
            continue;
        };
        let calls = looks(&o);
        // One that does both is two for who looks: first what there was, that has to be read before.
        let mut had = None;
        if calls && way == 3 {
            let low = b.load(m, size.min(B8), false, false);
            let high = if size == B16 { b.load(m.plus(8), B8, false, false) } else { ZERO };
            had = Some((low, high));
        }
        let mut at = ZERO;
        if calls {
            at = m.base;
            if m.index != ZERO {
                let i = b.bin(Bin::Shl, B8, m.index, Val::C(m.scale as u64));
                at = b.add(at, i);
            }
            at = b.add_n(at, m.disp as i64);
        }
        b.put(op);
        let info = size as Info | if sign { SIGN } else { 0 };
        if way & 1 != 0 {
            match had {
                Some((l, h)) => {
                    b.put(Op::Set { g: DATUM, a: l });
                    b.put(Op::Set { g: DATUM + 1, a: h });
                }
                None if calls => datum(b, m, size),
                None => {}
            }
            tell(b, o, 1, at, info);
        }
        if way & 2 != 0 {
            if calls {
                datum(b, m, size);
            }
            tell(b, o, 2, at, info | WRITES);
        }
    }
}
