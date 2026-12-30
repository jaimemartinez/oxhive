// From: hw/input/pckbd.c
// Public: UPI-42 Keyboard Controller (8042), Intel; Keyboard and Auxiliary Device Controller, IBM Personal System/2 Hardware Interface Technical Reference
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
//! The controller of the keyboard of a PC (8042), with its keyboard and its mouse.
//!
//! Its areas are the two ports, 0x60 and 0x64. It wakes for nothing but a key that somebody holds down.
use oxhive_engine_base::*;

mod keys;
mod mouse;
#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<Keyboard>();

choice! {
    /// Whose the byte is that waits for the guest.
    pub enum Whose {
        Keys = 1,
        Mouse = 2,
        /// Of the controller, as if a key said it.
        Reply = 3,
        /// Of the controller, as if the mouse said it.
        MouseReply = 4,
    }
}

state! {
    /// What a guest can notice of it.
    pub struct KeyboardState: "i8042", version 1 {
        /// The byte that says how it works (`mode`).
        mode: u8,
        /// The port that goes out of it, but for the two bits that are worked out.
        out: u8,
        tested: bool,
        /// The command whose second byte is missing, or 0.
        command: u8,
        /// What the controller has to say, and whether it is as if the mouse said it.
        reply: Option<(u8, bool)>,
        full: Option<Whose>,
        /// The lines to the 8259. To disable the keys later does not take back an interrupt that was asked for.
        interrupts: [bool; 2],
        /// The last byte that was read.
        last: u8,
        /// After a key it says nothing until then.
        quiet_until: Option<Ns>,
        keys: keys::Keys,
        mouse: mouse::Mouse,
        next: Ask,
        keys_asked: Option<Ask>,
        moves_asked: Option<Ask>,
    }
}

mod mode {
    pub const KEYS_INTERRUPT: u8 = 1;
    pub const MOUSE_INTERRUPTS: u8 = 2;
    pub const NO_KEYS: u8 = 0x10;
    pub const NO_MOUSE: u8 = 0x20;
    pub const TRANSLATES: u8 = 0x40;
}

mod status {
    pub const FULL: u8 = 1;
    pub const TESTED: u8 = 4;
    /// The last write was a command: always so.
    pub const COMMAND: u8 = 8;
    pub const UNLOCKED: u8 = 0x10;
    pub const OF_MOUSE: u8 = 0x20;
}

mod command {
    pub const READ_MODE: u8 = 0x20;
    pub const WRITE_MODE: u8 = 0x60;
    pub const NO_MOUSE: u8 = 0xa7;
    pub const MOUSE: u8 = 0xa8;
    pub const TEST_MOUSE: u8 = 0xa9;
    pub const TEST: u8 = 0xaa;
    pub const TEST_KEYS: u8 = 0xab;
    pub const NO_KEYS: u8 = 0xad;
    pub const KEYS: u8 = 0xae;
    pub const READ_IN: u8 = 0xc0;
    pub const READ_OUT: u8 = 0xd0;
    pub const WRITE_OUT: u8 = 0xd1;
    pub const AS_KEYS: u8 = 0xd2;
    pub const AS_MOUSE: u8 = 0xd3;
    pub const TO_MOUSE: u8 = 0xd4;
    pub const NO_A20: u8 = 0xdd;
    pub const A20: u8 = 0xdf;
    /// From here on, the bits that are 0 of the lowest four go down for an instant.
    pub const PULSE: u8 = 0xf0;
}

/// The port that goes out: 1 while the machine is not started again, and the line 20 of the addresses.
const RUNS: u8 = 1;
const A20_BIT: u8 = 2;
const OUT_FULL: u8 = 0x10;
const OUT_OF_MOUSE: u8 = 0x20;
const OUT_AT_FIRST: u8 = 0xcf;

/// With `kbd-throttle`.
const QUIET: u64 = 1_000_000;

/// Its lines.
const KEYS_LINE: u16 = 0;
const MOUSE_LINE: u16 = 1;
const A20: u16 = 2;
/// A message in this line that enters: the mouse has to say something, though it did not move. That of VMware interrupts so.
pub const MOUSE_EVENT: u16 = 0;
/// Its timers.
const AGAIN: u16 = 0;
const QUIET_ENDS: u16 = 1;

const DATA: u16 = 0;

#[derive(Clone, Copy, Debug, Default)]
pub struct Setup {
    /// Leaves a while between two keys, for guests that lose them.
    pub slowly: bool,
}

pub struct Keyboard {
    setup: Setup,
    s: KeyboardState,
}

fn new_state(next: Ask) -> KeyboardState {
    KeyboardState {
        mode: mode::KEYS_INTERRUPT | mode::MOUSE_INTERRUPTS,
        out: OUT_AT_FIRST,
        tested: false,
        command: 0,
        reply: None,
        full: None,
        interrupts: [false; 2],
        last: 0,
        quiet_until: None,
        keys: keys::new(),
        mouse: mouse::new(),
        next,
        keys_asked: None,
        moves_asked: None,
    }
}

impl Keyboard {
    fn translates(&self) -> bool {
        self.s.mode & mode::TRANSLATES != 0
    }
    fn is_of_mouse(&self) -> bool {
        matches!(self.s.full, Some(Whose::Mouse | Whose::MouseReply))
    }

    fn lines(&mut self, cx: &mut Cx) {
        let of_mouse = self.is_of_mouse();
        self.s.interrupts = [
            self.s.full.is_some() && !of_mouse && self.s.mode & (mode::KEYS_INTERRUPT | mode::NO_KEYS) == mode::KEYS_INTERRUPT,
            of_mouse && self.s.mode & mode::MOUSE_INTERRUPTS != 0,
        ];
        self.set_lines(cx);
    }
    fn set_lines(&self, cx: &mut Cx) {
        cx.set(KEYS_LINE, self.s.interrupts[0]);
        cx.set(MOUSE_LINE, self.s.interrupts[1]);
    }

    /// Gives the guest the next byte, if it has taken the last one.
    fn offer(&mut self, cx: &mut Cx) {
        if self.s.full.is_some() || self.s.quiet_until.is_some() {
            return;
        }
        self.s.full = match self.s.reply {
            Some((_, false)) => Some(Whose::Reply),
            Some((_, true)) => Some(Whose::MouseReply),
            None if !self.s.keys.is_empty() && self.s.mode & mode::NO_KEYS == 0 => Some(Whose::Keys),
            None if !self.s.mouse.is_empty() && self.s.mode & mode::NO_MOUSE == 0 => Some(Whose::Mouse),
            None => None,
        };
        if self.s.full.is_some() {
            self.lines(cx);
        }
    }

    fn reply(&mut self, value: u8) {
        self.s.reply = Some((value, false));
    }

    /// Asks for more of what the person does, when there is where to leave it.
    fn ask(&mut self, cx: &mut Cx) {
        if self.s.keys_asked.is_none() && self.s.keys.wants() {
            let ask = self.s.next.take();
            self.s.keys_asked = Some(ask);
            cx.ask(ask, Request::Input { with: inputs::KEYS });
        }
        if self.s.moves_asked.is_none() && self.s.mouse.wants() {
            let ask = self.s.next.take();
            self.s.moves_asked = Some(ask);
            cx.ask(ask, Request::Input { with: inputs::MOVES });
        }
    }

    fn read_data(&mut self, cx: &mut Cx) -> u8 {
        let Some(from) = self.s.full.take() else { return self.s.last };
        // It goes down also if there is another byte: that is how it interrupts again.
        self.lines(cx);
        let byte = match from {
            Whose::Keys => {
                let now = cx.now();
                if self.setup.slowly {
                    self.s.quiet_until = Some(now.after(QUIET));
                    cx.wake(QUIET_ENDS, self.s.quiet_until);
                }
                let byte = self.s.keys.read(now);
                cx.wake(AGAIN, self.s.keys.again_at());
                byte
            }
            Whose::Mouse => self.s.mouse.read(),
            Whose::Reply | Whose::MouseReply => self.s.reply.take().map(|(byte, _)| byte),
        };
        self.s.last = byte.unwrap_or(self.s.last);
        self.offer(cx);
        self.ask(cx);
        self.s.last
    }

    fn write_data(&mut self, value: u8, cx: &mut Cx) {
        match std::mem::take(&mut self.s.command) {
            0 => {
                let lights = self.s.keys.lights();
                self.s.keys.write(value, self.translates());
                self.s.mode &= !mode::NO_KEYS;
                cx.wake(AGAIN, self.s.keys.again_at());
                if self.s.keys.lights() != lights {
                    cx.tell(Tell::Lights(self.s.keys.lights()));
                }
            }
            command::WRITE_MODE => {
                self.s.mode = value;
                self.lines(cx);
            }
            command::AS_KEYS => self.reply(value),
            command::AS_MOUSE => self.s.reply = Some((value, true)),
            command::WRITE_OUT => {
                self.s.out = value & !(OUT_FULL | OUT_OF_MOUSE);
                cx.set(A20, value & A20_BIT != 0);
                if value & RUNS == 0 {
                    cx.tell(Tell::Restart);
                }
            }
            command::TO_MOUSE => {
                self.s.mouse.write(value);
                self.s.mode &= !mode::NO_MOUSE;
            }
            _ => {}
        }
        self.offer(cx);
        self.ask(cx);
    }

    fn command(&mut self, value: u8, cx: &mut Cx) {
        match value {
            command::READ_MODE => self.reply(self.s.mode),
            command::WRITE_MODE | command::WRITE_OUT | command::AS_KEYS | command::AS_MOUSE | command::TO_MOUSE => self.s.command = value,
            command::NO_MOUSE => self.s.mode |= mode::NO_MOUSE,
            command::MOUSE => self.s.mode &= !mode::NO_MOUSE,
            command::NO_KEYS => self.s.mode |= mode::NO_KEYS,
            command::KEYS => self.s.mode &= !mode::NO_KEYS,
            command::TEST_MOUSE | command::TEST_KEYS => self.reply(0),
            command::TEST => {
                self.s.tested = true;
                self.reply(0x55);
            }
            command::READ_IN => self.reply(0x80),
            command::READ_OUT => {
                let full = match self.s.full {
                    None => 0,
                    Some(_) if self.is_of_mouse() => OUT_FULL | OUT_OF_MOUSE,
                    Some(_) => OUT_FULL,
                };
                self.reply(self.s.out | full);
            }
            command::A20 | command::NO_A20 => {
                let high = value == command::A20;
                self.s.out = if high { self.s.out | A20_BIT } else { self.s.out & !A20_BIT };
                cx.set(A20, high);
            }
            command::PULSE..=0xff if value & RUNS == 0 => cx.tell(Tell::Restart),
            _ => {}
        }
        self.offer(cx);
    }
}

impl Device for Keyboard {
    const NAME: &'static str = "i8042";
    type Setup = Setup;
    type State = KeyboardState;

    const OPTIONS: &'static [Opt] = &[Opt { name: "kbd-throttle", kind: "yes", about: "leaves a while between two keys, for guests that lose them (off)" }];
    fn setup(options: &Options) -> Result<Setup, Refused> {
        Ok(Setup { slowly: options.yes("kbd-throttle")?.unwrap_or(false) })
    }

    fn new(setup: Setup) -> Result<Self, Refused> {
        Ok(Keyboard { setup, s: new_state(Ask(1)) })
    }
    fn shape(&self) -> Shape {
        let port = |name| Area::new(name, 1).works(Size::One, Size::One);
        Shape {
            areas: vec![port("i8042-data"), port("i8042-cmd")],
            lines_in: vec![Lines { name: "mouse", first: MOUSE_EVENT, count: 1 }],
            lines_out: vec![Lines { name: "sysbus-irq", first: KEYS_LINE, count: 2 }, Lines { name: "a20", first: A20, count: 1 }],
        }
    }
    fn state(&mut self) -> &mut KeyboardState {
        &mut self.s
    }

    fn check(&self, s: &KeyboardState) -> Result<(), Refused> {
        let waits = matches!(s.command, 0 | command::WRITE_MODE | command::WRITE_OUT | command::AS_KEYS | command::AS_MOUSE | command::TO_MOUSE);
        let asks = [s.keys_asked, s.moves_asked];
        let good = waits
            && s.out & (OUT_FULL | OUT_OF_MOUSE) == 0
            && (self.setup.slowly || s.quiet_until.is_none())
            && s.keys.check()
            && s.mouse.check()
            && asks.iter().flatten().all(|a| *a < s.next)
            && (asks[0].is_none() || asks[0] != asks[1]);
        if good { Ok(()) } else { Err(Refused::new("its registers do not agree with each other")) }
    }

    fn resume(&mut self, cx: &mut Cx) {
        self.set_lines(cx);
        cx.set(A20, self.s.out & A20_BIT != 0);
        cx.wake(AGAIN, self.s.keys.again_at());
        cx.wake(QUIET_ENDS, self.s.quiet_until);
        cx.tell(Tell::Lights(self.s.keys.lights()));
        for (ask, with) in [(self.s.keys_asked, inputs::KEYS), (self.s.moves_asked, inputs::MOVES)] {
            if let Some(ask) = ask {
                cx.ask(ask, Request::Input { with });
            }
        }
    }

    fn reset(&mut self, _why: Reset, cx: &mut Cx) {
        for ask in [self.s.keys_asked, self.s.moves_asked].into_iter().flatten() {
            cx.forget(ask);
        }
        self.s = new_state(self.s.next);
        self.s.keys_asked = Some(self.s.next.take());
        self.s.moves_asked = Some(self.s.next.take());
        self.resume(cx);
    }

    fn read(&mut self, place: Place, _size: Size, cx: &mut Cx) -> u64 {
        if place.area == DATA {
            return self.read_data(cx).into();
        }
        let mut value = status::COMMAND | status::UNLOCKED;
        if self.s.tested {
            value |= status::TESTED;
        }
        if self.s.full.is_some() {
            value |= status::FULL;
        }
        if self.is_of_mouse() {
            value |= status::OF_MOUSE;
        }
        value.into()
    }

    fn write(&mut self, place: Place, _size: Size, value: u64, cx: &mut Cx) {
        if place.area == DATA { self.write_data(value as u8, cx) } else { self.command(value as u8, cx) }
    }

    fn message(&mut self, _line: u16, _at: u64, _data: u64, cx: &mut Cx) {
        self.s.mouse.say_something();
        self.offer(cx);
    }

    fn due(&mut self, timer: u16, cx: &mut Cx) {
        if timer == AGAIN {
            let now = cx.now();
            self.s.keys.say_again(self.translates(), now);
            cx.wake(AGAIN, self.s.keys.again_at());
        } else {
            self.s.quiet_until = None;
        }
        self.offer(cx);
    }

    fn answered(&mut self, ask: Ask, answer: &Answer, cx: &mut Cx) {
        if Some(ask) == self.s.keys_asked {
            self.s.keys_asked = None;
            // If there is nobody, it is asked again when the guest next does something.
            let Answer::Input(what) = answer else { return };
            let (now, translate) = (cx.now(), self.translates());
            if self.s.keys.listens() && !what.is_empty() {
                cx.tell(Tell::WakeUp);
            }
            for input in what {
                if let Input::Key { usage, down } = *input {
                    self.s.keys.key(usage, down, translate, now);
                }
            }
            cx.wake(AGAIN, self.s.keys.again_at());
        } else if Some(ask) == self.s.moves_asked {
            self.s.moves_asked = None;
            // If there is nobody, it is asked again when the guest next does something.
            let Answer::Input(what) = answer else { return };
            for input in what {
                self.s.mouse.told(input);
            }
            if !what.is_empty() {
                self.s.mouse.say_moves();
            }
            if self.s.mouse.is_pressed() {
                cx.tell(Tell::WakeUp);
            }
        }
        self.offer(cx);
        self.ask(cx);
    }
}
