// Spec: docs/engine-specs/virtio-input.md
// Public: Virtual I/O Device (VIRTIO) Version 1.3, OASIS, "Input Device"; Linux Input Subsystem userspace API, "Input event codes" and "Multi-touch (MT) Protocol", kernel.org
//! The keyboard, the mouse, the tablet and the touch screen: what a person does goes to the guest in groups, each one whole.
//!
//! - Nothing is asked of whoever is outside until the guest works, and while a group waits for buffers of the guest nothing more is asked than what there is: what a person does meanwhile
//!   waits outside, that knows how to put it together.
//! - The end of a key that went down is never lost, even if there was no room for more: no key stays down.
use crate::agree::{Agreed, Config, Cx, Virtio};
use crate::bytes::front;
use crate::queue::{Chain, Fault, Tag};
use crate::Look;
use oxhive_engine_base::{Answer, Ask, Input, Opt, Options, Refused, Request, Tell, inputs, lights, state};

mod keys;
#[cfg(test)]
mod tests;

pub const KEYBOARD: u8 = 0;
pub const MOUSE: u8 = 1;
pub const TABLET: u8 = 2;
pub const TOUCH: u8 = 3;

/// The kinds of events, and the codes that are not in `keys`.
mod event {
    pub const SYNC: u16 = 0;
    pub const KEY: u16 = 1;
    pub const RELATIVE: u16 = 2;
    pub const ABSOLUTE: u16 = 3;
    pub const LIGHT: u16 = 0x11;
    pub const REPEAT: u16 = 0x14;

    pub const X: u16 = 0;
    pub const Y: u16 = 1;
    pub const WHEEL: u16 = 8;
    pub const SLOT: u16 = 0x2f;
    pub const PLACE_X: u16 = 0x35;
    pub const PLACE_Y: u16 = 0x36;
    pub const CONTACT: u16 = 0x39;
    pub const TOUCHES: u16 = 0x14a;
    pub const GEAR_DOWN: u16 = 0x150;
    pub const GEAR_UP: u16 = 0x151;
}
/// Left, right, middle, back and forward.
const BUTTONS: [u16; 5] = [0x110, 0x111, 0x112, 0x113, 0x114];
/// What a pointer says that it has.
const POINTER: [u16; 8] = [0x110, 0x111, 0x112, 0x113, 0x114, event::TOUCHES, event::GEAR_DOWN, event::GEAR_UP];
const CONTACTS: u32 = 10;
/// A finger goes away.
const ENDS: [(u16, u16, u32); 3] = [(event::ABSOLUTE, event::SLOT, 0), (event::ABSOLUTE, event::CONTACT, u32::MAX), (event::KEY, event::TOUCHES, 0)];

/// What the guest looks at in the configuration.
mod select {
    pub const NAME: u8 = 1;
    pub const SERIAL: u8 = 2;
    pub const NUMBERS: u8 = 3;
    pub const PROPERTIES: u8 = 0x10;
    pub const CODES: u8 = 0x11;
    pub const RANGE: u8 = 0x12;
}
/// The property of a screen that is touched.
const DIRECT: u16 = 1;

const PLACES: u16 = 64;
/// With so many events waiting only the ends of keys that are down are taken, and there is one for each at the most.
const MOST: usize = 256;
/// The most events of a group.
const GROUP: usize = 8;
/// The line by which all that is down is let go: whoever held it is not there any more.
pub const LET_GO: u16 = 0;

state! {
    pub struct Event: "virtio-input-event", version 1 {
        kind: u16,
        code: u16,
        value: u32,
    }
}
state! {
    pub struct PersonState: "virtio-input", version 1 {
        /// What the guest looks at: which, and which of those.
        select: u8,
        under: u8,
        asked: Option<Ask>,
        /// Groups that the guest has no buffers for yet. Each one ends with a synchronisation.
        waits: Vec<Event>,
        /// The keys and buttons that are down, also those that the guest has not been told of yet.
        down: Vec<u16>,
        /// Where a touch would be.
        place: (u16, u16),
        lights: u8,
    }
}
fn fresh() -> PersonState {
    PersonState { select: 0, under: 0, asked: None, waits: Vec::new(), down: Vec::new(), place: (0, 0), lights: 0 }
}

#[derive(Clone, Debug)]
pub struct Setup {
    pub serial: String,
    /// The wheel is an axis, and not two buttons.
    pub wheel: bool,
}
impl Default for Setup {
    fn default() -> Self {
        Setup { serial: String::new(), wheel: true }
    }
}

/// One of the four, by its number.
pub struct Person<const KIND: u8> {
    setup: Setup,
    s: PersonState,
    /// The tags of the buffers of a group.
    taken: Vec<(Tag, Vec<(u64, u32)>)>,
}

/// One thing that the guest looks at.
struct Entry {
    bytes: [u8; 128],
    len: usize,
}
impl Entry {
    fn of(bytes: &[u8]) -> Entry {
        let mut e = Entry { bytes: [0; 128], len: bytes.len().min(128) };
        e.bytes[..e.len].copy_from_slice(&bytes[..e.len]);
        e
    }
    /// One bit for each code, up to the last one that there is.
    fn bits(codes: impl Iterator<Item = u16>) -> Entry {
        let mut e = Entry { bytes: [0; 128], len: 0 };
        for c in codes {
            let n = usize::from(c / 8);
            if let Some(b) = e.bytes.get_mut(n) {
                *b |= 1 << (c % 8);
                e.len = e.len.max(n + 1);
            }
        }
        e
    }
}

impl<const KIND: u8> Person<KIND> {
    const NAMES: (&'static str, &'static str, &'static str) = match KIND {
        KEYBOARD => ("virtio-keyboard-device", "virtio-keyboard-pci", "QEMU Virtio Keyboard\0"),
        MOUSE => ("virtio-mouse-device", "virtio-mouse-pci", "QEMU Virtio Mouse\0"),
        TABLET => ("virtio-tablet-device", "virtio-tablet-pci", "QEMU Virtio Tablet\0"),
        _ => ("virtio-multitouch-device", "virtio-multitouch-pci", "QEMU Virtio MultiTouch\0"),
    };
    const WITH: u8 = match KIND {
        KEYBOARD => inputs::KEYS,
        MOUSE => inputs::MOVES,
        _ => inputs::PLACES,
    };

    fn entry(&self, select: u8, under: u8) -> Option<Entry> {
        let codes = |all: &[u16]| Some(Entry::bits(all.iter().copied()));
        let wheel = self.setup.wheel;
        match (select, u16::from(under)) {
            (select::NAME, 0) => Some(Entry::of(Self::NAMES.2.as_bytes())),
            (select::SERIAL, 0) if !self.setup.serial.is_empty() => Some(Entry::of(self.setup.serial.as_bytes())),
            (select::NUMBERS, 0) => {
                let (product, version) = match KIND {
                    KEYBOARD => (1, 1),
                    MOUSE => (2, if wheel { 2 } else { 1 }),
                    TABLET => (3, if wheel { 2 } else { 1 }),
                    _ => (3, 1),
                };
                // The bus is none of the real ones.
                Some(Entry::of([6u16, 0x0627, product, version].map(u16::to_le_bytes).as_flattened()))
            }
            (select::PROPERTIES, 0) if KIND == TOUCH => codes(&[DIRECT]),
            (select::CODES, event::KEY) => Some(if KIND == KEYBOARD { Entry::bits(keys::all()) } else { Entry::bits(POINTER.into_iter()) }),
            (select::CODES, event::LIGHT) if KIND == KEYBOARD => codes(&[0, 1, 2]),
            (select::CODES, event::REPEAT) if KIND == KEYBOARD => codes(&[0, 1]),
            (select::CODES, event::RELATIVE) if KIND == MOUSE => codes(&[event::X, event::Y, event::WHEEL][..if wheel { 3 } else { 2 }]),
            (select::CODES, event::RELATIVE) if KIND == TABLET && wheel => codes(&[event::WHEEL]),
            (select::CODES, event::ABSOLUTE) if KIND == TABLET => codes(&[event::X, event::Y]),
            (select::CODES, event::ABSOLUTE) if KIND == TOUCH => codes(&[event::SLOT, event::PLACE_X, event::PLACE_Y, event::CONTACT]),
            (select::RANGE, axis) => {
                let most = match (KIND, axis) {
                    (TABLET, event::X | event::Y) | (TOUCH, event::PLACE_X | event::PLACE_Y) => Input::EDGE.into(),
                    (TOUCH, event::SLOT | event::CONTACT) => CONTACTS,
                    _ => return None,
                };
                Some(Entry::of([0, most, 0, 0, 0].map(u32::to_le_bytes).as_flattened()))
            }
            _ => None,
        }
    }
    /// Whether it may say that code goes up or down.
    fn has(code: u16) -> bool {
        if KIND == KEYBOARD { keys::all().any(|c| c == code) } else { POINTER.contains(&code) }
    }

    fn put(&mut self, group: &[(u16, u16, u32)]) {
        self.s.waits.extend(group.iter().chain(&[(event::SYNC, 0, 0)]).map(|&(kind, code, value)| Event { kind, code, value }));
    }
    /// Notes that a key goes up or down. False if it was already so, or if there is no room for more.
    fn turn(&mut self, code: u16, down: bool) -> bool {
        let place = self.s.down.iter().position(|c| *c == code);
        match (place, down) {
            (None, true) if self.s.waits.len() < MOST => self.s.down.push(code),
            (Some(n), false) => {
                self.s.down.swap_remove(n);
            }
            _ => return false,
        }
        true
    }
    fn did(&mut self, what: &Input) {
        let room = self.s.waits.len() < MOST;
        match *what {
            Input::Key { usage, down } if KIND == KEYBOARD => {
                if let Some(code) = keys::code(usage)
                    && self.turn(code, down)
                {
                    self.put(&[(event::KEY, code, down.into())]);
                }
            }
            Input::Move { right, down } if KIND == MOUSE && room => {
                let all = [(event::RELATIVE, event::X, right as u32), (event::RELATIVE, event::Y, down as u32)];
                // An axis that does not move is not said.
                let from = usize::from(right == 0);
                let to = 2 - usize::from(down == 0);
                if from < to {
                    self.put(&all[from..to]);
                }
            }
            Input::At { x, y } if KIND == TABLET && room => self.put(&[(event::ABSOLUTE, event::X, x.min(Input::EDGE).into()), (event::ABSOLUTE, event::Y, y.min(Input::EDGE).into())]),
            // Whoever points with a button down touches with one finger.
            Input::At { x, y } if KIND == TOUCH => {
                self.s.place = (x.min(Input::EDGE), y.min(Input::EDGE));
                if room && !self.s.down.is_empty() {
                    self.put(&[(event::ABSOLUTE, event::SLOT, 0), (event::ABSOLUTE, event::PLACE_X, self.s.place.0.into()), (event::ABSOLUTE, event::PLACE_Y, self.s.place.1.into())]);
                }
            }
            Input::Button { button: 0, down } if KIND == TOUCH => {
                if self.turn(event::TOUCHES, down) {
                    let (x, y) = self.s.place;
                    let begins = [(event::ABSOLUTE, event::SLOT, 0), (event::ABSOLUTE, event::CONTACT, 0), (event::ABSOLUTE, event::PLACE_X, x.into()), (event::ABSOLUTE, event::PLACE_Y, y.into()), (event::KEY, event::TOUCHES, 1)];
                    self.put(if down { &begins } else { &ENDS });
                }
            }
            Input::Button { button, down } if KIND == MOUSE || KIND == TABLET => {
                if let Some(code) = BUTTONS.get(usize::from(button)).copied()
                    && self.turn(code, down)
                {
                    self.put(&[(event::KEY, code, down.into())]);
                }
            }
            Input::Wheel { away, .. } if (KIND == MOUSE || KIND == TABLET) && room && away != 0 => {
                if self.setup.wheel {
                    self.put(&[(event::RELATIVE, event::WHEEL, away as u32)]);
                } else {
                    let code = if away > 0 { event::GEAR_UP } else { event::GEAR_DOWN };
                    self.put(&[(event::KEY, code, 1)]);
                    self.put(&[(event::KEY, code, 0)]);
                }
            }
            _ => {}
        }
    }

    /// Gives what waits, as far as there are buffers for a whole group, and asks for more when nothing waits.
    fn give(&mut self, chain: &mut Chain, cx: &mut Cx<'_>) -> Result<(), Fault> {
        let mut done = 0;
        let mut whole = true;
        while whole && done < self.s.waits.len() {
            let mark = cx.mark(0);
            let len = self.s.waits[done..].iter().position(|e| e.kind == event::SYNC).map_or(self.s.waits.len() - done, |n| n + 1);
            self.taken.clear();
            while self.taken.len() < len {
                if !cx.take(0, chain)? {
                    whole = false;
                    break;
                }
                self.taken.push((chain.tag, chain.into.clone()));
            }
            if !whole {
                cx.rewind(0, mark);
                break;
            }
            for ((tag, into), e) in self.taken.drain(..).zip(&self.s.waits[done..]) {
                let bytes = u64::from(e.kind) | u64::from(e.code) << 16 | u64::from(e.value) << 32;
                let n = cx.write(&into, &bytes.to_le_bytes());
                cx.give(tag, n);
            }
            done += len;
        }
        self.s.waits.drain(..done);
        if self.s.waits.is_empty() && self.s.asked.is_none() && cx.is_open(0) {
            let ask = cx.alone();
            self.s.asked = Some(ask);
            cx.ask(ask, Request::Input { with: Self::WITH });
        }
        Ok(())
    }
    /// The guest is not there: what it was not told is lost, and what comes is of nobody.
    fn quiet(&mut self, cx: &mut Cx<'_>) {
        if let Some(ask) = self.s.asked.take() {
            cx.forget(ask);
        }
        self.s.waits.clear();
        self.s.down.clear();
    }
}

impl<const KIND: u8> Virtio for Person<KIND> {
    const NAME: &'static str = Self::NAMES.0;
    const ID: u32 = 18;
    const PCI: Look = Look {
        names: [Self::NAMES.1, "", ""],
        old: None,
        class: match KIND {
            KEYBOARD => 0x09_00_00,
            MOUSE => 0x09_02_00,
            _ => 0x09_80_00,
        },
    };
    type Setup = Setup;
    type State = PersonState;

    const LINES: u16 = 1;
    const OPTIONS: &'static [Opt] = if KIND == MOUSE || KIND == TABLET {
        &[
            Opt { name: "serial", kind: "text", about: "a number that the guest can read" },
            Opt { name: "wheel-axis", kind: "yes", about: "the wheel is an axis, and not two buttons" },
        ]
    } else {
        &[Opt { name: "serial", kind: "text", about: "a number that the guest can read" }]
    };
    fn setup(o: &Options) -> Result<Setup, Refused> {
        let serial = o.text("serial").unwrap_or_default();
        if serial.len() > 127 {
            return Err(Refused::new("serial: there is room for 127 letters"));
        }
        let wheel = if KIND == MOUSE || KIND == TABLET { o.yes("wheel-axis")?.unwrap_or(true) } else { true };
        Ok(Setup { serial: if serial.is_empty() { String::new() } else { format!("{serial}\0") }, wheel })
    }
    fn new(setup: Setup) -> Result<Self, Refused> {
        Ok(Person { setup, s: fresh(), taken: Vec::new() })
    }
    fn queues(&self) -> Vec<u16> {
        vec![PLACES; 2]
    }
    fn messages(&self) -> u16 {
        2
    }
    fn offers(&self, _modern: bool) -> u64 {
        0
    }
    fn state(&mut self) -> &mut PersonState {
        &mut self.s
    }
    fn check(&self, s: &PersonState, next: u64) -> Result<(), Refused> {
        let ask = |a: &Ask| a.0 >> 63 == 1 && a.0 & !(1 << 63) < next;
        // Beyond `MOST` there are only the ends of keys, two events for each.
        let most = MOST + GROUP + 2 * s.down.len().max(keys::all().count());
        let groups = s.waits.split_inclusive(|e| e.kind == event::SYNC).all(|g| g.len() <= GROUP && g.last().is_some_and(|e| e.kind == event::SYNC));
        let down = s.down.iter().enumerate().all(|(n, c)| Self::has(*c) && !s.down[..n].contains(c));
        let good = s.asked.iter().all(ask) && groups && s.waits.len() <= most && down && s.place.0.max(s.place.1) <= Input::EDGE && s.lights < 8;
        if good { Ok(()) } else { Err(Refused::new("what was done with it cannot be")) }
    }

    fn config(&self, _agreed: Agreed) -> Config {
        let Some(e) = self.entry(self.s.select, self.s.under) else { return Config::new(8 + 128) };
        Config::new(8 + 128).with(0, &[self.s.select, self.s.under, e.len as u8]).with(8, &e.bytes[..e.len])
    }
    fn write_config(&mut self, at: usize, bytes: &[u8], _cx: &mut Cx<'_>) {
        for (n, b) in (at..).zip(bytes) {
            match n {
                0 => self.s.select = *b,
                1 => self.s.under = *b,
                _ => {}
            }
        }
    }

    fn rung(&mut self, queue: u16, chain: &mut Chain, cx: &mut Cx<'_>) -> Result<(), Fault> {
        if queue == 0 {
            return self.give(chain, cx);
        }
        let before = self.s.lights;
        while cx.take(queue, chain)? {
            let mut b = [0; 8];
            let whole = front(cx.memory()?, &mut chain.out, &mut b)?;
            cx.give(chain.tag, 0);
            let [kind, code] = [0, 2].map(|n| u16::from_le_bytes([b[n], b[n + 1]]));
            if whole && KIND == KEYBOARD && kind == event::LIGHT && code < 3 {
                let bit = 1 << code;
                self.s.lights = if b[4..] == [0; 4] { self.s.lights & !bit } else { self.s.lights | bit };
            }
        }
        if self.s.lights != before {
            cx.tell(Tell::Lights(self.s.lights));
        }
        Ok(())
    }
    fn answered(&mut self, ask: Ask, answer: &Answer, cx: &mut Cx<'_>) -> Result<(), Fault> {
        if self.s.asked != Some(ask) {
            return Ok(());
        }
        self.s.asked = None;
        // If there is nobody, it is asked again when the guest rings.
        let Answer::Input(all) = answer else { return Ok(()) };
        for one in all.iter() {
            self.did(one);
        }
        self.give(&mut Chain::default(), cx)
    }
    fn message(&mut self, line: u16, _at: u64, _data: u64, cx: &mut Cx<'_>) -> Result<(), Fault> {
        if line != LET_GO {
            return Ok(());
        }
        for code in std::mem::take(&mut self.s.down) {
            if KIND == TOUCH { self.put(&ENDS) } else { self.put(&[(event::KEY, code, 0)]) }
        }
        self.give(&mut Chain::default(), cx)
    }

    fn stop(&mut self, queue: Option<u16>, _wait: bool, cx: &mut Cx<'_>) {
        // If only its queue goes, what waits is for when it is given again.
        if queue.is_none() {
            self.quiet(cx);
        }
    }
    fn reset(&mut self, _whole: bool, cx: &mut Cx<'_>) {
        self.quiet(cx);
        let lit = self.s.lights != 0;
        self.s = fresh();
        if lit {
            cx.tell(Tell::Lights(0));
        }
    }
    fn resume(&mut self, cx: &mut Cx<'_>) {
        if let Some(ask) = self.s.asked {
            cx.ask(ask, Request::Input { with: Self::WITH });
        }
        if KIND == KEYBOARD {
            cx.tell(Tell::Lights(self.s.lights));
        }
    }
}

const _: () = {
    let all = [lights::NUMBERS, lights::CAPITALS, lights::SCROLL];
    assert!(all[0] == 1 && all[1] == 2 && all[2] == 4, "the codes of the lights are the places of their bits");
};
