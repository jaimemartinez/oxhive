// Spec: docs/engine-specs/e500.md
// Public: NXP, "MPC8544E PowerQUICC III Integrated Processor Reference Manual"
//! The boards with an e500 processor: `ppce500`, that is only of virtual machines, and `mpc8544ds`, that exists.
//!
//! The controller of SD cards, and the devices of the platform bus, are not done yet: in their place nobody answers but with zeros.
use crate::board::{self, Board, Firmware, On, Processor, Value, Wanted};
use crate::root::Root;
use crate::small::Build;
use oxhive_engine_base::{Kind, Made, Options, Order, Part, Refused, Space};
use oxhive_engine_chips::e500_spin;
use oxhive_engine_chips::gpio_pwr;
use oxhive_engine_chips::i2c::Bus as I2c;
use oxhive_engine_chips::i2c::ds1338::Ds1338;
use oxhive_engine_chips::mpc_i2c::MpcI2c;
use oxhive_engine_chips::mpc8544_guts::{self, Guts};
use oxhive_engine_chips::mpc8xxx_gpio;
use oxhive_engine_chips::openpic::{self, Model, Openpic};
use oxhive_engine_chips::serial;
use oxhive_engine_chips::serial_mm::{SerialMm, Setup as SerialSetup};
use oxhive_engine_pci::e500_pci::{self, E500Pci};
use oxhive_engine_pci::{Bus, Link, Pci, Seat};

const fn on(cpu: &'static str, program: &'static str) -> On {
    On { program, cpu, order: Order::Big, usual: false }
}
const ON: &[On] = &[on("e500v2_v30-powerpc-cpu", "ppc"), on("e500v2_v30-powerpc64-cpu", "ppc64")];

pub static PPCE500: Board = Board { name: "ppce500", about: "generic paravirt e500 platform", on: ON, cpus: 32, ram: Some("mpc8544ds.ram"), make: |w| make(&VIRTUAL, w), ..Board::PLAIN };
pub static MPC8544DS: Board = Board { name: "mpc8544ds", about: "mpc8544ds", on: ON, cpus: 15, ram: Some("mpc8544ds.ram"), make: |w| make(&REAL, w), ..Board::PLAIN };

/// In what they are different.
struct Which {
    registers: u64,
    spin: u64,
    /// Where the devices of the platform bus go, and how much room they have.
    platform: (u64, u64),
    /// Its first place of PCI, and how many there are.
    slots: (u8, u8),
    controller: Model,
    /// It has pins and a controller of SD cards.
    pins: bool,
    most: Option<u64>,
}
const VIRTUAL: Which = Which { registers: 0xf_e000_0000, spin: 0xf_ef00_0000, platform: (0xf_0000_0000, 128 << 20), slots: (1, 31), controller: Model::Freescale42, pins: true, most: None };
const REAL: Which = Which { registers: 0xe000_0000, spin: 0xef00_0000, platform: (0xff80_0000, 8 << 20), slots: (0x11, 2), controller: Model::Freescale20, pins: false, most: Some(3 << 30) };

/// Among the registers of the board.
mod at {
    pub const I2C: u64 = 0x3000;
    pub const SERIAL: [u64; 2] = [0x4500, 0x4600];
    pub const PCI: u64 = 0x8000;
    pub const CARDS: u64 = 0x2e000;
    pub const CONTROLLER: u64 = 0x40000;
    pub const GUTS: u64 = 0xe0000;
    pub const PINS: u64 = 0xff000;
    pub const ALL: u64 = 1 << 20;
}
/// The inputs of the interrupt controller.
mod input {
    pub const PCI: u16 = 1;
    pub const PLATFORM: u16 = 5;
    pub const SERIAL: u16 = 42;
    pub const I2C: u16 = 43;
    pub const PINS: u16 = 47;
}
const PLATFORM_LINES: u16 = 10;
/// The first translation of a processor reaches so much, and the memory is made of whole pieces of it.
const PIECE: u64 = 64 << 20;
/// The version of an e500v2 of revision 3.0.
const PROCESSOR: u32 = 0x8021_0030;

fn make(is: &Which, w: &Wanted) -> Result<board::Made, Refused> {
    let bad = |why: String| Err(Refused::new(why));
    if w.memory == 0 || !w.memory.is_multiple_of(PIECE) {
        return bad(format!("RAM size must be multiple of {PIECE}"));
    }
    if is.most.is_some_and(|most| w.memory > most) {
        return bad("The MPC8544DS board only supports up to 3GB of RAM".into());
    }
    let model = w.cpu.clone().unwrap_or_else(|| "e500v2_v30".into());
    let family = model.split(',').next().unwrap_or_default().to_string();
    if !["e500", "e5500", "e6500"].iter().any(|f| family.to_ascii_lowercase().starts_with(f)) {
        return bad("This machine needs a CPU from the e500 family".into());
    }
    if w.kernel.is_some() || matches!(w.firmware, Firmware::Given(_)) && !w.held {
        return bad("-kernel and -bios are not there yet in this board".into());
    }
    if w.flashes.iter().any(Option::is_some) {
        return bad("a flash is not there yet in this board".into());
    }
    let mut b = Build::new(vec![Part { start: 0, len: w.memory, file: None, read_only: false }], w.held)?;
    let machine = b.made.machine.clone();
    let number = |kind, n: u64| Value::Number(kind, n);
    let registers = is.registers;

    let kind = format!("{family}-{}-cpu", if w.program == "ppc" { "powerpc" } else { "powerpc64" });
    for _ in 0..w.cpus {
        let path = b.unnamed();
        b.thing(&path, &kind, Build::device([]));
        for n in 0..7 {
            b.thing(format!("{path}/unnamed-gpio-in[{n}]"), "irq", Vec::new());
        }
        b.made.processors.push(Processor { path, model: model.clone(), options: Vec::new(), lines: Vec::new() });
    }
    b.thing("/machine/e500-ccsr", "e500-ccsr", Build::device([]));
    b.region("/machine/e500-ccsr", "e500-ccsr", registers, at::ALL, 0);

    let cpus = u8::try_from(w.cpus).map_err(|_| Refused::new("there are too many processors"))?;
    let setup = openpic::Setup { model: is.controller, processors: cpus };
    let values = [("model", number("uint32", if is.pins { 2 } else { 1 })), ("nb_cpus", number("uint32", cpus.into()))];
    let place = Some(registers + at::CONTROLLER);
    let pic = b.chip("/machine/pic", Made::of::<Openpic>(setup)?, "openpic", &[place], values)?;
    // What each processor sees as its own at the beginning is what the first one has, until there is a way to know who asks.
    machine.rank(&pic, 1, 1);
    machine.place(&pic, 1, place.map(|at| (Space::MEMORY, at)));
    for n in 0..w.cpus as usize {
        for (line, enters) in [(openpic::output::ORDINARY, 4), (openpic::output::CRITICAL, 3)] {
            b.interrupt(&pic, n as u16 * u16::from(openpic::output::ALL) + u16::from(line), n, enters);
        }
    }

    for at in at::SERIAL.into_iter().take(w.serials.unwrap_or(1)) {
        let path = b.unnamed();
        let setup = SerialSetup { regshift: 0, order: Order::Big, port: serial::Setup { baudbase: 399_193, ..serial::Setup::default() } };
        let slot = b.chip(&path, Made::of::<SerialMm>(setup)?, "serial-mm", &[Some(registers + at)], [("regshift", number("uint8", 0)), ("endianness", number("uint8", 1))])?;
        b.join(&slot, 0, &pic, input::SERIAL);
        b.made.serials.push(slot);
    }

    let mut bus = I2c::new();
    bus.chip(0x68, None, Ds1338::new())?;
    let path = b.unnamed();
    let i2c = b.chip(&path, Made::of::<MpcI2c>(bus)?, "mpc-i2c", &[Some(registers + at::I2C)], [])?;
    b.join(&i2c, 0, &pic, input::I2C);
    b.thing(format!("{path}/i2c"), "i2c-bus", Vec::new());
    let path = b.unnamed();
    b.thing(path, "ds1338", vec![("address".into(), number("uint8", 0x68))]);
    if is.pins {
        b.absent("esdhc", registers + at::CARDS, 0x1000, 0)?;
    }

    let path = b.unnamed();
    b.chip(&path, Made::of::<Guts>(mpc8544_guts::Setup { processor: PROCESSOR, chip: 0 })?, "mpc8544-guts", &[Some(registers + at::GUTS)], [])?;

    let host = "/machine/pci-host";
    b.thing(host, "e500-pcihost", Build::device([("first_slot", number("uint32", is.slots.0.into())), ("first_pin_irq", number("uint32", input::PCI.into()))]));
    b.thing(format!("{host}/pci.0"), "PCI", Vec::new());
    let seat = Seat { link: Link::Pci, zero: true, ..Seat::new(Bus::ROOT, 0, 0) };
    let setup = e500_pci::Setup { registers: registers + at::PCI, board: (registers, at::ALL) };
    let path = b.unnamed();
    let bridge = b.chip(&path, Made::of::<Pci<E500Pci>>((seat, setup))?, "e500-host-bridge", &[], [])?;
    let first = crate::pc::line(&bridge.shape().lines_out, "sysbus-irq")?;
    for n in 0..e500_pci::LINES {
        b.join(&bridge, first + n, &pic, input::PCI + n);
    }

    let path = b.unnamed();
    plain(&mut b, &path, &e500_spin::KIND, is.spin)?;
    if is.pins {
        let path = b.unnamed();
        let pins = plain(&mut b, &path, &mpc8xxx_gpio::KIND, registers + at::PINS)?;
        b.join(&pins, mpc8xxx_gpio::INTERRUPT, &pic, input::PINS);
        // The first one turns the machine off.
        let power = machine.add("power", gpio_pwr::KIND.make(&Options::default())?)?;
        machine.join(&pins, 0, &power, gpio_pwr::SHUTDOWN);
    }
    let path = b.unnamed();
    let mut values = Build::device([("num_irqs", number("uint32", PLATFORM_LINES.into())), ("mmio_size", number("uint32", is.platform.1))]);
    values.extend((0..PLATFORM_LINES).map(|n| (format!("sysbus-irq[{n}]"), Value::Link("irq", format!("/machine/pic/unnamed-gpio-in[{}]", input::PLATFORM + n)))));
    b.thing(&path, "platform-bus-device", values);
    b.region(&path, "platform bus", is.platform.0, is.platform.1, 0);

    let root = Root::new(&machine, &bridge, Link::Pci)?.with_zero().having(seat, &bridge).only(is.slots.0, is.slots.1);
    b.made.buses = Some(Box::new(root));
    Ok(b.made)
}

fn plain(b: &mut Build, path: &str, kind: &'static Kind, at: u64) -> Result<std::sync::Arc<oxhive_engine_base::Slot>, Refused> {
    b.plain(path, kind, &[Some(at)], [])
}

#[cfg(test)]
mod tests {
    use super::*;
    use oxhive_engine_base::{Door, Reset};
    use oxhive_engine_pci::sample;

    fn wanted() -> Wanted {
        Wanted { program: "ppc", memory: 128 << 20, serials: Some(2), held: true, ..Wanted::default() }
    }
    fn read<const N: usize>(door: &mut Door, at: u64) -> [u8; N] {
        let mut b = [0; N];
        door.read(Space::MEMORY, at, &mut b);
        b
    }

    #[test]
    fn what_is_in_each_place() {
        for (board, r, slot, spin) in [(&PPCE500, VIRTUAL.registers, 1, VIRTUAL.spin), (&MPC8544DS, REAL.registers, 0x11, REAL.spin)] {
            let mut made = board.made(&Wanted { cpus: 2, ..wanted() }).unwrap();
            made.buses.as_mut().unwrap().add("card", &sample::KIND, Options::default()).unwrap();
            made.machine.reset_all(Reset::On);
            let mut d = made.machine.door();
            assert_eq!((read(&mut d, r + at::SERIAL[1] + 5), read(&mut d, r + at::I2C + 0xc)), ([0x60], [0x81]), "{}", board.name);
            assert_eq!(u32::from_be_bytes(read(&mut d, r + at::GUTS + 0xa0)), PROCESSOR);
            assert_eq!(u64::from_be_bytes(read(&mut d, spin + 32)), 1);
            // The first card is in the first place that the board has.
            d.write(Space::MEMORY, r + at::PCI, &(0x8000_0000u32 | slot << 11).to_be_bytes());
            assert_eq!(u32::from_le_bytes(read(&mut d, r + at::PCI + 4)), 0x10ff_1af4);
        }
    }

    #[test]
    fn places_and_processors_that_it_has_not() {
        let mut made = MPC8544DS.made(&wanted()).unwrap();
        let buses = made.buses.as_mut().unwrap();
        for n in 0..3 {
            assert_eq!(buses.add(&format!("card{n}"), &sample::KIND, Options::default()).is_ok(), n < 2);
        }
        let why = |w: Wanted| MPC8544DS.made(&w).err().map(|e| e.to_string()).unwrap_or_default();
        assert_eq!(why(Wanted { memory: 4 << 30, ..wanted() }), "The MPC8544DS board only supports up to 3GB of RAM");
        assert_eq!(why(Wanted { memory: 100 << 20, ..wanted() }), "RAM size must be multiple of 67108864");
        assert_eq!(why(Wanted { cpu: Some("440epb".into()), ..wanted() }), "This machine needs a CPU from the e500 family");
    }
}
