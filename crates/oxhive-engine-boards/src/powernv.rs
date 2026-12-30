// Spec: docs/engine-specs/powernv-machine.md, docs/engine-specs/powernv-spi.md, docs/engine-specs/ppc64-first.md
// Public: OpenPOWER, the user's manuals of POWER8, POWER9 and POWER10
//! `powernv`: a server with a POWER8, POWER9 or POWER10 and nothing under its guest. Here are its processors, the inner registers of its chips and their controllers of I2C and of its serial buses.
use crate::board::{self, Board, Buses, Firmware, On, Processor, Value, Wanted};
use crate::small::Build;
use oxhive_engine_base::{Kind, Machine, Made, Opt, Options, Order, Part, Refused, Slot, Space};
use oxhive_engine_chips::csm04;
use oxhive_engine_chips::i2c::{pca9552::Pca9552, pca9554::Pca9554};
use oxhive_engine_chips::pnv_i2c::{self, PnvI2c};
use oxhive_engine_chips::pnv_spi::{self, PnvSpi};
use oxhive_engine_chips::pnv_xscom::{self, Model, PnvXscom};
use std::sync::Arc;

const HB: Opt = Opt { name: "hb-mode", kind: "yes", about: "the firmware is put where the first program of a real server would, and not at 0" };
const OPTIONS: [Opt; 3] = [
    HB,
    Opt { name: "big-core", kind: "yes", about: "two cores are seen as one, with the threads of both" },
    Opt { name: "lpar-per-core", kind: "yes", about: "the threads of a core are all of the same partition" },
];

const fn powernv(name: &'static str, on: &'static [On], models: &'static [&'static str], make: fn(&Wanted) -> Result<board::Made, Refused>) -> Board {
    Board { name, about: "", on, models, cpus: 2048, memory: 1 << 30, ram: Some("pnv.ram"), options: &OPTIONS, make, ..Board::PLAIN }
}
const fn on(cpu: &'static str) -> On {
    On { program: "ppc64", cpu, order: Order::Big, usual: false }
}
const ON_8: &[On] = &[on("power8_v2.0-powerpc64-cpu")];
const ON_9: &[On] = &[on("power9_v2.2-powerpc64-cpu")];
const ON_10: &[On] = &[on("power10_v2.0-powerpc64-cpu")];

pub static POWERNV8: Board = Board {
    about: "IBM PowerNV (Non-Virtualized) POWER8",
    options: &[HB],
    ..powernv("powernv8", ON_8, &["power8", "power8_v2.0", "power8e", "power8e_v2.1", "power8nvl", "power8nvl_v1.0"], |w| make("power8_v2.0", false, w))
};
pub static POWERNV9: Board = Board { about: "IBM PowerNV (Non-Virtualized) POWER9", ..powernv("powernv9", ON_9, &["power9", "power9_v2.0", "power9_v2.2"], |w| make("power9_v2.2", false, w)) };
pub static POWERNV10: Board = Board { about: "IBM PowerNV (Non-Virtualized) POWER10", aliases: &["powernv"], ..powernv("powernv10", ON_10, &["power10", "power10_v2.0"], |w| make("power10_v2.0", false, w)) };
pub static RAINIER: Board = Board { about: "IBM PowerNV (Non-Virtualized) POWER10 Rainier", ..powernv("powernv10-rainier", ON_10, &["power10", "power10_v2.0"], |w| make("power10_v2.0", true, w)) };

/// The least for the first chip.
const GIB: u64 = 1 << 30;
const CHIPS: u32 = 16;
/// Where the registers of the first chip are, and how far those of the next.
const fn registers(model: Model) -> (u64, u64) {
    match model {
        Model::Power9 => (0x6_03fc_0000_0000, 1 << 42),
        Model::Power10 => (0x6_03fc_0000_0000, 1 << 44),
        _ => (0x3_fc00_0000_0000, 32 << 30),
    }
}
/// How many ports each controller of I2C has.
const fn ports(model: Model) -> &'static [usize] {
    match model {
        Model::Power9 => &[2, 13, 2, 2],
        Model::Power10 => &[14, 14, 2, 16],
        _ => &[],
    }
}
const I2C: u64 = 0xa_0000;
const I2C_LEN: u64 = 0x1000;
/// The controllers of the serial buses of a POWER10.
const SPI: u64 = 0xc_0000;
const SPI_LEN: u64 = 0x20;
const SPIS: u64 = 6;

/// The serial buses, by their names, and whether somebody is in each one.
struct Serials {
    machine: Arc<Machine>,
    all: Vec<(String, Arc<Slot>, bool)>,
}
impl Buses for Serials {
    fn takes(&self, kind: &Kind) -> bool {
        kind.name == csm04::KIND.name
    }
    /// The memory is of its controller, so that one is who has the drive.
    fn add(&mut self, name: &str, _: &Kind, options: Options) -> Result<Arc<Slot>, Refused> {
        let bus = options.text("bus");
        if options.number("cs")?.is_some_and(|n| n != 0) {
            return Err(Refused::new(format!("{name}: a serial bus of this machine selects only one device, with cs=0")));
        }
        let one = self.all.iter_mut().find(|(of, _, taken)| bus.map_or(!taken, |b| b == of)).ok_or_else(|| Refused::new(format!("Bus '{}' not found", bus.unwrap_or("SSI"))))?;
        if std::mem::replace(&mut one.2, true) {
            return Err(Refused::new(format!("{name}: there is a device in {} already", one.0)));
        }
        self.machine.message(&one.1, pnv_spi::PUTS, 0, options.text("drive").is_some().into());
        Ok(one.1.clone())
    }
}

/// The numbers of the cores that a chip has.
fn cores(model: Model) -> Vec<u8> {
    match model {
        Model::Power8e => (4..7).chain(12..15).collect(),
        Model::Power8 | Model::Power8nvl => (1..7).chain(9..15).collect(),
        _ => (0..pnv_xscom::CORES as u8).collect(),
    }
}
fn chip_of(name: &str) -> Model {
    match name {
        n if n.starts_with("power8e") => Model::Power8e,
        n if n.starts_with("power8nvl") => Model::Power8nvl,
        n if n.starts_with("power8") => Model::Power8,
        n if n.starts_with("power9") => Model::Power9,
        _ => Model::Power10,
    }
}
/// The whole name of a model.
fn whole(name: &str) -> &str {
    match name {
        "power8" => "power8_v2.0",
        "power8e" => "power8e_v2.1",
        "power8nvl" => "power8nvl_v1.0",
        "power9" => "power9_v2.2",
        "power10" => "power10_v2.0",
        n => n,
    }
}
/// The memory of each chip, one after another.
fn memory(all: u64, chips: u32) -> Result<Vec<u64>, Refused> {
    let n = u64::from(chips);
    if all < GIB {
        return Err(Refused::new("Invalid RAM size, should be bigger than 1 GiB"));
    }
    let parts = if all / n >= GIB || n == 1 {
        vec![all / n; chips as usize]
    } else {
        let rest = (all - GIB) / (n - 1);
        std::iter::once(GIB).chain((1..n).map(|_| rest)).collect()
    };
    if parts.iter().sum::<u64>() == all && parts.iter().all(|p| p.is_multiple_of(1 << 20)) { Ok(parts) } else { Err(Refused::new("the memory cannot be shared out among the chips in parts of 1 MiB")) }
}

fn make(usual: &'static str, rainier: bool, w: &Wanted) -> Result<board::Made, Refused> {
    let bad = |why: String| Err(Refused::new(why));
    let asked = w.cpu.as_deref().unwrap_or(usual);
    let name = whole(asked.split(',').next().unwrap_or(usual));
    let model = chip_of(name);
    let shape = w.shape();
    let threads = shape.threads;
    let most = if model.is_8() { 8 } else { 4 };
    if w.options.yes("big-core")? == Some(true) || w.options.yes("lpar-per-core")? == Some(true) {
        return bad("big-core and lpar-per-core are not there yet".into());
    }
    if !threads.is_power_of_two() || threads > most {
        return bad(format!("Cannot support {threads} threads/core on {name}: it is a power of 2, and {most} at most"));
    }
    let of_a_chip = shape.cores.checked_mul(threads).filter(|n| *n != 0).ok_or_else(|| Refused::new("a chip has at least a core"))?;
    let chips = (shape.most / of_a_chip).max(1);
    if !chips.is_power_of_two() || chips > CHIPS {
        return bad(format!("invalid number of chips: '{chips}'"));
    }
    let there = cores(model);
    let each = usize::try_from(shape.cores).unwrap_or(usize::MAX);
    if each > there.len() {
        return bad(format!("warning: too many cores for chip ! Limit is {}", there.len()));
    }
    // They are one after another, so it is one piece; but it has to be possible.
    memory(w.memory, chips)?;

    let mut b = Build::new(vec![Part { start: 0, len: w.memory, file: None, read_only: false }], w.held)?;
    let mut left = w.cpus;
    let mut serials = Serials { machine: b.made.machine.clone(), all: Vec::new() };
    for c in 0..chips {
        let chip = format!("/machine/chip[{c}]");
        b.thing(chip.clone(), format!("{name}-pnv-chip"), Build::device([("chip-id", Value::Number("uint32", c.into())), ("nr-cores", Value::Number("uint32", shape.cores.into())), ("nr-threads", Value::Number("uint32", threads.into()))]));
        let mine: Vec<u8> = there[..each].to_vec();
        for (n, core) in (0u64..).zip(&mine) {
            let has = left.min(threads);
            left -= has;
            if has == 0 {
                break;
            }
            let first = if model.is_8() { c * 128 + u32::from(*core) * 8 } else { c * 256 + u32::from(*core) * 4 };
            let path = format!("{chip}/core[{core}]");
            b.thing(path.clone(), format!("{name}-powernv-cpu-core"), Build::device([("hwid", Value::Number("uint32", first.into())), ("core-id", Value::Number("int", n * u64::from(threads))), ("nr-threads", Value::Number("int", threads.into()))]));
            for t in 0..has {
                let path = format!("{path}/thread[{t}]");
                b.thing(path.clone(), format!("{name}-powerpc64-cpu"), Build::device([]));
                b.made.processors.push(Processor { path, model: asked.into(), options: vec![("pir", (first + t).into())], lines: Vec::new() });
            }
        }
        let (base, step) = registers(model);
        let base = base + step * u64::from(c);
        let xscom = Made::of::<PnvXscom>(pnv_xscom::Setup { model, cores: mine })?;
        b.chip(&format!("{chip}/xscom-{c}"), xscom, "pnv-xscom", &[Some(base)], [])?;
        for (n, ports) in ports(model).iter().enumerate() {
            let mut setup = pnv_i2c::Setup::empty(*ports);
            if rainier && n == 2 {
                // It switches on five slots of PCI, and each one says that it has current.
                let slots = (0..5).fold(Pca9552::new(), |chip, slot| chip.joining(slot, slot + 5));
                setup.ports[1].chip(0x63, None, slots)?;
                setup.ports[1].chip(0x25, None, Pca9554::new())?;
            }
            let slot = b.chip(&format!("{chip}/i2c[{n}]"), Made::of::<PnvI2c>(setup)?, "pnv-i2c", &[], [("engine", Value::Number("uint32", n as u64 + if model == Model::Power9 { 0 } else { 1 })), ("num-busses", Value::Number("uint32", *ports as u64))])?;
            // Over the registers of the chip.
            b.made.machine.rank(&slot, 0, 1);
            b.made.machine.place(&slot, 0, Some((Space::MEMORY, base + ((I2C + I2C_LEN * n as u64) << 3))));
        }
        for n in 0..if model == Model::Power10 { SPIS } else { 0 } {
            let slot = b.chip(&format!("{chip}/pib_spic[{n}]"), Made::of::<PnvSpi>(())?, "pnv-spi", &[], [("spic_num", Value::Number("uint32", n)), ("chip-id", Value::Number("uint32", c.into()))])?;
            b.made.machine.rank(&slot, 0, 1);
            b.made.machine.place(&slot, 0, Some((Space::MEMORY, base + ((SPI + SPI_LEN * n) << 3))));
            serials.all.push((format!("chip{c}.spi.{n}"), slot, false));
        }
    }
    if let Firmware::Given(file) = &w.firmware {
        let at = if w.options.yes("hb-mode")? == Some(true) { 0x800_0000 } else { 0 };
        let bytes = crate::program::whole(file.as_ref(), 16 << 20)?;
        b.made.begins.push((at, bytes.into()));
    }
    if !serials.all.is_empty() {
        b.made.buses = Some(Box::new(serials));
    }
    Ok(b.made)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::Shape;

    fn read(m: &board::Made, at: u64) -> u64 {
        let mut b = [0; 8];
        m.machine.door().read(Space::MEMORY, at, &mut b);
        u64::from_be_bytes(b)
    }
    fn wanted(cpus: u32) -> Wanted {
        Wanted { program: "ppc64", memory: 2 << 30, cpus, held: true, ..Wanted::default() }
    }

    #[test]
    fn each_board_has_its_chip() {
        for (board, cpu, base, id) in [
            (&POWERNV8, None, 0x3_fc00_0000_0000, 0x220e_a049_8000_0000_u64),
            (&POWERNV8, Some("power8nvl"), 0x3_fc00_0000_0000, 0x120d_3049_8000_0000),
            (&POWERNV9, None, 0x6_03fc_0000_0000, 0x220d_1049_0000_8000),
            (&POWERNV10, None, 0x6_03fc_0000_0000, 0x220d_a049_8000_0000),
        ] {
            let made = board.made(&Wanted { cpu: cpu.map(String::from), ..wanted(1) }).unwrap();
            let r = 0xf_000f;
            let at = if board.name == "powernv8" { r << 4 & !0xff | r << 3 & 0x78 } else { r << 3 };
            assert_eq!(read(&made, base + at), id, "{}", board.name);
        }
    }

    #[test]
    fn each_controller_of_i2c_is_over_the_registers() {
        for board in [&POWERNV9, &POWERNV10, &RAINIER] {
            let made = board.made(&wanted(1)).unwrap();
            for (n, ports) in ports(if board.name == "powernv9" { Model::Power9 } else { Model::Power10 }).iter().enumerate() {
                let state = read(&made, 0x6_03fc_0000_0000 + ((0xa_000b + 0x1000 * n as u64) << 3));
                assert_eq!(state >> 48 & 0x7f, *ports as u64 - 1);
            }
        }
    }

    #[test]
    fn a_memory_goes_in_a_serial_bus_of_power10() {
        let options = |bus: &str| Options(vec![("bus".into(), bus.into()), ("cs".into(), "0".into())]);
        let mut made = POWERNV10.made(&wanted(1)).unwrap();
        let buses = made.buses.as_mut().unwrap();
        assert!(buses.takes(&csm04::KIND));
        buses.add("eeprom", &csm04::KIND, options("chip0.spi.2")).unwrap();
        assert!(buses.add("other", &csm04::KIND, options("chip0.spi.2")).is_err());
        assert!(buses.add("other", &csm04::KIND, options("chip1.spi.2")).is_err());
        // With each ninth byte of correction, as it begins: its state, that is not writable.
        let register = |n: u64| 0x6_03fc_0000_0000 + ((0xc_0040 + n) << 3);
        let mut door = made.machine.door();
        for (n, value) in [(7, 0x1131_4110_0000_0000_u64), (5, 5 << 56)] {
            door.write(Space::MEMORY, register(n), &value.to_be_bytes());
        }
        assert_eq!((read(&made, register(6)), POWERNV9.made(&wanted(1)).unwrap().buses.is_none()), (0, true));
    }

    #[test]
    fn its_chips_and_their_memory() {
        let shape = Shape { sockets: 2, cores: 2, threads: 4, most: 16 };
        let made = POWERNV9.made(&Wanted { shape: Some(shape), ..wanted(16) }).unwrap();
        let pirs: Vec<u64> = made.processors.iter().map(|p| p.options[0].1).collect();
        assert_eq!(pirs, [0, 1, 2, 3, 4, 5, 6, 7, 256, 257, 258, 259, 260, 261, 262, 263]);
        assert_eq!(memory(3 << 30, 2).unwrap(), [3 << 29; 2]);
        assert_eq!(memory(3 << 29, 2).unwrap(), [1 << 30, 1 << 29]);
        assert!(memory(1 << 29, 1).is_err() && memory((2 << 30) + 1, 2).is_err());
        for shape in [Shape { sockets: 3, cores: 1, threads: 1, most: 3 }, Shape { sockets: 1, cores: 57, threads: 1, most: 57 }, Shape { sockets: 1, cores: 1, threads: 8, most: 8 }] {
            assert!(POWERNV9.made(&Wanted { shape: Some(shape), ..wanted(1) }).is_err());
        }
    }
}
