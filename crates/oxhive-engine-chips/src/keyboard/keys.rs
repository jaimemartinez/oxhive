// From: hw/input/ps2.c
// From: hw/input/hid.c
// Public: USB HID to PS/2 Scan Code Translation Table, Microsoft; PS/2 Keyboard, IBM Personal System/2 Hardware Interface Technical Reference
//
// Copyright (c) 2003 Fabrice Bellard
// Copyright (c) 2005 Fabrice Bellard
// Copyright (c) 2007 OpenMoko, Inc.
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
//! The keyboard. It is told the keys by the numbers that USB gives them, and gives the guest the codes of the set that it chose: 2 unless it says otherwise, that the controller turns into those of the 1.
//!
//! What a key says goes whole or not at all, and a key that goes on being down is said again and again as a real keyboard does: whoever tells it the keys only says once that it went down.
use oxhive_engine_base::*;

state! {
    pub struct Keys: "PS/2 keyboard", version 1 {
        /// It says what the keys do.
        enabled: bool,
        /// Of codes: 1, 2 or 3.
        set: u8,
        /// The command whose second byte is missing, or 0.
        command: u8,
        /// What it answered to the last command. It goes before the codes.
        answers: Fifo<4>,
        codes: Fifo<64>,
        /// The keys to combine that are down (`held`).
        held: u8,
        lights: u8,
        /// How long a key is down until it is said again, and how often after that, as the guest writes it.
        rate: u8,
        /// The key that is said again, and when. Without a time, when the guest has read all.
        again: Option<u32>,
        again_at: Option<Ns>,
    }
}

mod held {
    pub const CONTROL: u8 = 1;
    pub const SHIFT: u8 = 2;
    pub const LEFT_ALT: u8 = 4;
    pub const RIGHT_CONTROL: u8 = 8;
    pub const RIGHT_SHIFT: u8 = 0x10;
    pub const RIGHT_ALT: u8 = 0x20;
    pub const ALTS: u8 = LEFT_ALT | RIGHT_ALT;
    pub const CONTROLS: u8 = CONTROL | RIGHT_CONTROL;
}

mod command {
    pub const LIGHTS: u8 = 0xed;
    pub const ECHO: u8 = 0xee;
    pub const SET: u8 = 0xf0;
    pub const WHO: u8 = 0xf2;
    pub const RATE: u8 = 0xf3;
    pub const ENABLE: u8 = 0xf4;
    pub const DISABLE: u8 = 0xf5;
    pub const DEFAULTS: u8 = 0xf6;
    pub const ALL_REPEAT: u8 = 0xfa;
    pub const NO_REPEAT: u8 = 0xfc;
    pub const RESET: u8 = 0xff;
}
const DONE: u8 = 0xfa;
const AGAIN: u8 = 0xfe;
const WORKS: u8 = 0xaa;

/// Half a second, and then 10.9 in each one.
const USUAL_RATE: u8 = 0x2b;

/// With so few codes that wait, more keys are asked for.
const FEW: usize = 16;

const PAUSE: u32 = 7 << 16 | 0x48;
const PRINT: u32 = 7 << 16 | 0x46;
/// They are said when they go down, and never when they go up.
const HANGUL: u32 = 7 << 16 | 0x90;
const HANJA: u32 = 7 << 16 | 0x91;

/// The codes of a key, the most that there can be.
type Codes = Fifo<12>;

/// A code of the set 1, whether 0xe0 goes before, and whether it goes down.
type Move = (u8, bool, bool);

pub fn new() -> Keys {
    Keys {
        enabled: true,
        set: 2,
        command: 0,
        answers: Fifo::new(),
        codes: Fifo::new(),
        held: 0,
        lights: 0,
        rate: USUAL_RATE,
        again: None,
        again_at: None,
    }
}

/// The code of the set 1, and whether 0xe0 goes before.
fn first(usage: u32) -> Option<(u8, bool)> {
    let code = match (usage >> 16, usage as u16) {
        (7, n @ 0..=0xff) => FIRST[usize::from(n)],
        (1, 0x81) => 0xde,
        (1, 0x82) => 0xdf,
        (1, 0x83) => 0xe3,
        (12, n) => ON_TOP.iter().find(|(usage, _)| *usage == n)?.1,
        _ => 0,
    };
    (code != 0).then_some((code & 0x7f, code & 0x80 != 0))
}

/// The code of the set 2 that the controller turns into this one.
fn second(code: u8) -> u8 {
    // For two that are in it twice, the last one is that of a key.
    TRANSLATED.iter().rposition(|c| *c == code).unwrap_or(0) as u8
}

fn put(codes: &mut Codes, set: u8, moves: &[Move]) {
    for &(code, extended, down) in moves {
        if extended {
            codes.push(0xe0);
        }
        if set == 1 {
            codes.push(if down { code } else { code | 0x80 });
        } else {
            if !down {
                codes.push(0xf0);
            }
            codes.push(second(code));
        }
    }
}

impl Keys {
    pub fn is_empty(&self) -> bool {
        self.answers.is_empty() && self.codes.is_empty()
    }
    pub fn wants(&self) -> bool {
        self.codes.len() <= FEW
    }
    pub fn listens(&self) -> bool {
        self.enabled
    }
    pub fn again_at(&self) -> Option<Ns> {
        self.again_at
    }
    pub fn check(&self) -> bool {
        let waits = matches!(self.command, 0 | command::LIGHTS | command::SET | command::RATE | command::NO_REPEAT);
        (1..=3).contains(&self.set) && waits && (self.again.is_some() || self.again_at.is_none())
    }
    /// As `lights` of the base has them.
    pub fn lights(&self) -> u8 {
        let one = |bit: u8, light: u8| if self.lights & bit != 0 { light } else { 0 };
        one(1, lights::SCROLL) | one(2, lights::NUMBERS) | one(4, lights::CAPITALS)
    }

    /// What a key says when it goes up or down, or when it goes on being down.
    fn codes_of(&self, usage: u32, down: bool, again: bool) -> Codes {
        let mut codes = Codes::new();
        if self.set == 3 {
            let code = if usage >> 16 == 7 { THIRD.get(usage as usize & 0xffff).copied().unwrap_or(0) } else { 0 };
            if code != 0 {
                if !down {
                    codes.push(0xf0);
                }
                codes.push(code);
            }
            return codes;
        }
        let mut put = |moves: &[Move]| put(&mut codes, self.set, moves);
        let alt = self.held & held::ALTS != 0;
        match usage {
            PAUSE if !down => {}
            PAUSE if self.held & held::CONTROLS != 0 => put(&[(0x46, true, true), (0x46, true, false)]),
            PAUSE => {
                for down in [true, false] {
                    codes.push(0xe1);
                    self::put(&mut codes, self.set, &[(0x1d, false, down), (0x45, false, down)]);
                }
            }
            PRINT if again => put(&[if alt { (0x54, false, true) } else { (0x37, true, true) }]),
            PRINT if alt => {
                let right = self.held & held::LEFT_ALT == 0;
                let alt = [(0x38, right, false), (0x38, right, true)];
                if down {
                    put(&alt);
                    put(&[(0x54, false, true)]);
                } else {
                    put(&[(0x54, false, false)]);
                    put(&alt);
                }
            }
            PRINT if self.held != 0 => put(&[(0x37, true, down)]),
            PRINT if down => put(&[(0x2a, true, true), (0x37, true, true)]),
            PRINT => put(&[(0x37, true, false), (0x2a, true, false)]),
            HANGUL | HANJA if down => {
                codes.push(if usage == HANGUL { 0xf2 } else { 0xf1 });
            }
            _ => {
                if let Some((code, extended)) = first(usage) {
                    put(&[(code, extended, down)]);
                }
            }
        }
        codes
    }

    /// Leaves the codes for the guest. `translate`: it wants them from the controller as those of the set 1.
    fn say(&mut self, codes: &Codes, translate: bool) {
        if codes.len() > self.codes.room() {
            return;
        }
        let mut up = false;
        for &c in codes.as_slice() {
            if !translate {
                self.codes.push(c);
            } else if c == 0xf0 {
                up = true;
            } else {
                self.codes.push(TRANSLATED[usize::from(c)] | if up { 0x80 } else { 0 });
                up = false;
            }
        }
    }

    /// The first time that it is said again: 250 ms for each one of two bits, and one more.
    fn delay(&self) -> u64 {
        (u64::from(self.rate >> 5 & 3) + 1) * 250_000_000
    }
    /// How often after that: eight and three bits, times a power of two, times 1/240 of a second.
    fn period(&self) -> u64 {
        ((8 + u64::from(self.rate & 7)) << (self.rate >> 3 & 3)) * Ns::SECOND / 240
    }

    pub fn key(&mut self, usage: u32, down: bool, translate: bool, now: Ns) {
        let bit = match usage.wrapping_sub(7 << 16 | 0xe0) {
            0 => held::CONTROL,
            1 => held::SHIFT,
            2 => held::LEFT_ALT,
            4 => held::RIGHT_CONTROL,
            5 => held::RIGHT_SHIFT,
            6 => held::RIGHT_ALT,
            _ => 0,
        };
        if down {
            self.held |= bit;
        } else {
            self.held &= !bit;
            if self.again == Some(usage) {
                (self.again, self.again_at) = (None, None);
            }
        }
        if !self.enabled {
            return;
        }
        let codes = self.codes_of(usage, down, false);
        self.say(&codes, translate);
        if down && !codes.is_empty() && !matches!(usage, PAUSE | HANGUL | HANJA) {
            (self.again, self.again_at) = (Some(usage), Some(now.after(self.delay())));
        }
    }

    /// The key that is down is said again, if the guest has read what came before.
    pub fn say_again(&mut self, translate: bool, now: Ns) {
        self.again_at = None;
        let Some(usage) = self.again.filter(|_| self.codes.is_empty()) else { return };
        let codes = self.codes_of(usage, true, true);
        self.say(&codes, translate);
        self.again_at = Some(now.after(self.period()));
    }

    pub fn read(&mut self, now: Ns) -> Option<u8> {
        if let Some(b) = self.answers.pop() {
            return Some(b);
        }
        let b = self.codes.pop();
        if self.codes.is_empty() && self.again.is_some() && self.again_at.is_none() {
            self.again_at = Some(now.after(self.period()));
        }
        b
    }

    /// As new, but the fingers are where they were.
    fn defaults(&mut self, enabled: bool) {
        *self = Keys { held: self.held, enabled, ..new() };
    }

    pub fn write(&mut self, value: u8, translate: bool) {
        // Whoever sends a command does not want the answer to the one before.
        self.answers.clear();
        let mut other = None;
        let first = match std::mem::take(&mut self.command) {
            command::LIGHTS => {
                self.lights = value;
                DONE
            }
            command::RATE => {
                self.rate = value & 0x7f;
                DONE
            }
            command::SET => match value {
                0 => {
                    other = Some(if translate { TRANSLATED[usize::from(self.set)] } else { self.set });
                    DONE
                }
                1..=3 => {
                    self.set = value;
                    DONE
                }
                _ => AGAIN,
            },
            command::NO_REPEAT => DONE,
            _ => match value {
                command::WHO => {
                    self.answers = Fifo::of(&[DONE, 0xab, if translate { 0x41 } else { 0x83 }]);
                    return;
                }
                command::ECHO => command::ECHO,
                command::ENABLE => {
                    self.enabled = true;
                    DONE
                }
                command::SET | command::LIGHTS | command::RATE | command::NO_REPEAT => {
                    self.command = value;
                    DONE
                }
                command::DISABLE | command::DEFAULTS => {
                    self.defaults(value == command::DEFAULTS);
                    DONE
                }
                command::RESET => {
                    self.defaults(true);
                    other = Some(WORKS);
                    DONE
                }
                0 | command::ALL_REPEAT => DONE,
                _ => AGAIN,
            },
        };
        self.answers.push(first);
        if let Some(b) = other {
            self.answers.push(b);
        }
    }
}

/// The keys of the page 12 of USB, for sound and for a browser, as in `FIRST`.
static ON_TOP: [(u16, u8); 18] = [
    (0xb5, 0x99),
    (0xb6, 0x90),
    (0xb7, 0xa4),
    (0xcd, 0xa2),
    (0xe2, 0xa0),
    (0xe9, 0xb0),
    (0xea, 0xae),
    (0x183, 0xed),
    (0x18a, 0xec),
    (0x192, 0xa1),
    (0x194, 0xeb),
    (0x221, 0xe5),
    (0x223, 0xb2),
    (0x224, 0xea),
    (0x225, 0xe9),
    (0x226, 0xe8),
    (0x227, 0xe7),
    (0x22a, 0xe6),
];

/// In the set 1, by the number of the page 7 of USB. With the highest bit, 0xe0 goes before.
static FIRST: [u8; 256] = [
    0, 0, 0, 0, 0x1e, 0x30, 0x2e, 0x20, 0x12, 0x21, 0x22, 0x23, 0x17, 0x24, 0x25, 0x26,
    0x32, 0x31, 0x18, 0x19, 0x10, 0x13, 0x1f, 0x14, 0x16, 0x2f, 0x11, 0x2d, 0x15, 0x2c, 0x02, 0x03,
    0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0a, 0x0b, 0x1c, 0x01, 0x0e, 0x0f, 0x39, 0x0c, 0x0d, 0x1a,
    0x1b, 0x2b, 0x2b, 0x27, 0x28, 0x29, 0x33, 0x34, 0x35, 0x3a, 0x3b, 0x3c, 0x3d, 0x3e, 0x3f, 0x40,
    0x41, 0x42, 0x43, 0x44, 0x57, 0x58, 0, 0x46, 0, 0xd2, 0xc7, 0xc9, 0xd3, 0xcf, 0xd1, 0xcd,
    0xcb, 0xd0, 0xc8, 0x45, 0xb5, 0x37, 0x4a, 0x4e, 0x9c, 0x4f, 0x50, 0x51, 0x4b, 0x4c, 0x4d, 0x47,
    0x48, 0x49, 0x52, 0x53, 0x56, 0xdd, 0xde, 0x59, 0x64, 0x65, 0x66, 0x67, 0x68, 0x69, 0x6a, 0x6b,
    0x6c, 0x6d, 0x6e, 0x76, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0xa0,
    0xb0, 0xae, 0, 0, 0, 0x7e, 0, 0x73, 0x70, 0x7d, 0x79, 0x7b, 0, 0, 0, 0,
    0, 0, 0x78, 0x77, 0x76, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0x1d, 0x2a, 0x38, 0xdb, 0x9d, 0x36, 0xb8, 0xdc, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
];
/// In the set 3.
static THIRD: [u8; 256] = [
    0, 0, 0, 0, 0x1c, 0x32, 0x21, 0x23, 0x24, 0x2b, 0x34, 0x33, 0x43, 0x3b, 0x42, 0x4b,
    0x3a, 0x31, 0x44, 0x4d, 0x15, 0x2d, 0x1b, 0x2c, 0x3c, 0x2a, 0x1d, 0x22, 0x35, 0x1a, 0x16, 0x1e,
    0x26, 0x25, 0x2e, 0x36, 0x3d, 0x3e, 0x46, 0x45, 0x5a, 0x08, 0x66, 0x0d, 0x29, 0x4e, 0x55, 0x54,
    0x5b, 0x5c, 0x53, 0x4c, 0x52, 0x0e, 0x41, 0x49, 0x4a, 0x14, 0x07, 0x0f, 0x17, 0x1f, 0x27, 0x2f,
    0x37, 0x3f, 0x47, 0x4f, 0x56, 0x5e, 0x57, 0x5f, 0x62, 0x67, 0x6e, 0x6f, 0x64, 0x65, 0x6d, 0x6a,
    0x61, 0x60, 0x63, 0x76, 0x77, 0x7e, 0x84, 0x7c, 0x79, 0x69, 0x72, 0x7a, 0x6b, 0x73, 0x74, 0x6c,
    0x75, 0x7d, 0x70, 0x71, 0x13, 0x8d, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0x11, 0x12, 0x19, 0x8b, 0x58, 0x59, 0x39, 0x8c, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
];
/// What the controller makes of each code of the set 2: one of the set 1.
static TRANSLATED: [u8; 256] = [
    0xff, 0x43, 0x41, 0x3f, 0x3d, 0x3b, 0x3c, 0x58, 0x64, 0x44, 0x42, 0x40, 0x3e, 0x0f, 0x29, 0x59,
    0x65, 0x38, 0x2a, 0x70, 0x1d, 0x10, 0x02, 0x5a, 0x66, 0x71, 0x2c, 0x1f, 0x1e, 0x11, 0x03, 0x5b,
    0x67, 0x2e, 0x2d, 0x20, 0x12, 0x05, 0x04, 0x5c, 0x68, 0x39, 0x2f, 0x21, 0x14, 0x13, 0x06, 0x5d,
    0x69, 0x31, 0x30, 0x23, 0x22, 0x15, 0x07, 0x5e, 0x6a, 0x72, 0x32, 0x24, 0x16, 0x08, 0x09, 0x5f,
    0x6b, 0x33, 0x25, 0x17, 0x18, 0x0b, 0x0a, 0x60, 0x6c, 0x34, 0x35, 0x26, 0x27, 0x19, 0x0c, 0x61,
    0x6d, 0x73, 0x28, 0x74, 0x1a, 0x0d, 0x62, 0x6e, 0x3a, 0x36, 0x1c, 0x1b, 0x75, 0x2b, 0x63, 0x76,
    0x55, 0x56, 0x77, 0x78, 0x79, 0x7a, 0x0e, 0x7b, 0x7c, 0x4f, 0x7d, 0x4b, 0x47, 0x7e, 0x7f, 0x6f,
    0x52, 0x53, 0x50, 0x4c, 0x4d, 0x48, 0x01, 0x45, 0x57, 0x4e, 0x51, 0x4a, 0x37, 0x49, 0x46, 0x54,
    0x80, 0x81, 0x82, 0x41, 0x54, 0x85, 0x86, 0x87, 0x88, 0x89, 0x8a, 0x8b, 0x8c, 0x8d, 0x8e, 0x8f,
    0x90, 0x91, 0x92, 0x93, 0x94, 0x95, 0x96, 0x97, 0x98, 0x99, 0x9a, 0x9b, 0x9c, 0x9d, 0x9e, 0x9f,
    0xa0, 0xa1, 0xa2, 0xa3, 0xa4, 0xa5, 0xa6, 0xa7, 0xa8, 0xa9, 0xaa, 0xab, 0xac, 0xad, 0xae, 0xaf,
    0xb0, 0xb1, 0xb2, 0xb3, 0xb4, 0xb5, 0xb6, 0xb7, 0xb8, 0xb9, 0xba, 0xbb, 0xbc, 0xbd, 0xbe, 0xbf,
    0xc0, 0xc1, 0xc2, 0xc3, 0xc4, 0xc5, 0xc6, 0xc7, 0xc8, 0xc9, 0xca, 0xcb, 0xcc, 0xcd, 0xce, 0xcf,
    0xd0, 0xd1, 0xd2, 0xd3, 0xd4, 0xd5, 0xd6, 0xd7, 0xd8, 0xd9, 0xda, 0xdb, 0xdc, 0xdd, 0xde, 0xdf,
    0xe0, 0xe1, 0xe2, 0xe3, 0xe4, 0xe5, 0xe6, 0xe7, 0xe8, 0xe9, 0xea, 0xeb, 0xec, 0xed, 0xee, 0xef,
    0xf0, 0xf1, 0xf2, 0xf3, 0xf4, 0xf5, 0xf6, 0xf7, 0xf8, 0xf9, 0xfa, 0xfb, 0xfc, 0xfd, 0xfe, 0xff,
];
