// From: hw/usb/dev-hid.c
// From: hw/input/hid.c
// Public: Device Class Definition for Human Interface Devices 1.11, USB-IF, June 2001
//
// Release 10.0.16 of QEMU.
//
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
//! What a person uses: a keyboard, a mouse and a tablet. Their reports are those that a firmware understands too.
//!
//! Nobody is asked for what a person does until the guest looks at a mouse or a tablet: that is how the screen knows which of them is used.
use crate::describe::{self, Config, Description, End, Face, Microsoft, Shown};
use crate::gadget::{self, Asked, Gadget, Reply, Wire};
use crate::wire::{Request, Way};
use oxhive_engine_base::{Answer, Ask, Input, Ns, Opt, Options, Refused, Reset, Tell, inputs, state};
use std::marker::PhantomData;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum What {
    Mouse,
    Tablet,
    Keyboard,
}

/// Which of the three.
pub trait Which: Send + 'static {
    const NAME: &'static str;
    const WHAT: What;
}

state! {
    /// What a mouse or a tablet has to tell at once.
    pub struct Moved: "usb-moved", version 1 {
        /// So much to the right and down, or where it is.
        x: i32,
        y: i32,
        /// Away from the person.
        wheel: i32,
        buttons: u8,
    }
}
const STILL: Moved = Moved { x: 0, y: 0, wheel: 0, buttons: 0 };

state! {
    pub struct HidState: "usb-hid", version 1 {
        next: Ask,
        asked: Option<Ask>,
        protocol: u8,
        /// Of 4 ms: after so long it says again how it is. 0 is never.
        idle: u8,
        idle_at: Option<Ns>,
        idle_over: bool,
        /// What the guest has not taken yet, and what is being gathered.
        moves: Vec<Moved>,
        now: Moved,
        last: Moved,
        /// What is gathered did not fit.
        waits: bool,
        /// The keys that went down or up and the guest does not know, by their usage.
        strokes: Vec<(u8, bool)>,
        /// Those that the person holds, a bit for each. If some strokes were lost, this is what counts at the end.
        held: [u8; 32],
        lost: bool,
        /// Those that the guest knows, in their order.
        down: Vec<u8>,
        modifiers: u8,
        lights: u8,
    }
}

const MOVES: usize = 15;
const STROKES: usize = 16;
/// One more than those in a report are kept: more are an error for the guest, that ends when there are 6 again.
const DOWN: usize = 16;
const IDLE: u16 = 0;

#[derive(Clone, Debug)]
pub struct Setup {
    /// 1: only at full speed. 2: also at high speed.
    version: u8,
    serial: Option<String>,
    place: Option<String>,
    microsoft: bool,
}

pub struct Hid<W> {
    setup: Setup,
    s: HidState,
    which: PhantomData<fn() -> W>,
}

fn new_state(next: Ask) -> HidState {
    HidState {
        next,
        asked: None,
        protocol: 1,
        idle: 0,
        idle_at: None,
        idle_over: false,
        moves: vec![],
        now: STILL,
        last: STILL,
        waits: false,
        strokes: vec![],
        held: [0; 32],
        lost: false,
        down: vec![],
        modifiers: 0,
        lights: 0,
    }
}

impl HidState {
    fn hold(&mut self, usage: u8, down: bool) {
        let (at, bit) = (usize::from(usage >> 3), 1 << (usage & 7));
        self.held[at] = self.held[at] & !bit | if down { bit } else { 0 };
    }
    fn is_held(&self, usage: u8) -> bool {
        self.held[usize::from(usage >> 3)] >> (usage & 7) & 1 != 0
    }

    /// What was gathered goes to the row, or to what is last in it if only the place changed. True if the row has more than before.
    fn gathered(&mut self, tablet: bool) -> bool {
        let full = self.moves.len() >= MOVES;
        if let Some(last) = self.moves.last_mut().filter(|l| l.buttons == self.now.buttons) {
            if tablet {
                (last.x, last.y) = (self.now.x, self.now.y);
            } else {
                last.x = last.x.saturating_add(self.now.x);
                last.y = last.y.saturating_add(self.now.y);
                (self.now.x, self.now.y) = (0, 0);
            }
            last.wheel = last.wheel.saturating_add(self.now.wheel);
            self.now.wheel = 0;
            self.waits = false;
            return false;
        }
        // It is told when there is room, with what comes until then.
        self.waits = full;
        if full {
            return false;
        }
        self.moves.push(self.now.clone());
        if !tablet {
            (self.now.x, self.now.y) = (0, 0);
        }
        self.now.wheel = 0;
        true
    }

    /// Up to 6 bytes that say how a mouse or a tablet is.
    fn pointer(&mut self, tablet: bool) -> Vec<u8> {
        self.idle_over = false;
        let some = !self.moves.is_empty();
        let mut e = if some { self.moves[0].clone() } else { self.last.clone() };
        let wheel = e.wheel.clamp(-127, 127);
        e.wheel -= wheel;
        let mut b = vec![e.buttons];
        if tablet {
            b.extend((e.x as u16).to_le_bytes());
            b.extend((e.y as u16).to_le_bytes());
        } else {
            let (x, y) = (e.x.clamp(-127, 127), e.y.clamp(-127, 127));
            (e.x, e.y) = (e.x - x, e.y - y);
            b.extend([x as u8, y as u8]);
        }
        b.push(wheel as u8);
        if !some {
            self.last = e;
        } else if e.wheel == 0 && (tablet || (e.x, e.y) == (0, 0)) {
            self.moves.remove(0);
            self.last = e;
            if self.waits {
                self.gathered(tablet);
            }
        } else {
            self.moves[0] = e;
        }
        b
    }

    /// One more stroke counts, and these are the 8 bytes that say which keys are down.
    fn keys(&mut self) -> Vec<u8> {
        self.idle_over = false;
        if !self.strokes.is_empty() {
            let (usage, down) = self.strokes.remove(0);
            self.stroke(usage, down);
        }
        if self.strokes.is_empty() && self.lost {
            // Some were lost: from here on it is as the person has them.
            self.lost = false;
            let now = std::mem::take(&mut self.down);
            self.down = now.into_iter().filter(|k| self.is_held(*k)).collect();
            for usage in 4..0xe0 {
                if self.is_held(usage) {
                    self.stroke(usage, true);
                }
            }
            self.modifiers = self.held[0xe0 / 8];
        }
        let mut b = vec![self.modifiers, 0];
        if self.down.len() > 6 {
            // More than those that fit.
            b.extend([1; 6]);
        } else {
            b.extend(self.down.iter().copied().chain([0; 6]).take(6));
        }
        b
    }
    fn stroke(&mut self, usage: u8, down: bool) {
        if usage >= 0xe0 {
            let bit = 1 << (usage & 7);
            self.modifiers = self.modifiers & !bit | if down { bit } else { 0 };
        } else if down {
            if !self.down.contains(&usage) && self.down.len() < DOWN {
                self.down.push(usage);
            }
        } else if let Some(n) = self.down.iter().position(|k| *k == usage) {
            // The last one takes its place.
            self.down.swap_remove(n);
        }
    }

    fn next_idle(&mut self, cx: &mut Wire<'_, '_>) {
        self.idle_at = if self.idle == 0 { None } else { Some(cx.now().after(u64::from(self.idle) * 4_000_000)) };
        cx.wake(IDLE, self.idle_at);
    }
}

impl<W: Which> Hid<W> {
    const TABLET: bool = matches!(W::WHAT, What::Tablet);

    fn with() -> u8 {
        match W::WHAT {
            What::Mouse => inputs::MOVES,
            What::Tablet => inputs::PLACES,
            What::Keyboard => inputs::KEYS,
        }
    }
    /// From now on it is told what the person does.
    fn listen(&mut self, cx: &mut Wire<'_, '_>) {
        if self.s.asked.is_none() {
            let ask = self.s.next.take();
            self.s.asked = Some(ask);
            cx.ask(ask, oxhive_engine_base::Request::Input { with: Self::with() });
        }
    }
    fn report(&mut self) -> Vec<u8> {
        if W::WHAT == What::Keyboard { self.s.keys() } else { self.s.pointer(Self::TABLET) }
    }

    fn happened(&mut self, i: &Input) -> bool {
        let s = &mut self.s;
        match (W::WHAT, *i) {
            (What::Keyboard, Input::Key { usage, down }) => {
                let Some(usage @ 4..0xe8) = usage.checked_sub(7 << 16) else { return false };
                let usage = usage as u8;
                if s.is_held(usage) == down {
                    return false;
                }
                s.hold(usage, down);
                if s.strokes.len() >= STROKES {
                    s.lost = true;
                    return false;
                }
                s.strokes.push((usage, down));
                return true;
            }
            (What::Mouse, Input::Move { right, down }) => {
                s.now.x = s.now.x.saturating_add(right);
                s.now.y = s.now.y.saturating_add(down);
            }
            (What::Tablet, Input::At { x, y }) => (s.now.x, s.now.y) = (x.min(Input::EDGE).into(), y.min(Input::EDGE).into()),
            (What::Mouse | What::Tablet, Input::Wheel { away, .. }) => s.now.wheel = s.now.wheel.saturating_add(away),
            (What::Mouse | What::Tablet, Input::Button { button: button @ 0..5, down }) => {
                let bit = 1 << button;
                s.now.buttons = s.now.buttons & !bit | if down { bit } else { 0 };
                // Each one is seen, also if it goes up at once.
                return s.gathered(Self::TABLET);
            }
            _ => {}
        }
        false
    }
}

impl<W: Which> Gadget for Hid<W> {
    const NAME: &'static str = W::NAME;
    type Setup = Setup;
    type State = HidState;
    const OPTIONS: &'static [Opt] = &[
        Opt { name: "usb_version", kind: "number", about: "1: only at full speed; 2: at high speed too (2)" },
        Opt { name: "serial", kind: "text", about: "its serial number (it is made of its place)" },
        Opt { name: "place", kind: "text", about: "where it is plugged: the place of its controller, a hyphen, and that of the port" },
        Opt { name: "msos-desc", kind: "yes", about: "it says to Windows that it may put it to sleep (on)" },
    ];
    fn setup(o: &Options) -> Result<Setup, Refused> {
        let version = o.fitting("usb_version")?.unwrap_or(2u32);
        if !(1..=2).contains(&version) {
            return Err(Refused::new(format!("Invalid usb version {version} for usb hid device")));
        }
        Ok(Setup { version: version as u8, serial: o.text("serial").map(Into::into), place: o.text("place").map(Into::into), microsoft: o.yes("msos-desc")?.unwrap_or(true) })
    }
    fn new(setup: Setup) -> Result<Self, Refused> {
        Ok(Hid { setup, s: new_state(Ask(0)), which: PhantomData })
    }

    fn about(&self) -> Description {
        // Subclass and protocol, its report, the packet of its end, and how often it is asked at high speed.
        let (n, name, prefix, class, hid, packet, often) = match W::WHAT {
            What::Mouse => (0, "Mouse", "89126", [3, 1, 2], [1, 0, 0, 1, 0x22, MOUSE.len() as u8, 0], 4, 7),
            What::Tablet => (1, "Tablet", "28754", [3, 0, 0], [1, 0, 0, 1, 0x22, TABLET.len() as u8, 0], 8, 4),
            What::Keyboard => (2, "Keyboard", "68284", [3, 1, 1], [0x11, 1, 0, 1, 0x22, KEYBOARD.len() as u8, 0], 8, 7),
        };
        let shown = |usb, first, interval| Shown {
            usb,
            class: [0; 3],
            packet: first,
            configs: vec![Config {
                value: 1,
                name: 6 + n,
                attributes: 0xa0,
                power: 50,
                faces: vec![Face { class, more: [&[9, 0x21][..], &hid].concat(), ends: vec![End { address: 0x81, attributes: 3, packet, interval, ..End::default() }], ..Face::default() }],
            }],
        };
        let serial = describe::serial(prefix, &self.setup.serial, &self.setup.place);
        Description {
            vendor: 0x627,
            product: 1,
            release: 0,
            names: [1, 2 + n, 9 + n],
            speeds: [None, Some(shown(0x100, 8, 10)), (self.setup.version == 2).then(|| shown(0x200, 64, often)), None],
            strings: vec![(1, "QEMU".into()), (2 + n, format!("QEMU USB {name}")), (6 + n, format!("HID {name}")), (9 + n, serial)],
            microsoft: self.setup.microsoft.then(|| Microsoft { sleeps: true, ..Microsoft::default() }),
        }
    }
    fn state(&mut self) -> &mut HidState {
        &mut self.s
    }
    fn check(&self, s: &HidState) -> Result<(), Refused> {
        if s.moves.len() > MOVES || s.strokes.len() > STROKES || s.down.len() > DOWN {
            return Err(Refused::new("it has more to tell than it can"));
        }
        Ok(())
    }

    fn resume(&mut self, cx: &mut Wire<'_, '_>) {
        if W::WHAT == What::Keyboard {
            cx.tell(Tell::Lights(self.s.lights));
        }
        if let Some(ask) = self.s.asked {
            cx.ask(ask, oxhive_engine_base::Request::Input { with: Self::with() });
        }
        cx.wake(IDLE, self.s.idle_at);
    }
    fn reset(&mut self, _: Reset, cx: &mut Wire<'_, '_>) {
        if let Some(ask) = self.s.asked {
            cx.forget(ask);
        }
        self.s = new_state(self.s.next);
        if W::WHAT == What::Keyboard {
            self.s.asked = Some(self.s.next.take());
        }
        self.resume(cx);
    }
    fn port_reset(&mut self, cx: &mut Wire<'_, '_>) {
        let (next, asked, held) = (self.s.next, self.s.asked, self.s.held);
        self.s = new_state(next);
        // The person goes on holding what they held. The guest hears of it when it goes up, and that is nothing to it.
        (self.s.asked, self.s.held) = (asked, held);
        cx.wake(IDLE, None);
        if W::WHAT == What::Keyboard {
            cx.tell(Tell::Lights(0));
        }
    }

    fn request(&mut self, r: Request, data: &mut Vec<u8>, _: u32, cx: &mut Wire<'_, '_>) -> Reply {
        let boots = W::WHAT != What::Tablet;
        match r.what {
            0x8106 if r.value >> 8 == 0x22 => {
                *data = match W::WHAT {
                    What::Mouse => MOUSE,
                    What::Tablet => TABLET,
                    What::Keyboard => KEYBOARD,
                }
                .into();
            }
            // Its report, and how it is with it.
            0xa101 => {
                if W::WHAT != What::Keyboard {
                    self.listen(cx);
                } else if r.len < 2 {
                    return Reply::Done(0);
                }
                *data = self.report();
            }
            0x2109 if W::WHAT == What::Keyboard => {
                if let Some(lights) = data.first() {
                    self.s.lights = *lights & 0x1f;
                    cx.tell(Tell::Lights(self.s.lights));
                }
            }
            0xa103 if boots => *data = vec![self.s.protocol],
            0x210b if boots => self.s.protocol = r.value as u8,
            0xa102 => *data = vec![self.s.idle],
            0x210a => {
                self.s.idle = (r.value >> 8) as u8;
                self.s.next_idle(cx);
                if W::WHAT != What::Keyboard {
                    self.listen(cx);
                }
            }
            _ => return Reply::Stall,
        }
        Reply::Done(0)
    }

    fn packet(&mut self, p: Asked<'_>, cx: &mut Wire<'_, '_>) -> Reply {
        if p.packet.way != Way::In || p.packet.end != 1 {
            return Reply::Stall;
        }
        if W::WHAT != What::Keyboard {
            self.listen(cx);
        }
        if self.s.moves.is_empty() && self.s.strokes.is_empty() && !self.s.lost && !self.s.idle_over {
            return Reply::Nothing;
        }
        if W::WHAT == What::Keyboard && gadget::len(p.pieces) < 2 {
            return Reply::Done(0);
        }
        self.s.next_idle(cx);
        let report = self.report();
        cx.put(p.pieces, 0, &report).map_or(Reply::Failed, |n| Reply::Done(n as u32))
    }

    fn due(&mut self, _: u16, cx: &mut Wire<'_, '_>) {
        self.s.idle_at = None;
        self.s.idle_over = true;
        cx.ready(Way::In, 1, 0);
    }
    fn answered(&mut self, ask: Ask, answer: &Answer, cx: &mut Wire<'_, '_>) {
        if self.s.asked != Some(ask) {
            return;
        }
        self.s.asked = None;
        if let Answer::Input(all) = answer {
            let mut more = false;
            for i in all.iter() {
                more |= self.happened(i);
            }
            if W::WHAT != What::Keyboard && (self.s.now.x, self.s.now.y, self.s.now.wheel) != self.told() {
                more |= self.s.gathered(Self::TABLET);
            }
            if more {
                cx.ready(Way::In, 1, 0);
            }
        }
        self.listen(cx);
    }
}

impl<W: Which> Hid<W> {
    /// Where what is gathered is as the guest is going to know it.
    fn told(&self) -> (i32, i32, i32) {
        if Self::TABLET {
            let last = self.s.moves.last().unwrap_or(&self.s.last);
            (last.x, last.y, 0)
        } else {
            (0, 0, 0)
        }
    }
}

const MOUSE: &[u8] = &[
    0x05, 0x01, // Usage Page (Generic Desktop)
    0x09, 0x02, // Usage (Mouse)
    0xa1, 0x01, // Collection (Application)
    0x09, 0x01, //   Usage (Pointer)
    0xa1, 0x00, //   Collection (Physical)
    0x05, 0x09, //     Usage Page (Button)
    0x19, 0x01, //     Usage Minimum (1)
    0x29, 0x05, //     Usage Maximum (5)
    0x15, 0x00, //     Logical Minimum (0)
    0x25, 0x01, //     Logical Maximum (1)
    0x95, 0x05, //     Report Count (5)
    0x75, 0x01, //     Report Size (1)
    0x81, 0x02, //     Input (Data, Variable, Absolute)
    0x95, 0x01, //     Report Count (1)
    0x75, 0x03, //     Report Size (3)
    0x81, 0x01, //     Input (Constant)
    0x05, 0x01, //     Usage Page (Generic Desktop)
    0x09, 0x30, //     Usage (X)
    0x09, 0x31, //     Usage (Y)
    0x09, 0x38, //     Usage (Wheel)
    0x15, 0x81, //     Logical Minimum (-0x7f)
    0x25, 0x7f, //     Logical Maximum (0x7f)
    0x75, 0x08, //     Report Size (8)
    0x95, 0x03, //     Report Count (3)
    0x81, 0x06, //     Input (Data, Variable, Relative)
    0xc0, //   End Collection
    0xc0, // End Collection
];
const TABLET: &[u8] = &[
    0x05, 0x01, // Usage Page (Generic Desktop)
    0x09, 0x02, // Usage (Mouse)
    0xa1, 0x01, // Collection (Application)
    0x09, 0x01, //   Usage (Pointer)
    0xa1, 0x00, //   Collection (Physical)
    0x05, 0x09, //     Usage Page (Button)
    0x19, 0x01, //     Usage Minimum (1)
    0x29, 0x03, //     Usage Maximum (3)
    0x15, 0x00, //     Logical Minimum (0)
    0x25, 0x01, //     Logical Maximum (1)
    0x95, 0x03, //     Report Count (3)
    0x75, 0x01, //     Report Size (1)
    0x81, 0x02, //     Input (Data, Variable, Absolute)
    0x95, 0x01, //     Report Count (1)
    0x75, 0x05, //     Report Size (5)
    0x81, 0x01, //     Input (Constant)
    0x05, 0x01, //     Usage Page (Generic Desktop)
    0x09, 0x30, //     Usage (X)
    0x09, 0x31, //     Usage (Y)
    0x15, 0x00, //     Logical Minimum (0)
    0x26, 0xff, 0x7f, //     Logical Maximum (0x7fff)
    0x35, 0x00, //     Physical Minimum (0)
    0x46, 0xff, 0x7f, //     Physical Maximum (0x7fff)
    0x75, 0x10, //     Report Size (16)
    0x95, 0x02, //     Report Count (2)
    0x81, 0x02, //     Input (Data, Variable, Absolute)
    0x05, 0x01, //     Usage Page (Generic Desktop)
    0x09, 0x38, //     Usage (Wheel)
    0x15, 0x81, //     Logical Minimum (-0x7f)
    0x25, 0x7f, //     Logical Maximum (0x7f)
    0x35, 0x00, //     Physical Minimum (same as logical)
    0x45, 0x00, //     Physical Maximum (same as logical)
    0x75, 0x08, //     Report Size (8)
    0x95, 0x01, //     Report Count (1)
    0x81, 0x06, //     Input (Data, Variable, Relative)
    0xc0, //   End Collection
    0xc0, // End Collection
];
const KEYBOARD: &[u8] = &[
    0x05, 0x01, // Usage Page (Generic Desktop)
    0x09, 0x06, // Usage (Keyboard)
    0xa1, 0x01, // Collection (Application)
    0x75, 0x01, //   Report Size (1)
    0x95, 0x08, //   Report Count (8)
    0x05, 0x07, //   Usage Page (Key Codes)
    0x19, 0xe0, //   Usage Minimum (224)
    0x29, 0xe7, //   Usage Maximum (231)
    0x15, 0x00, //   Logical Minimum (0)
    0x25, 0x01, //   Logical Maximum (1)
    0x81, 0x02, //   Input (Data, Variable, Absolute)
    0x95, 0x01, //   Report Count (1)
    0x75, 0x08, //   Report Size (8)
    0x81, 0x01, //   Input (Constant)
    0x95, 0x05, //   Report Count (5)
    0x75, 0x01, //   Report Size (1)
    0x05, 0x08, //   Usage Page (LEDs)
    0x19, 0x01, //   Usage Minimum (1)
    0x29, 0x05, //   Usage Maximum (5)
    0x91, 0x02, //   Output (Data, Variable, Absolute)
    0x95, 0x01, //   Report Count (1)
    0x75, 0x03, //   Report Size (3)
    0x91, 0x01, //   Output (Constant)
    0x95, 0x06, //   Report Count (6)
    0x75, 0x08, //   Report Size (8)
    0x15, 0x00, //   Logical Minimum (0)
    0x25, 0xff, //   Logical Maximum (255)
    0x05, 0x07, //   Usage Page (Key Codes)
    0x19, 0x00, //   Usage Minimum (0)
    0x29, 0xff, //   Usage Maximum (255)
    0x81, 0x00, //   Input (Data, Array)
    0xc0, // End Collection
];

/// A person and a guest, without a controller.
#[cfg(test)]
pub(crate) mod testing {
    use super::*;
    use crate::gadget::Usb;
    use crate::wire::{Order, Packet, Piece, Said, Speed, Status};
    use oxhive_engine_base::{Back, Machine, Made, Memory, Outside, Part, Sink, Slot, Token};
    use std::sync::{Arc, Mutex};

    pub fn setup<W: Which>(of: &[(&str, &str)]) -> Setup {
        let mut o = Options::default();
        for (k, v) in of {
            o.0.push((k.to_string(), v.to_string()));
        }
        <Hid<W> as Gadget>::setup(&o).unwrap()
    }

    #[derive(Default)]
    struct Seen {
        said: Vec<Said>,
        asked: Vec<(Token, oxhive_engine_base::Request)>,
        told: Vec<Tell>,
    }
    #[derive(Clone)]
    struct Ears(Arc<Mutex<Seen>>);
    impl Sink for Ears {
        fn line(&self, _: u16, _: bool) {}
        fn message(&self, _: u16, at: u64, data: u64) -> bool {
            self.0.lock().unwrap().said.extend(Said::read(at, data));
            true
        }
    }
    impl Outside for Ears {
        fn ask(&mut self, token: Token, what: oxhive_engine_base::Request) -> Option<Answer> {
            self.0.lock().unwrap().asked.push((token, what));
            None
        }
        fn forget(&mut self, token: Token) {
            self.0.lock().unwrap().asked.retain(|t| t.0 != token);
        }
        fn tell(&mut self, what: Tell) {
            self.0.lock().unwrap().told.push(what);
        }
    }

    pub struct Hand {
        machine: Arc<Machine>,
        slot: Arc<Slot>,
        memory: Memory,
        seen: Ears,
        back: Back,
        number: u32,
    }
    impl Hand {
        pub fn new<W: Which>() -> Hand {
            Hand::of(Made::of::<Usb<Hid<W>>>(setup::<W>(&[])).unwrap(), Speed::High)
        }
        /// With any other device.
        pub fn of(it: Made, speed: Speed) -> Hand {
            let memory = Memory::new(vec![Part { start: 0, len: 1 << 20, file: None, read_only: false }]).unwrap();
            let machine = Machine::new(oxhive_engine_base::Setup { memory: memory.clone(), held: true, nobody_in_ports: 0xff, nobody: 0xff });
            let slot = machine.add("it", it).unwrap();
            let seen = Ears(Arc::default());
            let mut back = None;
            machine.set_outside(&slot, |b| {
                back = Some(b);
                Box::new(seen.clone())
            });
            machine.join_sink(&slot, 4, Arc::new(seen.clone()), 0);
            machine.reset(&slot, Reset::On);
            let h = Hand { machine, slot, memory, seen, back: back.unwrap(), number: 0 };
            h.order(Order::Reset(speed, 0));
            h
        }
        fn order(&self, o: Order) {
            let (at, data) = o.pack(0);
            self.machine.message(&self.slot, 0, at, data);
        }
        /// To a line of its own.
        pub fn message(&self, line: u16, at: u64, data: u64) {
            self.machine.message(&self.slot, line, at, data);
        }
        pub fn does(&mut self, what: &[Input]) {
            let (token, _) = self.seen.0.lock().unwrap().asked.pop().expect("it asked for what the person does");
            self.back.answer(token, Answer::Input(what.into()));
        }
        /// All that it asked for since the last time.
        pub fn asked(&mut self) -> Vec<(Token, oxhive_engine_base::Request)> {
            std::mem::take(&mut self.seen.0.lock().unwrap().asked)
        }
        pub fn tells(&mut self, token: Token, answer: Answer) {
            self.back.answer(token, answer);
        }
        /// A packet for one of its ends.
        pub fn put(&mut self, end: u8, bytes: &[u8]) -> Status {
            self.memory.write(0, bytes).unwrap();
            self.packet(Way::Out, end, bytes.len() as u32, false).0
        }
        /// The same, for one that goes by the clock.
        pub fn put_timed(&mut self, end: u8, bytes: &[u8]) -> Status {
            self.memory.write(0, bytes).unwrap();
            self.packet(Way::Out, end, bytes.len() as u32, true).0
        }
        /// All that it told since the last time.
        pub fn told(&mut self) -> Vec<Tell> {
            std::mem::take(&mut self.seen.0.lock().unwrap().told)
        }
        pub fn step(&self, ns: u64) {
            self.machine.step(self.machine.clock.now().after(ns)).unwrap();
        }
        /// It has nothing to do by itself.
        pub fn sleeps(&self) -> bool {
            self.machine.next_due().is_none()
        }
        pub fn get(&mut self, end: u8, len: u32) -> Result<Vec<u8>, Status> {
            let (status, len) = self.packet(Way::In, end, len, false);
            if status != Status::Good {
                return Err(status);
            }
            let mut b = vec![0; len as usize];
            self.memory.read(0, &mut b).unwrap();
            Ok(b)
        }
        fn packet(&mut self, way: Way, end: u8, len: u32, timed: bool) -> (Status, u32) {
            self.number += 1;
            let number = self.number;
            self.order(Order::Piece(Piece::Memory { at: 0, len }));
            self.order(Order::Packet(Packet { way, end, stream: 0, whole: false, timed, number }));
            self.answer(number)
        }
        /// A packet that may end later: [`Hand::over`] says it, by its number.
        pub fn send(&mut self, way: Way, end: u8, at: u64, len: u32) -> u32 {
            self.send_by(way, end, 0, at, len)
        }
        pub fn send_by(&mut self, way: Way, end: u8, stream: u16, at: u64, len: u32) -> u32 {
            self.number += 1;
            let number = self.number;
            self.order(Order::Piece(Piece::Memory { at, len }));
            self.order(Order::Packet(Packet { way, end, stream, whole: false, timed: false, number }));
            number
        }
        pub fn cancel(&mut self, number: u32) {
            self.order(Order::Cancel(number));
        }
        pub fn port_reset(&mut self) -> u32 {
            self.reset_at(Speed::High)
        }
        pub fn reset_at(&mut self, speed: Speed) -> u32 {
            self.number += 1;
            self.order(Order::Reset(speed, self.number));
            self.number
        }
        pub fn over(&mut self, number: u32) -> Option<(Status, u32)> {
            let said = &mut self.seen.0.lock().unwrap().said;
            let n = said.iter().position(|s| matches!(s, Said::Done { number: n, .. } if *n == number) || *s == Said::Over(number))?;
            match said.remove(n) {
                Said::Done { status, len, .. } => Some((status, len)),
                _ => Some((Status::Nobody, 0)),
            }
        }
        pub fn memory(&self) -> &Memory {
            &self.memory
        }
        pub fn is_plugged(&self) -> bool {
            self.slot.holds().0[4]
        }
        /// What it asked for and has no answer yet.
        pub fn waits(&self) -> bool {
            !self.seen.0.lock().unwrap().asked.is_empty()
        }
        fn answer(&mut self, number: u32) -> (Status, u32) {
            let all = std::mem::take(&mut self.seen.0.lock().unwrap().said);
            all.iter().find_map(|s| if let Said::Done { number: n, status, len } = s { (*n == number).then_some((*status, *len)) } else { None }).expect("an answer")
        }
        pub fn get_timed(&mut self, end: u8, len: u32) -> Result<Vec<u8>, Status> {
            let (status, len) = self.packet(Way::In, end, len, true);
            let mut b = vec![0; len as usize];
            self.memory.read(0, &mut b).unwrap();
            if status == Status::Good { Ok(b) } else { Err(status) }
        }
        /// A request that may end later: [`Hand::over`] says it, by its number.
        pub fn begin(&mut self, r: Request, brings: &[u8]) -> u32 {
            self.number += 1;
            self.memory.write(0, brings).unwrap();
            self.order(Order::Piece(Piece::Memory { at: 0, len: r.len.into() }));
            self.order(Order::Setup(r.bytes()));
            self.order(Order::Packet(Packet { way: Way::Out, end: 0, stream: 0, whole: true, timed: false, number: self.number }));
            self.number
        }
        /// A request of its end 0, with what it brings.
        pub fn request(&mut self, r: Request, brings: &[u8]) -> Result<Vec<u8>, Status> {
            self.number += 1;
            let number = self.number;
            self.memory.write(0, brings).unwrap();
            self.order(Order::Piece(Piece::Memory { at: 0, len: r.len.into() }));
            self.order(Order::Setup(r.bytes()));
            self.order(Order::Packet(Packet { way: if r.is_in() { Way::In } else { Way::Out }, end: 0, stream: 0, whole: true, timed: false, number }));
            match self.answer(number) {
                (Status::Good, len) if r.is_in() => {
                    let mut b = vec![0; len as usize];
                    self.memory.read(0, &mut b).unwrap();
                    Ok(b)
                }
                (Status::Good, _) => Ok(vec![]),
                (status, _) => Err(status),
            }
        }
        /// Its report, or nothing if it has nothing to say.
        pub fn asks(&mut self) -> Option<Vec<u8>> {
            self.number += 1;
            let number = self.number;
            self.order(Order::Piece(Piece::Memory { at: 0, len: 8 }));
            self.order(Order::Packet(Packet { way: Way::In, end: 1, stream: 0, whole: false, timed: false, number }));
            let (status, len) = self.answer(number);
            if status == Status::Nothing {
                return None;
            }
            assert_eq!(status, Status::Good);
            let mut b = vec![0; len as usize];
            self.memory.read(0, &mut b).unwrap();
            Some(b)
        }
    }
}
