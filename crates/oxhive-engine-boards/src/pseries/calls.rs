// From: hw/intc/xics_spapr.c
// Spec: docs/engine-specs/pseries-calls.md, docs/engine-specs/pseries-vio.md
// Public: Linux on Power Architecture Reference, "Hypervisor Call Functions"
//
// Release 10.0.16 of QEMU.
//
// QEMU PowerPC pSeries Logical Partition (aka sPAPR) hardware System Emulator
//
// PAPR Virtualized Interrupt System, aka ICS/ICP aka xics
//
// Copyright (c) 2010-2011 David Gibson, IBM Corporation.
//
// Permission is hereby granted, free of charge, to any person obtaining a copy
// of this software and associated documentation files (the "Software"), to deal
// in the Software without restriction, including without limitation the rights
// to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
// copies of the Software, and to permit persons to whom the Software is
// furnished to do so, subject to the following conditions:
//
// The above copyright notice and this permission notice shall be included in
// all copies or substantial portions of the Software.
//
// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
// IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
// FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL
// THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
// LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
// OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN
// THE SOFTWARE.
//! The calls to the hypervisor that are done with the memory of the machine and with its devices: translation, terminal, interrupts and the firmware. Those that change a processor are of who runs it.
//!
//! **What the guest gives is not believed**: each number is compared with what there is before it is used, and no call does more than 512 entries or 2^20 bytes at once: it is given back to be done again.
use super::rtas::{self, Rtas};
use oxhive_engine_base::Space;
use oxhive_engine_chips::spapr_tce::{self, register as table};
use oxhive_engine_chips::{spapr_vty, xics};

const WELL: i64 = 0;
/// The terminal has no room now.
const BUSY: i64 = 1;
const NOBODY: i64 = -2;
const WRONG: i64 = -4;

/// The registers of the call, from R4 on: its arguments, and then its results.
pub type Registers = [u64; 9];

/// Where the tables of translation are: each one with its entries, and its registers after them.
pub const TABLES_LEN: u64 = 0x1000_0000;
pub const TABLE_REGISTERS: u64 = 0x800_0000;
const _: () = assert!(spapr_tce::MOST as u64 * 8 <= TABLE_REGISTERS);
/// A table of translation: where it is, and how many entries it has.
#[derive(Clone, Copy, Debug)]
pub struct Table {
    pub at: u64,
    pub entries: u64,
}

/// Those that one call writes, or takes from a list.
const AT_ONCE: u64 = 512;

/// Does the call of that number that the processor `server` made: what goes in R3. `None` if the processor has to make it again, as it is not done yet.
pub fn call(r: &mut Rtas, server: u32, number: u64, g: &mut Registers) -> Option<i64> {
    let done = match number {
        0x1c => get_entry(r, g),
        0x20 => return entries(r, g[0], g[1], 1, |_| Some(g[2])),
        0x138 => {
            // As many as the table has may be asked for in one, so it goes by parts.
            let Some(t) = r.tables.get(&g[0]).filter(|t| g[3] != 0 && g[3] <= t.entries).copied() else { return Some(WRONG) };
            let first = g[1] / spapr_tce::PAGE;
            if first >= t.entries || g[3] > t.entries - first {
                // Those that fit stay written.
                let fit = t.entries.saturating_sub(first);
                return stuff(r, g, fit).map(|()| WRONG);
            }
            return stuff(r, g, g[3]).map(|()| WELL);
        }
        0x13c => {
            if !g[2].is_multiple_of(spapr_tce::PAGE) || g[3] == 0 || g[3] > AT_ONCE {
                return Some(WRONG);
            }
            let memory = r.door.machine().memory();
            let mut list = vec![0; g[3] as usize * 8];
            if memory.read(g[2], &mut list).is_err() {
                return Some(WRONG);
            }
            return entries(r, g[0], g[1], g[3], |n| list.as_chunks::<8>().0.get(n as usize).map(|b| u64::from_be_bytes(*b)));
        }
        0x3c | 0x44 => load(r, g),
        0x40 | 0x48 => store(r, g),
        0x4c | 0x50 => WELL,
        0x54 => receive(r, g),
        0x58 => send(r, g),
        0x64 => own(r, server, |r, at| r.door.write(rtas::SPACE, at + xics::register::XIRR, &(g[0] as u32).to_be_bytes())),
        0x68 => own(r, server, |r, at| r.door.write(rtas::SPACE, at + xics::register::XIRR, &[g[0] as u8])),
        0x6c => own(r, u32::try_from(g[0]).unwrap_or(u32::MAX), |r, at| r.door.write(rtas::SPACE, at + xics::register::MFRR, &[g[1] as u8])),
        0x70 => own(r, u32::try_from(g[0]).unwrap_or(u32::MAX), |r, at| {
            let mut mfrr = [0];
            r.door.read(rtas::SPACE, at + xics::register::MFRR, &mut mfrr);
            (g[0], g[1]) = (word(r, at + xics::register::POLL).into(), mfrr[0].into());
        }),
        0x74 => own(r, server, |r, at| g[0] = word(r, at + xics::register::XIRR).into()),
        0xf000 => firmware(r, g[0]),
        0xf001 => return copy(r, g),
        _ => NOBODY,
    };
    Some(done)
}

fn word(r: &mut Rtas, at: u64) -> u32 {
    let mut b = [0; 4];
    r.door.read(rtas::SPACE, at, &mut b);
    u32::from_be_bytes(b)
}

/// With the registers of the interrupts of that processor.
fn own(r: &mut Rtas, server: u32, act: impl FnOnce(&mut Rtas, u64)) -> i64 {
    let Some(n) = r.servers.iter().position(|s| *s == server) else { return WRONG };
    act(r, rtas::PROCESSORS + n as u64 * xics::REGISTERS);
    WELL
}

/// The entry of a table where an address of its bus is.
fn place(r: &Rtas, number: u64, address: u64) -> Option<(Table, u64)> {
    let table = *r.tables.get(&number)?;
    let n = address / spapr_tce::PAGE;
    (n < table.entries).then_some((table, n))
}
fn get_entry(r: &mut Rtas, g: &mut Registers) -> i64 {
    let Some((t, n)) = place(r, g[0], g[1]) else { return WRONG };
    let mut b = [0; 8];
    r.door.read(rtas::SPACE, t.at + n * 8, &mut b);
    g[0] = u64::from_be_bytes(b);
    WELL
}
/// Writes so many entries, one after another. Those before one that is out of the table stay.
fn entries(r: &mut Rtas, number: u64, address: u64, count: u64, what: impl Fn(u64) -> Option<u64>) -> Option<i64> {
    let Some((t, first)) = place(r, number, address) else { return Some(WRONG) };
    let mut end = WELL;
    for n in 0..count {
        let Some(entry) = what(n).filter(|_| first + n < t.entries) else {
            end = WRONG;
            break;
        };
        r.door.write(rtas::SPACE, t.at + (first + n) * 8, &entry.to_be_bytes());
    }
    // A card may still be using what was taken away: the guest is not told before it lets go.
    (word(r, t.at + TABLE_REGISTERS + table::BUSY) == 0).then_some(end)
}
/// The same entry in the first `count`. `None` if there are more to do in the next turn: the registers say then what is left.
fn stuff(r: &mut Rtas, g: &mut Registers, count: u64) -> Option<()> {
    let now = count.min(AT_ONCE);
    if now != 0 {
        entries(r, g[0], g[1], now, |_| Some(g[2]))?;
    }
    if now < count {
        g[1] = g[1].saturating_add(now * spapr_tce::PAGE);
        g[3] -= now;
        return None;
    }
    Some(())
}

/// An access of 1, 2, 4 or 8 bytes, to a device too.
fn width(size: u64) -> Option<usize> {
    matches!(size, 1 | 2 | 4 | 8).then_some(size as usize)
}
fn load(r: &mut Rtas, g: &mut Registers) -> i64 {
    let Some(len) = width(g[0]) else { return WRONG };
    let mut b = [0; 8];
    r.door.read(Space::MEMORY, g[1], &mut b[8 - len..]);
    g[0] = u64::from_be_bytes(b);
    WELL
}
fn store(r: &mut Rtas, g: &mut Registers) -> i64 {
    let Some(len) = width(g[0]) else { return WRONG };
    r.door.write(Space::MEMORY, g[1], &g[2].to_be_bytes()[8 - len..]);
    WELL
}

/// The registers of a terminal. The number 0 is that of the first one, if there is no other with it.
pub fn terminal(r: &Rtas, unit: u64) -> Option<u64> {
    let own = r.terminals.iter().find(|(n, _)| u64::from(*n) == unit);
    own.or(r.terminals.iter().min_by_key(|(n, _)| *n).filter(|_| unit == 0)).map(|(_, at)| *at)
}
fn receive(r: &mut Rtas, g: &mut Registers) -> i64 {
    let Some(at) = terminal(r, g[0]) else { return WRONG };
    let mut b = [0; 16];
    let come = (word(r, at + spapr_vty::COUNT) as usize).min(b.len());
    r.door.read(rtas::SPACE, at + spapr_vty::LETTERS, &mut b);
    // The kernel drops a zero that comes after a carriage return, unless it is the first one.
    let cut = (1..come).find(|n| b[n - 1] == b'\r' && b[*n] == 0).unwrap_or(come);
    b[cut..].fill(0);
    r.door.write(rtas::SPACE, at + spapr_vty::COUNT, &(cut as u32).to_be_bytes());
    g[0] = cut as u64;
    let (high, low) = b.split_at(8);
    for (to, from) in g[1..3].iter_mut().zip([high, low]) {
        *to = from.iter().fold(0, |all, b| all << 8 | u64::from(*b));
    }
    WELL
}
fn send(r: &mut Rtas, g: &Registers) -> i64 {
    let Some(at) = terminal(r, g[0]).filter(|_| g[1] <= 16) else { return WRONG };
    let len = g[1] as usize;
    if (word(r, at + spapr_vty::ROOM) as usize) < len {
        return BUSY;
    }
    let mut all = [0; 16];
    all[..8].copy_from_slice(&g[2].to_be_bytes());
    all[8..].copy_from_slice(&g[3].to_be_bytes());
    for b in &all[..len] {
        r.door.write(rtas::SPACE, at + spapr_vty::LETTERS, &[*b]);
    }
    WELL
}

/// A call to the firmware: its number, how many arguments and how many results, and then all of them.
fn firmware(r: &mut Rtas, at: u64) -> i64 {
    let mut b = [0; 12];
    r.door.read(Space::MEMORY, at, &mut b);
    let [token, count, results] = [0, 4, 8].map(|n| u32::from_be_bytes([b[n], b[n + 1], b[n + 2], b[n + 3]]));
    let args = at.wrapping_add(12);
    let rets = args.wrapping_add(4 * u64::from(count));
    // Some kernels write their first letters with the number of another machine, before they look for it in the tree.
    let token = if token == 0xa { rtas::FIRST } else { token };
    let name = Rtas::names().find(|(_, n)| *n == token).map(|(name, _)| name);
    if name.and_then(|name| r.call(name, args, count, rets, results)).is_some() {
        return WELL;
    }
    if results != 0 {
        r.door.write(Space::MEMORY, rets, &(-3i32).to_be_bytes());
    }
    WRONG
}

/// Copies elements from one place of the memory to another, perhaps turned over: to, from, the power of their size, how many, and whether they are.
fn copy(r: &mut Rtas, g: &mut Registers) -> Option<i64> {
    const PART: usize = 4096;
    let [to, from, size, count, turns, ..] = *g;
    if size > 3 || count > 1 << 31 || turns > 1 || (to | from) & ((1 << size) - 1) != 0 {
        return Some(WRONG);
    }
    let len = count << size;
    let memory = r.door.machine().memory();
    if len == 0 {
        return Some(WELL);
    }
    if !memory.inside(from, len, false) || !memory.inside(to, len, true) {
        return Some(WRONG);
    }
    // From its end if it goes over itself forwards, so that nothing is read after it was written.
    let back = from < to && to - from < len;
    let mut now = len.min(1 << 20);
    let mut done = 0;
    let mut piece = [0; PART];
    while done < now {
        let part = (now - done).min(PART as u64);
        let at = if back { len - done - part } else { done };
        let bytes = &mut piece[..part as usize];
        if memory.read(from + at, bytes).is_err() {
            return Some(WRONG);
        }
        if turns == 1 {
            bytes.iter_mut().for_each(|b| *b = !*b);
        }
        if memory.write(to + at, bytes).is_err() {
            return Some(WRONG);
        }
        done += part;
    }
    now = len - done;
    if now == 0 {
        return Some(WELL);
    }
    g[3] = now >> size;
    if !back {
        (g[0], g[1]) = (to + done, from + done);
    }
    None
}
