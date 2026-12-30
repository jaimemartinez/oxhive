// From: hw/input/adb.c
// From: hw/input/adb-kbd.c
// From: hw/input/adb-mouse.c
//
// Release 10.0.16 of QEMU.
//
// QEMU ADB support
// QEMU ADB keyboard support
// QEMU ADB mouse support
//
// Copyright (c) 2004 Fabrice Bellard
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
// Public: Apple, "Guide to the Macintosh Family Hardware", second edition, "The Apple Desktop Bus"
//! The desktop bus of the Macs, with its keyboard and its mouse. It is a part: who has it asks for each thing, and has a timer to ask by itself whether there is something new.
use oxhive_engine_base::{Answer, Ask, Cx, Fifo, Input, Ns, Request, inputs, state};

/// What is asked for, in the low half of the first byte. The other half is the address.
mod order {
    pub const RESET: u8 = 0;
    pub const FLUSH: u8 = 1;
    /// With one of four registers.
    pub const WRITE: u8 = 8;
    pub const READ: u8 = 0xc;
}
/// What the third register is told to do, that is no kind of its protocol.
mod only {
    pub const TEST: u8 = 0xff;
    pub const ADDRESS: u8 = 0xfe;
    pub const ADDRESS_AND_ACT: u8 = 0xfd;
    pub const ADDRESS_AND_ENABLE: u8 = 0;
}
const KEYBOARD: u8 = 2;
const MOUSE: u8 = 3;
const LEFT: u8 = 1;
const RIGHT: u8 = 2;
/// The key that turns it on. The only one with the same two bytes.
const POWER: u8 = 0x7f;
const RELEASED: u8 = 0x80;
/// Between two times that it asks by itself, in milliseconds.
const RATE: u8 = 20;
const MILLISECOND: u64 = 1_000_000;

state! {
    pub struct Keys: "adb_kbd", version 1 {
        address: u8,
        handler: u8,
        codes: Fifo<128>,
    }
}
state! {
    pub struct Mouse: "adb_mouse", version 1 {
        address: u8,
        handler: u8,
        buttons: u8,
        /// Those that the guest knows.
        told: u8,
        right: i32,
        down: i32,
    }
}
state! {
    pub struct Adb: "adb_bus", version 1 {
        keys: Keys,
        mouse: Mouse,
        /// It asks by itself, and who has it wants it quiet for a while.
        asks: bool,
        quiet: bool,
        rate: u8,
        /// Which addresses it asks.
        mask: u16,
        at: Option<Ns>,
        /// Whose turn it is.
        turn: u8,
        next: Ask,
        keys_asked: Option<Ask>,
        moves_asked: Option<Ask>,
    }
}

/// What came of a request.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Reply {
    /// There is nobody at that address.
    Nobody,
    Nothing,
    Two([u8; 2]),
}

impl Keys {
    const NEW: Keys = Keys { address: KEYBOARD, handler: 1, codes: Fifo::new() };
    fn register(&mut self, order: &[u8]) -> Reply {
        let first = order[0];
        if first & 0xf == order::FLUSH {
            self.codes.clear();
            return Reply::Nothing;
        }
        match (first & 0xc, first & 3) {
            (order::WRITE, 3) => {
                named(order, &mut self.address, &mut self.handler, 1..=3);
                Reply::Nothing
            }
            (order::READ, 0) => match self.codes.pop() {
                None => Reply::Nothing,
                Some(POWER) => Reply::Two([POWER; 2]),
                // There could be another key in the second one.
                Some(code) => Reply::Two([code, 0xff]),
            },
            // The lights.
            (order::READ, 2) => Reply::Two([0, 7]),
            (order::READ, 3) => Reply::Two([self.address, self.handler]),
            _ => Reply::Nothing,
        }
    }
}
/// The third register: another address, and another way to speak if it is one of those that it knows.
fn named(order: &[u8], address: &mut u8, handler: &mut u8, knows: std::ops::RangeInclusive<u8>) {
    // The driver of Mac OS 9 sends one of another length, that is not to be heard.
    let [_, to, what] = *order else { return };
    if what == only::TEST {
        return;
    }
    *address = to & 0xf;
    if !matches!(what, only::ADDRESS | only::ADDRESS_AND_ACT | only::ADDRESS_AND_ENABLE) && knows.contains(&what) {
        *handler = what;
    }
}

impl Mouse {
    const NEW: Mouse = Mouse { address: MOUSE, handler: 2, buttons: 0, told: 0, right: 0, down: 0 };
    fn has(&self) -> bool {
        (self.told, self.right, self.down) != (self.buttons, 0, 0)
    }
    fn register(&mut self, order: &[u8]) -> Reply {
        let first = order[0];
        if first & 0xf == order::FLUSH {
            (self.buttons, self.right, self.down) = (self.told, 0, 0);
            return Reply::Nothing;
        }
        match (first & 0xc, first & 3) {
            (order::WRITE, 3) => {
                named(order, &mut self.address, &mut self.handler, 1..=2);
                Reply::Nothing
            }
            (order::READ, 0) if self.has() => {
                let (right, down) = (self.right.clamp(-63, 63), self.down.clamp(-63, 63));
                self.right -= right;
                self.down -= down;
                self.told = self.buttons;
                let byte = |moved: i32, button: u8| moved as u8 & 0x7f | if self.buttons & button == 0 { 0x80 } else { 0 };
                Reply::Two([byte(down, LEFT), byte(right, RIGHT)])
            }
            (order::READ, 3) => Reply::Two([self.address, self.handler]),
            _ => Reply::Nothing,
        }
    }
}

impl Default for Adb {
    fn default() -> Self {
        Adb::new()
    }
}

impl Adb {
    pub const fn new() -> Adb {
        Adb { keys: Keys::NEW, mouse: Mouse::NEW, asks: false, quiet: false, rate: RATE, mask: 0xffff, at: None, turn: 0, next: Ask(1), keys_asked: None, moves_asked: None }
    }
    pub fn check(&self) -> bool {
        let asked = [self.keys_asked, self.moves_asked];
        self.keys.address < 16 && self.mouse.address < 16 && self.turn <= 2 && asked.iter().flatten().all(|a| *a < self.next) && (asked[0].is_none() || asked[0] != asked[1])
    }
    /// What the person does is asked for again.
    pub fn resume(&mut self, cx: &mut Cx) {
        for (ask, with) in [(self.keys_asked, inputs::KEYS), (self.moves_asked, inputs::MOVES)] {
            if let Some(ask) = ask {
                cx.ask(ask, Request::Input { with });
            }
        }
    }
    pub fn reset(&mut self, cx: &mut Cx) {
        for ask in [self.keys_asked, self.moves_asked].into_iter().flatten() {
            cx.forget(ask);
        }
        *self = Adb { next: self.next, ..Adb::new() };
        self.ask(cx);
    }
    /// Asks for more of what the person does, when there is where to leave it.
    pub fn ask(&mut self, cx: &mut Cx) {
        if self.keys_asked.is_none() && self.keys.codes.is_empty() {
            let ask = self.next.take();
            self.keys_asked = Some(ask);
            cx.ask(ask, Request::Input { with: inputs::KEYS });
        }
        if self.moves_asked.is_none() && !self.mouse.has() {
            let ask = self.next.take();
            self.moves_asked = Some(ask);
            cx.ask(ask, Request::Input { with: inputs::MOVES });
        }
    }
    pub fn answered(&mut self, ask: Ask, answer: &Answer, cx: &mut Cx) {
        if Some(ask) == self.keys_asked {
            self.keys_asked = None;
        } else if Some(ask) == self.moves_asked {
            self.moves_asked = None;
        } else {
            return;
        }
        // If there is nobody, it is asked again when the guest next does something.
        let Answer::Input(what) = answer else { return };
        for input in what {
            match *input {
                Input::Key { usage, down } => {
                    if let Some(code) = code(usage) {
                        self.keys.codes.push(code | if down { 0 } else { RELEASED });
                    }
                }
                Input::Move { right, down } => {
                    self.mouse.right = self.mouse.right.saturating_add(right);
                    self.mouse.down = self.mouse.down.saturating_add(down);
                }
                Input::Button { button: button @ 0..=1, down } => {
                    let bit = if button == 0 { LEFT } else { RIGHT };
                    self.mouse.buttons = if down { self.mouse.buttons | bit } else { self.mouse.buttons & !bit };
                }
                _ => {}
            }
        }
        self.ask(cx);
    }

    pub fn request(&mut self, order: &[u8]) -> Reply {
        let Some(first) = order.first() else { return Reply::Nobody };
        if first & 0xf == order::RESET {
            (self.keys, self.mouse) = (Keys::NEW, Mouse::NEW);
            return Reply::Nothing;
        }
        if self.keys.address == first >> 4 {
            self.keys.register(order)
        } else if self.mouse.address == first >> 4 {
            self.mouse.register(order)
        } else {
            Reply::Nobody
        }
    }
    /// Asks the devices whether they have something. What one says, after the order that asked for it.
    pub fn poll(&mut self) -> Option<[u8; 3]> {
        for _ in 0..2 {
            if self.turn >= 2 {
                self.turn = 0;
            }
            let address = if self.turn == 0 { self.keys.address } else { self.mouse.address };
            if self.mask >> address & 1 != 0 {
                let order = address << 4 | order::READ;
                if let Reply::Two([a, b]) = self.request(&[order]) {
                    // The same one is asked again the next time.
                    return Some([order, a, b]);
                }
            }
            self.turn += 1;
        }
        None
    }

    /// When it asks by itself the next time.
    pub fn at(&self) -> Option<Ns> {
        self.at
    }
    fn later(&mut self, now: Ns) {
        self.at = Some(now.after(u64::from(self.rate) * MILLISECOND));
    }
    pub fn set_asks(&mut self, asks: bool, now: Ns) {
        if std::mem::replace(&mut self.asks, asks) != asks {
            self.at = None;
            if asks {
                self.later(now);
            }
        }
    }
    /// In milliseconds, and never 0.
    pub fn set_rate(&mut self, rate: u8, now: Ns) {
        self.rate = rate.max(1);
        if self.asks {
            self.later(now);
        }
    }
    pub fn set_mask(&mut self, mask: u16, now: Ns) {
        if std::mem::replace(&mut self.mask, mask) != mask {
            self.at = None;
            if self.asks && mask != 0 {
                self.later(now);
            }
        }
    }
    /// Who has it speaks with the guest, or no longer.
    pub fn set_quiet(&mut self, quiet: bool, now: Ns) {
        self.quiet = quiet;
        if self.asks {
            self.at = None;
            if !quiet {
                self.later(now);
            }
        }
    }
    /// It is its time, but what it found before is still there.
    pub fn wait(&mut self, now: Ns) {
        self.later(now);
    }
    /// It is its time. What it finds is for the guest.
    pub fn due(&mut self, now: Ns) -> Option<[u8; 3]> {
        let found = if self.quiet { None } else { self.poll() };
        // Finding something may have made it quiet; if not, it goes on.
        self.later(now);
        found
    }
}

/// The number that Apple gives to a key, from the one of USB.
fn code(usage: u32) -> Option<u8> {
    /// From A (4) to F12 and those after it, to the point of the numbers (0x63).
    #[rustfmt::skip]
    const CODES: [u8; 0x60] = [
        // A to Z
        0x00, 0x0b, 0x08, 0x02, 0x0e, 0x03, 0x05, 0x04, 0x22, 0x26, 0x28, 0x25, 0x2e, 0x2d, 0x1f, 0x23, 0x0c, 0x0f, 0x01, 0x11, 0x20, 0x09, 0x0d, 0x07, 0x10, 0x06,
        // 1 to 0
        0x12, 0x13, 0x14, 0x15, 0x17, 0x16, 0x1a, 0x1c, 0x19, 0x1d,
        // Return, escape, backspace, tab, space, minus, equal, both brackets, backslash, the one of other countries, semicolon, apostrophe, grave accent, comma, point, slash, capitals
        0x24, 0x35, 0x33, 0x30, 0x31, 0x1b, 0x18, 0x21, 0x1e, 0x2a, NONE, 0x29, 0x27, 0x32, 0x2b, 0x2f, 0x2c, 0x39,
        // F1 to F12, and those of print, scroll and pause, that are F13 to F15
        0x7a, 0x78, 0x63, 0x76, 0x60, 0x61, 0x62, 0x64, 0x65, 0x6d, 0x67, 0x6f, 0x69, 0x6b, 0x71,
        // Insert (help), home, page up, delete, end, page down, right, left, down, up
        0x72, 0x73, 0x74, 0x75, 0x77, 0x79, 0x3c, 0x3b, 0x3d, 0x3e,
        // Of the numbers: lock (clear), divide, times, minus, plus, enter, 1 to 9, 0, point
        0x47, 0x4b, 0x43, 0x4e, 0x45, 0x4c, 0x53, 0x54, 0x55, 0x56, 0x57, 0x58, 0x59, 0x5b, 0x5c, 0x52, 0x41,
    ];
    /// Both controls, shifts, options and commands: the two commands are the same.
    const HELD: [u8; 8] = [0x36, 0x38, 0x3a, 0x37, 0x7d, 0x7b, 0x7c, 0x37];
    const NONE: u8 = 0xff;
    let (page, n) = (usage >> 16, usage & 0xffff);
    let found = match (page, n) {
        (7, 4..0x64) => CODES[n as usize - 4],
        (7, 0x66) => POWER,
        (7, 0x67) => 0x51,
        (7, 0x75) => 0x72,
        (7, 0xe0..0xe8) => HELD[n as usize - 0xe0],
        _ => NONE,
    };
    (found != NONE).then_some(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pressed(bus: &mut Adb, usage: u32, down: bool) {
        let code = code(7 << 16 | usage).unwrap();
        bus.keys.codes.push(code | if down { 0 } else { RELEASED });
    }

    #[test]
    fn keys() {
        let mut bus = Adb::new();
        pressed(&mut bus, 4, true);
        pressed(&mut bus, 4, false);
        pressed(&mut bus, 0x66, true);
        assert_eq!([0; 4].map(|_| bus.request(&[0x2c])), [Reply::Two([0, 0xff]), Reply::Two([0x80, 0xff]), Reply::Two([0x7f, 0x7f]), Reply::Nothing]);
        assert_eq!((bus.request(&[0x2f]), bus.request(&[0x5c])), (Reply::Two([2, 1]), Reply::Nobody));
        // Another address and another way to speak.
        assert_eq!(bus.request(&[0x2b, 0x68, 3]), Reply::Nothing);
        assert_eq!((bus.request(&[0x2f]), bus.request(&[0x8f])), (Reply::Nobody, Reply::Two([8, 3])));
        bus.request(&[0]);
        assert_eq!(bus.request(&[0x2f]), Reply::Two([2, 1]));
        // Each key has a code of its own, but for those that are meant to be the same.
        let mut all: Vec<u8> = (4..0x64).filter(|n| *n != 0x32).map(|n| code(7 << 16 | n).unwrap()).collect();
        all.sort_unstable();
        all.dedup();
        assert_eq!((all.len(), code(7 << 16), code(7 << 16 | 0x32), code(4)), (0x5f, None, None, None));
    }

    #[test]
    fn moves() {
        let mut bus = Adb::new();
        (bus.mouse.right, bus.mouse.down, bus.mouse.buttons) = (100, -2, LEFT);
        assert_eq!(bus.poll(), Some([0x3c, 0x7e, 0xbf]));
        assert_eq!(bus.poll(), Some([0x3c, 0, 0xa5]));
        assert_eq!(bus.poll(), None);
        // One of another length is not heard.
        bus.request(&[0x3b, 5]);
        assert_eq!(bus.request(&[0x3f]), Reply::Two([3, 2]));
        assert_eq!((bus.request(&[]), bus.request(&[0x3b, 5, 0xfe]), bus.request(&[0x5f])), (Reply::Nobody, Reply::Nothing, Reply::Two([5, 2])));
    }

    #[test]
    fn it_asks_by_itself() {
        let mut bus = Adb::new();
        bus.set_rate(10, Ns(0));
        assert_eq!(bus.at(), None);
        bus.set_asks(true, Ns(0));
        assert_eq!(bus.at(), Some(Ns(10 * MILLISECOND)));
        pressed(&mut bus, 5, true);
        bus.set_mask(1 << 3, Ns(5));
        assert_eq!(bus.due(Ns(10 * MILLISECOND)), None);
        bus.set_mask(1 << 2, Ns(5));
        bus.set_quiet(true, Ns(5));
        assert_eq!((bus.at(), bus.due(Ns(5))), (None, None));
        bus.set_quiet(false, Ns(6));
        assert_eq!(bus.due(Ns(6)), Some([0x2c, 0x0b, 0xff]));
    }
}
