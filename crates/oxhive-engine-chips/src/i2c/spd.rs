// From: hw/i2c/smbus_eeprom.c
//
// Release 10.0.16 of QEMU.
//
// QEMU SMBus EEPROM device
//
// Copyright (c) 2007 Arastra, Inc.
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
//! What the small memory of a module of memory says of it, for a firmware that asks (Serial Presence Detect).

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Sdr = 4,
    Ddr = 7,
    Ddr2 = 8,
}

/// The one of a module of so many bytes. `None` if there is none such: it is a power of two, from 4, 32 or 128 MiB on for each kind, and up to 8 banks of the largest.
pub fn describe(kind: Kind, bytes: u64) -> Option<[u8; 256]> {
    let (least, most) = match kind {
        Kind::Sdr => (2, 9),
        Kind::Ddr => (5, 12),
        Kind::Ddr2 => (7, 14),
    };
    if !bytes.is_power_of_two() || bytes < 1 << 20 {
        return None;
    }
    let mut size = bytes.trailing_zeros() - 20;
    if size < least {
        return None;
    }
    let mut banks = 1u8;
    while size > most && banks < 8 {
        size -= 1;
        banks *= 2;
    }
    if size > most {
        return None;
    }
    // In two if it can be, for a firmware that wants it so.
    if banks == 1 && size > least {
        size -= 1;
        banks = 2;
    }
    let density = 1u32 << (size - 2);
    let density = match kind {
        Kind::Ddr2 => density & 0xe0 | density >> 8 & 0x1f,
        Kind::Ddr => density & 0xf8 | density >> 8 & 7,
        Kind::Sdr => density & 0xff,
    };
    let new = kind == Kind::Ddr2;
    let mut all = [0u8; 256];
    let says = [
        // How many bytes it says and how many it has, as a power of two, and the kind.
        (0, 128),
        (1, 8),
        (2, kind as u8),
        // The bits of the row and of the column, the banks of the module and its width.
        (3, 13),
        (4, 10),
        (5, if new { banks - 1 } else { banks }),
        (6, 64),
        (8, 4),
        (9, 0x25),
        (10, 1),
        (12, 0x82),
        (13, 8),
        (15, u8::from(!new)),
        (16, 12),
        // The banks inside of each chip.
        (17, 4),
        (18, 12),
        (19, u8::from(!new)),
        (20, 2),
        (21, if new { 0 } else { 0x20 }),
        (23, 0x12),
        // Times.
        (27, 20),
        (28, 15),
        (29, 20),
        (30, 45),
        (31, density as u8),
        (32, 20),
        (33, 8),
        (34, 20),
        (35, 8),
    ];
    for (at, value) in says {
        all[at] = value;
    }
    all[63] = sum(&all);
    Some(all)
}
/// The sum of what goes before it. Who changes something writes it again.
pub fn sum(all: &[u8; 256]) -> u8 {
    all[..63].iter().fold(0, |sum, b| b.wrapping_add(sum))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_banks_and_their_size() {
        let of = |kind, mib: u64| describe(kind, mib << 20).map(|d| (d[5], d[31]));
        assert_eq!(of(Kind::Sdr, 512), Some((2, 64)));
        assert_eq!(of(Kind::Sdr, 4), Some((1, 1)));
        // The bits that do not fit go in the low ones.
        assert_eq!(of(Kind::Ddr, 512), Some((2, 64)));
        assert_eq!(of(Kind::Ddr, 2048), Some((2, 1)));
        assert_eq!(of(Kind::Ddr2, 16384), Some((1, 8)));
        assert_eq!([(Kind::Sdr, 2), (Kind::Sdr, 8192), (Kind::Sdr, 100), (Kind::Ddr, 16), (Kind::Ddr2, 0)].map(|(k, m)| of(k, m)), [None; 5]);
    }

    #[test]
    fn it_adds_up() {
        let d = describe(Kind::Sdr, 64 << 20).unwrap();
        assert_eq!((d[63], d[2], d[64..].iter().all(|b| *b == 0)), (sum(&d), 4, true));
        assert_ne!(d[63], 0);
    }
}
