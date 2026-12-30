// From: hw/display/vga.c
// From: hw/display/vga_int.h
// Public: IBM VGA/XGA Technical Reference Manual, IBM, May 1992
//
// Release 10.0.16 of QEMU.
//
// Copyright (c) 2003-2004 Fabrice Bellard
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
//! The chip of a VGA with the display registers of Bochs: its registers and the way to its memory, whatever bus it is in. How its picture comes out of them is in [`crate::scan`].
use crate::regs::{attribute as att, crt, dispi, graphics as gfx, port, sequencer as seq};
use oxhive_engine_base::{Buffer, Memory, Part, Refused, state};

const MIB: u64 = 1 << 20;

state! {
    /// What a guest can notice of a VGA, besides its memory.
    pub struct VgaState: "vga", version 1 {
        pub latch: u32,
        pub sr_index: u8,
        pub sr: [u8; 8],
        /// The ones that count while the display registers are on: the guest does not see them.
        pub sr_display: [u8; 8],
        pub gr_index: u8,
        pub gr: [u8; 16],
        /// With the bit that lets the picture be seen.
        pub ar_index: u8,
        pub ar: [u8; 21],
        /// The next write to the attributes is the value, and not the index.
        pub ar_value: bool,
        pub cr_index: u8,
        pub cr: Buffer,
        pub misc: u8,
        pub feature: u8,
        pub status_1: u8,
        pub dac_state: u8,
        pub dac_part: u8,
        pub dac_read: u8,
        pub dac_write: u8,
        pub dac_half: [u8; 3],
        pub dac_wide: bool,
        pub palette: Buffer,
        pub bank: u32,
        pub display_index: u16,
        pub display: [u16; 10],
        /// How many bytes a line has, and where the picture begins, in words of 4 bytes. Only while the display registers are on.
        pub line: u32,
        pub start: u32,
        pub big_first: bool,
    }
}

impl VgaState {
    pub fn new(big_first: bool) -> VgaState {
        let mut display = [0; 10];
        display[dispi::ID] = dispi::ID5;
        VgaState {
            latch: 0,
            sr_index: 0,
            sr: [0; 8],
            sr_display: [0; 8],
            gr_index: 0,
            gr: [0; 16],
            ar_index: 0,
            ar: [0; 21],
            ar_value: false,
            cr_index: 0,
            cr: Buffer::new(256),
            misc: 0,
            feature: 0,
            status_1: 0,
            dac_state: 0,
            dac_part: 0,
            dac_read: 0,
            dac_write: 0,
            dac_half: [0; 3],
            dac_wide: false,
            palette: Buffer::new(768),
            bank: 0,
            display_index: 0,
            display,
            line: 0,
            start: 0,
            big_first,
        }
    }
    pub fn display_on(&self) -> bool {
        self.display[dispi::ENABLE] & dispi::ON != 0
    }
    /// A register of the sequencer, as it counts now.
    pub fn sequencer(&self, n: usize) -> u8 {
        let of = if self.display_on() { &self.sr_display } else { &self.sr };
        of.get(n).copied().unwrap_or(0)
    }
    pub fn crt(&self, n: usize) -> u8 {
        self.cr.as_slice().get(n).copied().unwrap_or(0)
    }
    /// Of what it had stay the bits of `stay`.
    fn set_crt(&mut self, n: usize, stay: u8, value: u8) {
        if let Some(r) = self.cr.piece(n, 1).and_then(|p| p.first_mut()) {
            *r = *r & stay | value;
        }
    }
    /// The last line that is seen, from 0.
    pub fn last_line(&self) -> u32 {
        let more = u32::from(self.crt(crt::OVERFLOW));
        u32::from(self.crt(crt::V_DISPLAY_END)) | (more & 0x02) << 7 | (more & 0x40) << 3
    }
}

/// How much memory a card has, from the MiB that a person asked for: a power of 2.
pub fn video_size(mib: u64) -> u64 {
    mib.clamp(1, 512).next_power_of_two() * MIB
}
pub fn video_memory(size: u64) -> Result<Memory, Refused> {
    Memory::new(vec![Part { start: 0, len: size, file: None, read_only: false }])
}

/// A bit for each plane, as a byte for each one.
pub const fn planes(bits: u8) -> u32 {
    let mut n = 0;
    let mut out = 0;
    while n < 4 {
        if bits >> n & 1 != 0 {
            out |= 0xff << (8 * n);
        }
        n += 1;
    }
    out
}

/// What each register of the sequencer and of the graphics keeps of what is written.
const SR_KEEPS: [u8; 8] = [0x03, 0x3d, 0x0f, 0x3f, 0x0e, 0, 0, 0xff];
const GR_KEEPS: [u8; 16] = [0x0f, 0x0f, 0x0f, 0x1f, 0x03, 0x7b, 0x0f, 0x0f, 0xff, 0, 0, 0, 0, 0, 0, 0];

pub struct Vga {
    pub s: VgaState,
    video: Memory,
    /// A power of 2, from 1 MiB to 512 MiB.
    size: u32,
    big_first: bool,
}

impl Vga {
    /// `video` has `size` bytes from 0 on. `big_first`: how the bytes of the picture go while nobody says it.
    pub fn new(video: Memory, size: u64, big_first: bool) -> Result<Vga, Refused> {
        if !(MIB..=512 * MIB).contains(&size) || !size.is_power_of_two() || !video.inside(0, size, true) {
            return Err(Refused::new(format!("a VGA cannot have {size} bytes of memory")));
        }
        Ok(Vga { s: VgaState::new(big_first), video, size: size as u32, big_first })
    }
    pub fn video(&self) -> &Memory {
        &self.video
    }
    pub fn size(&self) -> u32 {
        self.size
    }
    /// Its memory stays as it was.
    pub fn reset(&mut self) {
        self.s = VgaState::new(self.big_first);
    }

    pub fn check(&self, s: &VgaState) -> Result<(), Refused> {
        let bank = u32::from(s.display[dispi::BANK]);
        let mut good = s.sr_index < 8
            && s.gr_index < 16
            && s.ar_index < 0x40
            && s.dac_part < 3
            && s.cr.as_slice().len() == 256
            && s.palette.as_slice().len() == 768
            && bank < self.size >> 16
            && (s.bank == 0 || s.bank == bank << 16)
            && s.sr.iter().zip(SR_KEEPS).all(|(v, k)| v & !k == 0)
            && s.gr.iter().zip(GR_KEEPS).all(|(v, k)| v & !k == 0);
        if s.display_on() {
            let mut display = s.display;
            good &= fit(&mut display, self.size) == (s.line, s.start) && display == s.display;
        }
        if good { Ok(()) } else { Err(Refused::new("vga: its registers do not agree with each other")) }
    }

    /// Where its memory is seen with nothing in between, under 1 MiB, now: from where on, how much, and from where in it. All of it is inside: the bank is one of those that there are, and there is 1 MiB at least.
    pub fn direct(&self) -> Option<(u64, u64, u64)> {
        let s = &self.s;
        if s.sequencer(seq::PLANES) & 0x0f != 0x0f || s.sequencer(seq::MODE) & seq::CHAIN_4 == 0 {
            return None;
        }
        Some(match s.gr[gfx::MISC] >> 2 & 3 {
            0 => (0xa0000, 0x20000, 0),
            1 => (0xa0000, 0x10000, s.bank.into()),
            2 => (0xb0000, 0x8000, 0),
            _ => (0xb8000, 0x8000, 0),
        })
    }

    /// Those of one kind of screen are not there while it is of the other.
    fn is_away(&self, at: u16) -> bool {
        let away = if self.s.misc & port::COLOUR != 0 { 0x3b0..=0x3bf } else { 0x3d0..=0x3df };
        away.contains(&at)
    }

    /// Reads one of the ports from 0x3b0 to 0x3df.
    pub fn port_read(&mut self, at: u16) -> u8 {
        if self.is_away(at) {
            return 0xff;
        }
        let s = &mut self.s;
        match at {
            port::ATTRIBUTE if !s.ar_value => s.ar_index,
            port::ATTRIBUTE_READ => s.ar.get(usize::from(s.ar_index & 0x1f)).copied().unwrap_or(0),
            port::SEQUENCER_INDEX => s.sr_index,
            port::SEQUENCER => s.sr[usize::from(s.sr_index & 7)],
            port::DAC_READ => s.dac_state,
            port::DAC_WRITE => s.dac_write,
            port::DAC => {
                let value = s.palette.as_slice().get(usize::from(s.dac_read) * 3 + usize::from(s.dac_part)).copied().unwrap_or(0);
                s.dac_part += 1;
                if s.dac_part >= 3 {
                    s.dac_part = 0;
                    s.dac_read = s.dac_read.wrapping_add(1);
                }
                value
            }
            port::FEATURE_READ => s.feature,
            port::MISC_READ => s.misc,
            port::GRAPHICS_INDEX => s.gr_index,
            port::GRAPHICS => s.gr[usize::from(s.gr_index & 15)],
            port::CRT_INDEX_MONO | port::CRT_INDEX => s.cr_index,
            port::CRT_MONO | port::CRT => s.crt(s.cr_index.into()),
            port::STATUS_1_MONO | port::STATUS_1 => {
                // There is no beam: each look finds the other half, so whoever waits for either one goes on.
                s.status_1 ^= port::RETRACE | port::NOT_SEEN;
                s.ar_value = false;
                s.status_1
            }
            // Also the status 0 (0x3c2): nothing in it is ever on.
            _ => 0,
        }
    }

    pub fn port_write(&mut self, at: u16, value: u8) {
        if self.is_away(at) {
            return;
        }
        let s = &mut self.s;
        match at {
            port::ATTRIBUTE => {
                if !s.ar_value {
                    s.ar_index = value & 0x3f;
                } else {
                    let n = usize::from(s.ar_index & 0x1f);
                    let keeps = match n {
                        att::MODE => 0xef,
                        att::OVERSCAN => 0xff,
                        att::PANNING | att::COLOUR => 0x0f,
                        // The sixteen colours, and which planes are seen.
                        _ => 0x3f,
                    };
                    if let Some(r) = s.ar.get_mut(n) {
                        *r = value & keeps;
                    }
                }
                s.ar_value = !s.ar_value;
            }
            port::MISC => s.misc = value & !0x10,
            port::SEQUENCER_INDEX => s.sr_index = value & 7,
            port::SEQUENCER => {
                let n = usize::from(s.sr_index & 7);
                s.sr[n] = value & SR_KEEPS[n];
            }
            port::DAC_READ => (s.dac_read, s.dac_part, s.dac_state) = (value, 0, 3),
            port::DAC_WRITE => (s.dac_write, s.dac_part, s.dac_state) = (value, 0, 0),
            port::DAC => {
                if let Some(half) = s.dac_half.get_mut(usize::from(s.dac_part)) {
                    *half = value;
                }
                s.dac_part += 1;
                if s.dac_part >= 3 {
                    if let Some(to) = s.palette.piece(usize::from(s.dac_write) * 3, 3) {
                        to.copy_from_slice(&s.dac_half);
                    }
                    s.dac_part = 0;
                    s.dac_write = s.dac_write.wrapping_add(1);
                }
            }
            port::GRAPHICS_INDEX => s.gr_index = value & 0x0f,
            port::GRAPHICS => {
                let n = usize::from(s.gr_index & 15);
                s.gr[n] = value & GR_KEEPS[n];
                self.follow_display();
            }
            port::CRT_INDEX_MONO | port::CRT_INDEX => s.cr_index = value,
            port::CRT_MONO | port::CRT => {
                let n = usize::from(s.cr_index);
                if s.crt(crt::V_SYNC_END) & crt::LOCKS == 0 || n > crt::OVERFLOW {
                    s.set_crt(n, 0, value);
                } else if n == crt::OVERFLOW {
                    // Of those that are locked, only this bit can always be written.
                    s.set_crt(n, !0x10, value & 0x10);
                }
                self.follow_display();
            }
            port::STATUS_1_MONO | port::STATUS_1 => s.feature = value & 0x10,
            _ => {}
        }
    }

    /// While the display registers are on, those of a VGA say what they say, as far as they can.
    fn follow_display(&mut self) {
        let s = &mut self.s;
        if !s.display_on() {
            return;
        }
        s.gr[gfx::MISC] = s.gr[gfx::MISC] & !0x0c | 0x04 | gfx::PICTURE;
        s.set_crt(crt::MODE, 0xff, 3);
        s.set_crt(crt::OFFSET, 0, (s.line >> 3) as u8);
        s.set_crt(crt::H_DISPLAY_END, 0, (s.display[dispi::WIDTH] >> 3).wrapping_sub(1) as u8);
        // Only good under 1024 lines.
        let last = s.display[dispi::HEIGHT].wrapping_sub(1);
        s.set_crt(crt::V_DISPLAY_END, 0, last as u8);
        // The line where the picture splits is beyond all of them.
        s.set_crt(crt::OVERFLOW, !0x42, (last >> 7) as u8 & 0x02 | (last >> 3) as u8 & 0x40 | 0x10);
        s.set_crt(crt::LINE_COMPARE, 0, 0xff);
        // And no line is seen twice.
        s.set_crt(crt::MAX_SCAN, 0x60, 0x40);
        let shift = if s.display[dispi::BITS] == 4 {
            s.sr_display[seq::CLOCK] &= !seq::HALF_CLOCK;
            0
        } else {
            s.sr_display[seq::MODE] |= seq::CHAIN_4;
            s.sr_display[seq::PLANES] |= 0x0f;
            2
        };
        s.gr[gfx::MODE] = s.gr[gfx::MODE] & !0x60 | shift << 5;
    }

    pub fn display_index(&self) -> u16 {
        self.s.display_index
    }
    pub fn set_display_index(&mut self, n: u16) {
        self.s.display_index = n;
    }
    pub fn display_read(&self) -> u16 {
        let s = &self.s;
        let n = usize::from(s.display_index);
        let most = s.display[dispi::ENABLE] & dispi::MOST != 0;
        match n {
            dispi::WIDTH if most => dispi::MOST_WIDTH,
            dispi::HEIGHT if most => dispi::MOST_HEIGHT,
            dispi::BITS if most => dispi::MOST_BITS,
            dispi::MEMORY_64K => (self.size >> 16) as u16,
            _ => s.display.get(n).copied().unwrap_or(0),
        }
    }
    pub fn display_write(&mut self, value: u16) {
        let size = self.size;
        let s = &mut self.s;
        let n = usize::from(s.display_index);
        match n {
            dispi::ID if (dispi::ID0..=dispi::ID5).contains(&value) => s.display[n] = value,
            dispi::WIDTH | dispi::HEIGHT | dispi::BITS | dispi::LINE_WIDTH | dispi::X | dispi::Y => {
                s.display[n] = value;
                self.fit_display();
                self.follow_display();
            }
            dispi::BANK => {
                let value = value & ((size >> 16) - 1) as u16;
                s.display[n] = value;
                s.bank = u32::from(value) << 16;
            }
            dispi::ENABLE => {
                if value & dispi::ON != 0 && !s.display_on() {
                    (s.display[dispi::LINE_WIDTH], s.display[dispi::X], s.display[dispi::Y]) = (0, 0, 0);
                    s.display[n] |= dispi::ON;
                    self.fit_display();
                    self.follow_display();
                    if value & dispi::KEEP == 0 {
                        self.clear(u64::from(self.s.display[dispi::HEIGHT]) * u64::from(self.s.line));
                    }
                } else {
                    s.bank = 0;
                }
                self.s.dac_wide = value & dispi::WIDE_DAC != 0;
                self.s.display[n] = value;
            }
            _ => {}
        }
    }
    fn fit_display(&mut self) {
        if self.s.display_on() {
            (self.s.line, self.s.start) = fit(&mut self.s.display, self.size);
        }
    }
    /// Puts zeros at the beginning of its memory. What is zeros already is only read, so that memory that was never used goes on taking nothing of the node.
    fn clear(&self, len: u64) {
        const PIECE: usize = 4096;
        let len = len.min(self.size.into());
        let mut piece = [0; PIECE];
        for at in (0..len).step_by(PIECE) {
            let piece = &mut piece[..(len - at).min(PIECE as u64) as usize];
            // It is inside, as `new` saw.
            if self.video.read(at, piece).is_ok() && piece.iter().any(|b| *b != 0) {
                piece.fill(0);
                let _ = self.video.write(at, piece);
            }
        }
    }

    /// From an address of the 128 KiB from 0xa0000 on, that from which its memory is counted.
    fn window(&self, at: u32) -> Option<u32> {
        let at = at & 0x1ffff;
        match self.s.gr[gfx::MISC] >> 2 & 3 {
            0 => Some(at),
            1 => (at < 0x10000).then_some(at + self.s.bank),
            2 => at.checked_sub(0x10000).filter(|a| *a < 0x8000),
            _ => at.checked_sub(0x18000),
        }
    }

    /// Reads a byte of those 128 KiB. It also fills the latch.
    pub fn memory_read(&mut self, at: u64) -> u8 {
        let Some(mut at) = self.window(at as u32) else { return 0xff };
        let s = &mut self.s;
        let pairs = s.gr[gfx::MODE] & gfx::ODD_EVEN != 0;
        let plane = if s.sequencer(seq::MODE) & seq::CHAIN_4 != 0 {
            let plane = at & 3;
            at &= !3;
            plane
        } else if pairs {
            u32::from(s.gr[gfx::READ_PLANE] & 2) | at & 1
        } else {
            u32::from(s.gr[gfx::READ_PLANE] & 3)
        };
        if s.gr[gfx::MISC] & gfx::CHAIN_ODD_EVEN != 0 {
            at &= !1;
        }
        // See `memory_write`.
        if s.crt(crt::UNDERLINE) & crt::DOUBLE_WORDS != 0 {
            at >>= 2;
        } else if pairs && s.crt(crt::MODE) & crt::BYTES == 0 {
            at >>= 1;
        }
        // Beyond its memory there is nothing.
        let Ok(word) = self.video.load_u32(u64::from(at) * 4) else { return 0xff };
        let byte = (word >> (8 * plane)) as u8;
        if s.sr[seq::MODE] & seq::CHAIN_4 != 0 {
            return byte;
        }
        s.latch = word;
        if s.gr[gfx::MODE] & gfx::COMPARES == 0 {
            byte
        } else {
            // A bit for each point that has the colour that is looked for, in the planes that count.
            let other = (word ^ planes(s.gr[gfx::COMPARE])) & planes(s.gr[gfx::COMPARE_PLANES]);
            !other.to_le_bytes().into_iter().fold(0, |all, b| all | b)
        }
    }

    /// Writes a byte in those 128 KiB.
    pub fn memory_write(&mut self, at: u64, value: u8) {
        let Some(mut at) = self.window(at as u32) else { return };
        let s = &self.s;
        let mode = s.sequencer(seq::MODE);
        let mut to = s.sequencer(seq::PLANES) & 0x0f;
        let chained = mode & seq::CHAIN_4 != 0;
        let plane = at & 3;
        if chained {
            to &= 1 << plane;
            at &= !3;
        } else {
            if mode & seq::NOT_PAIRS == 0 {
                to &= if at & 1 != 0 { 0x0a } else { 0x05 };
            }
            if s.gr[gfx::MISC] & gfx::CHAIN_ODD_EVEN != 0 {
                at &= !1;
            }
        }
        // Words and double words are of how the picture is fetched, and not of how the memory is reached. Here the address is moved now, so that the picture is always one byte of each plane after another, and in chain-4 the guest can
        // be given the memory itself. It is seen in one thing: whoever loads the letters of a text does it a byte at a time, also with the picture in words. That is told by the bit of the pairs.
        if s.crt(crt::UNDERLINE) & crt::DOUBLE_WORDS != 0 {
            at >>= 2;
        } else if mode & seq::NOT_PAIRS == 0 && s.crt(crt::MODE) & crt::BYTES == 0 {
            at >>= 1;
        }
        let at = u64::from(at) * 4;
        if chained {
            if to != 0 {
                // Beyond its memory nothing is written, here and below.
                let _ = self.video.store_u8(at + u64::from(plane), value);
            }
            return;
        }
        let bits = s.gr[gfx::BITS];
        let turned = value.rotate_right((s.gr[gfx::ROTATE] & 7).into());
        let own = planes(s.gr[gfx::SET]);
        // What goes to the planes, and which of its bits: the rest are those of the latch.
        let with = match s.gr[gfx::MODE] & 3 {
            0 => {
                let sets = planes(s.gr[gfx::SETS]);
                Some((u32::from_le_bytes([turned; 4]) & !sets | own & sets, bits))
            }
            1 => None,
            2 => Some((planes(value & 0x0f), bits)),
            _ => Some((own, bits & turned)),
        };
        let value = with.map_or(s.latch, |(value, bits)| {
            let value = match s.gr[gfx::ROTATE] >> 3 & 3 {
                0 => value,
                1 => value & s.latch,
                2 => value | s.latch,
                _ => value ^ s.latch,
            };
            let bits = u32::from_le_bytes([bits; 4]);
            value & bits | s.latch & !bits
        });
        let to = planes(to);
        if let Ok(was) = self.video.load_u32(at) {
            let _ = self.video.store_u32(at, was & !to | value & to);
        }
    }
}

/// Makes the display registers agree with each other and with the memory that there is, since the guest cannot be told that they do not. Gives the bytes of a line, and where the picture begins, in words of 4 bytes.
fn fit(r: &mut [u16; 10], size: u32) -> (u32, u32) {
    let bits = match r[dispi::BITS] {
        n @ (4 | 8 | 16 | 24 | 32) => u32::from(n),
        15 => 16,
        _ => {
            r[dispi::BITS] = 8;
            8
        }
    };
    r[dispi::WIDTH] = (r[dispi::WIDTH] & !7).clamp(8, dispi::MOST_WIDTH);
    r[dispi::LINE_WIDTH] = (r[dispi::LINE_WIDTH] & !7).clamp(r[dispi::WIDTH], dispi::MOST_WIDTH);
    let line = u32::from(r[dispi::LINE_WIDTH]) * bits / 8;
    // A line has from 4 to 64000 bytes and the memory 1 MiB at least, so there are some.
    let lines = size / line;
    r[dispi::HEIGHT] = u32::from(r[dispi::HEIGHT].clamp(1, dispi::MOST_HEIGHT)).min(lines) as u16;
    r[dispi::X] = r[dispi::X].min(dispi::MOST_WIDTH);
    r[dispi::Y] = r[dispi::Y].min(dispi::MOST_HEIGHT);
    let begins = |r: &[u16; 10]| u64::from(r[dispi::X]) * u64::from(bits) / 8 + u64::from(r[dispi::Y]) * u64::from(line);
    let whole = u64::from(r[dispi::HEIGHT]) * u64::from(line);
    for n in [dispi::Y, dispi::X] {
        if begins(r) + whole > size.into() {
            r[n] = 0;
        }
    }
    r[dispi::LINES] = lines as u16;
    (line, (begins(r) / 4) as u32)
}
