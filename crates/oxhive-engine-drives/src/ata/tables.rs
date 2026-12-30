// From: hw/ide/core.c
// Public: ATA/ATAPI Command Set - 3 (ACS-3), T13/2161-D
//
// Release 10.0.16 of QEMU.
//
// QEMU IDE disk and CD/DVD-ROM Emulator
//
// Copyright (c) 2003 Fabrice Bellard
// Copyright (c) 2006 Openedhand Ltd.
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
//! What a disk says of itself: what it is, how healthy it is, and the command that failed.
use super::{Act, Drive, END, MOST_MULTIPLE, Setup};

/// The way in which letters go: the second of each two first.
fn letters(words: &mut [u16], text: &str) {
    let mut from = text.bytes().chain(std::iter::repeat(b' '));
    for w in words {
        let (a, b) = (from.next().unwrap_or(b' '), from.next().unwrap_or(b' '));
        *w = u16::from(a) << 8 | u16::from(b);
    }
}
fn bytes(words: &[u16; 256]) -> Vec<u8> {
    words.iter().flat_map(|w| w.to_le_bytes()).collect()
}
/// The last byte makes the sum of all of them 0.
fn summed(mut page: Vec<u8>) -> Vec<u8> {
    let sum = page[..511].iter().fold(0u8, |n, b| n.wrapping_add(*b));
    page[511] = sum.wrapping_neg();
    page
}

/// For each one: its number, flags, value, worst value, six bytes of its own, and the least that is good.
const HEALTH: [[u8; 12]; 7] = [
    // Errors of reading.
    [0x01, 0x03, 0x00, 0x64, 0x64, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x06],
    // Time to start.
    [0x03, 0x03, 0x00, 0x64, 0x64, 0x10, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00],
    // How many times it started and stopped.
    [0x04, 0x02, 0x00, 0x64, 0x64, 0x64, 0x00, 0x00, 0x00, 0x00, 0x00, 0x14],
    // Sectors that were put somewhere else.
    [0x05, 0x03, 0x00, 0x64, 0x64, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x24],
    // Hours.
    [0x09, 0x03, 0x00, 0x64, 0x64, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00],
    // How many times it was turned on.
    [0x0c, 0x03, 0x00, 0x64, 0x64, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00],
    // The temperature of the air.
    [190, 0x03, 0x00, 0x45, 0x45, 0x1f, 0x00, 0x1f, 0x1f, 0x00, 0x00, 0x32],
];

impl Drive<'_> {
    /// What both kinds have: words 10 to 47, the queue, the name for the whole world.
    fn common(&self) -> [u16; 256] {
        let Setup { version, wwn, queue, .. } = self.setup;
        let mut p = [0; 256];
        letters(&mut p[10..20], self.setup.serial());
        p[20] = 3;
        p[21] = 512;
        p[22] = 4;
        letters(&mut p[23..27], version);
        letters(&mut p[27..47], self.setup.model());
        p[48] = 1;
        if *queue > 0 {
            p[75] = u16::from(*queue) - 1;
            p[76] = 1 << 8;
        }
        if *wwn != 0 {
            for n in 0..4 {
                p[108 + n] = (wwn >> (48 - 16 * n)) as u16;
            }
        }
        // The ways to move data that it has, and the one that is used.
        let way = self.s.way.unwrap_or(0x45);
        let used = |kind: u8| if way >> 3 == kind { 1 << ((way & 7) + 8) } else { 0 };
        p[62] = 7 | used(2);
        p[63] = 7 | used(4);
        p[88] = 0x3f | used(8);
        p
    }

    pub(super) fn identify(&self) -> Vec<u8> {
        let (cylinders, own_heads, own_sectors) = self.shape();
        let (heads, sectors) = self.now();
        let mut p = self.common();
        p[0] = 0x40;
        p[1] = cylinders;
        p[3] = own_heads.into();
        p[4] = 512 * u16::from(own_sectors);
        p[5] = 512;
        p[6] = own_sectors.into();
        p[47] = 0x8000 | u16::from(MOST_MULTIPLE);
        p[49] = 1 << 11 | 1 << 9 | 1 << 8;
        p[51] = 0x200;
        p[52] = 0x200;
        p[53] = 7;
        p[54] = cylinders;
        p[55] = heads.into();
        p[56] = sectors.into();
        let old = u32::from(cylinders) * u32::from(heads) * u32::from(sectors);
        (p[57], p[58]) = (old as u16, (old >> 16) as u16);
        if self.s.multiple != 0 {
            p[59] = 0x100 | u16::from(self.s.multiple);
        }
        let all = self.s.sectors();
        let short = all.min((1 << 28) - 1);
        (p[60], p[61]) = (short as u16, (short >> 16) as u16);
        p[64] = 3;
        p[65..69].fill(120);
        p[80] = 0xf0;
        p[81] = 0x16;
        let named = if self.setup.wwn != 0 { 1 << 8 } else { 0 };
        let keeps = if self.s.keeps_writes { 1 << 5 } else { 0 };
        p[82] = 1 << 14 | 1 << 5 | 1;
        p[83] = 1 << 14 | 1 << 13 | 1 << 12 | 1 << 10;
        p[84] = 1 << 14 | named;
        p[85] = 1 << 14 | keeps | 1;
        p[86] = 1 << 13 | 1 << 12 | 1 << 10;
        p[87] = 1 << 14 | named;
        p[93] = 1 | 1 << 14 | 0x2000;
        for n in 0..4 {
            p[100 + n] = (all >> (16 * n)) as u16;
        }
        p[106] = 0x6000 | u16::from(self.setup.block);
        if self.setup.gives_back {
            p[69] = 1 << 14;
            p[169] = 1;
        }
        p[217] = self.setup.rotation;
        bytes(&p)
    }
    pub(super) fn identify_packet(&self) -> Vec<u8> {
        let mut p = self.common();
        // A CD that can be taken out, with commands of 12 bytes, that answers in 50 us.
        p[0] = 2 << 14 | 5 << 8 | 1 << 7 | 2 << 5;
        p[49] = 1 << 9 | 1 << 8;
        p[53] = 7;
        p[64] = 3;
        p[65] = 0xb4;
        p[66] = 0xb4;
        p[67] = 0x12c;
        p[68] = 0xb4;
        p[71] = 30;
        p[72] = 30;
        p[80] = 0x1e;
        if self.setup.wwn != 0 {
            p[84] = 1 << 8;
            p[87] = 1 << 8;
        }
        bytes(&p)
    }

    /// SMART.
    pub(super) fn health(&mut self) -> Act {
        let s = &mut *self.s;
        let command = s.feature[0];
        if (s.high[0], s.low[0]) != (0xc2, 0x4f) || !s.health && command != 0xd8 {
            return self.aborted();
        }
        let mut page = vec![0; 512];
        page[0] = 1;
        match (command, s.sector[0]) {
            (0xd9, _) => s.health = false,
            (0xd8, _) => s.health = true,
            (0xd2, 0) => s.saves_health = false,
            (0xd2, 0xf1) => s.saves_health = true,
            // It is well: the registers stay as they are.
            (0xda, _) => {}
            (0xd1, _) => {
                for (h, to) in HEALTH.iter().zip(page[2..].chunks_mut(12)) {
                    (to[0], to[1]) = (h[0], h[11]);
                }
                return Act::Give(summed(page));
            }
            (0xd0, _) => {
                for (h, to) in HEALTH.iter().zip(page[2..].chunks_mut(12)) {
                    to[..11].copy_from_slice(&h[..11]);
                }
                page[362] = 2 | if s.saves_health { 0x80 } else { 0 };
                (page[364], page[365]) = (0x20, 1);
                page[367] = 1 << 4 | 1 << 3 | 1;
                page[368] = 3;
                page[370] = 1;
                (page[372], page[373], page[374]) = (2, 0x36, 1);
                return Act::Give(summed(page));
            }
            (0xd5, 1) => return Act::Give(summed(page)),
            (0xd5, 6) => {
                page[508] = s.tests.len() as u8;
                for (kind, to) in s.tests.iter().zip(page[2..].chunks_mut(24)) {
                    to[..4].copy_from_slice(&[*kind, 0, 0x34, 0x12]);
                }
                return Act::Give(summed(page));
            }
            (0xd4, kind @ 0..=2) => {
                // There is room for 21, and then it begins again.
                if s.tests.len() >= 21 {
                    s.tests.clear();
                }
                s.tests.push(kind);
            }
            _ => return self.aborted(),
        }
        END
    }

    /// READ LOG EXT: which logs there are, and which command of the queue failed.
    pub(super) fn read_log(&mut self) -> Act {
        let s = &mut *self.s;
        let count = s.count & 0xff | u32::from(s.count_before) << 8;
        if s.low[0] != 0 || s.low[1] != 0 || count != 1 {
            return self.aborted();
        }
        let mut page = vec![0; 512];
        match s.sector[0] {
            0 => {
                page[0] = 1;
                page[0x20] = 1;
                Act::Give(page)
            }
            0x10 => {
                match s.failure.take() {
                    Some(f) => {
                        let at = f.at.to_le_bytes();
                        page[0] = f.tag;
                        page[2] = 0x41;
                        page[3] = super::ABORTED;
                        page[4..7].copy_from_slice(&at[..3]);
                        page[7] = 0x40;
                        page[8..11].copy_from_slice(&at[3..6]);
                        page[12..14].copy_from_slice(&f.count.to_le_bytes()[..2]);
                    }
                    // Not of a queue.
                    None => page[0] = 0x80,
                }
                Act::Give(summed(page))
            }
            _ => self.aborted(),
        }
    }
}
