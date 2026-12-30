// Spec: docs/engine-specs/riscv-virt.md
// Public: Devicetree Specification 0.4; The RISC-V Advanced Interrupt Architecture 1.0; the bindings of device tree of RISC-V, of PCI and of syscon
//! What `virt` of RISC-V says of itself, in its tree of devices.
use crate::fdt::{Given, Node};
use crate::machine::Span;

/// Where each thing is, and how long.
pub mod map {
    pub const START: (u64, u64) = (0x1000, 0xf000);
    pub const TEST: u64 = 0x10_0000;
    pub const CLOCK: u64 = 0x10_1000;
    pub const TIMER: (u64, u64) = (0x200_0000, 0x1_0000);
    /// The part of `TIMER` where the timer is, if there are software interrupts before it; and how long one is by itself.
    pub const TIMER_AFTER: u64 = 0x4000;
    pub const TIMER_ALONE: u64 = 0x8000;
    /// Where the count is after the times of each processor.
    pub const COUNT: u64 = 0x7ff8;
    pub const SOFTWARE: (u64, u64) = (0x2f0_0000, 0x4000);
    pub const PORTS: (u64, u64) = (0x300_0000, 0x1_0000);
    pub const IOMMU: u64 = 0x301_0000;
    pub const PLATFORM: (u64, u64) = (0x400_0000, 0x200_0000);
    pub const PLIC: (u64, u64) = (0xc00_0000, 0x60_0000);
    pub const APLIC: [u64; 2] = [0xc00_0000, 0xd00_0000];
    pub const APLIC_LEN: u64 = 0x8000;
    pub const SERIAL: u64 = 0x1000_0000;
    pub const VIRTIO: (u64, u64) = (0x1000_1000, 0x1000);
    pub const VIRTIO_COUNT: u32 = 8;
    pub const FW_CFG: u64 = 0x1010_0000;
    pub const FLASH: (u64, u64) = (0x2000_0000, 0x200_0000);
    /// Of machine and of supervisor, and how far one group of processors is from the next one.
    pub const MESSAGES: [u64; 2] = [0x2400_0000, 0x2800_0000];
    pub const MESSAGES_STEP: u64 = 0x100_0000;
    pub const CONFIG: (u64, u64) = (0x3000_0000, 0x1000_0000);
    pub const PCI: (u64, u64) = (0x4000_0000, 0x4000_0000);
    pub const MEMORY: u64 = 0x8000_0000;
}
/// The inputs of the interrupt controller.
pub mod irq {
    pub const VIRTIO: u16 = 1;
    pub const SERIAL: u16 = 10;
    pub const CLOCK: u16 = 11;
    pub const PCI: u16 = 32;
    pub const IOMMU: u16 = 36;
    /// Of those that are added without a bus, up to the last one.
    pub const PLATFORM: u16 = 64;
    /// With number 0, that is of nobody.
    pub const ALL: u16 = 96;
}
/// The interrupts of a processor, of machine and of supervisor.
const SOFTWARE: [u32; 2] = [3, 1];
const TIMER: u32 = 7;
const OUTSIDE: [u32; 2] = [11, 9];
/// How many numbers of messages each processor has.
pub const NUMBERS: u16 = 255;
/// How many times each second the count goes up.
pub const COUNTS: u32 = 10_000_000;
/// That of the port, by 16.
pub const SERIAL_CLOCK: u32 = 3_686_400;

/// Processors that are together: each group has its own controller of interrupts and its timers.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Group {
    pub first: u32,
    pub harts: u16,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Controller {
    Plic,
    Aplic,
    /// With messages, and for how many guests of its own each processor has files.
    Messages {
        guests: u16,
    },
}

/// What the processors are, as a guest is told.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Model {
    /// They have 64 bits.
    pub wide: bool,
    /// The names of all that it has after the base, that is `i`, in their order.
    pub extensions: Vec<&'static str>,
    /// How it finds the memory of a program: `sv57`.
    pub pages: Option<&'static str>,
    /// How many bytes the instructions of the caches take at once: to keep, to clean and to bring.
    pub blocks: [Option<u32>; 3],
}

impl Model {
    /// Its base and all that it has, in one word: `rv64imac_zicsr`.
    pub fn name(&self) -> String {
        let (letters, names): (Vec<&str>, Vec<&str>) = self.extensions.iter().copied().partition(|e: &&str| e.len() == 1);
        names.iter().fold(format!("{}{}", self.base(), letters.concat()), |all, name| all + "_" + name)
    }
    fn base(&self) -> &'static str {
        if self.wide { "rv64i" } else { "rv32i" }
    }
}

pub struct Virt<'a> {
    pub model: Model,
    pub groups: Vec<Group>,
    pub controller: Controller,
    /// The software interrupts and the timer are told each one by itself.
    pub aclint: bool,
    pub memory: Vec<Span>,
    /// Each group and each piece of memory is told to be of the node with its number.
    pub nodes: bool,
    /// From each node to each one, row by row; or nothing if nobody said it.
    pub distances: Vec<u8>,
    /// The memory of PCI over the one of the machine.
    pub high: Span,
    /// There is an IOMMU for the cards.
    pub iommu: bool,
    /// The order with which a kernel is started, if there is one, and its first disk.
    pub order: Option<&'a str>,
    pub disk: Option<Span>,
    pub random: [u8; 32],
}

const IOMMU: u32 = 0x8000;
const LEVEL: u32 = 4;
const EDGE: u32 = 1;

struct Handles(u32);
impl Handles {
    fn next(&mut self) -> u32 {
        self.0 += 1;
        self.0
    }
}

/// The controller to which something is joined: its handle, and whether it wants to know how each line is.
#[derive(Clone, Copy)]
struct To {
    handle: u32,
    kinds: bool,
}
impl To {
    fn cells(self, line: u16, kind: u32) -> Vec<u32> {
        if self.kinds { vec![line.into(), kind] } else { vec![line.into()] }
    }
    fn joined(self, node: &mut Node, line: u16) {
        node.cells("interrupt-parent", &[self.handle]).cells("interrupts", &self.cells(line, LEVEL));
    }
}

/// How many bits tell `count` things apart.
pub(crate) fn bits(count: u64) -> u32 {
    count.max(1).next_power_of_two().trailing_zeros()
}

/// The tree that a person gives (`-dtb`), with what its kernel is told. The rest is as they wrote it, also the memory.
pub fn given(file: &[u8], m: &Virt) -> Result<Vec<u8>, String> {
    Ok(Given::read(file)?.chosen(m.order.unwrap_or_default(), m.disk)?.tree())
}

/// The device tree of the machine, as its guest finds it.
pub fn tree(m: &Virt) -> Vec<u8> {
    let mut h = Handles(0);
    let mut root = Node::new("");
    root.texts("model", &["riscv-virtio,qemu"]).texts("compatible", &["riscv-virtio"]).cells("#size-cells", &[2]).cells("#address-cells", &[2]);
    root.at("soc").mark("ranges").texts("compatible", &["simple-bus"]).cells("#size-cells", &[2]).cells("#address-cells", &[2]);
    let port = format!("/soc/serial@{:x}", map::SERIAL);
    let chosen = root.at("chosen");
    chosen.bytes("rng-seed", m.random.to_vec()).texts("stdout-path", &[&port]);
    if let Some(order) = m.order.filter(|o| !o.is_empty()) {
        chosen.texts("bootargs", &[order]);
    }
    if let Some(disk) = m.disk {
        chosen.wide("linux,initrd-start", &[disk.first]).wide("linux,initrd-end", &[disk.last.saturating_add(1)]);
    }
    root.at("aliases").texts("serial0", &[&port]);
    let (flash, len) = map::FLASH;
    root.at(&format!("flash@{flash:x}")).texts("compatible", &["cfi-flash"]).wide("reg", &[flash, len, flash + len, len]).cells("bank-width", &[4]);
    root.at(&format!("fw-cfg@{:x}", map::FW_CFG)).texts("compatible", &["qemu,fw-cfg-mmio"]).wide("reg", &[map::FW_CFG, 0x18]).mark("dma-coherent");
    // The counters, from the third on, that count each event: the two that have one of their own, and those of the caches of pages.
    let counts = [(1, 0x7_fff9), (2, 0x7_fffc), (0x1_0019, 0x7_fff8), (0x1_001b, 0x7_fff8), (0x1_0021, 0x7_fff8)];
    root.at("pmu").texts("compatible", &["riscv,pmu"]).cells("riscv,event-to-mhpmcounters", &counts.into_iter().flat_map(|(event, by)| [event, event, by]).collect::<Vec<_>>());

    let harts = processors(m, &mut h, root.at("cpus"));
    for (n, span) in m.memory.iter().enumerate().rev() {
        let node = root.at(&format!("memory@{:x}", span.first));
        node.wide("reg", &[span.first, span.len()]).texts("device_type", &["memory"]);
        if m.nodes {
            node.cells("numa-node-id", &[n as u32]);
        }
    }
    if !m.distances.is_empty() {
        let count = m.distances.len().isqrt().max(1);
        let rows = m.distances.iter().enumerate().flat_map(|(n, d)| [(n / count) as u32, (n % count) as u32, u32::from(*d)]);
        root.at("distance-map").texts("compatible", &["numa-distance-map-v1"]).cells("distance-matrix", &rows.collect::<Vec<_>>());
    }
    let soc = root.at("soc");
    let pci = format!("pci@{:x}", map::CONFIG.0);
    // It is the first one, so that it is found the last one.
    soc.at(&pci);
    timers(m, &harts, soc);
    let (inputs, messages) = controllers(m, &harts, &mut h, soc);
    let input = |n: usize| inputs.get(n).or(inputs.last()).copied().unwrap_or(To { handle: 0, kinds: false });
    let (slow, virtio) = (input(0), input(1));
    cards(m, soc.at(&pci), input(2), messages);
    for n in 0..map::VIRTIO_COUNT {
        let at = map::VIRTIO.0 + map::VIRTIO.1 * u64::from(n);
        let node = soc.at(&format!("virtio_mmio@{at:x}"));
        node.texts("compatible", &["virtio,mmio"]).wide("reg", &[at, map::VIRTIO.1]);
        virtio.joined(node, irq::VIRTIO + n as u16);
    }
    if m.iommu {
        let node = soc.at(&format!("iommu@{:x}", map::IOMMU));
        node.texts("compatible", &["riscv,iommu"]).cells("#iommu-cells", &[1]).cells("phandle", &[IOMMU]).wide("reg", &[map::IOMMU, 0x1000]);
        node.cells("interrupt-parent", &[slow.handle]).cells("interrupts", &(irq::IOMMU..irq::IOMMU + 4).flat_map(|n| slow.cells(n, EDGE)).collect::<Vec<_>>());
        if let Some(to) = messages {
            node.cells("msi-parent", &[to]);
        }
    }
    let test = h.next();
    soc.at(&format!("test@{:x}", map::TEST)).texts("compatible", &["sifive,test1", "sifive,test0", "syscon"]).wide("reg", &[map::TEST, 0x1000]).cells("phandle", &[test]);
    let node = soc.at(&format!("serial@{:x}", map::SERIAL));
    node.texts("compatible", &["ns16550a"]).wide("reg", &[map::SERIAL, 0x100]).cells("clock-frequency", &[SERIAL_CLOCK]);
    slow.joined(node, irq::SERIAL);
    let node = soc.at(&format!("rtc@{:x}", map::CLOCK));
    node.texts("compatible", &["google,goldfish-rtc"]).wide("reg", &[map::CLOCK, 0x1000]);
    slow.joined(node, irq::CLOCK);

    let (at, len) = map::PLATFORM;
    let bus = root.at(&format!("platform-bus@{at:x}"));
    bus.texts("compatible", &["qemu,platform", "simple-bus"]).cells("#size-cells", &[1]).cells("#address-cells", &[1]);
    bus.cells("ranges", &[0, 0, at as u32, len as u32]).cells("interrupt-parent", &[slow.handle]);
    for (name, says, value) in [("reboot", "syscon-reboot", 0x7777), ("poweroff", "syscon-poweroff", 0x5555)] {
        root.at(name).texts("compatible", &[says]).cells("regmap", &[test]).cells("offset", &[0]).cells("value", &[value]);
    }
    root.tree()
}

/// Gives the handle of what each processor listens with, in each group.
fn processors(m: &Virt, h: &mut Handles, cpus: &mut Node) -> Vec<Vec<u32>> {
    cpus.cells("timebase-frequency", &[COUNTS]).cells("#size-cells", &[0]).cells("#address-cells", &[1]);
    let all = m.model.name();
    let each: Vec<&str> = ["i"].into_iter().chain(m.model.extensions.iter().copied()).collect();
    cpus.at("cpu-map");
    let mut harts = vec![Vec::new(); m.groups.len()];
    // From the last one, so that the first one is found first.
    for (n, g) in m.groups.iter().enumerate().rev() {
        for core in (0..g.harts).rev() {
            let (cpu, enters) = (h.next(), h.next());
            let hart = g.first + u32::from(core);
            let node = cpus.at(&format!("cpu@{hart:x}"));
            if let Some(pages) = m.model.pages {
                node.texts("mmu-type", &[&format!("riscv,{pages}")]);
            }
            node.texts("riscv,isa", &[&all]).texts("riscv,isa-base", &[m.model.base()]).texts("riscv,isa-extensions", &each);
            for (name, len) in ["riscv,cbom-block-size", "riscv,cboz-block-size", "riscv,cbop-block-size"].into_iter().zip(m.model.blocks) {
                if let Some(len) = len {
                    node.cells(name, &[len]);
                }
            }
            node.texts("compatible", &["riscv"]).texts("status", &["okay"]).cells("reg", &[hart]).texts("device_type", &["cpu"]);
            of_node(m, n, node);
            node.cells("phandle", &[cpu]);
            node.at("interrupt-controller").cells("phandle", &[enters]).texts("compatible", &["riscv,cpu-intc"]).mark("interrupt-controller").cells("#interrupt-cells", &[1]);
            cpus.at("cpu-map").at(&format!("cluster{n}")).at(&format!("core{core}")).cells("cpu", &[cpu]);
            harts[n].insert(0, enters);
        }
    }
    harts
}

fn of_node(m: &Virt, group: usize, node: &mut Node) {
    if m.nodes {
        node.cells("numa-node-id", &[group as u32]);
    }
}
/// Each processor of a group, with those of its interrupts.
fn to_each(harts: &[u32], lines: &[u32]) -> Vec<u32> {
    harts.iter().flat_map(|h| lines.iter().flat_map(|line| [*h, *line])).collect()
}

fn timers(m: &Virt, harts: &[Vec<u32>], soc: &mut Node) {
    let alone = m.aclint && matches!(m.controller, Controller::Messages { .. });
    for (n, own) in harts.iter().enumerate().rev() {
        let number = n as u64;
        if !m.aclint {
            let at = map::TIMER.0 + number * map::TIMER.1;
            let node = soc.at(&format!("clint@{at:x}"));
            node.texts("compatible", &["sifive,clint0", "riscv,clint0"]).wide("reg", &[at, map::TIMER.1]).cells("interrupts-extended", &to_each(own, &[SOFTWARE[0], TIMER]));
            of_node(m, n, node);
            continue;
        }
        let software = |soc: &mut Node, name: &str, at: u64, line: u32| {
            let node = soc.at(&format!("{name}@{at:x}"));
            node.texts("compatible", &[&format!("riscv,aclint-{name}")]).wide("reg", &[at, 0x4000]).cells("interrupts-extended", &to_each(own, &[line]));
            node.mark("interrupt-controller").cells("#interrupt-cells", &[0]);
            of_node(m, n, node);
        };
        let (at, end) = if alone {
            let at = map::TIMER.0 + number * map::TIMER_ALONE;
            (at, at + map::TIMER_ALONE)
        } else {
            let at = map::TIMER.0 + number * map::TIMER.1;
            software(soc, "mswi", at, SOFTWARE[0]);
            (at + map::TIMER_AFTER, at + map::TIMER.1)
        };
        let count = at + map::COUNT;
        let node = soc.at(&format!("mtimer@{at:x}"));
        node.texts("compatible", &["riscv,aclint-mtimer"]).wide("reg", &[count, end - count, at, map::COUNT]).cells("interrupts-extended", &to_each(own, &[TIMER]));
        of_node(m, n, node);
        if !alone {
            software(soc, "sswi", map::SOFTWARE.0 + number * map::SOFTWARE.1, SOFTWARE[1]);
        }
    }
}

/// How far the files of supervisor of a processor are from those of the next one: its own and one for each guest, up to a power of 2.
pub fn files_len(guests: u16) -> u64 {
    0x1000 * u64::from((guests + 1).next_power_of_two())
}

/// To which one each group is joined, and who takes the messages of the cards.
fn controllers(m: &Virt, harts: &[Vec<u32>], h: &mut Handles, soc: &mut Node) -> (Vec<To>, Option<u32>) {
    let mut inputs = vec![To { handle: 0, kinds: true }; harts.len()];
    if m.controller == Controller::Plic {
        for (n, own) in harts.iter().enumerate().rev() {
            let at = map::PLIC.0 + n as u64 * map::PLIC.1;
            let node = soc.at(&format!("plic@{at:x}"));
            node.cells("#interrupt-cells", &[1]).cells("#address-cells", &[0]).texts("compatible", &["sifive,plic-1.0.0", "riscv,plic0"]).mark("interrupt-controller");
            node.cells("interrupts-extended", &to_each(own, &OUTSIDE)).wide("reg", &[at, map::PLIC.1]).cells("riscv,ndev", &[u32::from(irq::ALL) - 1]);
            of_node(m, n, node);
            inputs[n] = To { handle: h.next(), kinds: false };
            node.cells("phandle", &[inputs[n].handle]);
        }
        return (inputs, None);
    }
    let mut messages = None;
    if let Controller::Messages { guests } = m.controller {
        let most = m.groups.iter().map(|g| u64::from(g.harts)).max().unwrap_or(1);
        messages = Some([0, 1].map(|level| {
            let each = if level == 0 { 0x1000 } else { files_len(guests) };
            let first = map::MESSAGES[level];
            let node = soc.at(&format!("interrupt-controller@{first:x}"));
            node.texts("compatible", &["qemu,imsics", "riscv,imsics"]).cells("#interrupt-cells", &[0]).mark("interrupt-controller").mark("msi-controller");
            node.cells("interrupts-extended", &harts.iter().flat_map(|own| to_each(own, &[OUTSIDE[level]])).collect::<Vec<_>>());
            node.wide("reg", &(0..).zip(&m.groups).flat_map(|(n, g)| [first + n * map::MESSAGES_STEP, u64::from(g.harts) * each]).collect::<Vec<_>>());
            node.cells("riscv,num-ids", &[NUMBERS.into()]);
            if level == 1 && guests > 0 {
                node.cells("riscv,guest-index-bits", &[bits(u64::from(guests) + 1)]);
            }
            if m.groups.len() > 1 {
                node.cells("riscv,hart-index-bits", &[bits(most)]).cells("riscv,group-index-bits", &[bits(m.groups.len() as u64)]);
                node.cells("riscv,group-index-shift", &[map::MESSAGES_STEP.trailing_zeros()]);
            }
            let handle = h.next();
            node.cells("phandle", &[handle]);
            handle
        }));
    }
    for (n, own) in harts.iter().enumerate().rev() {
        let handles = [h.next(), h.next()];
        for level in [0, 1] {
            let at = map::APLIC[level] + n as u64 * map::APLIC_LEN;
            let node = soc.at(&format!("interrupt-controller@{at:x}"));
            node.texts("compatible", &["qemu,aplic", "riscv,aplic"]).cells("#address-cells", &[0]).cells("#interrupt-cells", &[2]).mark("interrupt-controller");
            match messages {
                Some(to) => node.cells("msi-parent", &[to[level]]),
                None => node.cells("interrupts-extended", &to_each(own, &[OUTSIDE[level]])),
            };
            node.wide("reg", &[at, map::APLIC_LEN]).cells("riscv,num-sources", &[irq::ALL.into()]);
            if level == 0 {
                // What it gives to the one of supervisor: all. The second name is that of the first drafts.
                let given = [handles[1], 1, irq::ALL.into()];
                node.cells("riscv,children", &[handles[1]]).cells("riscv,delegation", &given).cells("riscv,delegate", &given);
            }
            of_node(m, n, node);
            node.cells("phandle", &[handles[level]]);
        }
        inputs[n].handle = handles[1];
    }
    (inputs, messages.map(|m| m[1]))
}

/// PCI.
fn cards(m: &Virt, node: &mut Node, to: To, messages: Option<u32>) {
    let split = |n: u64| [(n >> 32) as u32, n as u32];
    node.cells("#address-cells", &[3]).cells("#interrupt-cells", &[1]).cells("#size-cells", &[2]).texts("compatible", &["pci-host-ecam-generic"]).texts("device_type", &["pci"]);
    node.cells("linux,pci-domain", &[0]).cells("bus-range", &[0, 255]).mark("dma-coherent");
    if let Some(messages) = messages {
        node.cells("msi-parent", &[messages]);
    }
    node.wide("reg", &[map::CONFIG.0, map::CONFIG.1]);
    // Its kind (ports, memory of 32 bits, memory of 64), its address there, that of the processor, and how much.
    let ranges = [(0x0100_0000, 0, map::PORTS.0, map::PORTS.1), (0x0200_0000, map::PCI.0, map::PCI.0, map::PCI.1), (0x0300_0000, m.high.first, m.high.first, m.high.len())];
    node.cells("ranges", &ranges.iter().flat_map(|(kind, there, here, len)| [*kind].into_iter().chain([*there, *here, *len].into_iter().flat_map(split))).collect::<Vec<_>>());
    if m.iommu {
        node.cells("iommu-map", &[0, IOMMU, 0, 0x1_0000]);
    }
    let lines = (0..4u16).flat_map(|slot| {
        (0..4u16).flat_map(move |pin| {
            let mut row = vec![u32::from(slot) << 11, 0, 0, u32::from(pin) + 1, to.handle];
            row.extend(to.cells(irq::PCI + (slot + pin) % 4, LEVEL));
            row
        })
    });
    node.cells("interrupt-map", &lines.collect::<Vec<_>>()).cells("interrupt-map-mask", &[3 << 11, 0, 0, 7]);
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[rustfmt::skip]
    const RV64: [&str; 45] = [
        "m", "a", "f", "d", "c", "h", "zic64b", "zicbom", "zicbop", "zicboz", "ziccamoa", "ziccif", "zicclsm", "ziccrse", "zicntr", "zicsr", "zifencei", "zihintntl", "zihintpause", "zihpm", "zmmul", "za64rs", "zaamo", "zalrsc", "zawrs",
        "zfa", "zca", "zcd", "zba", "zbb", "zbc", "zbs", "shcounterenw", "shgatpa", "shtvala", "shvsatpa", "shvstvala", "shvstvecd", "ssccptr", "sscounterenw", "sstc", "sstvala", "sstvecd", "ssu64xl", "svadu",
    ];

    /// What a tree says, without the order of the names of its properties, that nobody sees.
    fn said(tree: &[u8]) -> Vec<u8> {
        let word = |at: usize| u32::from_be_bytes(tree[at..at + 4].try_into().unwrap()) as usize;
        let text = |at: usize| tree[at..].split_inclusive(|b| *b == 0).next().unwrap();
        let (mut at, names, mut out) = (word(8), word(12), Vec::new());
        loop {
            match word(at) {
                1 => {
                    let name = text(at + 4);
                    out.extend([b"{", name].concat());
                    at = (at + 4 + name.len()).next_multiple_of(4);
                }
                3 => {
                    let len = word(at + 4);
                    out.extend([b"=", text(names + word(at + 8)), &tree[at + 12..at + 12 + len]].concat());
                    at = (at + 12 + len).next_multiple_of(4);
                }
                9 => return out,
                _ => {
                    out.push(b'}');
                    at += 4;
                }
            }
        }
    }

    /// Asked of the original, of 10.0.16: how long its tree is, and the sum of what it says.
    #[rustfmt::skip]
    pub const CASES: [(&str, usize, u64); 11] = [
        ("64 plain", 4996, 0x2b51740c2b7bff54),
        ("64 m3g", 4996, 0xffbe2328f2f0cb6c),
        ("64 smp4", 7996, 0x4e1fdc6cbf2dd855),
        ("64 aclint", 5260, 0xfbb8d0a1b9d6c1ec),
        ("64 aplic", 5418, 0x5053ae5de76d5d6b),
        ("64 tests", 5890, 0xde32e80e5af0fb44),
        ("64 guests", 6953, 0xaf71df78cae2022a),
        ("64 numa", 8549, 0x3f60fe05b2584d94),
        ("64 numa-msi", 10000, 0x054233ca1061de78),
        ("32 plain", 5004, 0x228db23139ec3fa5),
        ("32 m3g", 5004, 0x1247cac1cd5abc2d),
    ];

    /// The machine of one of those.
    pub fn machine(case: &str) -> Virt<'static> {
        const M: u64 = 1 << 20;
        let (bits, name) = case.split_once(' ').unwrap();
        let wide = bits == "64";
        let mut extensions = RV64.to_vec();
        extensions.push("svvptc");
        if !wide {
            extensions.insert(27, "zcf");
        }
        let messages = matches!(name, "tests" | "guests" | "numa-msi");
        if messages {
            extensions.splice(38..38, ["smaia", "ssaia"]);
        }
        let nodes = name.starts_with("numa");
        let memory = if name == "m3g" { 3072 * M } else { 128 * M };
        Virt {
            model: Model { wide, extensions, pages: Some(if wide { "sv57" } else { "sv32" }), blocks: [Some(64); 3] },
            groups: match name {
                "smp4" => vec![Group { first: 0, harts: 4 }],
                "guests" => vec![Group { first: 0, harts: 2 }],
                _ if nodes => vec![Group { first: 0, harts: 2 }, Group { first: 2, harts: 2 }],
                _ => vec![Group { first: 0, harts: 1 }],
            },
            controller: match name {
                "aplic" => Controller::Aplic,
                "guests" => Controller::Messages { guests: 3 },
                _ if messages => Controller::Messages { guests: 0 },
                _ => Controller::Plic,
            },
            aclint: matches!(name, "tests" | "aclint" | "numa-msi"),
            memory: (0..1 + u64::from(nodes)).filter_map(|n| Span::of(map::MEMORY + n * memory, memory)).collect(),
            nodes,
            distances: Vec::new(),
            high: if wide { Span { first: 16 << 30, last: (32 << 30) - 1 } } else { Span { first: 12 << 30, last: (16 << 30) - 1 } },
            iommu: false,
            order: None,
            disk: None,
            random: [0; 32],
        }
    }

    #[test]
    fn each_tree_is_that_of_the_original() {
        let mut bad = Vec::new();
        for (case, len, sum) in CASES {
            let ours = tree(&machine(case));
            let ours_said = said(&ours);
            let of = ours_said.iter().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ u64::from(*b)).wrapping_mul(0x100_0000_01b3));
            if (ours.len(), of) != (len, sum) {
                bad.push(format!("{case}: {} and not {len}\n{}", ours.len(), String::from_utf8_lossy(&ours_said).escape_debug()));
            }
        }
        assert!(bad.is_empty(), "{}", bad.join("\n\n"));
    }

    #[test]
    fn a_kernel_and_an_iommu_are_told() {
        let model = Model { wide: true, extensions: vec!["m", "a", "zicsr"], pages: None, blocks: [None; 3] };
        let group = Group { first: 0, harts: 1 };
        let high = Span { first: 16 << 30, last: (32 << 30) - 1 };
        let disk = Some(Span { first: 0x8820_0000, last: 0x8820_0fff });
        let m = Virt { model, groups: vec![group], controller: Controller::Plic, aclint: false, memory: vec![], nodes: false, distances: vec![10, 20, 20, 10], high, iommu: true, order: Some("quiet"), disk, random: [7; 32] };
        let t = said(&tree(&m));
        let has = |what: &[u8]| t.windows(what.len()).any(|w| w == what);
        assert!(has(b"=bootargs\0quiet\0") && has(b"=linux,initrd-end\0\0\0\0\0\x88\x20\x10\0") && has(b"=riscv,isa\0rv64ima_zicsr\0"));
        assert!(has(b"{iommu@3010000\0") && has(b"=iommu-map\0\0\0\0\0\0\0\x80\0\0\0\0\0\0\x01\0\0") && !has(b"msi-parent") && !has(b"mmu-type"));
        // One cell for each line of a PLIC, that does not know their kinds.
        assert!(has(b"=interrupts\0\0\0\0\x24\0\0\0\x25\0\0\0\x26\0\0\0\x27="));
        assert!(has(b"=distance-matrix\0\0\0\0\0\0\0\0\0\0\0\0\x0a\0\0\0\0\0\0\0\x01"));
        assert_eq!([bits(1), bits(2), bits(3), bits(4), bits(0)], [0, 1, 2, 2, 0]);
        assert_eq!([0, 1, 3, 4, 7].map(files_len), [0x1000, 0x2000, 0x4000, 0x8000, 0x8000]);
    }
}
