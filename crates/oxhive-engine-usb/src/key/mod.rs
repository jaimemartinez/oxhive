// From: hw/usb/u2f.c
// From: hw/usb/u2f-passthru.c
// Public: FIDO U2F HID Protocol Specification, FIDO Alliance, April 2017
//
// Release 10.0.16 of QEMU.
//
// Copyright (c) 2020 César Belley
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
//! A key that proves who a person is (U2F): `u2f-passthru`, that is a real one of the node, and `u2f-emulated`, that is a program. Both are the same for the guest: packets of 64 bytes that go and come.
//!
//! The programs of the node may be using the same real key. The guest hears only the answers to what it asked, and nobody listens to the key while it has asked nothing.
use crate::describe::{Config, Description, End, Face, Shown};
use crate::gadget::{self, Asked, Gadget, Reply, Usb, Wire};
use crate::wire::{Request, Way};
use oxhive_engine_base::{Answer, Ask, Frame, Kind, Ns, Opt, Options, Refused, Reset, Takes, Work, state};

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<Usb<Key<false>>>();

const PACKET: usize = 64;
/// So many packets wait for the guest, and so many for the key.
const HEARD: usize = 32;
const SENDS: usize = 32;
/// So many things may be asked of it at once, and each is forgotten after so long.
const TALKS: usize = 4;
const LONG: u64 = 120_000_000_000;
/// Whoever has no channel yet asks for one here, with eight bytes of its own to know its answer.
const ANYBODY: u32 = 0xffff_ffff;
const FORGET: u16 = 0;

state! {
    /// Something that the guest asked and has not been answered whole.
    pub struct Talk: "u2f-talk", version 1 {
        channel: u32,
        nonce: [u8; 8],
        /// Bytes of its answer that are still to come, once it has begun.
        left: Option<u16>,
    }
}
state! {
    pub struct KeyState: "u2f-key", version 1 {
        next: Ask,
        hears: Option<Ask>,
        sends: Vec<Ask>,
        full: bool,
        idle: u8,
        there: bool,
        packets: Vec<[u8; 64]>,
        talks: Vec<Talk>,
        until: Option<Ns>,
    }
}

/// With `EMULATED`, a program is at the other end.
pub struct Key<const EMULATED: bool> {
    s: KeyState,
}

fn new_state(next: Ask, there: bool) -> KeyState {
    KeyState { next, hears: None, sends: vec![], full: false, idle: 0, there, packets: vec![], talks: vec![], until: None }
}

impl<const EMULATED: bool> Gadget for Key<EMULATED> {
    const NAME: &'static str = if EMULATED { "u2f-emulated" } else { "u2f-passthru" };
    type Setup = ();
    type State = KeyState;
    const OPTIONS: &'static [Opt] = &[Opt { name: "place", kind: "text", about: "where it is plugged: the place of its controller, a hyphen, and that of the port" }];
    fn setup(_: &Options) -> Result<(), Refused> {
        Ok(())
    }
    fn new((): ()) -> Result<Self, Refused> {
        Ok(Key { s: new_state(Ask(0), true) })
    }
    fn about(&self) -> Description {
        let end = |address| End { address, attributes: 3, packet: PACKET as u16, interval: 5, ..End::default() };
        let face = Face { class: [3, 0, 0], name: 5, more: vec![9, 0x21, 0x10, 1, 0, 1, 0x22, REPORT.len() as u8, 0], ends: vec![end(0x81), end(1)], ..Face::default() };
        let shown = Shown { usb: 0x100, class: [0; 3], packet: PACKET as u8, configs: vec![Config { value: 1, name: 4, attributes: 0x80, power: 15, faces: vec![face] }] };
        let names = ["QEMU", "U2F USB key", "0", "U2F key config", "U2F key interface"];
        Description { vendor: 0x46f4, product: 5, release: 0, names: [1, 2, 3], speeds: [None, Some(shown), None, None], strings: (1..).zip(names.map(Into::into)).collect(), microsoft: None }
    }
    fn state(&mut self) -> &mut KeyState {
        &mut self.s
    }
    fn check(&self, s: &KeyState) -> Result<(), Refused> {
        if s.packets.len() > HEARD || s.sends.len() > SENDS || s.talks.len() > TALKS {
            return Err(Refused::new("it has more than it can have"));
        }
        Ok(())
    }
    fn is_there(&self) -> bool {
        self.s.there
    }

    fn resume(&mut self, cx: &mut Wire<'_, '_>) {
        for ask in &self.s.sends {
            cx.unsure(*ask);
        }
        if let Some(ask) = self.s.hears {
            cx.ask(ask, HEAR);
        }
        cx.wake(FORGET, self.s.until);
    }
    fn reset(&mut self, _: Reset, cx: &mut Wire<'_, '_>) {
        for ask in self.s.sends.iter().chain(&self.s.hears) {
            cx.forget(*ask);
        }
        self.s = new_state(self.s.next, self.s.there);
        cx.wake(FORGET, None);
    }
    fn port_reset(&mut self, cx: &mut Wire<'_, '_>) {
        self.reset(Reset::On, cx);
    }

    fn request(&mut self, r: Request, data: &mut Vec<u8>, _: u32, _: &mut Wire<'_, '_>) -> Reply {
        match r.what {
            0x8106 if r.value >> 8 == 0x22 => *data = REPORT.into(),
            0xa102 => *data = vec![self.s.idle],
            0x210a => self.s.idle = (r.value >> 8) as u8,
            _ => return Reply::Stall,
        }
        Reply::Done(0)
    }
    fn packet(&mut self, p: Asked<'_>, cx: &mut Wire<'_, '_>) -> Reply {
        if p.packet.end != 1 {
            return Reply::Stall;
        }
        if p.packet.way == Way::In {
            let Some(first) = self.s.packets.first() else { return Reply::Nothing };
            let Ok(n) = cx.put(p.pieces, 0, first) else { return Reply::Failed };
            self.s.packets.remove(0);
            self.listen(cx);
            return Reply::Done(n as u32);
        }
        let len = gadget::len(p.pieces);
        if len != PACKET as u64 {
            // It is not one of the key.
            return Reply::Done(len as u32);
        }
        if self.s.sends.len() == SENDS {
            self.s.full = true;
            return Reply::Nothing;
        }
        let mut b = [0; PACKET];
        if cx.take(p.pieces, 0, &mut b).is_err() {
            return Reply::Failed;
        }
        if b[4] & 0x80 != 0 {
            let (channel, nonce) = whose(&b);
            // The oldest goes if there are too many, and one that begins again does so whole.
            self.s.talks.retain(|t| t.channel != channel || channel == ANYBODY && t.nonce != nonce);
            if self.s.talks.len() == TALKS {
                self.s.talks.remove(0);
            }
            self.s.talks.push(Talk { channel, nonce, left: None });
            self.s.until = Some(cx.now().after(LONG));
            cx.wake(FORGET, self.s.until);
            self.listen(cx);
        }
        let ask = self.s.next.take();
        self.s.sends.push(ask);
        cx.ask(ask, oxhive_engine_base::Request::Transmit { bytes: Frame::Own(b[..].into()), work: Work::default() });
        Reply::Done(PACKET as u32)
    }
    fn due(&mut self, _: u16, cx: &mut Wire<'_, '_>) {
        self.s.talks.clear();
        self.quiet(cx);
    }
    fn answered(&mut self, ask: Ask, answer: &Answer, cx: &mut Wire<'_, '_>) {
        if let Some(n) = self.s.sends.iter().position(|a| *a == ask) {
            self.s.sends.remove(n);
            if std::mem::take(&mut self.s.full) {
                cx.ready(Way::Out, 1, 0);
            }
        } else if self.s.hears == Some(ask) {
            self.s.hears = None;
            match answer {
                Answer::Packets(all) => {
                    for p in all.iter() {
                        if let Ok(b) = <&[u8; PACKET]>::try_from(&p.bytes[..]) {
                            self.came(b);
                        }
                    }
                    if !self.s.packets.is_empty() {
                        cx.ready(Way::In, 1, 0);
                    }
                    if self.s.talks.is_empty() {
                        self.quiet(cx);
                    }
                    self.listen(cx);
                }
                // Somebody took the real one out.
                _ => self.s.there = false,
            }
        }
    }
}

const HEAR: oxhive_engine_base::Request = oxhive_engine_base::Request::Hear { most: 1, takes: Takes { sum: false, cut: false } };

/// The channel of a packet, and what tells apart those that have none.
fn whose(b: &[u8; PACKET]) -> (u32, [u8; 8]) {
    let channel = u32::from_le_bytes([b[0], b[1], b[2], b[3]]);
    let mut nonce = [0; 8];
    if channel == ANYBODY {
        nonce.copy_from_slice(&b[7..15]);
    }
    (channel, nonce)
}

impl<const EMULATED: bool> Key<EMULATED> {
    fn listen(&mut self, cx: &mut Wire<'_, '_>) {
        if self.s.hears.is_none() && self.s.there && !self.s.talks.is_empty() && self.s.packets.len() < HEARD {
            let ask = self.s.next.take();
            self.s.hears = Some(ask);
            cx.ask(ask, HEAR);
        }
    }
    /// The guest waits for nothing more.
    fn quiet(&mut self, cx: &mut Wire<'_, '_>) {
        self.s.until = None;
        cx.wake(FORGET, None);
        if let Some(ask) = self.s.hears.take() {
            cx.forget(ask);
        }
    }
    /// One from the key, that may be for somebody else.
    fn came(&mut self, b: &[u8; PACKET]) {
        let begins = b[4] & 0x80 != 0;
        let (channel, nonce) = whose(b);
        let Some(n) = self.s.talks.iter().position(|t| t.channel == channel && (channel != ANYBODY || begins && t.nonce == nonce)) else { return };
        let left = if begins { Some(u16::from_be_bytes([b[5], b[6]]).saturating_sub(57)) } else { self.s.talks[n].left.map(|left| left.saturating_sub(59)) };
        // "Wait" (0x3b) comes before the answer, as many times as it wants.
        if left == Some(0) && !(begins && b[4] == 0xbb) {
            self.s.talks.remove(n);
        } else {
            self.s.talks[n].left = left;
        }
        if self.s.packets.len() < HEARD {
            self.s.packets.push(*b);
        }
    }
}

const REPORT: &[u8] = &[
    0x06, 0xd0, 0xf1, // Usage Page (FIDO)
    0x09, 0x01, // Usage (FIDO)
    0xa1, 0x01, // Collection (HID Application)
    0x09, 0x20, //    Usage (FIDO data in)
    0x15, 0x00, //        Logical Minimum (0)
    0x26, 0xff, 0x00, //        Logical Maximum (0xff)
    0x75, 0x08, //        Report Size (8)
    0x95, 0x40, //        Report Count (0x40)
    0x81, 0x02, //        Input (Data, Variable, Absolute)
    0x09, 0x21, //    Usage (FIDO data out)
    0x15, 0x00, //        Logical Minimum (0)
    0x26, 0xff, 0x00, //        Logical Maximum (0xFF)
    0x75, 0x08, //        Report Size (8)
    0x95, 0x40, //        Report Count (0x40)
    0x91, 0x02, //        Output (Data, Variable, Absolute)
    0xc0, // End Collection
];
