// From: hw/net/pcnet.c
// From: hw/net/pcnet-pci.c
// Public: AMD, "Am79C970A PCnet-PCI II Single-Chip Full-Duplex Ethernet Controller" (19436)
//
// Release 10.0.16 of QEMU.
//
// QEMU AMD PC-Net II (Am79C970A) emulation
//
// Copyright (c) 2004 Antony T Curtis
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
//! AMD's PCnet-PCI II, the card of the first virtual machines of many makers.
//!
//! What is not as in the original: a packet waits while the guest has given nowhere to put it, and is not lost with `MISS`; one that goes out is waited for before the next one; one that would need more pieces than three goes in as many as it
//! needs; `STOP` stops also what goes out; `TXSTRT` is the bit of the data sheet and not its mask; and the CRC of the loop is the one of Ethernet.
use crate::later::Later;
use crate::wire::{News, Wire, address_of};
use oxhive_engine_base::*;
use oxhive_engine_net::sum;
use oxhive_engine_pci::{About, Bar, Cx, Function, Pci, Seat, Wide};

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<Pci<Pcnet>>();

state! {
    pub struct PcnetState: "pcnet", version 1 {
        csr: [u16; 128],
        bcr: [u16; 32],
        prom: [u8; 16],
        /// The register that is seen by its window.
        shown: u8,
        wire: Wire,
        /// It has not yet found the end of what the guest gave to go out.
        more: bool,
        /// When it looks again at the memory of the guest.
        looks: Option<Ns>,
    }
}

pub struct Pcnet {
    mac: [u8; 6],
    s: PcnetState,
    writes: Later,
    /// How many descriptors were used in this call, of those that come and of those that go: what is written in them is not seen until its end.
    used: [u32; 2],
}

/// Bits of `CSR0`, and of others.
#[rustfmt::skip]
mod bits {
    pub const INIT: u16 = 0x0001;
    pub const STRT: u16 = 0x0002;
    pub const STOP: u16 = 0x0004;
    pub const TDMD: u16 = 0x0008;
    pub const TXON: u16 = 0x0010;
    pub const RXON: u16 = 0x0020;
    pub const INEA: u16 = 0x0040;
    pub const INTR: u16 = 0x0080;
    pub const IDON: u16 = 0x0100;
    pub const TINT: u16 = 0x0200;
    pub const RINT: u16 = 0x0400;
    pub const MERR: u16 = 0x0800;
    pub const MISS: u16 = 0x1000;
    pub const CERR: u16 = 0x2000;
    pub const ERR: u16 = 0x8000;

    /// Of CSR3.
    pub const DXSUFLO: u16 = 0x0040;
    /// Of CSR4: what happened, and each one has its mask in the bit below.
    pub const TXSTRT: u16 = 0x0008;
    pub const UINT: u16 = 0x0040;
    pub const UINTCMD: u16 = 0x0080;
    pub const DPOLL: u16 = 0x1000;
    /// Of CSR5.
    pub const SPND: u16 = 0x0001;
    pub const LTINTEN: u16 = 0x4000;
    pub const TOKINTD: u16 = 0x8000;
    /// Of CSR15, the mode.
    pub const DRX: u16 = 0x0001;
    pub const DTX: u16 = 0x0002;
    pub const LOOP: u16 = 0x0004;
    pub const DXMTFCS: u16 = 0x0008;
    pub const INTL: u16 = 0x0040;
    pub const DRCVPA: u16 = 0x2000;
    pub const DRCVBC: u16 = 0x4000;
    pub const PROM: u16 = 0x8000;

    /// Of a descriptor, in the word of its state. Those below 0x100 are only in the long ones.
    pub const BAM: u16 = 0x0010;
    pub const LAFM: u16 = 0x0020;
    pub const PAM: u16 = 0x0040;
    pub const ENP: u16 = 0x0100;
    pub const STP: u16 = 0x0200;
    pub const CRC: u16 = 0x0800;
    pub const LTINT: u16 = 0x1000;
    pub const ADD_FCS: u16 = 0x2000;
    pub const D_ERR: u16 = 0x4000;
    pub const OWN: u16 = 0x8000;
    /// In its other word, when it went out badly.
    pub const LCAR: u32 = 0x0800_0000;
    pub const UFLO: u32 = 0x4000_0000;
    pub const BUFF: u32 = 0x8000_0000;
}
use bits::*;

/// Registers of the bus that do something.
const MC: usize = 2;
const LNKST: usize = 4;
const LED3: usize = 7;
const BSBC: usize = 18;
const SWS: usize = 20;
/// The ports are of 32 bits.
const DWIO: u16 = 0x80;

/// The lists: where each one begins, how many it has, and how many are left until its end.
const COMES: usize = 0;
const GOES: usize = 1;
const LISTS: [[usize; 3]; 2] = [[24, 76, 72], [30, 78, 74]];
/// A list has no more, and no call uses more than these.
const MOST: u32 = 512;
/// The longest packet, either way.
const LONGEST: usize = 4088;
const LOOKS: u16 = 0;

/// A descriptor, whatever its form.
#[derive(Clone, Copy)]
struct Descriptor {
    at: u64,
    to: u32,
    len: u16,
    state: u16,
    other: u32,
}
impl Descriptor {
    fn size(&self) -> usize {
        4096 - usize::from(self.len & 0xfff)
    }
}

/// How the guest writes them: by words as in the first cards, by longs, or by longs with the address in the middle.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Style {
    Words,
    Longs,
    Middle,
}

impl Pcnet {
    fn begin(mac: &[u8; 6], wire: Wire) -> PcnetState {
        let mut prom = [0; 16];
        prom[..6].copy_from_slice(mac);
        prom[9] = 0x11;
        (prom[14], prom[15]) = (0x57, 0x57);
        let all: u16 = prom.iter().map(|b| u16::from(*b)).sum();
        prom[12..14].copy_from_slice(&all.to_le_bytes());
        let mut bcr = [0; 32];
        for (n, v) in [(0, 5), (1, 5), (MC, 2), (LNKST, 0xc0), (5, 0x84), (6, 0x88), (LED3, 0x90), (BSBC, 0x9001), (19, 2), (SWS, 0x200), (22, 0xff06)] {
            bcr[n] = v;
        }
        let mut s = PcnetState { csr: [0; 128], bcr, prom, shown: 0, wire, more: false, looks: None };
        s.stop_all();
        s
    }

    fn style(&self) -> Style {
        match self.s.bcr[SWS] as u8 {
            1 | 2 => Style::Longs,
            3 => Style::Middle,
            _ => Style::Words,
        }
    }
    /// An address of 24 bits has its highest 8 in a register.
    fn whole(&self, at: u32) -> u64 {
        u64::from(if self.style() == Style::Words { at & 0xff_ffff | u32::from(self.s.csr[2] & 0xff00) << 16 } else { at })
    }
    fn long(&self, at: usize) -> u32 {
        u32::from(self.s.csr[at]) | u32::from(self.s.csr[at + 1]) << 16
    }
    fn set_long(&mut self, at: usize, value: u32) {
        (self.s.csr[at], self.s.csr[at + 1]) = (value as u16, (value >> 16) as u16);
    }

    fn list_len(&self, list: usize) -> u16 {
        self.s.csr[LISTS[list][1]].max(1)
    }
    fn left(&self, list: usize) -> u16 {
        let left = self.s.csr[LISTS[list][2]];
        if (1..=self.list_len(list)).contains(&left) { left } else { self.list_len(list) }
    }
    fn after(&self, list: usize, left: u16) -> u16 {
        if left <= 1 { self.list_len(list) } else { left - 1 }
    }
    fn advance(&mut self, list: usize) {
        self.s.csr[LISTS[list][2]] = self.after(list, self.left(list));
        self.used[list] += 1;
    }
    /// How many more of a list can be looked at in this call.
    fn budget(&self, list: usize) -> u32 {
        u32::from(self.list_len(list)).min(MOST).saturating_sub(self.used[list])
    }
    /// The descriptor of that place, if it is of the card.
    fn load(&self, list: usize, left: u16, memory: &Memory) -> Option<Descriptor> {
        let base = self.long(LISTS[list][0]);
        if base == 0 {
            return None;
        }
        let style = self.style();
        let step = if style == Style::Words { 8 } else { 16 };
        let at = u64::from(base.wrapping_add(u32::from(self.list_len(list) - left) * step));
        // Its owner first: the rest is of the card, and written, only after it.
        if memory.load_u8(at + if step == 8 { 3 } else { 7 }).ok()? & 0x80 == 0 {
            return None;
        }
        let mut b = [0; 12];
        memory.read(at, &mut b[..if step == 8 { 8 } else { 12 }]).ok()?;
        let word = |n: usize| u16::from_le_bytes([b[n], b[n + 1]]);
        let long = |n: usize| u32::from(word(n)) | u32::from(word(n + 2)) << 16;
        let d = match style {
            Style::Words => {
                let other = u32::from(word(6));
                Descriptor { at, to: long(0) & 0xff_ffff, len: word(4), state: word(2) & 0xff00, other: if list == GOES { other << 16 } else { other } }
            }
            Style::Longs => Descriptor { at, to: long(0), len: word(4), state: word(6), other: long(8) },
            Style::Middle => Descriptor { at, to: long(8), len: word(4), state: word(6), other: long(0) },
        };
        // The highest 4 of its length have to be ones, and in one for a packet that comes there are 4 zeros.
        let right = d.len >> 12 == 15 && (list == GOES || d.other & 0xf000 == 0);
        (right && d.state & OWN != 0).then_some(d)
    }
    /// Gives it back to the guest. Its owner goes last.
    fn give(&mut self, list: usize, d: &Descriptor) {
        let state = d.state & !OWN;
        match self.style() {
            Style::Words => {
                let other = if list == GOES { (d.other >> 16) as u16 } else { d.other as u16 };
                self.writes.small(d.at + 6, &other.to_le_bytes());
                self.writes.byte(d.at + 3, (state >> 8) as u8);
            }
            style => {
                self.writes.small(d.at + if style == Style::Longs { 8 } else { 0 }, &d.other.to_le_bytes());
                self.writes.byte(d.at + 6, state as u8);
                self.writes.byte(d.at + 7, (state >> 8) as u8);
            }
        }
    }

    /// Reads the block with which the guest says all at once.
    fn initialize(&mut self, cx: &mut Cx<'_, '_>) {
        let at = self.whole(self.long(1));
        let mut b = [0; 28];
        let words = self.style() == Style::Words;
        let read = cx.memory().and_then(|m| m.read(at, &mut b[..if words { 24 } else { 28 }]));
        if read.is_err() {
            self.s.csr[0] |= MERR;
            return;
        }
        let word = |n: usize| u16::from_le_bytes([b[n], b[n + 1]]);
        let long = |n: usize| u32::from(word(n)) | u32::from(word(n + 2)) << 16;
        let (address, groups, lists, comes, goes) = if words { (2, 8, 16, b[19] >> 5, b[23] >> 5) } else { (4, 12, 20, b[2] >> 4, b[3] >> 4) };
        let c = &mut self.s.csr;
        c[15] = word(0);
        for n in 0..3 {
            c[12 + n] = word(address + 2 * n);
        }
        for n in 0..4 {
            c[8 + n] = word(groups + 2 * n);
        }
        c[6] = u16::from(goes) << 12 | u16::from(comes) << 8;
        for (list, n) in [(COMES, comes), (GOES, goes)] {
            let len = 1 << n.min(9);
            (c[LISTS[list][1]], c[LISTS[list][2]]) = (len, len);
        }
        c[0] = c[0] & !STOP | IDON | INIT;
        for list in [COMES, GOES] {
            let base = self.whole(long(lists + 4 * list)) as u32;
            self.set_long(LISTS[list][0], base);
        }
    }

    fn write_first(&mut self, value: u16, cx: &mut Cx<'_, '_>) {
        let c = &mut self.s.csr[0];
        *c = *c & !(value & 0x7f00) & !INEA | value & INEA;
        // With the three, only the one that stops counts.
        let orders = if value & 7 == 7 { STOP } else { value };
        if *c & STOP == 0 && orders & STOP != 0 {
            *c = STOP;
            self.s.csr[4] &= !0x02c2;
            self.s.csr[5] &= !0x0011;
            self.s.more = false;
            self.s.wire.forget_sent(cx);
        }
        if self.s.csr[0] & INIT == 0 && orders & INIT != 0 {
            self.initialize(cx);
        }
        if self.s.csr[0] & STRT == 0 && orders & STRT != 0 {
            let mode = self.s.csr[15];
            let on = if mode & DTX == 0 { TXON } else { 0 } | if mode & DRX == 0 { RXON } else { 0 };
            self.s.csr[0] = self.s.csr[0] & !STOP | STRT | on;
            self.s.more = true;
        }
        if value & TDMD != 0 {
            self.s.more = true;
        }
    }
    fn read_control(&mut self, n: usize) -> u32 {
        match n {
            0 => {
                self.is_high();
                let c = self.s.csr[0];
                (c | if c & 0x7800 != 0 { ERR } else { 0 }).into()
            }
            16 | 17 => self.s.csr[n - 15].into(),
            58 => self.s.bcr[SWS].into(),
            // Which chip it is, whole for those that read 32 bits.
            88 => self.long(88),
            _ => self.s.csr[n].into(),
        }
    }
    fn write_control(&mut self, n: usize, value: u16, cx: &mut Cx<'_, '_>) {
        let still = self.s.csr[0] & STOP != 0 || self.s.csr[5] & SPND != 0;
        // Some bits go off by writing a one.
        let mixed = |old: u16, off: u16| value & !off | old & !value & off;
        let new = match n {
            0 => return self.write_first(value, cx),
            16 | 17 => return self.write_control(n - 15, value, cx),
            58 => return self.write_bus(SWS, value),
            1..=3 | 8..=15 | 18..=47 | 72 | 74 => value,
            4 => mixed(self.s.csr[4], 0x026a),
            5 => mixed(self.s.csr[5], 0x0a90),
            76 | 78 => if value == 0 { MOST as u16 } else { value },
            112 if still => value,
            _ => return,
        };
        self.s.csr[n] = new;
    }
    fn read_bus(&self, n: usize) -> u16 {
        match self.s.bcr.get(n) {
            None => 0,
            Some(v) if (LNKST..=LED3).contains(&n) => {
                let lit = self.s.wire.is_up() && v & 0x40 != 0;
                v & 0x7fff | u16::from(lit) << 15
            }
            Some(v) => *v,
        }
    }
    fn write_bus(&mut self, n: usize, value: u16) {
        match n {
            SWS => {
                if self.s.csr[0] & STOP != 0 || self.s.csr[5] & SPND != 0 {
                    let style = match value & 0xff {
                        0 => value & 0xfc00 | 0x200,
                        1 => value & 0xfcff | 0x100,
                        2 | 3 => value | 0x300,
                        _ => 0x200,
                    };
                    self.s.bcr[SWS] = style;
                }
            }
            MC | LNKST..=LED3 | 9 | BSBC | 19 | 22 => self.s.bcr[n] = value,
            _ => {}
        }
    }

    /// Whether it interrupts. It writes it also in its register.
    fn is_high(&mut self) -> bool {
        let c = &mut self.s.csr;
        if c[4] & UINTCMD != 0 {
            c[4] = c[4] & !UINTCMD | UINT;
        }
        let wanted = c[0] & !c[3] & 0x5f00 != 0 || c[4] >> 1 & !c[4] & 0x0115 != 0 || c[5] >> 1 & c[5] & 0x0048 != 0 || c[4] & UINT != 0;
        // These two do not ask whether interrupts are on.
        let always = c[5] >> 1 & c[5] & 0x0500 != 0;
        c[0] = c[0] & !INTR | if wanted || always { INTR } else { 0 };
        wanted && c[0] & INEA != 0 || always
    }

    fn receives(&self) -> bool {
        let c = &self.s.csr;
        c[0] & (STOP | RXON) == RXON && c[5] & SPND == 0 && c[15] & (DRX | LOOP) == 0
    }
    /// By which of its filters a packet comes in.
    fn is_for_us(&self, p: &[u8]) -> Option<u16> {
        let to = p.first_chunk::<6>()?;
        let c = &self.s.csr;
        let mode = c[15];
        let word = |n: usize| u16::from_le_bytes([to[n], to[n + 1]]);
        if mode & PROM != 0 {
            Some(0)
        } else if mode & DRCVPA == 0 && [word(0), word(2), word(4)] == c[12..15] {
            Some(PAM)
        } else if *to == [0xff; 6] {
            // As in the original, one for all is also of a group.
            (mode & DRCVBC == 0).then_some(BAM).or_else(|| self.is_of_group(to))
        } else {
            self.is_of_group(to)
        }
    }
    fn is_of_group(&self, to: &[u8; 6]) -> Option<u16> {
        let n = (sum::crc(to) >> 26) as usize;
        (to[0] & 1 == 1 && self.s.csr[8 + n / 16] >> (n % 16) & 1 == 1).then_some(LAFM)
    }
    /// Gives a packet to the guest, with 4 bytes of CRC that are `last`, or nothing if they are already there. False if there is no room for it yet.
    fn receive(&mut self, bytes: &std::sync::Arc<[u8]>, last: Option<[u8; 4]>, bad: bool, cx: &mut Cx<'_, '_>) -> bool {
        let Some(filter) = self.is_for_us(bytes) else { return true };
        if bytes.len() > LONGEST {
            return true;
        }
        let Ok(memory) = cx.memory() else { return false };
        if self.load(COMES, self.left(COMES), memory).is_none() {
            // The guest may have begun again at another place.
            let mut left = self.left(COMES);
            for _ in 1..self.budget(COMES) {
                left = self.after(COMES, left);
                if self.load(COMES, left, memory).is_some() {
                    self.s.csr[LISTS[COMES][2]] = left;
                    break;
                }
            }
        }
        let len = bytes.len() + if last.is_some() { 4 } else { 0 };
        let (mut all, mut room, mut left) = (Vec::new(), 0, self.left(COMES));
        while room < len {
            let found = if all.len() < self.budget(COMES) as usize { self.load(COMES, left, memory) } else { None };
            let Some(d) = found else {
                // One for which the whole list is too little would wait for ever, and all the others behind it.
                let never = all.len() >= u32::from(self.list_len(COMES)).min(MOST) as usize;
                if never {
                    self.s.csr[0] |= MISS;
                    self.s.csr[112] = self.s.csr[112].wrapping_add(1);
                }
                return never;
            };
            room += d.size();
            all.push(d);
            left = self.after(COMES, left);
        }
        self.set_long(28, all[0].at as u32);
        let (mut from, count) = (0, all.len());
        for (n, mut d) in all.into_iter().enumerate() {
            let end = (from + d.size()).min(len);
            let to = self.whole(d.to);
            self.writes.part(to, bytes, from.min(bytes.len()), end.min(bytes.len()));
            if let Some(last) = &last
                && end > bytes.len()
            {
                let first = from.max(bytes.len());
                self.writes.small(to + (first - from) as u64, &last[first - bytes.len()..end - bytes.len()]);
            }
            from = end;
            d.state = if n == 0 { STP } else { 0 };
            if n + 1 == count {
                d.state |= ENP | filter | if bad { CRC | D_ERR } else { 0 };
                d.other = len as u32;
            }
            self.give(COMES, &d);
            self.advance(COMES);
        }
        self.s.csr[0] |= RINT;
        true
    }
    /// Those that wait, while there is room.
    fn take(&mut self, cx: &mut Cx<'_, '_>) {
        if self.s.wire.held.is_empty() || !self.receives() {
            return;
        }
        let all = std::mem::take(&mut self.s.wire.held);
        let n = all.iter().position(|p| !self.receive(&p.bytes, Some([0; 4]), false, cx)).unwrap_or(all.len());
        self.s.wire.held = all;
        self.s.wire.held.drain(..n);
    }

    /// Goes on with what goes out, until something has to be waited for.
    fn send(&mut self, cx: &mut Cx<'_, '_>) {
        while self.s.more && !self.s.wire.is_sending() && self.s.csr[5] & SPND == 0 {
            if self.s.csr[0] & (STOP | TXON) != TXON {
                self.s.more = false;
                return;
            }
            let Ok(memory) = cx.memory() else {
                self.s.csr[0] |= MERR;
                self.s.more = false;
                return;
            };
            let mode = self.s.csr[15];
            let loops = mode & LOOP != 0;
            let dead = !self.s.wire.is_up() && (!loops || mode & INTL == 0 && self.s.bcr[MC] & 0x4000 == 0);
            let (mut all, mut bytes) = (Vec::<Descriptor>::new(), Vec::new());
            // Where the packet begins in those, and whether it can go.
            let (mut first, mut fits, mut whole) = (None, true, false);
            let mut left = self.left(GOES);
            let most = self.budget(GOES) as usize;
            while all.len() < most && !whole {
                let Some(mut d) = self.load(GOES, left, memory) else { break };
                left = self.after(GOES, left);
                if all.is_empty() {
                    self.s.csr[34] = d.at as u16;
                    self.s.csr[35] = (d.at >> 16) as u16;
                }
                if d.state & STP != 0 {
                    (first, fits) = (Some(all.len()), true);
                    bytes.clear();
                }
                if dead {
                    d.other |= LCAR;
                    d.state |= D_ERR;
                } else if first.is_some() {
                    let (from, n) = (bytes.len(), d.size());
                    fits &= from + n <= LONGEST;
                    if fits {
                        bytes.resize(from + n, 0);
                        fits = memory.read(self.whole(d.to), &mut bytes[from..]).is_ok();
                    }
                }
                whole = first.is_some() && d.state & ENP != 0;
                all.push(d);
            }
            if all.is_empty() {
                // There are no more, or no more in this call.
                self.s.more = most == 0;
                return;
            }
            if !whole && all.len() == most && most < u32::from(self.list_len(GOES)).min(MOST) as usize {
                // It was cut only by the end of this call: whole in the next one.
                return;
            }
            let mut causes = 0;
            if dead {
                causes |= CERR;
            } else if !whole && all.len() < most && let Some(f) = first {
                // The guest gave the beginning of a packet, and not its end.
                all[f].other |= BUFF | UFLO;
                all[f].state |= D_ERR;
                causes |= TINT;
                if self.s.csr[3] & DXSUFLO == 0 {
                    self.s.csr[0] &= !TXON;
                }
            }
            let quiet = self.s.csr[5] & TOKINTD != 0;
            let asked = self.s.csr[5] & LTINTEN != 0 && all.iter().any(|d| d.state & LTINT != 0);
            causes |= if !quiet || asked { TINT } else { 0 };
            self.s.csr[0] |= causes;
            let adds = first.is_some_and(|f| all[f].state & ADD_FCS != 0);
            for d in &all {
                self.give(GOES, d);
                self.advance(GOES);
            }
            if dead || !whole || !fits || bytes.len() < 14 {
                continue;
            }
            self.s.csr[4] |= TXSTRT;
            if loops {
                // In the first style of longs that bit says the opposite.
                let adds = if self.s.bcr[SWS] as u8 == 1 { !adds } else { adds };
                self.back(bytes, adds, cx);
            } else {
                self.s.wire.send(Packet { bytes: bytes.into(), work: Work::default() }, cx);
            }
        }
    }
    /// A packet that comes back by itself, with its CRC: that of the card, or that of the guest, that may be wrong.
    fn back(&mut self, bytes: Vec<u8>, adds: bool, cx: &mut Cx<'_, '_>) {
        let c = &self.s.csr;
        if c[0] & RXON == 0 || c[15] & DRX != 0 {
            return;
        }
        let right = |p: &[u8]| (!sum::crc(p)).to_le_bytes();
        let (last, bad) = if adds || c[15] & DXMTFCS == 0 || bytes.len() < 64 {
            (Some(right(&bytes)), false)
        } else {
            let (p, theirs) = bytes.split_at(bytes.len() - 4);
            (None, right(p) != theirs)
        };
        // Without room it is lost: there is no cable where it could wait.
        self.receive(&bytes.into(), last, bad, cx);
    }

    fn end(&mut self, cx: &mut Cx<'_, '_>) {
        self.take(cx);
        self.send(cx);
        let listens = self.receives();
        self.s.wire.listen(listens, Takes::default(), cx);
        let c = &self.s.csr;
        let works = c[0] & STOP == 0 && c[5] & SPND == 0;
        let waits = !self.s.wire.held.is_empty() && listens;
        let polls = c[0] & TXON != 0 && c[4] & DPOLL == 0 && !self.s.wire.is_sending();
        self.s.looks = if works && (waits || polls || self.s.more && !self.s.wire.is_sending()) {
            // In units of 30 ns. A guest that wants it nearer than this would only take time from itself.
            let every = if self.s.more { 0 } else { (65536 - u64::from(c[47])) * 30 };
            self.s.looks.or(Some(cx.now().after(every.max(100_000))))
        } else {
            None
        };
        // What is said goes out when the call has ended, so after what is written. Nothing may fail after the memory has changed.
        self.say(cx);
        self.writes.end(cx);
    }
    fn say(&mut self, cx: &mut Cx<'_, '_>) {
        let high = self.is_high();
        cx.pin(high);
        cx.wake(LOOKS, self.s.looks);
    }
    fn first(&mut self) {
        self.writes.begin();
        self.used = [0; 2];
    }
    fn is_wide(&self) -> bool {
        self.s.bcr[BSBC] & DWIO != 0
    }
}

impl PcnetState {
    /// The reset of its port: the registers of the bus stay, but for the width of its ports.
    fn stop_all(&mut self) {
        let c = &mut self.csr;
        for n in [3, 5, 6, 8, 9, 10, 11, 24, 25, 30, 31, 94, 112, 114, 122, 124] {
            c[n] = 0;
        }
        for (n, two) in self.prom[..6].as_chunks::<2>().0.iter().enumerate() {
            c[12 + n] = u16::from_le_bytes(*two);
        }
        c[15] &= 0x21c4;
        for (n, v) in [(0, STOP), (4, 0x0115), (72, 1), (74, 1), (76, 1), (78, 1), (80, 0x1410), (88, 0x1003), (89, 0x0262), (100, 0x0200), (103, 0x0105)] {
            c[n] = v;
        }
        self.bcr[BSBC] &= !DWIO;
        self.shown = 0;
        self.more = false;
        self.looks = None;
    }
}

impl Function for Pcnet {
    const NAME: &'static str = "pcnet";
    type Setup = [u8; 6];
    type State = PcnetState;

    const OPTIONS: &'static [Opt] = &[Opt { name: "mac", kind: "text", about: "its address, as 52:54:00:12:34:56" }];
    fn setup(options: &Options) -> Result<[u8; 6], Refused> {
        address_of(options)
    }
    fn new(mac: [u8; 6]) -> Result<Self, Refused> {
        Ok(Pcnet { mac, s: Pcnet::begin(&mac, Wire::default()), writes: Later::default(), used: [0; 2] })
    }
    fn about(&self, _: &Seat) -> About {
        About {
            vendor: 0x1022,
            device: 0x2000,
            revision: 0x10,
            class: 0x02_00_00,
            subsystem: Some((0, 0)),
            pin: Some(0),
            bars: vec![Bar::new(0, Wide::Ports, Area::new("pcnet-io", 0x20)), Bar::new(1, Wide::Memory, Area::new("pcnet-mmio", 0x20))],
            // It answers in a middle time, and says how often and how long it wants the bus.
            begin: vec![(0x06, vec![0x80, 0x02]), (0x3e, vec![0x06, 0xff])],
            ..About::default()
        }
    }
    fn state(&mut self) -> &mut PcnetState {
        &mut self.s
    }
    fn check(&self, s: &PcnetState) -> Result<(), Refused> {
        if s.shown > 127 {
            return Err(Refused::new("the card shows a register that it has not"));
        }
        s.wire.check()
    }
    fn resume(&mut self, cx: &mut Cx<'_, '_>) {
        self.first();
        self.s.wire.resume(cx);
        self.say(cx);
    }
    fn reset(&mut self, _: Reset, cx: &mut Cx<'_, '_>) {
        self.first();
        let mut wire = std::mem::take(&mut self.s.wire);
        wire.reset(cx);
        self.s = Pcnet::begin(&self.mac, wire);
        self.say(cx);
    }

    /// Both windows are the same: the first 16 are its PROM.
    fn read(&mut self, place: Place, size: Size, cx: &mut Cx<'_, '_>) -> u64 {
        self.first();
        let at = place.at as usize;
        let (wide, n) = (self.is_wide(), size.bytes());
        if at < 0x10 {
            let whole = if wide { n == 4 } else { n <= 2 };
            return match self.s.prom.get(at..at + n) {
                Some(b) if whole && at.is_multiple_of(n) => b.iter().rev().fold(0, |v, b| v << 8 | u64::from(*b)),
                _ => size.mask(),
            };
        }
        let shown = self.s.shown.into();
        let value = match (at - 0x10, n, wide) {
            (0, 2, false) | (0, 4, true) => self.read_control(shown),
            (2, 2, false) | (4, 4, true) => shown as u32,
            (4, 2, false) | (8, 4, true) => {
                self.s.stop_all();
                self.s.wire.forget_sent(cx);
                self.s.wire.held.clear();
                self.end(cx);
                0
            }
            (6, 2, false) | (12, 4, true) => self.read_bus(shown).into(),
            _ => return size.mask(),
        };
        u64::from(value) & size.mask()
    }
    fn write(&mut self, place: Place, size: Size, value: u64, cx: &mut Cx<'_, '_>) {
        self.first();
        let at = place.at as usize;
        let (wide, n) = (self.is_wide(), size.bytes());
        if at < 0x10 {
            let whole = if wide { n == 4 } else { n <= 2 };
            if whole && at.is_multiple_of(n) && self.s.bcr[MC] & 0x100 != 0
                && let Some(to) = self.s.prom.get_mut(at..at + n)
            {
                to.copy_from_slice(&value.to_le_bytes()[..n]);
            }
            return;
        }
        let shown = self.s.shown.into();
        match (at - 0x10, n, wide) {
            (0, 2, false) | (0, 4, true) => self.write_control(shown, value as u16, cx),
            (2, 2, false) | (4, 4, true) => self.s.shown = value as u8 & 0x7f,
            (6, 2, false) | (12, 4, true) => self.write_bus(shown, value as u16),
            // This turns its ports into those of 32 bits, and does nothing more.
            (0, 4, false) => self.s.bcr[BSBC] |= DWIO,
            _ => {}
        }
        self.end(cx);
    }
    fn due(&mut self, _: u16, cx: &mut Cx<'_, '_>) {
        self.first();
        self.s.looks = None;
        self.s.more |= self.s.csr[4] & DPOLL == 0;
        self.end(cx);
    }
    fn answered(&mut self, ask: Ask, answer: &Answer, cx: &mut Cx<'_, '_>) {
        self.first();
        // Once one has gone the next one is looked for.
        if self.s.wire.answered(ask, answer, cx) == News::Went {
            self.s.more = true;
        }
        self.end(cx);
    }
    fn configured(&mut self, at: usize, _: usize, cx: &mut Cx<'_, '_>) {
        self.first();
        if at < 8 {
            self.end(cx);
        }
    }
}
