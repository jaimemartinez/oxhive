// From: hw/usb/dev-wacom.c
//
// Release 10.0.16 of QEMU.
//
// Copyright (c) 2006 Openedhand Ltd.
// Copyright (c) 2005 Fabrice Bellard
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
//! A tablet of Wacom, the PenPartner. It is a mouse until its driver asks for the pen.
use crate::describe::{self, Config, Description, End, Face, Shown};
use crate::gadget::{Asked, Gadget, Reply, Usb, Wire};
use crate::wire::{Request, Way};
use oxhive_engine_base::{Answer, Ask, Input, Kind, Ns, Opt, Options, Refused, Reset, inputs, state};

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<Wacom>();
pub type Wacom = Usb<Pen>;

/// What it is for its guest.
const MOUSE: u8 = 1;
const PEN: u8 = 2;
/// How many places it tells apart.
const WIDE: u32 = 5040;
const HIGH: u32 = 3780;
const IDLE: u16 = 0;

state! {
    pub struct PenState: "usb-wacom", version 1 {
        next: Ask,
        asked: Option<Ask>,
        mode: u8,
        /// Of 4 ms: after so long it says again how it is. 0 is never.
        idle: u8,
        idle_at: Option<Ns>,
        /// It has something to say.
        changed: bool,
        /// So much to the right and down, or where the pen is.
        x: i32,
        y: i32,
        wheel: i32,
        buttons: u8,
    }
}

#[derive(Clone, Debug)]
pub struct Setup {
    serial: Option<String>,
    place: Option<String>,
}
pub struct Pen {
    setup: Setup,
    s: PenState,
}

fn new_state(next: Ask) -> PenState {
    PenState { next, asked: None, mode: MOUSE, idle: 0, idle_at: None, changed: true, x: 0, y: 0, wheel: 0, buttons: 0 }
}

impl Gadget for Pen {
    const NAME: &'static str = "usb-wacom-tablet";
    type Setup = Setup;
    type State = PenState;
    const OPTIONS: &'static [Opt] = &[
        Opt { name: "serial", kind: "text", about: "its serial number (it is made of its place)" },
        Opt { name: "place", kind: "text", about: "where it is plugged: the place of its controller, a hyphen, and that of the port" },
    ];
    fn setup(o: &Options) -> Result<Setup, Refused> {
        Ok(Setup { serial: o.text("serial").map(Into::into), place: o.text("place").map(Into::into) })
    }
    fn new(setup: Setup) -> Result<Self, Refused> {
        Ok(Pen { setup, s: new_state(Ask(0)) })
    }
    fn about(&self) -> Description {
        let face = Face {
            class: [3, 1, 2],
            more: vec![9, 0x21, 1, 0x10, 0, 1, 0x22, REPORT.len() as u8, 0],
            ends: vec![End { address: 0x81, attributes: 3, packet: 8, interval: 10, ..End::default() }],
            ..Face::default()
        };
        let shown = Shown { usb: 0x110, class: [0; 3], packet: 8, configs: vec![Config { value: 1, name: 0, attributes: 0x80, power: 40, faces: vec![face] }] };
        Description {
            vendor: 0x56a,
            product: 0,
            release: 0x4210,
            names: [1, 2, 3],
            speeds: [None, Some(shown), None, None],
            strings: vec![(1, "QEMU".into()), (2, "Wacom PenPartner".into()), (3, describe::serial("1", &self.setup.serial, &self.setup.place))],
            microsoft: None,
        }
    }
    fn state(&mut self) -> &mut PenState {
        &mut self.s
    }

    fn resume(&mut self, cx: &mut Wire<'_, '_>) {
        if let Some(ask) = self.s.asked {
            cx.ask(ask, self.wants());
        }
        cx.wake(IDLE, self.s.idle_at);
    }
    fn reset(&mut self, _: Reset, cx: &mut Wire<'_, '_>) {
        self.forget(cx);
        self.s = new_state(self.s.next);
        self.resume(cx);
    }
    fn port_reset(&mut self, cx: &mut Wire<'_, '_>) {
        self.reset(Reset::On, cx);
    }

    fn request(&mut self, r: Request, data: &mut Vec<u8>, _: u32, cx: &mut Wire<'_, '_>) -> Reply {
        match r.what {
            0x8106 if r.value >> 8 == 0x22 => *data = REPORT.into(),
            // Its driver says what it wants it to be, and asks for it.
            0x2109 => {
                let Some(mode) = data.first() else { return Reply::Stall };
                self.forget(cx);
                self.s.mode = *mode;
                (self.s.x, self.s.y, self.s.wheel) = (0, 0, 0);
            }
            0xa101 if r.value >> 8 == 3 => *data = vec![0, self.s.mode],
            0xa101 => {
                self.listen(cx);
                *data = self.report();
            }
            0xa102 => *data = vec![self.s.idle],
            0x210a => {
                self.s.idle = (r.value >> 8) as u8;
                self.next_idle(cx);
            }
            _ => return Reply::Stall,
        }
        Reply::Done(0)
    }
    fn packet(&mut self, p: Asked<'_>, cx: &mut Wire<'_, '_>) -> Reply {
        if p.packet.way != Way::In || p.packet.end != 1 {
            return Reply::Stall;
        }
        self.listen(cx);
        if !self.s.changed {
            return Reply::Nothing;
        }
        self.next_idle(cx);
        let report = self.report();
        cx.put(p.pieces, 0, &report).map_or(Reply::Failed, |n| Reply::Done(n as u32))
    }
    fn due(&mut self, _: u16, cx: &mut Wire<'_, '_>) {
        self.s.idle_at = None;
        self.s.changed = true;
        cx.ready(Way::In, 1, 0);
    }
    fn answered(&mut self, ask: Ask, answer: &Answer, cx: &mut Wire<'_, '_>) {
        if self.s.asked != Some(ask) {
            return;
        }
        self.s.asked = None;
        if let Answer::Input(all) = answer {
            let had = self.s.clone();
            for i in all.iter() {
                self.happened(i);
            }
            if self.s != had {
                self.s.changed = true;
                cx.ready(Way::In, 1, 0);
            }
        }
        self.listen(cx);
    }
}

impl Pen {
    fn wants(&self) -> oxhive_engine_base::Request {
        oxhive_engine_base::Request::Input { with: if self.s.mode == PEN { inputs::PLACES } else { inputs::MOVES } }
    }
    fn listen(&mut self, cx: &mut Wire<'_, '_>) {
        if self.s.asked.is_none() {
            let ask = self.s.next.take();
            self.s.asked = Some(ask);
            cx.ask(ask, self.wants());
        }
    }
    fn forget(&mut self, cx: &mut Wire<'_, '_>) {
        if let Some(ask) = self.s.asked.take() {
            cx.forget(ask);
        }
    }
    fn next_idle(&mut self, cx: &mut Wire<'_, '_>) {
        self.s.idle_at = if self.s.idle == 0 { None } else { Some(cx.now().after(u64::from(self.s.idle) * 4_000_000)) };
        cx.wake(IDLE, self.s.idle_at);
    }
    fn happened(&mut self, i: &Input) {
        let s = &mut self.s;
        match (s.mode, *i) {
            (PEN, Input::At { x, y }) => {
                let edge = u32::from(Input::EDGE);
                s.x = (u32::from(x.min(Input::EDGE)) * WIDE / edge) as i32;
                s.y = (u32::from(y.min(Input::EDGE)) * HIGH / edge) as i32;
            }
            (MOUSE, Input::Move { right, down }) => {
                s.x = s.x.saturating_add(right);
                s.y = s.y.saturating_add(down);
            }
            (_, Input::Wheel { away, .. }) => s.wheel = s.wheel.saturating_add(away),
            (_, Input::Button { button: button @ 0..3, down }) => {
                let bit = 1 << button;
                s.buttons = s.buttons & !bit | if down { bit } else { 0 };
            }
            _ => {}
        }
    }
    fn report(&mut self) -> Vec<u8> {
        let s = &mut self.s;
        s.changed = false;
        match s.mode {
            MOUSE => {
                let mut b = vec![s.buttons];
                for v in [&mut s.x, &mut s.y, &mut s.wheel] {
                    let now = (*v).clamp(-128, 127);
                    *v -= now;
                    // What does not fit is for the next one.
                    s.changed |= *v != 0;
                    b.push(now as i8 as u8);
                }
                b
            }
            PEN => {
                // The tip, the button and the other end, that rubs out.
                let [tip, button, eraser] = [1, 2, 4].map(|bit| s.buttons & bit != 0);
                let ([x, x_high, ..], [y, y_high, ..]) = (s.x.to_le_bytes(), s.y.to_le_bytes());
                let buttons = u8::from(button) << 6 | u8::from(eraser) << 5;
                vec![PEN, x, x_high, y, y_high, buttons, if tip || eraser { 0 } else { 129 }]
            }
            _ => vec![],
        }
    }
}

const REPORT: &[u8] = &[
    0x05, 0x01, // Usage Page (Desktop)
    0x09, 0x02, // Usage (Mouse)
    0xa1, 0x01, // Collection (Application)
    0x85, 0x01, //    Report ID (1)
    0x09, 0x01, //    Usage (Pointer)
    0xa1, 0x00, //    Collection (Physical)
    0x05, 0x09, //       Usage Page (Button)
    0x19, 0x01, //       Usage Minimum (01h)
    0x29, 0x03, //       Usage Maximum (03h)
    0x15, 0x00, //       Logical Minimum (0)
    0x25, 0x01, //       Logical Maximum (1)
    0x95, 0x03, //       Report Count (3)
    0x75, 0x01, //       Report Size (1)
    0x81, 0x02, //       Input (Data, Variable, Absolute)
    0x95, 0x01, //       Report Count (1)
    0x75, 0x05, //       Report Size (5)
    0x81, 0x01, //       Input (Constant)
    0x05, 0x01, //       Usage Page (Desktop)
    0x09, 0x30, //       Usage (X)
    0x09, 0x31, //       Usage (Y)
    0x09, 0x38, //       Usage (Wheel)
    0x15, 0x81, //       Logical Minimum (-127)
    0x25, 0x7f, //       Logical Maximum (127)
    0x75, 0x08, //       Report Size (8)
    0x95, 0x03, //       Report Count (3)
    0x81, 0x06, //       Input (Data, Variable, Relative)
    0x95, 0x03, //       Report Count (3)
    0x81, 0x01, //       Input (Constant)
    0xc0, //    End Collection
    0xc0, // End Collection
    0x05, 0x0d, // Usage Page (Digitizer)
    0x09, 0x01, // Usage (Digitizer)
    0xa1, 0x01, // Collection (Application)
    0x85, 0x02, //    Report ID (2)
    0xa1, 0x00, //    Collection (Physical)
    0x06, 0x00, 0xff, //       Usage Page (ff00h), of its maker
    0x09, 0x01, //       Usage (01h)
    0x15, 0x00, //       Logical Minimum (0)
    0x26, 0xff, 0x00, //       Logical Maximum (255)
    0x75, 0x08, //       Report Size (8)
    0x95, 0x07, //       Report Count (7)
    0x81, 0x02, //       Input (Data, Variable, Absolute)
    0xc0, //    End Collection
    0x09, 0x01, //    Usage (01h)
    0x85, 0x63, //    Report ID (99)
    0x95, 0x07, //    Report Count (7)
    0x81, 0x02, //    Input (Data, Variable, Absolute)
    0x09, 0x01, //    Usage (01h)
    0x85, 0x02, //    Report ID (2)
    0x95, 0x01, //    Report Count (1)
    0xb1, 0x02, //    Feature (Variable)
    0x09, 0x01, //    Usage (01h)
    0x85, 0x03, //    Report ID (3)
    0x95, 0x01, //    Report Count (1)
    0xb1, 0x02, //    Feature (Variable)
    0xc0, // End Collection
];
