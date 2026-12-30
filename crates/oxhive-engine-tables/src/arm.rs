// Spec: docs/engine-specs/arm-virt.md
// Public: the bindings of device tree of Linux, Documentation/devicetree/bindings; ARM DEN 0022, PSCI; ARM DEN 0094, Base System Architecture
//! The machine `virt` of ARM: what it is, and its device tree.

use crate::fdt::{Given, Node};
use crate::machine::Span;

/// Where each thing is, for ever.
pub mod map {
    pub const FLASH: u64 = 0;
    pub const FLASH_SIZE: u64 = 0x0400_0000;
    pub const DISTRIBUTOR: u64 = 0x0800_0000;
    pub const GIC_CPU: u64 = 0x0801_0000;
    pub const GIC_MESSAGES: u64 = 0x0802_0000;
    pub const GIC_HYP: u64 = 0x0803_0000;
    pub const GIC_VIRTUAL: u64 = 0x0804_0000;
    pub const ITS: u64 = 0x0808_0000;
    pub const SERIAL: u64 = 0x0900_0000;
    pub const CLOCK: u64 = 0x0901_0000;
    pub const FW_CFG: u64 = 0x0902_0000;
    pub const PINS: u64 = 0x0903_0000;
    pub const SERIAL_2: u64 = 0x0904_0000;
    pub const SMMU: u64 = 0x0905_0000;
    pub const SLOTS: u64 = 0x0907_0000;
    pub const EVENTS: u64 = 0x0908_0000;
    pub const NVDIMM: u64 = 0x0909_0000;
    pub const SECURE_PINS: u64 = 0x090b_0000;
    pub const VIRTIO: u64 = 0x0a00_0000;
    pub const VIRTIO_EACH: u64 = 0x200;
    pub const VIRTIO_COUNT: u32 = 32;
    pub const PLATFORM: u64 = 0x0c00_0000;
    pub const PLATFORM_SIZE: u64 = 0x0200_0000;
    pub const SECURE_MEMORY: u64 = 0x0e00_0000;
    pub const PCI_MEMORY: u64 = 0x1000_0000;
    pub const PCI_MEMORY_SIZE: u64 = 0x2eff_0000;
    pub const PCI_PORTS: u64 = 0x3eff_0000;
    pub const PCI_CONFIG: u64 = 0x3f00_0000;
}
/// The common lines, without the 32 of each processor.
pub mod line {
    pub const SERIAL: u32 = 1;
    pub const CLOCK: u32 = 2;
    pub const PCI: u32 = 3;
    pub const PINS: u32 = 7;
    pub const SERIAL_2: u32 = 8;
    pub const EVENTS: u32 = 9;
    pub const VIRTIO: u32 = 16;
    pub const MESSAGES: u32 = 48;
    pub const SMMU: u32 = 74;
    pub const PLATFORM: u32 = 112;
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Core {
    /// Its number in MPIDR, without the marks.
    pub affinity: u64,
    /// Its socket, its cluster in it, its core in it and its thread in it.
    pub place: [u32; 4],
    pub node: Option<u32>,
}
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Gic {
    /// Version 2, with its messages for PCI or without them.
    V2 { messages: bool },
    /// Version 3 or 4, with its regions of redistributors.
    V3 { redistributors: Vec<Span>, its: bool, fourth: bool },
}
/// How PSCI is asked for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Calls {
    Hvc,
    Smc,
}
/// What Linux is given if it is started without firmware.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Start {
    pub line: String,
    pub initrd: Option<Span>,
}
/// What is random in each start: that of the address of the kernel, and that of its generator.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Seeds {
    pub place: [u8; 8],
    pub random: [u8; 32],
}

/// The machine.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Virt {
    pub cores: Vec<Core>,
    /// How the tree says its model: `arm,cortex-a57`.
    pub model: String,
    /// It has the instructions of 64 bits.
    pub wide: bool,
    /// It counts events.
    pub counters: bool,
    /// The place of each processor is told: from 6.2 on.
    pub topology: bool,
    pub gic: Gic,
    /// The guest has EL2, and EL3 with its secure world.
    pub hypervisor: bool,
    pub secure: bool,
    /// The virtual timer of EL2 has its line.
    pub second_timer: bool,
    /// Up to 2.8 the lines of the timers were told as edges.
    pub edges: bool,
    pub calls: Option<Calls>,
    /// The guest starts where it cannot ask for them, and its tree does not tell them.
    pub untold: bool,
    /// Each piece of memory, with its node.
    pub memory: Vec<(Span, Option<u32>)>,
    /// From each node to each other, row by row; empty if nobody said it.
    pub distances: Vec<u8>,
    /// The configuration of PCI, 1 MiB for each bus, and its memory above 4 GiB.
    pub config: Span,
    pub high: Option<Span>,
    pub smmu: bool,
    /// The identifiers of PCI that go by the SMMU: 256 for each bus. With `default-bus-bypass-iommu=on` those of the first root are not here.
    pub guarded: Vec<(u32, u32)>,
    /// The identifier of a `virtio-iommu` of the first root.
    pub iommu: Option<u16>,
    /// The machine has the register of events: there is a firmware, and the version is 4.2 or later. Without it the button is a pin.
    pub events: bool,
    /// A second serial port for everybody. With `secure` there is always one, of the secure world.
    pub second_serial: bool,
    pub start: Option<Start>,
    /// Those of the guest and those of its secure world.
    pub seeds: Option<[Seeds; 2]>,
}

/// It is not an SPI but a PPI, in the cells of the GIC.
const OF_EACH: u32 = 1;
const EDGE: u32 = 1;
const LEVEL: u32 = 4;
const POWER_KEY: u32 = 116;

struct Handles(u32);
impl Handles {
    fn next(&mut self) -> u32 {
        self.0 += 1;
        self.0 - 1
    }
}

/// Of a device that the secure world alone uses.
fn hide(node: &mut Node) {
    node.texts("status", &["disabled"]).texts("secure-status", &["okay"]);
}

/// The device tree of the machine, as its guest finds it.
pub fn tree(m: &Virt) -> Vec<u8> {
    let mut h = Handles(0x8000);
    let mut root = Node::new("");
    root.texts("compatible", &["linux,dummy-virt"]).cells("#address-cells", &[2]).cells("#size-cells", &[2]);
    root.texts("model", &["linux,dummy-virt"]).mark("dma-coherent");
    root.at("chosen");
    if m.secure {
        root.at("secure-chosen");
    }
    if let Some(seeds) = &m.seeds {
        for (name, s) in [("chosen", &seeds[0]), ("secure-chosen", &seeds[1])].iter().take(1 + usize::from(m.secure)) {
            root.at(name).bytes("kaslr-seed", s.place.to_vec()).bytes("rng-seed", s.random.to_vec());
        }
    }
    root.at("aliases");
    let clock = h.next();
    root.at("apb-pclk").texts("compatible", &["fixed-clock"]).cells("#clock-cells", &[0]).cells("clock-frequency", &[24_000_000]).texts("clock-output-names", &["clk24mhz"]).cells("phandle", &[clock]);
    if !m.distances.is_empty() {
        let count = m.distances.len().isqrt().max(1);
        let rows = m.distances.iter().enumerate().flat_map(|(n, d)| [(n / count) as u32, (n % count) as u32, u32::from(*d)]);
        root.at("distance-map").texts("compatible", &["numa-distance-map-v1"]).cells("distance-matrix", &rows.collect::<Vec<_>>());
    }
    // In version 2 each line of a processor says to whom it goes.
    let everybody = match m.gic {
        Gic::V2 { .. } => ((1u32 << m.cores.len().min(8)) - 1) << 8,
        Gic::V3 { .. } => 0,
    };
    let kind = everybody | if m.edges { EDGE } else { LEVEL };
    let models: &[&str] = if m.wide { &["arm,armv8-timer", "arm,armv7-timer"] } else { &["arm,armv7-timer"] };
    let mut lines: Vec<u32> = [13, 14, 11, 10].iter().flat_map(|n| [OF_EACH, *n, kind]).collect();
    if m.second_timer {
        lines.extend([OF_EACH, 12, kind]);
    }
    root.at("timer").texts("compatible", models).mark("always-on").cells("interrupts", &lines);
    processors(m, &mut h, root.at("cpus"));

    let flash = |node: &mut Node, places: &[u64]| {
        node.texts("compatible", &["cfi-flash"]).wide("reg", places).cells("bank-width", &[4]);
    };
    let second = map::FLASH + map::FLASH_SIZE;
    if m.secure {
        let first = root.at("secflash@0");
        flash(first, &[map::FLASH, map::FLASH_SIZE]);
        hide(first);
        flash(root.at(&format!("flash@{second:x}")), &[second, map::FLASH_SIZE]);
    } else {
        flash(root.at("flash@0"), &[map::FLASH, map::FLASH_SIZE, second, map::FLASH_SIZE]);
    }
    let (gic, messages) = interrupts(m, &mut h, &mut root);
    root.cells("interrupt-parent", &[gic]);

    if m.counters {
        // Linux only knows those of 64 bits by this name, and for the others it stays empty.
        root.at("pmu");
    }
    if m.counters && m.wide {
        root.at("pmu").texts("compatible", &["arm,armv8-pmuv3"]).cells("interrupts", &[OF_EACH, 7, everybody | LEVEL]);
    }
    if m.second_serial && !m.secure {
        serial(&mut root, clock, map::SERIAL_2, line::SERIAL_2, "serial1");
    }
    serial(&mut root, clock, map::SERIAL, line::SERIAL, "serial0");
    root.at("chosen").texts("stdout-path", &[&format!("/pl011@{:x}", map::SERIAL)]);
    if m.secure {
        serial(&mut root, clock, map::SERIAL_2, line::SERIAL_2, "serial1");
        let name = format!("pl011@{:x}", map::SERIAL_2);
        hide(root.at(&name));
        root.at("secure-chosen").texts("stdout-path", &[&format!("/{name}")]);
        let memory = root.at(&format!("secram@{:x}", map::SECURE_MEMORY));
        memory.texts("device_type", &["memory"]).wide("reg", &[map::SECURE_MEMORY, 0x0100_0000]);
        hide(memory);
    }
    let node = root.at(&format!("pl031@{:x}", map::CLOCK));
    node.texts("compatible", &["arm,pl031", "arm,primecell"]).wide("reg", &[map::CLOCK, 0x1000]).cells("interrupts", &[0, line::CLOCK, LEVEL]);
    node.cells("clocks", &[clock]).texts("clock-names", &["apb_pclk"]);
    pci(m, &mut h, &mut root, gic, messages);

    if !m.events {
        let pins = gpio(&mut root, &mut h, clock, map::PINS, line::PINS);
        root.at("gpio-keys").texts("compatible", &["gpio-keys"]);
        root.at("gpio-keys").at("poweroff").texts("label", &["GPIO Key Poweroff"]).cells("linux,code", &[POWER_KEY]).cells("gpios", &[pins, 3, 0]);
    }
    if m.secure {
        let pins = gpio(&mut root, &mut h, clock, map::SECURE_PINS, 0);
        hide(root.at(&format!("pl061@{:x}", map::SECURE_PINS)));
        for (name, pin) in [("gpio-poweroff", 0), ("gpio-restart", 1)] {
            hide(root.at(name).texts("compatible", &[name]).cells("gpios", &[pins, pin, 0]));
        }
    }
    for n in (0..map::VIRTIO_COUNT).rev() {
        let at = map::VIRTIO + u64::from(n) * map::VIRTIO_EACH;
        let node = root.at(&format!("virtio_mmio@{at:x}"));
        node.texts("compatible", &["virtio,mmio"]).wide("reg", &[at, map::VIRTIO_EACH]).cells("interrupts", &[0, line::VIRTIO + n, EDGE]).mark("dma-coherent");
    }
    root.at(&format!("fw-cfg@{:x}", map::FW_CFG)).texts("compatible", &["qemu,fw-cfg-mmio"]).wide("reg", &[map::FW_CFG, 0x18]).mark("dma-coherent");
    let bus = root.at(&format!("platform-bus@{:x}", map::PLATFORM));
    bus.texts("compatible", &["qemu,platform", "simple-bus"]).cells("#size-cells", &[1]).cells("#address-cells", &[1]);
    bus.cells("ranges", &[0, 0, map::PLATFORM as u32, map::PLATFORM_SIZE as u32]).cells("interrupt-parent", &[gic]);
    for (span, of) in &m.memory {
        let node = root.at(&format!("memory@{:x}", span.first));
        node.texts("device_type", &["memory"]).wide("reg", &[span.first, span.len()]);
        if let Some(of) = of {
            node.cells("numa-node-id", &[*of]);
        }
    }
    if let Some(start) = &m.start {
        let chosen = root.at("chosen");
        if !start.line.is_empty() {
            chosen.texts("bootargs", &[&start.line]);
        }
        if let Some(initrd) = start.initrd {
            chosen.wide("linux,initrd-start", &[initrd.first]).wide("linux,initrd-end", &[initrd.last.saturating_add(1)]);
        }
    }
    if let Some(calls) = m.calls.filter(|_| !m.untold) {
        psci(root.at("psci"), calls, m.wide);
    }
    root.tree()
}

/// How the processors are turned on and off.
fn psci(node: &mut Node, calls: Calls, wide: bool) {
    // The functions with addresses have another number in 64 bits.
    let wide = if wide { 0x4000_0000 } else { 0 };
    node.texts("compatible", &["arm,psci-1.0", "arm,psci-0.2", "arm,psci"]).texts("method", &[if calls == Calls::Hvc { "hvc" } else { "smc" }]);
    for (name, number) in [("cpu_suspend", 0x8400_0001 | wide), ("cpu_off", 0x8400_0002), ("cpu_on", 0x8400_0003 | wide), ("migrate", 0x8400_0005 | wide)] {
        node.cells(name, &[number]);
    }
}

/// The tree that a person gives (`-dtb`), with the memory of this machine, what its kernel is told, and how its processors are turned on.
pub fn given(file: &[u8], m: &Virt) -> Result<Vec<u8>, String> {
    let mut given = Given::read(file)?;
    given.memory(&m.memory)?;
    if let Some(start) = &m.start {
        given.chosen(&start.line, start.initrd)?;
    }
    if let Some(calls) = m.calls.filter(|_| !m.untold) {
        psci(given.again("psci"), calls, m.wide);
    }
    Ok(given.tree())
}

fn processors(m: &Virt, h: &mut Handles, cpus: &mut Node) {
    let long = m.cores.iter().any(|c| c.affinity >> 32 != 0);
    cpus.cells("#address-cells", &[1 + u32::from(long)]).cells("#size-cells", &[0]);
    let mut handles = vec![0; m.cores.len()];
    // From the last one, so that the first one is found first.
    for (n, c) in m.cores.iter().enumerate().rev() {
        let node = cpus.at(&format!("cpu@{n}"));
        node.texts("device_type", &["cpu"]).texts("compatible", &[&m.model]);
        if m.calls.is_some() && m.cores.len() > 1 {
            node.texts("enable-method", &["psci"]);
        }
        if long {
            node.wide("reg", &[c.affinity]);
        } else {
            node.cells("reg", &[c.affinity as u32]);
        }
        if let Some(of) = c.node {
            node.cells("numa-node-id", &[of]);
        }
        if m.topology {
            handles[n] = h.next();
            node.cells("phandle", &[handles[n]]);
        }
    }
    if !m.topology {
        return;
    }
    let threads = m.cores.iter().any(|c| c.place[3] > 0);
    let places = cpus.at("cpu-map");
    for (c, handle) in m.cores.iter().zip(&handles).rev() {
        let [socket, cluster, core, thread] = c.place;
        let mut at = places.at(&format!("socket{socket}")).at(&format!("cluster{cluster}")).at(&format!("core{core}"));
        if threads {
            at = at.at(&format!("thread{thread}"));
        }
        at.cells("cpu", &[*handle]);
    }
}

/// The handles of the controller and of who takes its messages.
fn interrupts(m: &Virt, h: &mut Handles, root: &mut Node) -> (u32, Option<u32>) {
    let gic = root.at(&format!("intc@{:x}", map::DISTRIBUTOR));
    gic.cells("#interrupt-cells", &[3]).mark("interrupt-controller").cells("#address-cells", &[2]).cells("#size-cells", &[2]).mark("ranges");
    let mut places = vec![map::DISTRIBUTOR, 0x1_0000];
    match &m.gic {
        Gic::V2 { .. } => {
            gic.texts("compatible", &["arm,cortex-a15-gic"]);
            places.extend([map::GIC_CPU, 0x1_0000]);
            if m.hypervisor {
                places.extend([map::GIC_HYP, 0x1_0000, map::GIC_VIRTUAL, 0x1_0000]);
            }
        }
        Gic::V3 { redistributors, .. } => {
            gic.texts("compatible", &["arm,gic-v3"]).cells("#redistributor-regions", &[redistributors.len() as u32]);
            places.extend(redistributors.iter().flat_map(|r| [r.first, r.len()]));
        }
    }
    gic.wide("reg", &places);
    if m.hypervisor {
        gic.cells("interrupts", &[OF_EACH, 9, LEVEL]);
    }
    let handle = h.next();
    gic.cells("phandle", &[handle]);
    let messages = match m.gic {
        Gic::V3 { its: true, .. } => {
            let node = gic.at(&format!("its@{:x}", map::ITS));
            node.texts("compatible", &["arm,gic-v3-its"]).mark("msi-controller").cells("#msi-cells", &[1]).wide("reg", &[map::ITS, 0x2_0000]);
            node
        }
        Gic::V2 { messages: true } => {
            let node = gic.at(&format!("v2m@{:x}", map::GIC_MESSAGES));
            node.texts("compatible", &["arm,gic-v2m-frame"]).mark("msi-controller").wide("reg", &[map::GIC_MESSAGES, 0x1000]);
            node
        }
        _ => return (handle, None),
    };
    let to = h.next();
    messages.cells("phandle", &[to]);
    (handle, Some(to))
}

fn serial(root: &mut Node, clock: u32, at: u64, irq: u32, alias: &'static str) {
    let name = format!("pl011@{at:x}");
    root.at("aliases").texts(alias, &[&format!("/{name}")]);
    let node = root.at(&name);
    node.texts("compatible", &["arm,pl011", "arm,primecell"]).wide("reg", &[at, 0x1000]).cells("interrupts", &[0, irq, LEVEL]);
    node.cells("clocks", &[clock, clock]).texts("clock-names", &["uartclk", "apb_pclk"]);
}

fn gpio(root: &mut Node, h: &mut Handles, clock: u32, at: u64, irq: u32) -> u32 {
    let handle = h.next();
    let node = root.at(&format!("pl061@{at:x}"));
    node.wide("reg", &[at, 0x1000]).texts("compatible", &["arm,pl061", "arm,primecell"]).cells("#gpio-cells", &[2]).mark("gpio-controller");
    node.cells("interrupts", &[0, irq, LEVEL]).cells("clocks", &[clock]).texts("clock-names", &["apb_pclk"]).cells("phandle", &[handle]);
    handle
}

fn pci(m: &Virt, h: &mut Handles, root: &mut Node, gic: u32, messages: Option<u32>) {
    let split = |n: u64| [(n >> 32) as u32, n as u32];
    let node = root.at(&format!("pcie@{:x}", map::PCI_MEMORY));
    node.texts("compatible", &["pci-host-ecam-generic"]).texts("device_type", &["pci"]).cells("#address-cells", &[3]).cells("#size-cells", &[2]);
    let buses = (m.config.len() >> 20).clamp(1, 256) as u32;
    node.cells("linux,pci-domain", &[0]).cells("bus-range", &[0, buses - 1]).mark("dma-coherent");
    if let Some(to) = messages {
        node.cells("msi-map", &[0, to, 0, 0x1_0000]);
    }
    node.wide("reg", &[m.config.first, m.config.len()]);
    let mut ranges = Vec::new();
    // Its kind (ports, memory of 32 bits, memory of 64), its address there, that of the processor, and how much.
    let mut range = |kind: u32, there: u64, here: u64, len: u64| {
        ranges.push(kind);
        ranges.extend([there, here, len].iter().flat_map(|n| split(*n)));
    };
    range(0x0100_0000, 0, map::PCI_PORTS, 0x1_0000);
    range(0x0200_0000, map::PCI_MEMORY, map::PCI_MEMORY, map::PCI_MEMORY_SIZE);
    if let Some(high) = m.high {
        range(0x0300_0000, high.first, high.first, high.len());
    }
    node.cells("ranges", &ranges).cells("#interrupt-cells", &[1]);
    let lines = (0..4u32).flat_map(|slot| (0..4u32).flat_map(move |pin| [slot << 11, 0, 0, pin + 1, gic, 0, 0, 0, line::PCI + (slot + pin) % 4, LEVEL]));
    node.cells("interrupt-map", &lines.collect::<Vec<_>>()).cells("interrupt-map-mask", &[3 << 11, 0, 0, 7]);
    if m.smmu {
        let handle = h.next();
        if m.guarded.iter().any(|g| g.0 == 0) {
            node.cells("iommu-map", &[0, handle, 0, 0x1_0000]);
        }
        let smmu = root.at(&format!("smmuv3@{:x}", map::SMMU));
        smmu.texts("compatible", &["arm,smmu-v3"]).wide("reg", &[map::SMMU, 0x2_0000]);
        smmu.cells("interrupts", &(0..4).flat_map(|n| [0, line::SMMU + n, EDGE]).collect::<Vec<_>>()).texts("interrupt-names", &["eventq", "priq", "cmdq-sync", "gerror"]);
        smmu.mark("dma-coherent").cells("#iommu-cells", &[1]).cells("phandle", &[handle]);
    }
    if let Some(id) = m.iommu.map(u32::from) {
        // All go by it but itself.
        let handle = h.next();
        let mut maps = if id > 0 { vec![0, handle, 0, id] } else { Vec::new() };
        maps.extend([id + 1, handle, id + 1, 0xffff - id]);
        let node = root.at(&format!("pcie@{:x}", map::PCI_MEMORY));
        node.cells("iommu-map", &maps);
        let own = node.at(&format!("virtio_iommu@{:x},{:x}", id >> 3 & 31, id & 7));
        own.texts("compatible", &["virtio,pci-iommu", "pci1af4,1057"]).cells("reg", &[id << 8, 0, 0, 0, 0]).cells("#iommu-cells", &[1]).cells("phandle", &[handle]);
    }
}
