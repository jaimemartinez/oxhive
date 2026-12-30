// Public: Arm Architecture Reference Manual for A-profile architecture (DDI 0487), C3.2, C4.1 and C6.2, B2 for the order
//! What reads and writes memory. The node keeps more order than ARM asks for, but in one case: a store that releases and a load that acquires after it may not change places, so a [`Op::Fence`] goes after the first.
use crate::Did::{self, *};
use crate::{Arm, HAD, HELD, MIDDLE, SP, V, ra, rd, rm, rn, slow, whole};
use oxhive_engine_translate::ir::*;
use oxhive_engine_translate::table::{field, field_s};

/// What is done with the register of the address.
enum After {
    Nothing,
    Add(i64),
    AddRegister(Val),
}

fn change(a: &mut Arm, n: u32, base: Val, what: After) {
    let v = match what {
        After::Nothing => return,
        After::Add(k) => a.b.add_n(base, k),
        After::AddRegister(r) => a.b.add(base, r),
    };
    a.b.set(n as u8, v);
}

/// `ldr`, `str` and the like, of whole registers.
fn one(a: &mut Arm, c: u32, m: Mem) -> Did {
    let (size, t) = (field(c, 30, 2) as Size, rd(c));
    match field(c, 22, 2) {
        0 => {
            let v = a.r(t);
            a.b.store(m, v, size);
        }
        1 => {
            let v = a.b.load(m, size, false, false);
            a.set(t, v);
        }
        // A hint.
        2 if size == B8 => {}
        op if size < B4 + (3 - op) as Size => {
            let v = a.b.load(m, size, true, op == 3);
            a.set(t, v);
        }
        _ => return Unknown,
    }
    Next
}

/// Reads a vector with zeros above.
fn load_v(a: &mut Arm, m: Mem, size: Size) -> Val {
    if size >= B4 {
        a.b.load_v(m, size)
    } else {
        let v = a.b.load(m, size, false, false);
        a.b.to_vec(v, false)
    }
}

fn store_v(a: &mut Arm, m: Mem, v: Val, size: Size) {
    if size >= B4 {
        a.b.put(Op::StoreV { m, a: v, size });
    } else {
        let v = a.b.from_vec(v, false);
        a.b.store(m, v, size);
    }
}

fn size_v(c: u32) -> Option<Size> {
    let size = field(c, 30, 2) | field(c, 23, 1) << 2;
    (size <= 4).then_some(size as Size)
}

fn one_v(a: &mut Arm, c: u32, m: Mem) -> Did {
    let Some(size) = size_v(c) else { return Unknown };
    if c >> 22 & 1 != 0 {
        let v = load_v(a, m, size);
        a.set_v(rd(c), v);
    } else {
        let v = a.v(rd(c));
        store_v(a, m, v, size);
    }
    Next
}

pub fn literal(a: &mut Arm, c: u32) -> Did {
    let m = Mem::at(Val::C(a.pc.wrapping_add((field_s(c, 5, 19) * 4) as u64)));
    let v = match c >> 30 {
        0 => a.b.load(m, B4, false, false),
        1 => a.b.load(m, B8, false, false),
        2 => a.b.load(m, B4, true, false),
        _ => return Next,
    };
    a.set(rd(c), v);
    Next
}

pub fn literal_v(a: &mut Arm, c: u32) -> Did {
    if c >> 30 == 3 {
        return Unknown;
    }
    let m = Mem::at(Val::C(a.pc.wrapping_add((field_s(c, 5, 19) * 4) as u64)));
    let v = load_v(a, m, 2 + (c >> 30) as Size);
    a.set_v(rd(c), v);
    Next
}

/// With a number of nine bits: as it is, after, without privilege, before.
fn nine(a: &mut Arm, c: u32, how: u32, f: fn(&mut Arm, u32, Mem) -> Did) -> Did {
    let n = field_s(c, 12, 9);
    let base = a.rs(rn(c));
    let m = if how == 1 { Mem::at(base) } else { Mem::at(base).plus(n as i32) };
    if how == 2 && a.system {
        a.b.put(Op::Space { n: 0 });
    }
    let did = f(a, c, m);
    if how & 1 != 0 && !matches!(did, Unknown) {
        change(a, rn(c), base, After::Add(n));
    }
    did
}

pub fn near(a: &mut Arm, c: u32) -> Did {
    // With the register of the address that changes and is loaded too, the manual says nothing: the last one wins.
    nine(a, c, field(c, 10, 2), one)
}

pub fn near_v(a: &mut Arm, c: u32) -> Did {
    nine(a, c, field(c, 10, 2), one_v)
}

pub fn up(a: &mut Arm, c: u32) -> Did {
    let m = Mem::at(a.rs(rn(c))).plus((field(c, 10, 12) << field(c, 30, 2)) as i32);
    one(a, c, m)
}

pub fn up_v(a: &mut Arm, c: u32) -> Did {
    let Some(size) = size_v(c) else { return Unknown };
    let m = Mem::at(a.rs(rn(c))).plus((field(c, 10, 12) << size) as i32);
    one_v(a, c, m)
}

fn with_register(a: &mut Arm, c: u32, size: Size) -> Option<Mem> {
    let option = field(c, 13, 3);
    if option & 2 == 0 {
        return None;
    }
    let base = a.rs(rn(c));
    let index = a.r(rm(c));
    let index = whole::extended(a, index, option);
    let by = if c >> 12 & 1 != 0 { size } else { 0 };
    Some(if by <= 3 {
        Mem { base, index, scale: by, disp: 0 }
    } else {
        let index = a.b.bin(Bin::Shl, B8, index, Val::C(4));
        Mem { base, index, scale: 0, disp: 0 }
    })
}

pub fn by_register(a: &mut Arm, c: u32) -> Did {
    match with_register(a, c, field(c, 30, 2) as Size) {
        Some(m) => one(a, c, m),
        None => Unknown,
    }
}

pub fn by_register_v(a: &mut Arm, c: u32) -> Did {
    let Some(size) = size_v(c) else { return Unknown };
    match with_register(a, c, size) {
        Some(m) => one_v(a, c, m),
        None => Unknown,
    }
}

/// How the address of a pair is, and what it leaves: 0 no change (a hint for the caches), 1 after, 2 no change, 3 before.
fn pair_place(a: &mut Arm, c: u32, size: Size) -> (Mem, Val, After) {
    let n = field_s(c, 15, 7) << size;
    let base = a.rs(rn(c));
    let how = field(c, 23, 2);
    let m = if how == 1 { Mem::at(base) } else { Mem::at(base).plus(n as i32) };
    (m, base, if how & 1 != 0 { After::Add(n) } else { After::Nothing })
}

pub fn pair(a: &mut Arm, c: u32) -> Did {
    let (kind, load) = (c >> 30, c >> 22 & 1 != 0);
    let size = if kind == 2 { B8 } else { B4 };
    if kind == 3 || (kind == 1 && (!load || field(c, 23, 2) == 0)) {
        return Unknown;
    }
    let (m, base, after) = pair_place(a, c, size);
    let far = m.plus(1 << size);
    if load {
        let x = a.b.load(m, size, kind == 1, false);
        let y = a.b.load(far, size, kind == 1, false);
        change(a, rn(c), base, after);
        a.set(rd(c), x);
        a.set(ra(c), y);
    } else {
        let (x, y) = (a.r(rd(c)), a.r(ra(c)));
        a.b.store(m, x, size);
        a.b.store(far, y, size);
        change(a, rn(c), base, after);
    }
    Next
}

pub fn pair_v(a: &mut Arm, c: u32) -> Did {
    let size = 2 + (c >> 30) as Size;
    if size > B16 {
        return Unknown;
    }
    let (m, base, after) = pair_place(a, c, size);
    let far = m.plus(1 << size);
    if c >> 22 & 1 != 0 {
        let x = a.b.load_v(m, size);
        let y = a.b.load_v(far, size);
        a.set_v(rd(c), x);
        a.set_v(ra(c), y);
    } else {
        let (x, y) = (a.v(rd(c)), a.v(ra(c)));
        a.b.put(Op::StoreV { m, a: x, size });
        a.b.put(Op::StoreV { m: far, a: y, size });
    }
    change(a, rn(c), base, after);
    Next
}

// ------------------------------------------------------ reservations and atomics

/// 1 if it is not zero, without looking at the flags.
fn some(a: &mut Arm, v: Val) -> Val {
    let d = a.b.tmp();
    a.b.put(Op::PickIf { d, t: v, a: Val::C(1), b: ZERO });
    Val::T(d)
}

/// The low half and the upper one.
fn halves(a: &mut Arm, v: Val) -> (Val, Val) {
    let lo = a.b.from_vec(v, true);
    // psrldq by 8
    let v = a.b.vec_s(0x73, 3, v, 8);
    (lo, a.b.from_vec(v, true))
}

/// The place of an access that has to be aligned: if it is not, one that no program can have, so that the node itself says that it is wrong. That it was for this is known afterwards, by [`crate::unaligned`].
fn aligned(a: &mut Arm, at: Val, size: Size) -> Mem {
    if size == 0 {
        return Mem::at(at);
    }
    let low = a.b.bin(Bin::And, B8, at, Val::C((1 << size) - 1));
    if a.system {
        // There whoever has the exceptions is told: `System::exact`.
        let d = a.b.tmp();
        a.b.put(Op::PickIf { d, t: low, a: ZERO, b: Val::C(1) });
        a.b.put(Op::MustBe { a: Val::T(d) });
        return Mem::at(at);
    }
    let far = a.b.bin(Bin::Shl, B8, low, Val::C(60));
    Mem::at(a.b.bin(Bin::Or, B8, at, far))
}

/// A load with a reservation keeps what it read; the store is done if it is still there. That another wrote the same thing in the middle is not seen, as in all those that do it with one instruction.
pub fn exclusive(a: &mut Arm, c: u32) -> Did {
    let size = field(c, 30, 2) as Size;
    let at = a.rs(rn(c));
    if c >> 22 & 1 != 0 {
        let m = aligned(a, at, size);
        let v = a.b.load(m, size, false, false);
        a.b.set(HELD, at);
        a.b.set(HAD, v);
        a.set(rd(c), v);
        return Next;
    }
    let m = aligned(a, at, size);
    let (held, had, new) = (a.b.get(HELD), a.b.get(HAD), a.r(rd(c)));
    let other = a.b.bin(Bin::Xor, B8, at, held);
    let new = kept(a, other, had, new);
    let d = a.b.tmp();
    a.b.put(Op::Swap { d, m, old: had, new, size, f: Fl::Keep });
    let there = a.b.ext(Val::T(d), size, false, false);
    let not = a.b.bin(Bin::Xor, B8, there, had);
    let not = a.b.bin(Bin::Or, B8, not, other);
    let not = some(a, not);
    a.b.set(HELD, Val::C(u64::MAX));
    a.set(rm(c), not);
    Next
}

/// What is written: the same as before if the address is another one.
fn kept(a: &mut Arm, other: Val, had: Val, new: Val) -> Val {
    let d = a.b.tmp();
    a.b.put(Op::PickIf { d, t: other, a: had, b: new });
    Val::T(d)
}

pub fn exclusive_two(a: &mut Arm, c: u32) -> Did {
    let wide = c >> 30 & 1 != 0;
    let at = a.rs(rn(c));
    if c >> 22 & 1 != 0 {
        let (x, y) = if wide {
            let d = a.b.tmp();
            let m = if a.system { aligned(a, at, B16) } else { Mem::at(at) };
            a.b.put(Op::LoadA { d, m });
            let (x, y) = halves(a, Val::T(d));
            a.b.set(HAD, x);
            a.b.set(HAD + 1, y);
            (x, y)
        } else {
            let m = aligned(a, at, B8);
            let v = a.b.load(m, B8, false, false);
            a.b.set(HAD, v);
            (a.b.ext(v, B4, false, false), a.b.bin(Bin::Shr, B8, v, Val::C(32)))
        };
        a.b.set(HELD, at);
        a.set(rd(c), x);
        a.set(ra(c), y);
        return Next;
    }
    let (held, had, x, y) = (a.b.get(HELD), a.b.get(HAD), a.r(rd(c)), a.r(ra(c)));
    let other = a.b.bin(Bin::Xor, B8, at, held);
    let not = if wide {
        let more = a.b.get(HAD + 1);
        let new = [kept(a, other, had, x), kept(a, other, more, y)];
        let (lo, hi) = (a.b.tmp(), a.b.tmp());
        let m = if a.system { aligned(a, at, B16) } else { Mem::at(at) };
        a.b.put(Op::Swap2 { lo, hi, m, old: [had, more], new });
        let p = a.b.bin(Bin::Xor, B8, Val::T(lo), had);
        let q = a.b.bin(Bin::Xor, B8, Val::T(hi), more);
        a.b.bin(Bin::Or, B8, p, q)
    } else {
        let m = aligned(a, at, B8);
        let x = a.b.ext(x, B4, false, false);
        let y = a.b.bin(Bin::Shl, B8, y, Val::C(32));
        let new = a.b.bin(Bin::Or, B8, x, y);
        let new = kept(a, other, had, new);
        let d = a.b.tmp();
        a.b.put(Op::Swap { d, m, old: had, new, size: B8, f: Fl::Keep });
        a.b.bin(Bin::Xor, B8, Val::T(d), had)
    };
    let not = a.b.bin(Bin::Or, B8, not, other);
    let not = some(a, not);
    a.b.set(HELD, Val::C(u64::MAX));
    a.set(rm(c), not);
    Next
}

pub fn ordered(a: &mut Arm, c: u32) -> Did {
    let size = field(c, 30, 2) as Size;
    let m = Mem::at(a.rs(rn(c)));
    if c >> 22 & 1 != 0 {
        let v = a.b.load(m, size, false, false);
        a.set(rd(c), v);
    } else {
        let v = a.r(rd(c));
        a.b.store(m, v, size);
        a.b.put(Op::Fence);
    }
    Next
}

pub fn compare(a: &mut Arm, c: u32) -> Did {
    let size = field(c, 30, 2) as Size;
    let (at, old, new) = (a.rs(rn(c)), a.r(rm(c)), a.r(rd(c)));
    let d = a.b.tmp();
    a.b.put(Op::Swap { d, m: Mem::at(at), old, new, size, f: Fl::Keep });
    let v = a.b.ext(Val::T(d), size, false, false);
    a.set(rm(c), v);
    Next
}

pub fn compare_two(a: &mut Arm, c: u32) -> Did {
    let (s, t) = (rm(c), rd(c));
    if (s | t) & 1 != 0 {
        return Unknown;
    }
    let at = a.rs(rn(c));
    let (o, p, x, y) = (a.r(s), a.r(s + 1), a.r(t), a.r(t + 1));
    if c >> 30 & 1 != 0 {
        let (lo, hi) = (a.b.tmp(), a.b.tmp());
        a.b.put(Op::Swap2 { lo, hi, m: Mem::at(at), old: [o, p], new: [x, y] });
        a.set(s, Val::T(lo));
        a.set(s + 1, Val::T(hi));
        return Next;
    }
    let join = |a: &mut Arm, x: Val, y: Val| {
        let x = a.b.ext(x, B4, false, false);
        let y = a.b.bin(Bin::Shl, B8, y, Val::C(32));
        a.b.bin(Bin::Or, B8, x, y)
    };
    let (old, new) = (join(a, o, p), join(a, x, y));
    let d = a.b.tmp();
    a.b.put(Op::Swap { d, m: Mem::at(at), old, new, size: B8, f: Fl::Keep });
    let x = a.b.ext(Val::T(d), B4, false, false);
    let y = a.b.bin(Bin::Shr, B8, Val::T(d), Val::C(32));
    a.set(s, x);
    a.set(s + 1, y);
    Next
}

/// The least and the most of two: what there is is read and changed if it is still the same, and if not the instruction is done again.
fn most(a: &mut Arm, c: u32, at: Val, v: Val, size: Size, op: u32) -> Did {
    let was = a.b.load(Mem::at(at), size, false, false);
    let sign = op < 6;
    let (x, y) = (a.b.ext(was, size, sign, false), a.b.ext(v, size, sign, false));
    let f = a.b.tmp();
    a.b.put(Op::GetFlags { d: f });
    a.b.bin_f(Bin::Sub, B8, x, y, Fl::Set);
    let new = a.b.pick([15, 12, 7, 2][op as usize - 4], x, y);
    a.b.put(Op::SetFlags { a: Val::T(f) });
    let d = a.b.tmp();
    a.b.put(Op::Swap { d, m: Mem::at(at), old: was, new, size, f: Fl::Keep });
    let there = a.b.ext(Val::T(d), size, false, false);
    let other = a.b.bin(Bin::Xor, B8, there, was);
    // Its operand may be this same register.
    if rd(c) != 31 {
        let had = a.r(rd(c));
        let now = kept(a, other, had, was);
        a.set(rd(c), now);
    }
    a.b.finish(End::IfBits { size: B8, a: other, bits: u64::MAX, zero: true, yes: To::Out(a.pc + 4), no: To::Out(a.pc) });
    Done
}

pub fn atomic(a: &mut Arm, c: u32) -> Did {
    let size = field(c, 30, 2) as Size;
    let at = a.rs(rn(c));
    let v = a.r(rm(c));
    let (op, v) = match field(c, 12, 4) {
        0 => (Locked::Add, v),
        1 => (Locked::And, a.b.un(Un::Not, B8, v)),
        2 => (Locked::Xor, v),
        3 => (Locked::Or, v),
        8 => (Locked::Xchg, v),
        // ldapr
        12 => {
            let v = a.b.load(Mem::at(at), size, false, false);
            a.set(rd(c), v);
            return Next;
        }
        o @ 4..=7 => return most(a, c, at, v, size, o),
        _ => return Unknown,
    };
    let d = a.b.tmp();
    a.b.put(Op::Fetch { op, d, m: Mem::at(at), a: v, size, f: Fl::Keep });
    let v = a.b.ext(Val::T(d), size, false, false);
    a.set(rd(c), v);
    Next
}

// ----------------------------------------------------------- several vectors

fn after_many(a: &mut Arm, c: u32, base: Val, bytes: i64) {
    if c >> 23 & 1 != 0 {
        let what = if rm(c) == 31 { After::Add(bytes) } else { After::AddRegister(a.r(rm(c))) };
        change(a, rn(c), base, what);
    }
}

/// `ld1` to `ld4` with whole vectors.
pub fn many(a: &mut Arm, c: u32) -> Did {
    // How many registers, and how many by element.
    let (n, by) = match field(c, 12, 4) {
        0 => (4, 4),
        2 => (4, 1),
        4 => (3, 3),
        6 => (3, 1),
        7 => (1, 1),
        8 => (2, 2),
        10 => (2, 1),
        _ => return Unknown,
    };
    let (q, load, esize) = (c >> 30 & 1, c >> 22 & 1 != 0, field(c, 10, 2));
    if by > 1 && esize == 3 && q == 0 {
        return Unknown;
    }
    let size = 3 + q as Size;
    let base = a.rs(rn(c));
    let t = |i: u32| (rd(c) + i) % 32;
    let how = [Val::C(rd(c) as u64), Val::C(by as u64), Val::C((esize << 1 | q) as u64)];
    if load {
        let v: [Val; 4] = std::array::from_fn(|i| if i < n as usize { a.b.load_v(Mem::at(base).plus((i as i32) << size), size) } else { ZERO });
        for i in 0..n {
            a.set_v(t(i), v[i as usize]);
        }
        after_many(a, c, base, (n as i64) << size);
        if by > 1 {
            a.b.call(slow::apart, how, false, false);
        }
        return Next;
    }
    if by > 1 {
        a.b.call(slow::together, how, false, false);
    }
    let base = a.rs(rn(c));
    for i in 0..n {
        let v = if by > 1 { a.b.get(MIDDLE + i as u8) } else { a.v(t(i)) };
        a.b.put(Op::StoreV { m: Mem::at(base).plus((i as i32) << size), a: v, size });
    }
    after_many(a, c, base, (n as i64) << size);
    Next
}

/// An element of a vector, changed for the low part of a whole register.
pub(crate) fn put_lane(a: &mut Arm, v: Val, x: Val, size: Size, n: u32) -> Val {
    let (op, wide) = [(Vop(0x66, 3, 0x20), false), (Vop(0x66, 1, 0xc4), false), (Vop(0x66, 3, 0x22), false), (Vop(0x66, 3, 0x22), true)][size as usize];
    let d = a.b.tmp();
    a.b.put(Op::VecIn { op, d, a: v, b: x, wide, n: Some(n as u8) });
    Val::T(d)
}

pub(crate) fn get_lane(a: &mut Arm, v: Val, size: Size, n: u32) -> Val {
    if size >= B4 && n == 0 {
        return a.b.from_vec(v, size == B8);
    }
    let (op, wide) = [(Vop(0x66, 3, 0x14), false), (Vop(0x66, 1, 0xc5), false), (Vop(0x66, 3, 0x16), false), (Vop(0x66, 3, 0x16), true)][size as usize];
    let d = a.b.tmp();
    a.b.put(Op::VecOut { op, d, a: v, wide, n: Some(n as u8) });
    Val::T(d)
}

/// All the elements the same.
pub(crate) fn all(a: &mut Arm, x: Val, size: Size, q: bool) -> Val {
    let x = match size {
        B1 => {
            let x = a.b.ext(x, B1, false, false);
            a.b.bin(Bin::Mul, B4, x, Val::C(0x0101_0101))
        }
        B2 => {
            let x = a.b.ext(x, B2, false, false);
            a.b.bin(Bin::Mul, B4, x, Val::C(0x0001_0001))
        }
        _ => x,
    };
    let v = a.b.to_vec(x, size == B8);
    let v = a.b.vec_n(Vop(0x66, 1, 0x70), v, v, if size == B8 { 0x44 } else { 0 });
    if q { v } else { crate::vector::half(a, v) }
}

/// One element of each register, or the same for all.
pub fn lane(a: &mut Arm, c: u32) -> Did {
    let (q, load, op, s) = (c >> 30 & 1, c >> 22 & 1 != 0, field(c, 13, 3), field(c, 12, 1));
    let low = field(c, 10, 2);
    let n = ((op & 1) << 1 | field(c, 21, 1)) + 1;
    let base = a.rs(rn(c));
    let t = |i: u32| (rd(c) + i) % 32;
    if op >= 6 {
        if !load || s != 0 {
            return Unknown;
        }
        let size = low as Size;
        let x: [Val; 4] = std::array::from_fn(|i| if i < n as usize { a.b.load(Mem::at(base).plus((i as i32) << size), size, false, false) } else { ZERO });
        for i in 0..n {
            let v = all(a, x[i as usize], size, q != 0);
            a.set_v(t(i), v);
        }
        after_many(a, c, base, (n as i64) << size);
        return Next;
    }
    let (size, at) = match (op >> 1, low) {
        (0, _) => (B1, q << 3 | s << 2 | low),
        (1, 0 | 2) => (B2, q << 2 | s << 1 | low >> 1),
        (2, 0) => (B4, q << 1 | s),
        (2, 1) if s == 0 => (B8, q),
        _ => return Unknown,
    };
    if load {
        let x: [Val; 4] = std::array::from_fn(|i| if i < n as usize { a.b.load(Mem::at(base).plus((i as i32) << size), size, false, false) } else { ZERO });
        for i in 0..n {
            let v = a.v(t(i));
            let v = put_lane(a, v, x[i as usize], size, at);
            a.set_v(t(i), v);
        }
    } else {
        for i in 0..n {
            let v = a.v(t(i));
            let x = get_lane(a, v, size, at);
            a.b.store(Mem::at(base).plus((i as i32) << size), x, size);
        }
    }
    after_many(a, c, base, (n as i64) << size);
    Next
}

const _: () = assert!(SP == 31 && V == 64);
