// From: hw/dma/i8257.c
// Public: 8237A High Performance Programmable DMA Controller, Intel
//
// Copyright (c) 2003-2004 Vassili Karpov (malc)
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
//! The 8237 of a PC, that says to the slow devices where in the memory their bytes go. A PC has two; the second one (`wide`) counts in words.
//!
//! **It asks nobody.** A device raises its line, and if the guest let that channel through, it is given a `Grant` by the same number of line: where, and how many bytes. It copies them itself, whenever it
//! wants, and says how many (`Grant::moved`). If the guest changes its mind the grant is taken back. So nothing goes round while a device waits, and the guest can read at any moment how far it is.
use oxhive_engine_base::*;

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<Dma>();

state! {
    /// What a device may do with the memory. It is part of the state of that device.
    pub struct Grant: "grant of DMA", version 1 {
        number: u32,
        at: u32,
        left: u32,
        /// Nothing is copied: it is only counted.
        only_counts: bool,
        down: bool,
    }
}

const ONLY_COUNTS: u64 = 1 << 32;
const DOWN: u64 = 1 << 33;

impl Grant {
    /// From what comes to `message`. `None`: the one that there was is taken back.
    pub fn of(at: u64, data: u64) -> Option<Grant> {
        let left = data as u32;
        (left != 0).then_some(Grant { number: (data >> 32) as u32, at: at as u32, left, only_counts: at & ONLY_COUNTS != 0, down: at & DOWN != 0 })
    }
    /// How many bytes it is still for. With none left, the count of the guest has ended.
    pub fn left(&self) -> usize {
        self.left as usize
    }
    fn go(&mut self, n: usize) {
        self.left -= n as u32;
        self.at = if self.down { self.at.wrapping_sub(n as u32) } else { self.at.wrapping_add(n as u32) };
    }
    /// From the memory to `out`, as many as there are left. The memory that there is not is read as zeros.
    pub fn read(&mut self, memory: &Memory, out: &mut [u8]) -> usize {
        let n = out.len().min(self.left());
        let out = &mut out[..n];
        out.fill(0);
        if !self.only_counts && self.down {
            for (k, b) in out.iter_mut().enumerate() {
                let _ = memory.read(self.at.wrapping_sub(k as u32).into(), std::slice::from_mut(b));
            }
        } else if !self.only_counts {
            let _ = memory.read(self.at.into(), out);
        }
        self.go(n);
        n
    }
    /// To the memory, as many as there are left.
    pub fn write(&mut self, memory: &Memory, bytes: &[u8]) -> usize {
        let bytes = &bytes[..bytes.len().min(self.left())];
        if !self.only_counts && self.down {
            for (k, b) in bytes.iter().enumerate() {
                let _ = memory.write(self.at.wrapping_sub(k as u32).into(), std::slice::from_ref(b));
            }
        } else if !self.only_counts {
            let _ = memory.write(self.at.into(), bytes);
        }
        self.go(bytes.len());
        bytes.len()
    }
    /// Says that so many have been copied, by the line with which it was asked for.
    pub fn moved(&self, cx: &mut Cx, line: u16, n: usize) {
        cx.send(line, self.number.into(), n as u64);
    }
}

state! {
    pub struct ChannelState: "channel of the 8237", version 1 {
        /// As the guest wrote them.
        address: u16,
        count: u16,
        mode: u8,
        page: u8,
        page_high: u8,
        /// Where it began, in bytes, without the page; and how many have gone.
        start: u32,
        moved: u32,
        /// The number of the grant that somebody has.
        granted: Option<u32>,
    }
}

state! {
    /// What a guest can notice of it.
    pub struct DmaState: "i8257", version 1 {
        channels: [ChannelState; 4],
        command: u8,
        masked: u8,
        /// The channels whose count has ended since the guest last looked.
        ended: u8,
        /// The second byte of a pair is next.
        second: bool,
        /// Who asks: the lines, and the guest itself.
        lines: u8,
        by_hand: u8,
        numbers: u32,
    }
}

mod mode {
    /// To the memory, from it, or none of them: only to count.
    pub const COPIES: u8 = 0x0c;
    /// It begins again when it ends.
    pub const AGAIN: u8 = 0x10;
    pub const DOWN: u8 = 0x20;
}
/// The command that stops all of it. Those of `UNKNOWN` are left out.
const STOP: u8 = 4;
const UNKNOWN: u8 = !STOP;

mod area {
    pub const CHANNELS: u16 = 0;
    pub const CONTROL: u16 = 1;
    pub const PAGE_0: u16 = 3;
    pub const HIGH_PAGES: u16 = 4;
    pub const HIGH_PAGE_0: u16 = 5;
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Setup {
    /// The one that counts in words.
    pub wide: bool,
}

pub struct Dma {
    setup: Setup,
    s: DmaState,
}

const NEW: ChannelState = ChannelState { address: 0, count: 0, mode: 0, page: 0, page_high: 0, start: 0, moved: 0, granted: None };

fn new_state() -> DmaState {
    DmaState { channels: [NEW; 4], command: 0, masked: 0xff, ended: 0, second: false, lines: 0, by_hand: 0, numbers: 0 }
}

impl Dma {
    fn shift(&self) -> u32 {
        self.setup.wide.into()
    }
    fn total(&self, c: &ChannelState) -> u32 {
        (u32::from(c.count) + 1) << self.shift()
    }

    /// Takes back what was granted.
    fn take_back(&mut self, n: usize, cx: &mut Cx) {
        if self.s.channels[n].granted.take().is_some() {
            cx.send(n as u16, 0, 0);
        }
    }
    /// Grants what can be granted, and takes back the rest.
    fn plan(&mut self, cx: &mut Cx) {
        for n in 0..4 {
            let c = &self.s.channels[n];
            let left = self.total(c).saturating_sub(c.moved);
            let goes = (self.s.lines | self.s.by_hand) & !self.s.masked & 1 << n != 0 && self.s.command & STOP == 0 && left > 0;
            if goes == c.granted.is_some() {
                continue;
            }
            if !goes {
                self.take_back(n, cx);
                continue;
            }
            let down = c.mode & mode::DOWN != 0;
            let page = u32::from(c.page_high & 0x7f) << 24 | u32::from(c.page) << 16;
            let start = page | c.start;
            let mut at = u64::from(if down { start.wrapping_sub(c.moved) } else { start.wrapping_add(c.moved) });
            if c.mode & mode::COPIES == 0 {
                at |= ONLY_COUNTS;
            }
            if down {
                at |= DOWN;
            }
            self.s.numbers = self.s.numbers.wrapping_add(1);
            self.s.channels[n].granted = Some(self.s.numbers);
            cx.send(n as u16, at, u64::from(self.s.numbers) << 32 | u64::from(left));
        }
    }

    /// Which of the two bytes of a pair is next: how much it is moved.
    fn next_byte(&mut self) -> u32 {
        self.s.second = !self.s.second;
        if self.s.second { 0 } else { 8 }
    }
    fn read_channel(&mut self, at: usize) -> u8 {
        let byte = self.next_byte();
        let c = &self.s.channels[at >> 1];
        let value = if at & 1 != 0 {
            (u32::from(c.count) << self.shift()).wrapping_sub(c.moved)
        } else if c.mode & mode::DOWN != 0 {
            c.start.wrapping_sub(c.moved)
        } else {
            c.start.wrapping_add(c.moved)
        };
        (value >> (self.shift() + byte)) as u8
    }
    fn write_channel(&mut self, at: usize, value: u8, cx: &mut Cx) {
        let n = at >> 1;
        self.take_back(n, cx);
        let (byte, shift) = (self.next_byte(), self.shift());
        let c = &mut self.s.channels[n];
        let whole = if at & 1 != 0 { &mut c.count } else { &mut c.address };
        *whole = *whole & (0xff00 >> byte) | u16::from(value) << byte;
        if byte != 0 {
            (c.start, c.moved) = (u32::from(c.address) << shift, 0);
        }
        let total = self.total(&self.s.channels[n]);
        self.s.channels[n].moved = self.s.channels[n].moved.min(total);
        self.plan(cx);
    }

    fn read_control(&mut self, at: u64) -> u8 {
        match at {
            0 => (self.s.lines | self.s.by_hand) << 4 | std::mem::take(&mut self.s.ended),
            1 => self.s.masked,
            _ => 0,
        }
    }
    fn write_control(&mut self, at: u64, value: u8, cx: &mut Cx) {
        let n = usize::from(value & 3);
        let bit = 1 << n;
        match at {
            0 if value & UNKNOWN == 0 => self.s.command = value,
            1 => {
                self.s.by_hand = if value & 4 != 0 { self.s.by_hand | bit } else { self.s.by_hand & !bit };
                self.s.ended &= !bit;
            }
            2 => self.s.masked = if value & 4 != 0 { self.s.masked | bit } else { self.s.masked & !bit },
            3 => {
                self.take_back(n, cx);
                self.s.channels[n].mode = value;
            }
            4 => self.s.second = false,
            5 => {
                self.s.second = false;
                (self.s.masked, self.s.ended, self.s.command, self.s.by_hand) = (0xff, 0, 0, 0);
            }
            6 => self.s.masked = 0,
            7 => self.s.masked = value,
            _ => {}
        }
        self.plan(cx);
    }

    fn page(&mut self, place: Place) -> (usize, &mut u8) {
        let n = match (place.area, place.at) {
            (area::PAGE_0 | area::HIGH_PAGE_0, _) => 0,
            (_, 0) => 2,
            (_, 1) => 3,
            _ => 1,
        };
        let c = &mut self.s.channels[n];
        (n, if place.area >= area::HIGH_PAGES { &mut c.page_high } else { &mut c.page })
    }
}

impl Device for Dma {
    const NAME: &'static str = "i8257";
    type Setup = Setup;
    type State = DmaState;

    const OPTIONS: &'static [Opt] = &[Opt { name: "dshift", kind: "number", about: "1: the one that counts in words (0)" }];
    fn setup(options: &Options) -> Result<Setup, Refused> {
        match options.number("dshift")? {
            None | Some(0) => Ok(Setup { wide: false }),
            Some(1) => Ok(Setup { wide: true }),
            Some(n) => Err(Refused::new(format!("dshift={n}: it is 0 or 1"))),
        }
    }

    fn new(setup: Setup) -> Result<Self, Refused> {
        Ok(Dma { setup, s: new_state() })
    }
    fn shape(&self) -> Shape {
        let area = |name, size| Area::new(name, size).works(Size::One, Size::One);
        Shape {
            areas: vec![
                area("dma-chan", 8 << self.shift()),
                area("dma-cont", 8 << self.shift()),
                area("dma-page", 3),
                area("dma-page-0", 1),
                area("dma-pageh", 3),
                area("dma-pageh-0", 1),
            ],
            lines_in: vec![Lines { name: "dreq", first: 0, count: 4 }],
            lines_out: vec![Lines { name: "dack", first: 0, count: 4 }],
        }
    }
    fn state(&mut self) -> &mut DmaState {
        &mut self.s
    }

    fn check(&self, s: &DmaState) -> Result<(), Refused> {
        let good = s.lines < 16
            && s.by_hand < 16
            && s.ended < 16
            && s.command & UNKNOWN == 0
            && s.channels.iter().all(|c| {
                let total = self.total(c);
                c.start < 0x1_0000 << self.shift() && c.moved <= total && (c.granted.is_none() || c.moved < total)
            });
        if good { Ok(()) } else { Err(Refused::new("its registers do not agree with each other")) }
    }

    fn resume(&mut self, _cx: &mut Cx) {}
    fn reset(&mut self, _why: Reset, _cx: &mut Cx) {
        self.s = new_state();
    }

    fn read(&mut self, place: Place, _size: Size, _cx: &mut Cx) -> u64 {
        let at = place.at >> self.shift();
        let value = match place.area {
            area::CHANNELS => self.read_channel(at as usize & 7),
            area::CONTROL => self.read_control(at),
            _ => *self.page(place).1,
        };
        value.into()
    }
    fn write(&mut self, place: Place, _size: Size, value: u64, cx: &mut Cx) {
        let (at, value) = (place.at >> self.shift(), value as u8);
        match place.area {
            area::CHANNELS => self.write_channel(at as usize & 7, value, cx),
            area::CONTROL => self.write_control(at, value, cx),
            _ => {
                let (n, page) = self.page(place);
                *page = value;
                self.take_back(n, cx);
                self.plan(cx);
            }
        }
    }

    fn line(&mut self, line: u16, high: bool, cx: &mut Cx) {
        let bit = 1 << line;
        self.s.lines = if high { self.s.lines | bit } else { self.s.lines & !bit };
        self.plan(cx);
    }
    /// Somebody copied so many bytes with the grant of that number.
    fn message(&mut self, line: u16, at: u64, data: u64, cx: &mut Cx) {
        let n = usize::from(line & 3);
        // One that was taken back while it was copied does not count.
        if self.s.channels[n].granted.map(u64::from) != Some(at) {
            return;
        }
        let total = self.total(&self.s.channels[n]);
        let c = &mut self.s.channels[n];
        c.moved = c.moved.saturating_add(u32::try_from(data).unwrap_or(u32::MAX)).min(total);
        if c.moved == total {
            c.granted = None;
            if c.mode & mode::AGAIN != 0 {
                c.moved = 0;
            }
            self.s.ended |= 1 << n;
            self.s.by_hand &= !(1 << n);
            self.plan(cx);
        }
    }
}
