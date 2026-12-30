// Spec: docs/engine-specs/pcie.md
//! The standard controller of plugging of a bridge to PCI (SHPC 1.0): 31 places, from device 1 on, that the guest turns on and off with orders. It has its registers in a region of memory, and also behind two words of the
//! configuration.
//!
//! Different from QEMU 10.0.16: what is written through the configuration is what the guest wrote, and with messages there is one for each new event and none when they end.
use crate::function::{Cx, Messages};
use oxhive_engine_base::{Size, Tell, state};

pub(crate) const SLOTS: usize = 31;
/// Its registers, of 4 bytes, and where those of the slots begin.
const REGISTERS: usize = FIRST + SLOTS;
const FIRST: usize = 9;
pub(crate) const LEN: u64 = 256;
/// Its capability: a byte that chooses a register, and its word 4 bytes from the beginning.
pub(crate) const CAP: usize = 0x40;
const CHOICE: usize = CAP + 2;
const WORD: usize = CAP + 4;

/// Of a slot. Its state: only with power, enabled, or disabled. A light: on, blinking, or off.
const STATE: u32 = 3;
const POWERED: u32 = 1;
const ENABLED: u32 = 2;
const DISABLED: u32 = 3;
const LIGHT: u32 = 3 << 2;
const LIGHT_ON: u32 = 1 << 2;
const BLINKS: u32 = 2 << 2;
const LIGHT_OFF: u32 = 3 << 2;
const OPEN: u32 = 1 << 8;
const EMPTY: u32 = 3 << 10;
const CHANGED: u32 = 1 << 16;
const BUTTON: u32 = 1 << 18;
const LATCH: u32 = 1 << 19;
const EVENTS: u32 = 0x1f << 16;
const MASKS: u32 = 0x7f << 24;
/// After a reset, all masked: enabled with the light of its power, or with nothing.
const WITH: u32 = MASKS | 0x36;
const WITHOUT: u32 = MASKS | EMPTY | OPEN | 0x3f;

/// Of the whole controller.
const QUIET: u32 = 1;
const QUIET_DONE: u32 = 1 << 2;
const DONE: u32 = 1 << 16;

const BAD_ORDER: u16 = 1 << 2;
const BAD_SPEED: u16 = 1 << 3;

state! {
    pub struct Shpc: "pci-shpc", version 1 {
        order: u8,
        slot: u8,
        status: u16,
        control: u32,
        slots: [u32; SLOTS],
    }
}

impl Shpc {
    /// `there`: in which places there is a device, one bit for each.
    pub fn new(there: u32) -> Shpc {
        Shpc { order: 0, slot: 0, status: 0, control: 0xf, slots: std::array::from_fn(|n| if there >> (n + 1) & 1 != 0 { WITH } else { WITHOUT }) }
    }

    /// Those that interrupt, one bit for each event of a slot.
    fn waits(slot: u32) -> u32 {
        (slot & EVENTS) >> 16 & !(slot >> 24)
    }
    fn done(&self) -> bool {
        self.control & DONE != 0 && self.control & QUIET_DONE == 0
    }
    fn who(&self) -> u32 {
        (1..).zip(&self.slots).filter(|(_, s)| Shpc::waits(**s) != 0).fold(u32::from(self.done()), |all, (n, _)| all | 1 << n)
    }
    /// Its line, and a message if there is something that there was not in `before`.
    pub fn tell(&self, before: Option<&Shpc>, cx: &mut Cx) {
        let loud = self.control & QUIET == 0;
        cx.pin(loud && self.who() != 0);
        let Some(before) = before.filter(|_| loud && cx.messages() != Messages::Pin) else { return };
        let was_loud = before.control & QUIET == 0;
        let new = |now: u32, was: u32| now & !(if was_loud { was } else { 0 }) != 0;
        if new(self.done().into(), before.done().into()) || self.slots.iter().zip(&before.slots).any(|(now, was)| new(Shpc::waits(*now), Shpc::waits(*was))) {
            cx.message(0);
        }
    }

    fn register(&self, n: usize) -> u32 {
        match n {
            1 => SLOTS as u32,
            // How many, the first device, and that the first one is 1, that they go up, and that there are latch and button.
            3 => 0xe001 << 16 | 1 << 8 | SLOTS as u32,
            4 => 1 << 24,
            5 => u32::from(self.status) << 16 | u32::from(self.slot) << 8 | u32::from(self.order),
            6 => self.who(),
            8 => self.control,
            FIRST..REGISTERS => self.slots[n - FIRST],
            _ => 0,
        }
    }
    pub fn read(&self, at: u64, size: Size) -> u64 {
        u64::from(self.register(at as usize / 4)) >> (8 * (at % 4)) & size.mask()
    }

    /// Writes some bytes of a register. The places that the guest lets go are given back, one bit for each device.
    pub fn write(&mut self, at: u64, size: Size, value: u64) -> u32 {
        let shift = 8 * (at % 4);
        let (mask, value) = ((size.mask() << shift) as u32, ((value & size.mask()) << shift) as u32);
        match at as usize / 4 {
            5 if mask & 0xffff != 0 => {
                let [order, slot, ..] = (self.register(5) & !mask | value).to_le_bytes();
                (self.order, self.slot) = (order, slot & 0x1f);
                return self.run();
            }
            8 => self.control = (self.control & !(mask & 0xf) | value & 0xf) & !(value & 3 << 16),
            n @ FIRST..REGISTERS => {
                let s = &mut self.slots[n - FIRST];
                *s = (*s & !(mask & MASKS) | value & MASKS) & !(value & EVENTS);
            }
            _ => {}
        }
        0
    }
    /// Does the order that is written.
    fn run(&mut self) -> u32 {
        let before = self.slots;
        self.status = 0;
        self.control |= DONE;
        let order = u32::from(self.order);
        match order {
            0..0x40 => match usize::from(self.slot).checked_sub(1).and_then(|n| self.slots.get_mut(n)) {
                Some(s) if !(*s & STATE == ENABLED && order & STATE == POWERED) => {
                    for part in [STATE, LIGHT, 3 << 4] {
                        if order & part != 0 {
                            *s = *s & !part | order & part;
                        }
                    }
                }
                _ => self.status = BAD_ORDER,
            },
            0x40 => {}
            0x41..=0x47 => self.status = BAD_SPEED,
            0x48 | 0x49 if self.slots.iter().all(|s| s & STATE != ENABLED) => {
                for s in &mut self.slots {
                    *s = if *s & OPEN != 0 { *s | LIGHT_OFF } else { *s & !(STATE | LIGHT) | LIGHT_ON | if order == 0x48 { POWERED } else { ENABLED } };
                }
            }
            _ => self.status = BAD_ORDER,
        }
        let mut gone = 0;
        for ((n, was), s) in (1..).zip(before).zip(&mut self.slots) {
            if Shpc::is_off(*s) && !Shpc::is_off(was) {
                Shpc::empty(s);
                gone |= 1 << n;
            }
        }
        gone
    }
    fn is_off(slot: u32) -> bool {
        slot & (STATE | LIGHT) == DISABLED | LIGHT_OFF
    }
    fn empty(slot: &mut u32) {
        *slot |= OPEN | EMPTY | CHANGED | LATCH;
    }
    fn of(&mut self, device: u16) -> Option<&mut u32> {
        self.slots.get_mut(usize::from(device).checked_sub(1)?)
    }

    /// A device has been put there or has been taken out. `told`: with the machine running.
    pub fn there(&mut self, device: u16, yes: bool, told: bool) {
        let Some(s) = self.of(device) else { return };
        let events = if told { u32::MAX } else { !EVENTS };
        if yes && *s & OPEN != 0 {
            *s = *s & !(OPEN | EMPTY) | (CHANGED | BUTTON | LATCH) & events;
        } else if yes {
            *s |= BUTTON & events;
        } else if *s & OPEN == 0 {
            *s |= OPEN | EMPTY | (CHANGED | LATCH) & events;
        }
    }
    /// Somebody wants to take out the device that is there. True if it goes now.
    pub fn asked(&mut self, device: u16, cx: &mut Cx) -> bool {
        let Some(s) = self.of(device) else { return false };
        if Shpc::is_off(*s) {
            Shpc::empty(s);
            return true;
        }
        if *s & LIGHT == BLINKS {
            cx.tell(Tell::Said("Hot-unplug failed: guest is busy (power indicator blinking)".into()));
        } else {
            *s |= BUTTON;
        }
        false
    }

    /// The guest has written these bytes of its capability. What it lets go, as in `write`.
    pub fn through(&mut self, at: usize, new: &[u8], cx: &mut Cx) -> u32 {
        let chosen = u64::from(cx.config()[CHOICE]);
        let mut gone = 0;
        // An order has to come whole: 2 bytes together, and not one after another.
        let from = at.max(WORD);
        let bytes = new.get(from - at..).unwrap_or_default();
        let bytes = &bytes[..bytes.len().min((WORD + 4).saturating_sub(from))];
        if let Some(size) = match bytes.len() {
            1 => Some(Size::One),
            2 => Some(Size::Two),
            4 => Some(Size::Four),
            _ => None,
        } {
            let value = bytes.iter().rev().fold(0, |all, b| all << 8 | u64::from(*b));
            gone = self.write(chosen * 4 + (from - WORD) as u64, size, value);
        }
        cx.set_config(WORD, &self.register(chosen as usize).to_le_bytes());
        gone
    }
    pub fn touched(at: usize, len: usize) -> bool {
        crate::host::touches(at, len, CAP, 8)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn order(c: &mut Shpc, slot: u64, order: u64) -> (u32, u64) {
        let gone = c.write(0x14, Size::Two, slot << 8 | order);
        (gone, c.read(0x16, Size::Two))
    }
    fn slot(c: &Shpc, n: u64) -> u64 {
        c.read(0x24 + 4 * (n - 1), Size::Four)
    }

    #[test]
    fn as_it_comes() {
        let c = Shpc::new(1 << 2);
        let all: Vec<_> = (0..9).map(|n| c.read(4 * n, Size::Four)).collect();
        assert_eq!(all, [0, 31, 0, 0xe001_011f, 0x0100_0000, 0, 0, 0, 0xf]);
        assert_eq!((slot(&c, 1), slot(&c, 2), slot(&c, 31), c.read(160, Size::Four), c.read(0x0d, Size::One)), (0x7f00_0d3f, 0x7f00_0036, 0x7f00_0d3f, 0, 1));
    }

    #[test]
    fn put_turned_on_and_let_go() {
        let mut c = Shpc::new(0);
        c.there(5, true, true);
        assert_eq!(slot(&c, 5), 0x7f0d_003f);
        c.write(0x24 + 16, Size::Four, 0x001f_0000);
        assert_eq!((slot(&c, 5), c.read(0x18, Size::Four)), (0x3f, 0));
        // On with its light, and then only with power, which cannot be.
        assert_eq!((order(&mut c, 5, 0x06), slot(&c, 5)), ((0, 0), 0x36));
        assert_eq!((order(&mut c, 5, 0x01), slot(&c, 5)), ((0, 4), 0x36));
        assert_eq!((order(&mut c, 0, 0x06), order(&mut c, 5, 0x43), order(&mut c, 5, 0x49), order(&mut c, 5, 0x77)), ((0, 4), (0, 8), (0, 4), (0, 4)));
        c.there(5, true, true);
        assert_eq!((slot(&c, 5), c.read(0x18, Size::Four)), (0x0004_0036, 1 << 5));
        assert_eq!((order(&mut c, 5, 0x0f), slot(&c, 5)), ((1 << 5, 0), 0x000d_0d3f));
        // Off already: nothing more goes.
        assert_eq!(order(&mut c, 5, 0x0f), (0, 0));
        assert_eq!(c.read(0x20, Size::Four), 0x0001_000f);
        c.write(0x20, Size::Four, 0x0001_0000);
        assert_eq!(c.read(0x20, Size::Four), 0);
    }

    #[test]
    fn all_at_once() {
        let mut c = Shpc::new(0);
        c.there(1, true, false);
        c.there(9, true, false);
        assert_eq!((order(&mut c, 0, 0x48), slot(&c, 1), slot(&c, 2)), ((0, 0), 0x7f00_0035, 0x7f00_0d3f));
        assert_eq!((order(&mut c, 0, 0x49), slot(&c, 9)), ((0, 0), 0x7f00_0036));
        assert_eq!(order(&mut c, 0, 0x49), (0, 4));
    }
}
