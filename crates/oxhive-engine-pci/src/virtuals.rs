// Public: PCI Express Base Specification 5.0, PCI-SIG, May 2019, 9.3
// Spec: docs/engine-specs/pcie-more.md
//! Virtual functions (SR-IOV): the other functions that a device has when the guest turns them on, each with its configuration, its BARs and its messages. All of them are in the state of the device.
use crate::about::{About, Extended, Wide};
use crate::function::{Cx, PciState, Seat};
use crate::layout::{CONFIG, Layout};
use crate::regs::{self, command};
use crate::rom::Rom;
use oxhive_engine_base::{Beyond, Memory, Refused};

/// The virtual functions that a function can have.
#[derive(Clone, Debug)]
pub struct Virtuals {
    /// Where its capability goes, after all the others of [`About::extended`].
    pub at: u16,
    pub count: u16,
    /// How far the first one is from the function that has them, and each one from that before it.
    pub offset: u16,
    pub stride: u16,
    pub device: u16,
    /// What each one is. It has no pin, no ROM, no ports and no areas out of its BARs. Its vendor and device are not seen in it: the guest takes them from here and from the capability.
    pub about: Box<About>,
}

/// The capability, and the areas of the virtual functions: `each` for one, from `first` on.
#[derive(Clone, Copy)]
pub(crate) struct Sriov {
    at: usize,
    count: u16,
    first: u16,
    each: u16,
}

const ID: u16 = 0x10;
const CONTROL: usize = 0x08;
const ON: u16 = 1;
const MEMORY: u16 = 8;
const ARI: u16 = 0x10;
const NUMBER: usize = 0x10;
const PAGE: usize = 0x20;
const BARS: usize = 0x24;
const LEN: usize = 0x40;
/// 4, 8, 64 and 256 KiB, 1 and 4 MiB.
const PAGES: u32 = 0x553;

impl Virtuals {
    pub(crate) fn cap(&self) -> Extended {
        let (mut bytes, mut mask) = (vec![0; LEN], vec![0; LEN]);
        let put = |to: &mut Vec<u8>, at: usize, bytes: &[u8]| to[at..at + bytes.len()].copy_from_slice(bytes);
        for (at, value) in [(0x0c, self.count), (0x0e, self.count), (0x14, self.offset), (0x16, self.stride), (0x1a, self.device)] {
            put(&mut bytes, at, &value.to_le_bytes());
        }
        put(&mut bytes, 0x1c, &PAGES.to_le_bytes());
        put(&mut bytes, PAGE, &1u32.to_le_bytes());
        put(&mut mask, CONTROL, &(ON | MEMORY | ARI).to_le_bytes());
        put(&mut mask, NUMBER, &[0xff; 2]);
        put(&mut mask, PAGE, &PAGES.to_le_bytes());
        // One that is not good is refused afterwards, with the rest of what they are.
        for bar in self.about.bars.iter().filter(|b| usize::from(b.number) + usize::from(b.wide.is_64()) < 6 && b.size.is_power_of_two()) {
            let at = BARS + 4 * usize::from(bar.number);
            bytes[at] = bar.wide.bits();
            put(&mut mask, at, &(!(bar.size - 1)).to_le_bytes()[..if bar.wide.is_64() { 8 } else { 4 }]);
        }
        Extended { id: ID, version: 1, at: self.at, bytes: bytes.split_off(4), mask: mask.split_off(4), clears: Vec::new() }
    }

    /// What each one is. Their areas go after the `first` ones, that are of the function that has them.
    pub(crate) fn layouts(self, seat: &Seat, first: usize) -> Result<(Sriov, Vec<Layout>), Refused> {
        let bad = |why: &str| Refused::new(format!("its virtual functions: {why}"));
        let a = &self.about;
        if self.count == 0 || self.count > 1 && self.stride == 0 || self.offset == 0 {
            return Err(bad("they are nowhere"));
        }
        if !a.express || a.bridge || a.pin.is_some() || a.virtuals.is_some() || !(a.rom.is_empty() && a.areas.is_empty() && a.lines_in.is_empty() && a.lines_out.is_empty()) || a.bars.iter().any(|b| b.wide == Wide::Ports) {
            return Err(bad("they have something that they cannot have"));
        }
        let mut all: Vec<Layout> = Vec::new();
        let mut next = first;
        for n in 0..u32::from(self.count) {
            let devfn = u32::from(seat.devfn) + u32::from(self.offset) + u32::from(self.stride) * n;
            let devfn = u8::try_from(devfn).map_err(|_| Refused::new("VF addr overflows"))?;
            let mut l = Layout::new((*self.about).clone(), Seat { devfn, multifunction: false, rom: Rom::default(), ..*seat })?;
            if l.power.is_some() {
                return Err(bad("they sleep with the function that has them, and not by themselves"));
            }
            l.begin[regs::VENDOR..regs::VENDOR + 4].fill(0xff);
            // Its memory is opened, and placed, by the capability.
            l.begin[regs::BARS..regs::BARS + 24].fill(0);
            l.mask[regs::BARS..regs::BARS + 24].fill(0);
            l.mask[regs::COMMAND..regs::COMMAND + 2].copy_from_slice(&command::MASTER.to_le_bytes());
            l.mask[regs::LINE] = 0;
            l.first = u16::try_from(next).map_err(|_| bad("they are too many"))?;
            for part in l.bars.iter_mut().flat_map(|w| &mut w.parts) {
                part.0 = part.0.checked_add(l.first).ok_or_else(|| bad("they are too many"))?;
            }
            next += l.shape.areas.len();
            all.push(l);
        }
        let each = all[0].shape.areas.len() as u16;
        Ok((Sriov { at: self.at.into(), count: self.count, first: first as u16, each }, all))
    }
}

impl Sriov {
    /// How many are on.
    fn on(&self, config: &[u8]) -> u16 {
        if regs::word(config, self.at + CONTROL) & ON == 0 { 0 } else { regs::word(config, self.at + NUMBER).min(self.count) }
    }
    fn page(&self, config: &[u8]) -> u64 {
        // The smallest one, if it says several or none.
        4096 << (regs::long(config, self.at + PAGE) & PAGES).trailing_zeros().min(10)
    }
}

impl Layout {
    /// Of which virtual function an area is, and which one of it.
    pub(crate) fn of_virtual(&self, area: u16) -> Option<(u16, u16)> {
        let v = self.sriov?;
        let n = area.checked_sub(v.first)?;
        Some((n / v.each, n % v.each))
    }
}

impl<'b> Cx<'_, 'b> {
    /// How many virtual functions are on: from 0 to one less than this.
    pub fn virtuals(&self) -> u16 {
        self.layout.sriov.map_or(0, |v| v.on(self.config()))
    }
    /// The memory of the guest for a virtual function, if the guest lets it be master of the bus.
    pub fn virtual_memory(&mut self, n: u16) -> Result<&Memory, Beyond> {
        let free = self.one(n).is_some_and(|v| v.may_send());
        if free { Ok(self.base.memory()) } else { Err(Beyond) }
    }
    /// As `message`, from a virtual function.
    pub fn virtual_message(&mut self, n: u16, message: u32) {
        if let Some(mut v) = self.one(n) {
            v.message(message);
        }
    }

    /// One that is on, as a function.
    pub(crate) fn one(&mut self, n: u16) -> Option<Cx<'_, 'b>> {
        if n >= self.virtuals() || self.s.off {
            return None;
        }
        let at = usize::from(n);
        Some(Cx { base: &mut *self.base, s: self.virtuals.get_mut(at)?, layout: self.layout.virtuals.get(at)?, virtuals: &mut [] })
    }

    /// How many were on, and the number that cannot change, before the guest writes in the configuration.
    pub(crate) fn virtuals_before(&self) -> (u16, Option<u16>) {
        let Some(v) = self.layout.sriov else { return (0, None) };
        let turned = regs::word(self.config(), v.at + CONTROL) & ON != 0;
        (self.virtuals(), turned.then(|| regs::word(self.config(), v.at + NUMBER)))
    }
    /// The guest wrote in the configuration. True if now there are others.
    pub(crate) fn virtuals_written(&mut self, (before, number): (u16, Option<u16>), touches: &impl Fn(usize, usize) -> bool) -> bool {
        let Some(v) = self.layout.sriov.filter(|v| touches(v.at, LEN)) else { return false };
        let control = regs::word(self.config(), v.at + CONTROL);
        if control & ON != 0 {
            match number {
                // How many they are does not change while they are on.
                Some(number) => self.set_config(v.at + NUMBER, &number.to_le_bytes()),
                None if regs::word(self.config(), v.at + NUMBER) > v.count => self.set_config(v.at + CONTROL, &(control & !ON).to_le_bytes()),
                None => {}
            }
        }
        // No BAR is smaller than the page.
        let page = v.page(self.config());
        let layout = self.layout;
        for w in layout.virtuals.first().into_iter().flat_map(|l| &l.bars) {
            let (at, len) = (v.at + BARS + w.at - regs::BARS, if w.wide.is_64() { 8 } else { 4 });
            let now = regs::number(self.config(), at, len);
            let then = now & !(w.size.max(page) - 1) | u64::from(w.wide.bits());
            self.set_config(at, &then.to_le_bytes()[..len]);
        }
        let changed = before != self.virtuals();
        if changed {
            for (s, l) in self.virtuals.iter_mut().zip(&layout.virtuals) {
                *s = PciState::new(l);
            }
        }
        self.places();
        changed
    }

    /// Those that are on answer in the bus, each BAR after that of the one before.
    pub(crate) fn virtual_places(&mut self, awake: bool) {
        let layout = self.layout;
        let Some(v) = layout.sriov else { return };
        let on = if self.s.off { 0 } else { v.on(self.config()) };
        let open = awake && regs::word(self.config(), v.at + CONTROL) & MEMORY != 0;
        let page = v.page(self.config());
        for (n, l) in (0..).zip(&layout.virtuals) {
            let bus = l.seat.bus;
            self.base.place(l.first + CONFIG, (n < on).then(|| (bus.config(), u64::from(l.seat.devfn) << 12)));
            for w in &l.bars {
                let size = w.size.max(page);
                let first = regs::number(self.config(), v.at + BARS + w.at - regs::BARS, if w.wide.is_64() { 8 } else { 4 }) & !(size - 1);
                let top = if w.wide.is_64() { u64::MAX } else { u32::MAX.into() };
                let at = size.checked_mul(n.into()).and_then(|far| first.checked_add(far));
                let at = at.filter(|at| n < on && open && first != 0 && at.checked_add(size - 1).is_some_and(|last| last < top));
                for (rank, (area, from)) in (crate::host::CHIP..).zip(&w.parts) {
                    self.base.rank(*area, rank);
                    self.base.place(*area, at.map(|at| (bus.memory(), at + from)));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests;
