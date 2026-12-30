// From: hw/i386/vmport.c
// From: hw/i386/vmmouse.c
// Public: vmmouse_defs.h of the X.Org driver of this mouse, VMware, 2006 (licence MIT)
// Public: the list of orders by Ken Kato, and VMware KB 1009458
//
// Copyright (C) 2007 Hervé Poussineau
// Copyright (C) 2007 Anthony Liguori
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
//! What VMware has in the port 0x5658 for its guests, and its mouse, that says where it is instead of how much it moves.
//!
//! **A guest calls it with its registers** and not with a value, so whoever has the processors attends to that port: it writes the six registers in the area of this device (`EAX` to `EDI`, four bytes each, in
//! a space of its own), writes anything at `CALL`, and gives the guest what it then reads in them. Only one processor may do it at a time. Whoever reads the port without a processor finds nobody.
//!
//! The mouse interrupts by the keyboard controller, as its driver wants: each time that there is something new, a message leaves by the line `mouse`.
use oxhive_engine_base::*;

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<VmPort>();

/// Where the area has the order to do what the registers say.
pub const CALL: u64 = 24;
pub const PORT: u64 = 0x5658;
const MAGIC: u32 = 0x564d_5868;
const MOUSE: u16 = 0;

/// Of the registers.
const EAX: usize = 0;
const EBX: usize = 1;
const ECX: usize = 2;
const EDX: usize = 3;

mod command {
    pub const VERSION: u8 = 10;
    pub const UUID: u8 = 19;
    pub const MEMORY: u8 = 20;
    pub const MOUSE_DATA: u8 = 39;
    pub const MOUSE_STATUS: u8 = 40;
    pub const MOUSE_ORDER: u8 = 41;
    pub const SPEED: u8 = 45;
    pub const PROCESSOR: u8 = 68;
}
mod mouse {
    pub const READ_ID: u32 = 0x4541_4552;
    pub const DISABLE: u32 = 0xf5;
    pub const RELATIVE: u32 = 0x4c45_5252;
    pub const ABSOLUTE: u32 = 0x5342_4152;
    pub const ID: u32 = 0x3442_554a;
    pub const LEFT: u32 = 0x20;
    pub const RIGHT: u32 = 0x10;
    pub const MIDDLE: u32 = 8;
    pub const MOVED: u32 = 0x1_0000;
    /// The high half of its status when it is off or was used badly.
    pub const OFF: u32 = 0xffff_0000;
}

/// What waits for the guest. When there is no more room it is added up, and nothing more is asked for.
const QUEUE: usize = 128;
const PACKET: usize = 4;

state! {
    /// What a guest can notice of it.
    pub struct VmPortState: "vmport", version 1 {
        registers: [u32; 6],
        queue: [u32; QUEUE],
        count: u8,
        on: bool,
        absolute: bool,
        buttons: u8,
        /// Where it is, or how much it has moved since it was last said.
        x: i32,
        y: i32,
        wheel: i32,
        /// Something has changed, and there was no room to say it.
        waits: bool,
        next: Ask,
        asked: Option<Ask>,
    }
}

#[derive(Clone, Debug)]
pub struct Setup {
    /// What it says that its VMware is.
    pub version: u32,
    pub kind: u8,
    /// The memory of the guest, in bytes.
    pub memory: u64,
    pub uuid: [u8; 16],
    /// How many times in a second the counter of the processor and the clock of its APIC count, if it is known.
    pub speeds: Option<(u64, u32)>,
    /// The processors have an x2APIC.
    pub x2apic: bool,
    /// As in the machines until 5.1: fewer orders, and nothing is said of one that there is not.
    pub old: bool,
    pub mouse: bool,
}

impl Default for Setup {
    fn default() -> Self {
        Setup { version: 6, kind: 2, memory: 0, uuid: [0; 16], speeds: None, x2apic: false, old: false, mouse: true }
    }
}

pub struct VmPort {
    setup: Setup,
    s: VmPortState,
}

fn new_state(next: Ask) -> VmPortState {
    VmPortState { registers: [0; 6], queue: [0; QUEUE], count: 0, on: false, absolute: false, buttons: 0, x: 0, y: 0, wheel: 0, waits: false, next, asked: None }
}

impl VmPortState {
    fn push(&mut self, words: &[u32]) -> bool {
        let at = usize::from(self.count);
        let Some(room) = self.queue.get_mut(at..at + words.len()) else { return false };
        room.copy_from_slice(words);
        self.count += words.len() as u8;
        true
    }
    /// Says where it is and what is pressed, or that it waits for room.
    fn say(&mut self) {
        let pressed = [(1, mouse::LEFT), (2, mouse::RIGHT), (4, mouse::MIDDLE)];
        let buttons = pressed.iter().filter(|(bit, _)| self.buttons & bit != 0).map(|(_, says)| says).sum::<u32>();
        let first = if self.absolute { buttons } else { buttons | mouse::MOVED };
        self.waits = !self.push(&[first, self.x as u32, self.y as u32, self.wheel as u32]);
        if !self.waits {
            self.wheel = 0;
            if !self.absolute {
                (self.x, self.y) = (0, 0);
            }
        }
    }
    fn hear(&mut self, input: &Input) {
        match *input {
            Input::Move { right, down } if !self.absolute => {
                (self.x, self.y) = (self.x.saturating_add(right), self.y.saturating_add(down));
                self.waits = true;
            }
            Input::At { x, y } if self.absolute => {
                let place = |n: u16| i32::from(n.min(Input::EDGE)) * 0xffff / i32::from(Input::EDGE);
                (self.x, self.y) = (place(x), place(y));
                self.waits = true;
            }
            Input::Wheel { away, .. } => {
                self.wheel = self.wheel.saturating_sub(away);
                self.waits = true;
            }
            Input::Button { button: button @ 0..=2, down } => {
                let bit = 1 << button;
                self.buttons = if down { self.buttons | bit } else { self.buttons & !bit };
                // One that goes down and up at once is seen.
                self.say();
            }
            _ => {}
        }
    }
}

impl VmPort {
    /// Asks for what the person does, while the guest wants it and there is where to leave it.
    fn ask(&mut self, cx: &mut Cx) {
        if self.s.on && !self.s.waits && self.s.asked.is_none() {
            let ask = self.s.next.take();
            self.s.asked = Some(ask);
            cx.ask(ask, self.wants());
        }
    }
    fn wants(&self) -> Request {
        Request::Input { with: if self.s.absolute { inputs::PLACES } else { inputs::MOVES } }
    }
    fn stop(&mut self, cx: &mut Cx) {
        if let Some(ask) = self.s.asked.take() {
            cx.forget(ask);
        }
        (self.s.on, self.s.waits, self.s.buttons) = (false, false, 0);
    }
    /// The other way of saying where it is: what was asked for is not of it.
    fn change(&mut self, absolute: bool, cx: &mut Cx) {
        if self.s.on && self.s.absolute != absolute {
            self.stop(cx);
            (self.s.on, self.s.absolute) = (true, absolute);
            (self.s.x, self.s.y, self.s.wheel) = (0, 0, 0);
        }
    }

    fn of_mouse(&mut self, order: u8, cx: &mut Cx) {
        let [_, ebx, ecx, ..] = self.s.registers;
        if ecx & 0xffff != order.into() {
            return;
        }
        match (order, ebx) {
            (command::MOUSE_STATUS, _) => {
                let off = if self.s.on { 0 } else { mouse::OFF };
                self.s.registers[EAX] = off | u32::from(self.s.count);
            }
            (command::MOUSE_DATA, words) => {
                let (n, count) = (words as usize, usize::from(self.s.count));
                if n == 0 || n > self.s.registers.len() || n > count {
                    cx.tell(Tell::Said("the guest asks its mouse for more than it has".into()));
                    return self.stop(cx);
                }
                self.s.registers[..n].copy_from_slice(&self.s.queue[..n]);
                self.s.queue.copy_within(n..count, 0);
                self.s.queue[count - n..count].fill(0);
                self.s.count -= n as u8;
                if self.s.waits {
                    self.s.say();
                }
            }
            (_, mouse::DISABLE) => self.stop(cx),
            (_, mouse::READ_ID) => {
                if self.s.push(&[mouse::ID]) {
                    self.s.on = true;
                }
            }
            (_, mouse::RELATIVE) => self.change(false, cx),
            (_, mouse::ABSOLUTE) => self.change(true, cx),
            _ => {}
        }
        self.ask(cx);
    }

    fn call(&mut self, cx: &mut Cx) {
        let new = !self.setup.old;
        let r = &mut self.s.registers;
        match r[ECX] as u8 {
            _ if r[EAX] != MAGIC => {
                if new {
                    r[EAX] = u32::MAX;
                }
            }
            command::VERSION => {
                (r[EAX], r[EBX]) = (self.setup.version, MAGIC);
                if new {
                    r[ECX] = self.setup.kind.into();
                }
            }
            command::MEMORY => (r[EAX], r[EBX]) = (self.setup.memory as u32, 0x1177),
            command::UUID if new => {
                for (r, part) in r[EAX..=EDX].iter_mut().zip(self.setup.uuid.as_chunks::<4>().0) {
                    *r = u32::from_le_bytes(*part);
                }
            }
            command::SPEED if new => match self.setup.speeds {
                Some((counter, bus)) => (r[EAX], r[EBX], r[ECX]) = (counter as u32, (counter >> 32) as u32, bus),
                None => r[EBX] = u32::MAX,
            },
            command::PROCESSOR if new => r[EAX] = u32::from(self.setup.x2apic) << 3,
            order @ (command::MOUSE_DATA | command::MOUSE_STATUS | command::MOUSE_ORDER) if self.setup.mouse => self.of_mouse(order, cx),
            _ if new => r[EAX] = u32::MAX,
            _ => {}
        }
    }
}

impl Device for VmPort {
    const NAME: &'static str = "vmport";
    type Setup = Setup;
    type State = VmPortState;

    const OPTIONS: &'static [Opt] = &[
        Opt { name: "vmware-vmx-version", kind: "number", about: "the version of VMware that it says (6)" },
        Opt { name: "vmware-vmx-type", kind: "number", about: "which product of VMware it says that it is (2, ESX Server)" },
        Opt { name: "mouse", kind: "yes", about: "with its mouse (on)" },
    ];
    fn setup(options: &Options) -> Result<Setup, Refused> {
        let own = Setup::default();
        Ok(Setup {
            version: options.fitting("vmware-vmx-version")?.unwrap_or(own.version),
            kind: options.fitting("vmware-vmx-type")?.unwrap_or(own.kind),
            mouse: options.yes("mouse")?.unwrap_or(own.mouse),
            ..own
        })
    }

    fn new(setup: Setup) -> Result<Self, Refused> {
        Ok(VmPort { setup, s: new_state(Ask(1)) })
    }
    fn shape(&self) -> Shape {
        Shape {
            areas: vec![Area::new("vmport", CALL + 4).works(Size::Four, Size::Four)],
            lines_in: vec![],
            lines_out: vec![Lines { name: "mouse", first: MOUSE, count: 1 }],
        }
    }
    fn state(&mut self) -> &mut VmPortState {
        &mut self.s
    }

    fn check(&self, s: &VmPortState) -> Result<(), Refused> {
        let good = usize::from(s.count) <= QUEUE
            && s.buttons < 8
            && s.asked.is_none_or(|a| a < s.next)
            && (s.on || (s.asked.is_none() && !s.waits))
            // It is said as soon as there is room.
            && (!s.waits || usize::from(s.count) > QUEUE - PACKET);
        if good { Ok(()) } else { Err(Refused::new("its mouse has what it cannot have")) }
    }
    fn resume(&mut self, cx: &mut Cx) {
        if let Some(ask) = self.s.asked {
            cx.ask(ask, self.wants());
        }
    }
    fn reset(&mut self, _why: Reset, cx: &mut Cx) {
        self.stop(cx);
        self.s = new_state(self.s.next);
    }

    fn read(&mut self, place: Place, _size: Size, _cx: &mut Cx) -> u64 {
        self.s.registers.get(place.at as usize / 4).copied().unwrap_or(0).into()
    }
    fn write(&mut self, place: Place, _size: Size, value: u64, cx: &mut Cx) {
        match self.s.registers.get_mut(place.at as usize / 4) {
            Some(r) => *r = value as u32,
            None => self.call(cx),
        }
    }

    fn answered(&mut self, ask: Ask, answer: &Answer, cx: &mut Cx) {
        if self.s.asked != Some(ask) {
            return;
        }
        self.s.asked = None;
        // If there is nobody, it is asked again when the guest next does something.
        let Answer::Input(what) = answer else { return };
        let before = self.s.count;
        for input in what {
            self.s.hear(input);
        }
        if self.s.waits {
            self.s.say();
        }
        if self.s.count != before {
            cx.send(MOUSE, 0, 0);
        }
        self.ask(cx);
    }
}
