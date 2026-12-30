// Spec: docs/engine-specs/microvm.md
//! The machine `microvm`: what a person can say of it, and what its firmware reads.
use crate::boards::{Kernel, Made, Wanted};
use crate::cpu::About;
use crate::line::Values;
use oxhive_engine_base::{Part, Refused};
use oxhive_engine_boards::Pc;
use oxhive_engine_boards::microvm::{How, microvm};
use oxhive_engine_boot::fw_cfg::{Item, Setup};
use oxhive_engine_tables::machine::{Isa, Processor, Span};
use oxhive_engine_tables::microvm::{self as tables, Microvm};

/// What `-machine microvm` has and no other machine: how it is made, and what is said to the kernel.
#[derive(Clone, Copy, Debug)]
pub struct Small {
    how: How,
    serial: bool,
    /// Without tables, a kernel is told in its line where the devices are.
    told: bool,
}
impl Default for Small {
    fn default() -> Small {
        Small { how: How::default(), serial: true, told: true }
    }
}

const KEYS: [&str; 9] = ["pcie", "usb", "ioapic2", "rtc", "pic", "pit", "isa-serial", "x-option-roms", "auto-kernel-cmdline"];

impl Small {
    /// Takes from `v` what is only of this machine, and the names of what it took.
    pub fn read(&mut self, v: &mut Values) -> Result<Vec<String>, String> {
        let auto = |v: &Values, key: &str| match v.get(key) {
            None | Some("auto") => Ok(None),
            Some(_) => v.yes(key),
        };
        if let Some(yes) = v.yes("acpi")? {
            self.how.acpi = yes;
        }
        // There is none by itself.
        self.how.pcie = auto(v, "pcie")?.unwrap_or(self.how.pcie);
        if v.yes("usb")? == Some(true) {
            return Err("usb=on is not there yet".into());
        }
        self.how.second = auto(v, "ioapic2")?.or(self.how.second);
        self.how.clock = auto(v, "rtc")?.or(self.how.clock);
        self.how.pic = auto(v, "pic")?.unwrap_or(self.how.pic);
        self.how.pit = auto(v, "pit")?.unwrap_or(self.how.pit);
        self.serial = v.yes("isa-serial")?.unwrap_or(self.serial);
        self.told = v.yes("auto-kernel-cmdline")?.unwrap_or(self.told);
        // There are no ROMs but those of the firmware.
        v.yes("x-option-roms")?;
        let its = v.0.extract_if(.., |(k, _)| k == "acpi" || KEYS.contains(&k.as_str()));
        Ok(its.map(|(k, _)| k).collect())
    }
}

pub fn make(w: &Wanted, kernel: Kernel<'_>) -> Result<Made, Refused> {
    if w.firmware.has_flash() {
        return Err(Refused::new("machine type does not support if=pflash,bus=0,unit=0"));
    }
    if kernel.is_some() && w.firmware.is_empty() {
        return Err(Refused::new("there is no firmware: this machine needs -bios"));
    }
    let wanted = oxhive_engine_boards::Wanted {
        memory: vec![Part { start: 0, len: w.memory.unwrap_or(crate::boards::PC.memory), file: None, read_only: false }],
        most_below: w.most_below,
        serials: w.serials.unwrap_or(1).min(usize::from(w.small.serial)),
        cpus: w.most(),
        clock: w.clock.clone(),
        kernel: kernel.is_some(),
        held: w.held,
        globals: w.globals.clone(),
        ..Default::default()
    };
    let pc = microvm(wanted, w.small.how, w.firmware.low()?)?;
    w.firmware.put(&pc, false)?;
    let mut taken = Vec::new();
    if let Some(kernel) = kernel {
        let to = kernel(&pc.machine, None)?;
        pc.interrupts(to.lines);
        taken = to.taken;
    }
    Ok(Made { all: pc.machine.clone().into(), pc: Some(pc), taken })
}

/// What a guest finds in the files of its firmware. There is nothing here that changes later.
pub fn tell(pc: &Pc, w: &Wanted, ids: &[u32], about: &About, to: &mut Setup) {
    let Some(small) = &pc.small else { return };
    let mut it = Microvm::new(0);
    it.processors = ids.iter().zip(0..).map(|(id, n)| Processor { apic: *id, present: n < w.cpus.max(1), node: 0 }).collect();
    (it.acpi, it.second_ioapic) = (small.acpi, small.second);
    it.virtio = small.taken().map(|n| n as u32).collect();
    it.isa = pc.serials.iter().map(|_| Isa::Serial { number: 1, port: 0x3f8, irq: 4 }).chain(small.clock.then_some(Isa::Clock)).collect();
    // The last quarter of what a processor can address.
    let end = 1u64 << about.bits.clamp(36, 52);
    it.pci = small.pcie.then_some(Span { first: end / 4 * 3, last: end - 1 });
    // The tables are made before the firmware gives it a place, so this says that it has none.
    it.errors = crate::boards::errors(&pc.found()).map(|at| at.unwrap_or(u64::MAX));
    to.files.insert("etc/fdt".into(), Item::bytes(tables::tree(&it)));
    if small.acpi {
        to.files.extend(tables::acpi(&it).for_firmware().into_iter().map(|f| (f.name.to_string(), Item::bytes(f.bytes))));
    }
}

/// The line of a kernel, with where each device is if nothing else says it.
pub fn line(pc: &Pc, w: &Wanted, line: &str) -> String {
    let mut line = line.to_string();
    if let Some(small) = pc.small.as_ref().filter(|s| !s.acpi && w.small.told) {
        for (at, irq) in small.taken().rev().map(|n| small.place(n)) {
            line += &format!(" virtio_mmio.device=512@{at:#x}:{irq}");
        }
    }
    line
}

/// The first of those keys that is not of another machine.
pub fn not_of(name: &str, said: &[String]) -> Result<(), String> {
    said.first().map_or(Ok(()), |k| Err(format!("Property '{name}-machine.{k}' not found")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_said_of_it() {
        let mut one = Small::default();
        let mut v = Values::of("type=microvm,pcie=on,ioapic2=auto,rtc=off,pit=off,isa-serial=off", None);
        assert_eq!(one.read(&mut v).unwrap(), ["pcie", "ioapic2", "rtc", "pit", "isa-serial"]);
        assert!(one.how.pcie && one.how.second.is_none() && one.how.clock == Some(false) && one.how.pic && !one.how.pit && !one.serial);
        assert_eq!(v.0.len(), 1);
        assert!(one.read(&mut Values::of("pcie=x", None)).is_err() && one.read(&mut Values::of("usb=on", None)).is_err());
    }

    #[test]
    fn a_line_says_where_the_devices_are() {
        let mut w = Wanted { held: true, cpus: 1, ..Wanted::default() };
        w.small.how.acpi = false;
        let mut pc = make(&w, None).unwrap().pc.unwrap();
        for name in ["v", "w"] {
            pc.virtio(name, &oxhive_engine_virtio::rng::KIND, Default::default()).unwrap();
        }
        assert_eq!(line(&pc, &w, "quiet"), "quiet virtio_mmio.device=512@0xfeb00e00:12 virtio_mmio.device=512@0xfeb00c00:11");
        let mut to = Setup::default();
        tell(&pc, &w, &[0], &About { shape: [1; 3], says: [0; 2], control: None, bits: 40 }, &mut to);
        assert_eq!(to.files.keys().collect::<Vec<_>>(), ["etc/boot-fail-wait", "etc/fdt"]);
    }
}
