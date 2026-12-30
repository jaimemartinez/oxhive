// From: hw/input/ps2.c
// Public: PS/2 Mouse, IBM Personal System/2 Hardware Interface Technical Reference
//
// Copyright (c) 2003 Fabrice Bellard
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
//! The mouse, with three buttons, and with a wheel or five buttons and two wheels for whoever asks for them in the way that it is done.
//!
//! What it moves while the guest does not read is added up, and is said when there is room.
use oxhive_engine_base::*;

state! {
    pub struct Mouse: "PS/2 mouse", version 1 {
        /// As the guest reads it (`status`).
        status: u8,
        resolution: u8,
        rate: u8,
        /// It gives back whatever it is told.
        wraps: bool,
        /// 0; 3 with a wheel, and 4 with two of them and five buttons.
        kind: u8,
        /// How much has been heard of the three rates that ask for them.
        heard: u8,
        /// The command whose second byte is missing, or 0.
        command: u8,
        buttons: u8,
        /// To the right, up, towards the person and to the left, that has not been said.
        right: i32,
        up: i32,
        near: i32,
        left: i32,
        /// There is something to say, and there was no room.
        waits: bool,
        bytes: Fifo<24>,
    }
}

mod status {
    pub const DOUBLE: u8 = 0x10;
    pub const ENABLED: u8 = 0x20;
    /// It only says what it is asked.
    pub const REMOTE: u8 = 0x40;
}

mod command {
    pub const SCALE_1: u8 = 0xe6;
    pub const SCALE_2: u8 = 0xe7;
    pub const RESOLUTION: u8 = 0xe8;
    pub const STATUS: u8 = 0xe9;
    pub const STREAM: u8 = 0xea;
    pub const POLL: u8 = 0xeb;
    pub const NO_WRAP: u8 = 0xec;
    pub const WRAP: u8 = 0xee;
    pub const REMOTE: u8 = 0xf0;
    pub const WHO: u8 = 0xf2;
    pub const RATE: u8 = 0xf3;
    pub const ENABLE: u8 = 0xf4;
    pub const DISABLE: u8 = 0xf5;
    pub const DEFAULTS: u8 = 0xf6;
    pub const RESET: u8 = 0xff;
}
const DONE: u8 = 0xfa;
const AGAIN: u8 = 0xfe;
const WORKS: u8 = 0xaa;

/// What moves goes up to here, so that there is always room for an answer.
const MOST: usize = 16;

pub fn new() -> Mouse {
    Mouse {
        status: 0,
        resolution: 0,
        rate: 0,
        wraps: false,
        kind: 0,
        heard: 0,
        command: 0,
        buttons: 0,
        right: 0,
        up: 0,
        near: 0,
        left: 0,
        waits: false,
        bytes: Fifo::new(),
    }
}

/// As much of it as fits up to `most`, and the rest stays.
fn part(of: &mut i32, most: i32) -> i32 {
    let n = (*of).clamp(-most, most);
    *of -= n;
    n
}

impl Mouse {
    pub fn is_empty(&self) -> bool {
        self.bytes.is_empty()
    }
    /// More of what the person does can be told to it.
    pub fn wants(&self) -> bool {
        !self.waits
    }
    pub fn is_pressed(&self) -> bool {
        self.buttons != 0
    }
    pub fn check(&self) -> bool {
        (!self.waits || !self.bytes.is_empty())
            && matches!(self.kind, 0 | 3 | 4)
            && self.heard < 4
            && self.buttons < 0x20
            && matches!(self.command, 0 | command::RESOLUTION | command::RATE)
    }
    fn streams(&self) -> bool {
        self.status & (status::ENABLED | status::REMOTE) == status::ENABLED
    }

    pub fn told(&mut self, what: &Input) {
        if self.status & status::ENABLED == 0 {
            return;
        }
        match *what {
            Input::Move { right, down } => {
                self.right = self.right.saturating_add(right);
                self.up = self.up.saturating_sub(down);
            }
            Input::Wheel { away, right } => {
                self.near = self.near.saturating_sub(away);
                self.left = self.left.saturating_sub(right);
            }
            Input::Button { button: button @ 0..=4, down } => {
                let bit = 1 << button;
                self.buttons = if down { self.buttons | bit } else { self.buttons & !bit };
                // One that goes down and up at once is seen.
                self.say_all();
            }
            _ => {}
        }
    }

    /// Says how much it has moved, if it has.
    pub fn say_moves(&mut self) {
        if !self.waits && !self.is_still() {
            self.say_all();
        }
    }
    /// As if it had moved, for one that says elsewhere where it is.
    pub fn say_something(&mut self) {
        if self.is_empty() && self.streams() {
            self.right = self.right.saturating_add(1);
            self.say_moves();
        }
    }
    fn is_still(&self) -> bool {
        (self.right, self.up, self.near, self.left) == (0, 0, 0, 0)
    }
    /// Says all that there is to say, as far as there is room.
    fn say_all(&mut self) {
        self.waits = false;
        if !self.streams() {
            return;
        }
        loop {
            if self.bytes.len() + self.size() > MOST {
                self.waits = true;
                return;
            }
            // The buttons at the side do not go with the wheel that goes to the side.
            let whole = self.kind != 4 || self.left == 0;
            self.say();
            if whole && self.is_still() {
                return;
            }
        }
    }
    fn size(&self) -> usize {
        if self.kind == 0 { 3 } else { 4 }
    }
    /// Where it is now, in three or four bytes.
    fn say(&mut self) {
        if self.bytes.room() < self.size() {
            return;
        }
        let (right, up) = (part(&mut self.right, 127), part(&mut self.up, 127));
        for b in [8 | u8::from(right < 0) << 4 | u8::from(up < 0) << 5 | self.buttons & 7, right as u8, up as u8] {
            self.bytes.push(b);
        }
        match self.kind {
            3 => {
                self.left = 0;
                let near = part(&mut self.near, 127);
                self.bytes.push(near as u8);
            }
            4 if self.left != 0 => {
                let left = part(&mut self.left, 31);
                self.bytes.push(left as u8 & 0x3f | 0x40);
            }
            4 => {
                let near = part(&mut self.near, 7);
                self.bytes.push(near as u8 & 0x0f | (self.buttons & 0x18) << 1);
            }
            _ => (self.near, self.left) = (0, 0),
        }
    }

    pub fn read(&mut self) -> Option<u8> {
        let b = self.bytes.pop();
        if self.waits {
            self.say_all();
        }
        b
    }

    fn answer(&mut self, bytes: &[u8]) {
        if bytes.len() <= self.bytes.room() {
            for b in bytes {
                self.bytes.push(*b);
            }
        }
    }

    pub fn write(&mut self, value: u8) {
        match std::mem::take(&mut self.command) {
            command::RATE => {
                self.rate = value;
                // 200, 100 and 80 ask for a wheel; 200, 200 and 80, for the five buttons.
                let heard = std::mem::take(&mut self.heard);
                match (heard, value) {
                    (0, 200) => self.heard = 1,
                    (1, 100) => self.heard = 2,
                    (1, 200) => self.heard = 3,
                    (2, 80) => self.kind = 3,
                    (3, 80) => self.kind = 4,
                    _ => {}
                }
                return self.answer(&[DONE]);
            }
            command::RESOLUTION => {
                self.resolution = value;
                return self.answer(&[DONE]);
            }
            _ => {}
        }
        if self.wraps && value != command::NO_WRAP && value != command::RESET {
            return self.answer(&[value]);
        }
        match value {
            command::SCALE_1 => self.status &= !status::DOUBLE,
            command::SCALE_2 => self.status |= status::DOUBLE,
            command::STREAM => self.status &= !status::REMOTE,
            command::REMOTE => self.status |= status::REMOTE,
            command::WRAP => self.wraps = true,
            command::NO_WRAP if self.wraps => self.wraps = false,
            command::WHO => return self.answer(&[DONE, self.kind]),
            command::RESOLUTION | command::RATE => self.command = value,
            command::STATUS => return self.answer(&[DONE, self.status, self.resolution, self.rate]),
            command::POLL => {
                self.answer(&[DONE]);
                return self.say();
            }
            command::ENABLE => self.status |= status::ENABLED,
            command::DISABLE => self.status &= !status::ENABLED,
            command::DEFAULTS => (self.rate, self.resolution, self.status) = (100, 2, 0),
            command::RESET => {
                (self.rate, self.resolution, self.status, self.kind) = (100, 2, 0, 0);
                (self.right, self.up, self.near, self.left) = (0, 0, 0, 0);
                self.wraps = false;
                self.bytes.clear();
                self.waits = false;
                return self.answer(&[DONE, WORKS, 0]);
            }
            _ => return self.answer(&[AGAIN]),
        }
        if self.waits && !self.streams() {
            self.waits = false;
        }
        self.answer(&[DONE]);
    }
}
