// Spec: docs/engine-specs/via-southbridge.md
//! The south bridges of VIA in a board: their functions of PCI, and the slow chips that each one has inside, joined as in a PC.
//!
//! Not there yet: the disks (function 1), USB (2 and 3) and the sound (5).
use crate::Root;
use crate::board::{Thing, Value, Wanted};
use crate::small::Build;
use oxhive_engine_base::{Device, Made, Refused, Slot, Space};
use oxhive_engine_chips::{dma, floppy, keyboard, parallel, pic, pit, rtc, serial};
use oxhive_engine_pci::via_isa::{self, MOVED, ViaIsa, Which, moved};
use oxhive_engine_pci::via_modem::ViaModem;
use oxhive_engine_pci::via_pm::{self, ViaPm};
use oxhive_engine_pci::{Link, Pci, Seat};
use std::sync::Arc;

/// Where the ports of the bus are, in the tree.
pub(crate) struct South<'a> {
    pub which: Which,
    pub device: u8,
    pub ports: &'a str,
    /// The memories of its I2C bus, from 0x50.
    pub memories: Vec<(u8, [u8; 256])>,
}
/// What the board joins of it.
pub(crate) struct Inside {
    pub isa: Arc<Slot>,
    pub pic: Arc<Slot>,
}

/// What goes out of the pair of controllers to the processor, and the area where it says which interrupt it is.
pub(crate) const PIC_OUT: u16 = 0;
pub(crate) const PIC_ACKNOWLEDGE: u16 = 3;
/// The channel of DMA of the floppy, that asks for it by its line 1.
const CHANNEL: u16 = 2;
const ASKS: u16 = 1;

/// A slow chip in the ports that are under `inside` in the tree. Those that are always at the same ports are seen there.
pub(crate) fn slow<D: Device>(b: &mut Build, inside: &str, path: &str, kind: &str, setup: D::Setup, ports: &[(Space, u64)], values: Vec<(&str, Value)>) -> Result<Arc<Slot>, Refused> {
    let slot = b.chip(path, Made::of::<D>(setup)?, kind, &[], [])?;
    if let Some(last) = b.made.things.iter_mut().rfind(|t| t.path == path) {
        last.values.extend(values.into_iter().map(|(n, v)| (n.to_string(), v)));
    }
    for ((n, at), area) in (0..).zip(ports).zip(&slot.shape().areas) {
        b.made.machine.place(&slot, n, Some(*at));
        if at.0 == Space::PORTS {
            b.region_in(inside, path, area.name, (at.1, area.size), 0);
        }
    }
    Ok(slot)
}

impl South<'_> {
    fn chip<D: Device>(&self, b: &mut Build, path: &str, kind: &str, setup: D::Setup, ports: &[(Space, u64)], values: Vec<(&str, Value)>) -> Result<Arc<Slot>, Refused> {
        slow::<D>(b, self.ports, path, kind, setup, ports, values)
    }

    pub(crate) fn put(self, b: &mut Build, root: &mut Root, w: &Wanted) -> Result<Inside, Refused> {
        let number = |n: u64| Value::Number("uint32", n);
        let port = |at: u64| (Space::PORTS, at);
        let old = self.which == Which::Vt82c686b;
        let (isa_name, pm_name, super_name) = if old { ("vt82c686b-isa", "vt82c686b-pm", "vt82c686b-superio") } else { ("vt8231-isa", "vt8231-pm", "vt8231-superio") };
        let seat = |function| Seat { link: Link::Pci, zero: true, multifunction: function == 0, ..Seat::new(root.bus(), self.device, function) };
        let seats = [0, 4, 6].map(seat);

        let path = b.unnamed();
        let isa = b.chip(&path, Made::of::<Pci<ViaIsa>>((seats[0], via_isa::Setup { which: self.which }))?, isa_name, &[], [])?;
        b.thing(format!("{path}/isa.0"), "ISA", Vec::new());
        let setup = via_pm::Setup { of_8231: !old, memories: self.memories.clone() };
        let pm = b.chip(&format!("{path}/pm"), Made::of::<Pci<ViaPm>>((seats[1], setup))?, pm_name, &[], [])?;
        b.thing(format!("{path}/pm/i2c"), "i2c-bus", Vec::new());
        let modem = b.chip(&format!("{path}/mc97"), Made::of::<Pci<ViaModem>>((seats[2], ()))?, "via-mc97", &[], [])?;
        for (seat, slot) in seats.into_iter().zip([&isa, &pm, &modem]) {
            root.has(seat, slot)?;
        }

        // The two controllers are one chip here.
        let own = [b.unnamed(), b.unnamed()];
        let elcr = |at, mask, first| vec![("elcr_addr", number(at)), ("elcr_mask", Value::Number("uint8", mask)), ("iobase", number(if first { 0x20 } else { 0xa0 })), ("master", Value::Yes(first))];
        let pic = self.chip::<pic::Pic>(b, &own[0], "isa-i8259", (), &[port(0x20), port(0xa0), port(0x4d0)], elcr(0x4d0, 0xf8, true))?;
        let values = elcr(0x4d1, 0xde, false).into_iter().map(|(n, v)| (n.to_string(), v)).collect();
        b.made.things.push(Thing { path: own[1].clone(), kind: "isa-i8259".into(), values, slot: None });
        for n in 0..16 {
            b.join(&isa, n, &pic, n);
        }
        let mut chips = Vec::new();
        let own = b.unnamed();
        // No loudspeaker: there is nothing at 0x61.
        chips.push((self.chip::<pit::Pit>(b, &own, "isa-pit", pit::Setup::default(), &[port(0x40)], vec![("iobase", number(0x40))])?, 0, 0));
        let mut dmas = Vec::new();
        for (n, wide, chan, cont, page) in [(0, false, 0, 8, 0x81), (1, true, 0xc0, 0xd0, 0x89)] {
            let values = vec![("base", number(chan)), ("page-base", number(page - 1)), ("dshift", number(n))];
            dmas.push(self.chip::<dma::Dma>(b, &format!("{path}/dma[{n}]"), "i8257", dma::Setup { wide }, &[port(chan), port(cont), port(page), port(page + 6)], values)?);
        }
        let clock = w.clock.clone().unwrap_or(rtc::Setup { base_year: 2000, ..rtc::Setup::default() });
        chips.push((self.chip::<rtc::Rtc>(b, &format!("{path}/rtc"), "mc146818rtc", clock, &[port(0x70)], vec![("iobase", number(0x70)), ("irq", Value::Number("uint8", 8))])?, 0, 8));

        let sio = format!("{path}/sio");
        b.thing(&sio, super_name, Build::device([]));
        let keys = self.chip::<keyboard::Keyboard>(b, &format!("{sio}/i8042"), "i8042", keyboard::Setup::default(), &[port(0x60), port(0x64)], vec![("kbd-irq", number(1)), ("mouse-irq", number(12))])?;
        chips.extend([(keys.clone(), 0, 1), (keys, 1, 12)]);
        // Where these are, and whether they are, the super I/O chip says.
        for n in 0..if old { 2 } else { 1 } {
            let wanted = n < w.serials.unwrap_or(1);
            let name = format!("{sio}/{}serial{n}", if wanted { "" } else { "discarding-" });
            let values = vec![("index", number(n as u64)), ("irq", number(4 - n as u64))];
            let slot = self.chip::<serial::Serial>(b, &name, "isa-serial", serial::Setup::default(), &[(MOVED, moved::SERIAL[n])], values)?;
            if wanted {
                b.made.serials.push(slot.clone());
            }
            chips.push((slot, 0, 4 - n as u16));
        }
        chips.push((self.chip::<parallel::Parallel>(b, &format!("{sio}/parallel0"), "isa-parallel", (), &[(MOVED, moved::PARALLEL)], vec![("index", number(0)), ("irq", number(7))])?, 0, 7));
        let disks = self.chip::<floppy::Floppy>(b, &format!("{sio}/isa-fdc"), "isa-fdc", floppy::Setup::default(), &[(MOVED, moved::FLOPPY + 1), (MOVED, moved::FLOPPY + 7)], vec![("irq", number(6)), ("dma", number(CHANNEL.into()))])?;
        b.join(&disks, ASKS, &dmas[0], CHANNEL);
        b.join(&dmas[0], CHANNEL, &disks, 0);
        chips.push((disks, 0, 6));
        for (from, line, to) in chips {
            b.join(&from, line, &pic, to);
        }
        Ok(Inside { isa, pic })
    }
}
