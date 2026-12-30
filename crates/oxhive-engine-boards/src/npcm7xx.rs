// Spec: docs/engine-specs/arm-npcm.md, arm-npcm-io.md
//! The boards with an NPCM7xx of Nuvoton, that look after a server: two Cortex-A9, and many small devices around.
//!
//! **Not done**: the reader of SD cards, USB, a drive for the flash, and what is put in the memory for `-kernel`, that is refused. Without `-bios` the memory of the start is empty.
use crate::a9;
use crate::board::{self, Board, Firmware, Nics, On, Value, Wanted};
use crate::program;
use crate::small::{Build, UNATTACHED, UNDER};
use oxhive_engine_base::{Made, Order, Part, Refused, Slot};
use oxhive_engine_cards::{npcm_gmac, npcm7xx_emc};
use oxhive_engine_chips::i2c::{Bus, eeprom::Eeprom, mux::Mux, tmp105::Tmp105};
use oxhive_engine_chips::serial_flash::{Model, Setup as Flash};
use oxhive_engine_chips::*;
use std::sync::Arc;

const fn on(program: &'static str) -> On {
    On { program, cpu: "cortex-a9-arm-cpu", order: Order::Little, usual: false }
}
static ON: [On; 2] = [on("arm"), on("aarch64")];
const PLAIN: Board = Board { on: &ON, models: &["cortex-a9"], cpus_least: 2, cpus: 2, cpus_usual: 2, memory: 512 << 20, ram: Some("ram"), ..Board::PLAIN };

pub static BOARDS: [Board; 5] = [
    Board { name: "npcm750-evb", about: "Nuvoton NPCM750 Evaluation Board (Cortex-A9)", make: |w| make(&NPCM750_EVB, w), ..PLAIN },
    Board { name: "quanta-gsj", about: "Quanta GSJ (Cortex-A9)", make: |w| make(&QUANTA_GSJ, w), ..PLAIN },
    Board { name: "quanta-gbs-bmc", about: "Quanta GBS (Cortex-A9)", memory: 1 << 30, make: |w| make(&QUANTA_GBS, w), ..PLAIN },
    Board { name: "kudo-bmc", about: "Kudo BMC (Cortex-A9)", memory: 1 << 30, make: |w| make(&KUDO, w), ..PLAIN },
    Board { name: "mori-bmc", about: "Mori BMC (Cortex-A9)", memory: 1 << 30, make: |w| make(&MORI, w), ..PLAIN },
];

/// What a chip of I2C is.
#[derive(Clone, Copy)]
enum Is {
    Heat,
    /// Of 8192 bytes.
    Bytes,
    /// Of eight ways, with who is behind them: the way and the address of each thermometer.
    Ways(&'static [(u8, u8)]),
}
struct About {
    kind: &'static str,
    /// The devices that this chip has not.
    disabled: u32,
    straps: u32,
    /// The flash in the first select of the first interface, and of the other one.
    flashes: [Option<&'static str>; 2],
    /// By their bus and their address.
    chips: &'static [(u16, u8, Is)],
    /// How many outputs of the pulses have two fans each.
    fans: u16,
}
const NPCM750: About = About { kind: "npcm750", disabled: 0, straps: 0x1ff1, flashes: [None; 2], chips: &[], fans: 0 };
const NPCM730: About = About { kind: "npcm730", disabled: 0x0030_0395, straps: 0x1ff9, ..NPCM750 };

static NPCM750_EVB: About = About { flashes: [Some("w25q256"), None], chips: &[(0, 0x48, Is::Heat), (1, 0x48, Is::Heat), (2, 0x48, Is::Heat), (6, 0x48, Is::Heat)], fans: 8, ..NPCM750 };
static QUANTA_GSJ: About = About {
    flashes: [Some("mx25l25635e"), None],
    chips: &[(1, 0x5c, Is::Heat), (2, 0x5c, Is::Heat), (3, 0x5c, Is::Heat), (4, 0x5c, Is::Heat), (9, 0x55, Is::Bytes), (10, 0x55, Is::Bytes), (15, 0x75, Is::Ways(&[]))],
    fans: 3,
    ..NPCM730
};
static QUANTA_GBS: About = About { straps: 0x17f9, flashes: [Some("mx66u51235f"), None], ..NPCM730 };
static KUDO: About = About {
    flashes: [Some("mx66u51235f"); 2],
    chips: &[
        (1, 0x75, Is::Ways(&[(4, 0x5c), (5, 0x5c), (6, 0x5c), (7, 0x5c)])),
        (1, 0x77, Is::Ways(&[])),
        (4, 0x77, Is::Ways(&[])),
        (4, 0x50, Is::Bytes),
        (13, 0x77, Is::Ways(&[(2, 0x48), (3, 0x49), (4, 0x48), (5, 0x49)])),
        (14, 0x55, Is::Bytes),
    ],
    ..NPCM730
};
static MORI: About = About { flashes: [None, Some("mx66u51235f")], ..NPCM730 };

const PRIVATE: u64 = 0xf03f_e000;
const ROM: (u64, u64) = (0xffff_0000, 64 << 10);
const RAM2: (u64, u64) = (0xfffd_0000, 128 << 10);
const RAM3: (u64, u64) = (0xc000_8000, 4 << 10);

/// The number of the first flash between those that have no place of their own: after the cache, the serial ports and those of `ABSENT`.
const FIRST_FLASH: usize = 5 + ABSENT.len();
/// Those that nobody has done: their path and where they are.
const LEFT: &[(&str, u64, u64)] = &[("ehci", 0xf080_6000, 0x1000), ("ohci", 0xf080_7000, 0x100), ("mmc", 0xf084_2000, 0x1000)];
/// Those that the original has not either.
const ABSENT: &[(&str, u64, u64)] = &[
    ("npcm7xx.shm", 0xc000_1000, 0x1000),
    ("npcm7xx.vdmx", 0xe080_0000, 0x1000),
    ("npcm7xx.pcierc", 0xe100_0000, 0x1_0000),
    ("npcm7xx.kcs", 0xf000_7000, 0x1000),
    ("npcm7xx.gfxi", 0xf000_e000, 0x1000),
    ("npcm7xx.espi", 0xf009_f000, 0x1000),
    ("npcm7xx.peci", 0xf010_0000, 0x1000),
    ("npcm7xx.siox[1]", 0xf010_1000, 0x1000),
    ("npcm7xx.siox[2]", 0xf010_2000, 0x1000),
    ("npcm7xx.ahbpci", 0xf040_0000, 0x10_0000),
    ("npcm7xx.mcphy", 0xf05f_0000, 0x1_0000),
    ("npcm7xx.vcd", 0xf081_0000, 0x1_0000),
    ("npcm7xx.ece", 0xf082_0000, 0x2000),
    ("npcm7xx.vdma", 0xf082_2000, 0x2000),
    ("npcm7xx.usbd[0]", 0xf083_0000, 0x1000),
    ("npcm7xx.usbd[1]", 0xf083_1000, 0x1000),
    ("npcm7xx.usbd[2]", 0xf083_2000, 0x1000),
    ("npcm7xx.usbd[3]", 0xf083_3000, 0x1000),
    ("npcm7xx.usbd[4]", 0xf083_4000, 0x1000),
    ("npcm7xx.usbd[5]", 0xf083_5000, 0x1000),
    ("npcm7xx.usbd[6]", 0xf083_6000, 0x1000),
    ("npcm7xx.usbd[7]", 0xf083_7000, 0x1000),
    ("npcm7xx.usbd[8]", 0xf083_8000, 0x1000),
    ("npcm7xx.usbd[9]", 0xf083_9000, 0x1000),
    ("npcm7xx.sd", 0xf084_0000, 0x2000),
    ("npcm7xx.pcimbx", 0xf084_8000, 0x8_0000),
    ("npcm7xx.aes", 0xf085_8000, 0x1000),
    ("npcm7xx.des", 0xf085_9000, 0x1000),
    ("npcm7xx.sha", 0xf085_a000, 0x1000),
    ("npcm7xx.secacc", 0xf085_b000, 0x1000),
    ("npcm7xx.spixcs0", 0xf800_0000, 0x100_0000),
    ("npcm7xx.spixcs1", 0xf900_0000, 0x100_0000),
    ("npcm7xx.spix", 0xfb00_1000, 0x1000),
];
/// The parts of the clocks that are seen: what each one is, and how many clocks enter it. 0 is one that has no number.
const CLOCKS: &[(&str, &str, u16)] = &[
    ("adc-divider", "npcm7xx-clock-divider", 0),
    ("ahb-divider", "npcm7xx-clock-divider", 0),
    ("ahb3-divider", "npcm7xx-clock-divider", 0),
    ("apb1-divider", "npcm7xx-clock-divider", 0),
    ("apb2-divider", "npcm7xx-clock-divider", 0),
    ("apb3-divider", "npcm7xx-clock-divider", 0),
    ("apb4-divider", "npcm7xx-clock-divider", 0),
    ("apb5-divider", "npcm7xx-clock-divider", 0),
    ("axi-divider", "npcm7xx-clock-divider", 0),
    ("clkout-divider", "npcm7xx-clock-divider", 0),
    ("clkoutsel", "npcm7xx-clock-sel", 5),
    ("cpucksel", "npcm7xx-clock-sel", 5),
    ("gfxm-divider", "npcm7xx-clock-divider", 0),
    ("gfxmksel", "npcm7xx-clock-sel", 5),
    ("mc-divider", "npcm7xx-clock-divider", 0),
    ("mccksel", "npcm7xx-clock-sel", 5),
    ("mmc-divider", "npcm7xx-clock-divider", 0),
    ("pixcksel", "npcm7xx-clock-sel", 5),
    ("pll0", "npcm7xx-clock-pll", 0),
    ("pll1", "npcm7xx-clock-pll", 0),
    ("pll1d2", "npcm7xx-clock-divider", 0),
    ("pll2", "npcm7xx-clock-pll", 0),
    ("pll2d2", "npcm7xx-clock-divider", 0),
    ("pllg", "npcm7xx-clock-pll", 0),
    ("sdcksel", "npcm7xx-clock-sel", 5),
    ("sdhc-divider", "npcm7xx-clock-divider", 0),
    ("spi0-divider", "npcm7xx-clock-divider", 0),
    ("spix-divider", "npcm7xx-clock-divider", 0),
    ("sucksel", "npcm7xx-clock-sel", 5),
    ("timcksel", "npcm7xx-clock-sel", 5),
    ("timer-divider", "npcm7xx-clock-divider", 0),
    ("uart-divider", "npcm7xx-clock-divider", 0),
    ("uartcksel", "npcm7xx-clock-sel", 5),
    ("utmi-divider", "npcm7xx-clock-divider", 0),
];

fn make(about: &About, w: &Wanted) -> Result<board::Made, Refused> {
    if w.kernel.is_some() {
        return Err(Refused::new("-kernel: this board cannot be given one yet"));
    }
    if w.memory > 2 << 30 {
        return Err(Refused::new("NPCM7xx cannot address more than 2048 MiB of DRAM"));
    }
    if !w.memory.is_power_of_two() || w.memory < 128 << 20 {
        return Err(Refused::new(format!("unsupported DRAM size {}: DRAM size must be a power of two between 128 MiB and 2 GiB, inclusive.", w.memory)));
    }
    let mut b = Build::new([(0, w.memory), RAM3, RAM2].map(|(start, len)| Part { start, len, file: None, read_only: false }).into(), w.held)?;
    let number = |n: u32| Value::Number("uint32", n.into());
    let memory = || Value::Link("memory-region", "/objects/ram/ram[0]".into());
    // The device whose parts are the chips.
    b.thing("/machine/soc", about.kind, Build::on("", [("power-on-straps", number(about.straps)), ("dram-mr", memory())]));
    match &w.firmware {
        Firmware::Given(file) => b.rom(ROM.0, ROM.1, &[(ROM.0, &program::whole(file.as_ref(), ROM.1)?)])?,
        Firmware::Usual | Firmware::Nothing => b.rom(ROM.0, ROM.1, &[])?,
    }
    for (name, (at, len)) in [("irom", ROM), ("ram2", RAM2), ("ram3", RAM3)] {
        b.region("/machine/soc", name, at, len, 0);
    }
    for n in 0..w.cpus {
        b.processor(&format!("/machine/soc/cpu[{n}]"), "cortex-a9", "arm", ("unnamed-gpio-in", 4), &[("reset-cbar", PRIVATE), ("reset-hivecs", 1), ("has_el3", 0)]);
    }
    let gic = a9::block(&mut b, "/machine/soc/a9mpcore", PRIVATE, 160, false)?;
    let cache = b.next();
    b.plain(&cache, &l2x0::KIND, &[Some(0xf03f_c000)], [("cache-type", number(0x1c10_0100))])?;
    for n in 0..4 {
        serial_port(&mut b, &gic, n)?;
    }

    let gcr = Made::of::<npcm7xx_gcr::Global>(npcm7xx_gcr::Setup { straps: about.straps, disabled: about.disabled, memory: w.memory })?;
    b.chip("/machine/soc/gcr", gcr, npcm7xx_gcr::KIND.name, &[Some(0xf080_0000)], [("disabled-modules", number(about.disabled)), ("power-on-straps", number(about.straps)), ("dram-mr", memory())])?;
    let clocks = b.plain("/machine/soc/clk", &npcm7xx_clk::KIND, &[Some(0xf080_1000)], [])?;
    for (name, kind, enter) in CLOCKS {
        let path = format!("/machine/soc/clk/{name}");
        b.thing(&path, *kind, Build::on("", []));
        match enter {
            0 => b.thing(format!("{path}/clock-in"), "clock", Vec::new()),
            many => (0..*many).for_each(|n| b.thing(format!("{path}/clock-in[{n}]"), "clock", Vec::new())),
        }
        b.thing(format!("{path}/clock-out"), "clock", Vec::new());
    }
    b.thing("/machine/soc/clk/clkref", "clock", Vec::new());
    let converter = npcm7xx_adc::Setup::default();
    let read: Vec<u8> = [500_000, 1_500_000].iter().flat_map(|v| converter.reads(*v).to_le_bytes()).collect();
    let burnt: Vec<(u16, Arc<[u8]>)> = vec![(24, npcm7xx_otp::with_checks(&read).into()), (64, npcm7xx_otp::with_checks(&about.disabled.to_le_bytes()).into())];
    for (name, kind, at, keys, burnt) in [("otp1", "npcm7xx-key-storage", 0xf018_9000, true, Vec::new()), ("otp2", "npcm7xx-fuse-array", 0xf018_a000, false, burnt)] {
        let made = Made::of::<npcm7xx_otp::Fuses>(npcm7xx_otp::Setup { keys, burnt: burnt.into() })?;
        b.chip(&format!("/machine/soc/{name}"), made, kind, &[Some(at)], [])?;
    }
    b.plain("/machine/soc/mc", &npcm7xx_mc::KIND, &[Some(0xf082_4000)], [])?;
    b.plain("/machine/soc/rng", &npcm7xx_rng::KIND, &[Some(0xf000_b000)], [])?;

    let adc = b.chip("/machine/soc/adc", Made::of::<npcm7xx_adc::Converter>(converter)?, npcm7xx_adc::KIND.name, &[Some(0xf000_c000)], [("iref", number(2_000_000))])?;
    b.by_name(&adc, npcm7xx_adc::BY_NAME, (0..8).map(|n| (format!("adci[{n}]"), "uint32", 8 * n)).chain([("vref".to_string(), "uint32", 64)]));
    b.join(&clocks, npcm7xx_clk::CONVERTER, &adc, npcm7xx_adc::FREQUENCY);
    gic.hears(&mut b, &adc, 0, 0);
    for n in 0..3 {
        let slot = b.plain(&format!("/machine/soc/tim[{n}]"), &npcm7xx_timer::KIND, &[Some(0xf000_8000 + 0x1000 * u64::from(n))], [])?;
        b.join(&clocks, npcm7xx_clk::TIMERS, &slot, npcm7xx_timer::FREQUENCY);
        (0..5).for_each(|line| gic.hears(&mut b, &slot, line, 32 + 5 * n + line));
        gic.hears(&mut b, &slot, 5, 47 + n);
        b.join(&slot, npcm7xx_timer::RESET, &clocks, n);
    }
    for (n, new) in (0..).zip(npcm7xx_gpio::NEW) {
        let made = Made::of::<npcm7xx_gpio::Pins>(npcm7xx_gpio::Setup { new })?;
        let values = [("reset-pullup", number(new[0])), ("reset-pulldown", number(new[1])), ("reset-osrc", number(new[2])), ("reset-odsc", number(new[3]))];
        let slot = b.chip(&format!("/machine/soc/gpio[{n}]"), made, npcm7xx_gpio::KIND.name, &[Some(0xf001_0000 + 0x1000 * u64::from(n))], values)?;
        gic.hears(&mut b, &slot, npcm7xx_gpio::INTERRUPT, 116 + n);
    }
    fans(&mut b, &gic, &clocks, about.fans)?;

    let mut nics = Nics::of(w);
    let mac = |mac: [u8; 6]| Value::Text("str", mac.map(|b| format!("{b:02x}")).join(":"));
    for (n, sent, received) in [(0, 16, 15), (1, 115, 114)] {
        let (its, address) = nics.take(&format!("emc{n}"), "npcm7xx-emc")?;
        let made = Made::of::<npcm7xx_emc::Emc>(address)?;
        let slot = b.chip(&format!("/machine/soc/emc[{n}]"), made, npcm7xx_emc::KIND.name, &[Some(0xf082_5000 + 0x1000 * n)], [("mac", mac(address)), ("netdev", Value::Text("str", String::new()))])?;
        gic.hears(&mut b, &slot, npcm7xx_emc::SENT, sent);
        gic.hears(&mut b, &slot, npcm7xx_emc::RECEIVED, received);
        b.made.cards.push((slot, its));
    }
    for (n, irq) in [(0, 14), (1, 17)] {
        let (its, address) = nics.take(&format!("gmac{n}"), "npcm-gmac")?;
        let made = Made::of::<npcm_gmac::Gmac>(address)?;
        let slot = b.chip(&format!("/machine/soc/gmac[{n}]"), made, npcm_gmac::KIND.name, &[Some(0xf080_2000 + 0x2000 * n)], [("mac", mac(address)), ("netdev", Value::Text("str", String::new()))])?;
        gic.hears(&mut b, &slot, 0, irq);
        b.made.cards.push((slot, its));
    }
    for (name, at, irq) in [("pspi[0]", 0xf020_0000, 31), ("pspi[1]", 0xf020_1000, 28)] {
        let slot = b.plain(&format!("/machine/soc/{name}"), &npcm_pspi::KIND, &[Some(at)], [])?;
        gic.hears(&mut b, &slot, 0, irq);
    }
    let (mut flashes_seen, mut soldered) = (Vec::new(), 0);
    for (flash, (name, at, seen, selects)) in about.flashes.iter().zip([("fiu0", 0xfb00_0000, 0x8000_0000, 2), ("fiu3", 0xc000_0000, 0xa000_0000, 4)]) {
        let mut flashes = vec![None; selects];
        if let Some(model) = flash {
            let model = Model::called(model).ok_or_else(|| Refused::new(format!("there is no flash {model}")))?;
            flashes[0] = Some(Flash::empty(model)?);
        }
        let mut places = vec![Some(at)];
        places.extend((0..selects as u64).map(|s| Some(seen + s * npcm7xx_fiu::SEEN)));
        let made = Made::of::<npcm7xx_fiu::Interface>(npcm7xx_fiu::Setup { flashes })?;
        let path = format!("/machine/soc/{name}");
        // The flash is made after all that is not done.
        let chip = flash.map(|model| (model, format!("{UNATTACHED}/device[{}]", FIRST_FLASH + soldered)));
        soldered += usize::from(chip.is_some());
        let slot = b.chip(&path, made, npcm7xx_fiu::KIND.name, &places, [("cs-count", Value::Number("int32", selects as u64)), ("flash-size", Value::Number("size", npcm7xx_fiu::SEEN))])?;
        let chosen = |n| Value::Link("irq", chip.iter().filter(|_| n == 0).map(|(_, at)| format!("{at}/ssi-gpio-cs[0]")).collect());
        b.says(&slot, (0..selects).map(|n| (format!("cs[{n}]"), chosen(n))));
        let bus = format!("{path}/spi");
        let mut values = vec![("hotplug-handler".to_string(), Value::Link("hotplug-handler", String::new()))];
        values.extend(chip.iter().map(|&(model, ref at)| ("child[0]".to_string(), Value::Link(model, at.clone()))));
        b.thing(&bus, "SSI", values);
        if let Some((model, at)) = chip {
            flashes_seen.push((model, at, bus, b.door(&slot, npcm7xx_fiu::FLASHES + selects as u16)));
        }
    }
    for (name, at, size) in LEFT {
        b.absent_at(&format!("/machine/soc/{name}"), &format!("npcm7xx.{name}"), *at, *size, UNDER)?;
    }
    for (name, at, size) in ABSENT {
        b.absent(name, *at, *size, UNDER)?;
    }
    for (model, at, bus, door) in flashes_seen {
        b.next();
        let mut values = Build::on(&bus, [("cs", Value::Number("uint8", 0)), ("drive", Value::Text("str", String::new())), ("nonvolatile-cfg", number(0x8fff)), ("write-enable", Value::Live("bool", door))]);
        values.extend([0, 8, 2, 16].into_iter().zip(1..).map(|(new, n)| (format!("spansion-cr{n}nv"), Value::Number("uint8", new))));
        b.thing(&at, model, values);
        ["WP#[0]", "ssi-gpio-cs[0]"].iter().for_each(|name| b.thing(format!("{at}/{name}"), "irq", Vec::new()));
    }
    for n in 0..16 {
        smbus(&mut b, &gic, n, about.chips)?;
    }
    Ok(b.done())
}

fn serial_port(b: &mut Build, gic: &a9::Block, n: u16) -> Result<(), Refused> {
    let path = b.next();
    let setup = serial_mm::Setup { regshift: 2, order: Order::Little, port: serial::Setup::default() };
    let values = [
        ("regshift", Value::Number("uint8", 2)),
        ("endianness", Value::Number("uint8", 2)),
        ("baudbase", Value::Number("uint32", 115_200)),
        ("wakeup", Value::Yes(false)),
        ("chardev", Value::Text("str", String::new())),
    ];
    let slot = b.chip(&path, Made::of::<serial_mm::SerialMm>(setup)?, serial_mm::KIND.name, &[Some(0xf000_1000 + 0x1000 * u64::from(n))], values)?;
    // The port itself, without what puts it in the memory.
    let port = Build::on("", [("baudbase", Value::Number("uint32", 115_200)), ("wakeup", Value::Yes(false)), ("chardev", Value::Text("str", String::new()))]);
    b.thing(format!("{path}/serial"), "serial", port);
    gic.hears(b, &slot, 0, 2 + n);
    b.made.serials.push(slot);
    Ok(())
}

/// One of the buses, with its chips and what is seen of them.
fn smbus(b: &mut Build, gic: &a9::Block, n: u16, chips: &[(u16, u8, Is)]) -> Result<(), Refused> {
    let path = format!("/machine/soc/smbus[{n}]");
    let mut bus = Bus::new();
    // The path of each one, with its type, its bus, its address and what more it says. Their order is that of their places in the bus.
    let mut there = Vec::new();
    let its = format!("{path}/i2c-bus");
    for (_, address, is) in chips.iter().filter(|c| c.0 == n) {
        let at = b.next();
        match is {
            Is::Heat => {
                bus.put(*address, None, Tmp105::new())?;
                there.push((at, "tmp105", its.clone(), *address));
            }
            Is::Bytes => {
                bus.put(*address, None, Eeprom::new(8192, 2, true, &[])?)?;
                there.push((at, "at24c-eeprom", its.clone(), *address));
            }
            Is::Ways(behind) => {
                let ways = bus.put(*address, None, Mux::new(8))?;
                there.push((at.clone(), "pca9548", its.clone(), *address));
                for (way, address) in *behind {
                    bus.put(*address, Some((ways, *way)), Tmp105::new())?;
                    there.push((b.next(), "tmp105", format!("{at}/i2c.{way}"), *address));
                }
            }
        }
    }
    let slot = b.chip(&path, Made::of::<npcm7xx_smbus::Master>(npcm7xx_smbus::Setup { bus })?, npcm7xx_smbus::KIND.name, &[Some(0xf008_0000 + 0x1000 * u64::from(n))], [])?;
    gic.hears(b, &slot, 0, 64 + n);
    let door = b.door(&slot, npcm7xx_smbus::BY_NAME);
    // Who is on each bus.
    let mut buses: Vec<String> = vec![its];
    buses.extend(there.iter().filter(|c| c.1 == "pca9548").flat_map(|c| (0..8).map(|way| format!("{}/i2c.{way}", c.0))));
    for bus in buses {
        let mut values = vec![("hotplug-handler".to_string(), Value::Link("hotplug-handler", String::new()))];
        values.extend(there.iter().filter(|c| c.2 == bus).enumerate().map(|(n, c)| (format!("child[{n}]"), Value::Link(c.1, c.0.clone()))));
        b.thing(bus, "i2c-bus", values);
    }
    for (chip, (at, kind, bus, address)) in there.into_iter().enumerate() {
        let mut values = Build::on(&bus, [("address", Value::Number("uint8", address.into()))]);
        let more = match kind {
            "tmp105" => vec![("temperature", Value::Live("int", door + ((chip as u64) << 8))), ("unnamed-gpio-out[0]", Value::Link("irq", String::new()))],
            "at24c-eeprom" => vec![("rom-size", Value::Number("uint32", 8192)), ("address-size", Value::Number("uint8", 2)), ("writable", Value::Yes(true)), ("drive", Value::Text("str", String::new()))],
            _ => vec![("name", Value::Text("str", String::new()))],
        };
        values.extend(more.into_iter().map(|(name, v)| (name.to_string(), v)));
        b.thing(at, kind, values);
    }
    Ok(())
}

/// The pulses, and those that measure the fans that they turn: `outputs` of the pulses have two each.
fn fans(b: &mut Build, gic: &a9::Block, clocks: &Arc<Slot>, outputs: u16) -> Result<(), Refused> {
    let mut pulses = Vec::new();
    for n in 0..2 {
        let slot = b.plain(&format!("/machine/soc/pwm[{n}]"), &npcm7xx_pwm::KIND, &[Some(0xf010_3000 + 0x1000 * n)], [])?;
        b.by_name(&slot, npcm7xx_pwm::BY_NAME, (0..4).flat_map(|n| [(format!("freq[{n}]"), "uint32", 8 * n), (format!("duty[{n}]"), "uint32", 32 + 8 * n)]));
        b.join(clocks, npcm7xx_clk::PULSES, &slot, npcm7xx_pwm::FREQUENCY);
        gic.hears(b, &slot, npcm7xx_pwm::INTERRUPTS, 93 + n as u16);
        pulses.push(slot);
    }
    let mut meters = Vec::new();
    for n in 0..8 {
        let slot = b.plain(&format!("/machine/soc/mft[{n}]"), &npcm7xx_mft::KIND, &[Some(0xf018_0000 + 0x1000 * u64::from(n))], [])?;
        b.by_name(&slot, npcm7xx_mft::BY_NAME, (0..4).map(|n| (format!("max_rpm[{n}]"), "uint32", 8 * n)));
        b.join(clocks, npcm7xx_clk::FANS, &slot, npcm7xx_mft::FREQUENCY);
        gic.hears(b, &slot, 0, 96 + n);
        ["clock-in", "clock1", "clock2"].iter().for_each(|name| b.thing(format!("/machine/soc/mft[{n}]/{name}"), "clock", Vec::new()));
        meters.push(slot);
    }
    // There are sixteen fans at the most: two on each of the eight outputs, and two in each meter.
    for output in 0..outputs {
        let from = &pulses[usize::from(output / 4)];
        let path = format!("/machine/fan-splitter[{output}]");
        let mut values = Build::on("", [("num-lines", Value::Number("uint16", 2))]);
        for fan in 0..2 {
            b.join(from, output % 4, &meters[usize::from(output)], fan);
            values.push((format!("unnamed-gpio-out[{fan}]"), Value::Link("irq", format!("/machine/soc/mft[{output}]/duty[{fan}]"))));
        }
        // What makes two of one line is seen, but it is no device here.
        b.points(from, output % 4, format!("{path}/unnamed-gpio-in[0]"));
        b.thing(format!("{path}/unnamed-gpio-in[0]"), "irq", Vec::new());
        b.thing(path, "split-irq", values);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use oxhive_engine_base::{Machine, Reset, Space};

    fn made(b: &Board) -> board::Made {
        let m = b.made(&Wanted { program: "arm", cpus: 2, memory: b.memory, held: true, ..Wanted::default() }).unwrap();
        m.machine.reset_all(Reset::On);
        m
    }
    fn get(m: &Machine, at: u64) -> u32 {
        let mut b = [0; 4];
        m.door().read(Space::MEMORY, at, &mut b);
        u32::from_le_bytes(b)
    }
    fn set(m: &Machine, at: u64, value: u32) {
        m.door().write(Space::MEMORY, at, &value.to_le_bytes());
    }
    fn byte(m: &Machine, at: u64) -> u8 {
        let mut b = [0];
        m.door().read(Space::MEMORY, at, &mut b);
        b[0]
    }

    #[test]
    fn each_board_says_which_it_is() {
        for (b, (disabled, straps, size)) in BOARDS.iter().zip([(0, 0x1ff1, 0x1202), (0x0030_0395, 0x1ff9, 0x1202), (0x0030_0395, 0x17f9, 0x1302), (0x0030_0395, 0x1ff9, 0x1302), (0x0030_0395, 0x1ff9, 0x1302)]) {
            let m = made(b);
            let global = |at| get(&m.machine, 0xf080_0000 + at);
            assert_eq!((global(0), global(4), global(0x7c), global(0x9c)), (0x04a9_2750, straps, disabled, size), "{}", b.name);
            assert_eq!((m.processors.len(), m.serials.len(), m.cards.len()), (2, 4, 4));
            // A flash that nobody has written, or nobody.
            assert_eq!(get(&m.machine, 0x8000_0000), if b.name == "mori-bmc" { 0 } else { u32::MAX }, "{}", b.name);
            assert_eq!(get(&m.machine, 0xa000_0000), if ["mori-bmc", "kudo-bmc"].contains(&b.name) { u32::MAX } else { 0 }, "{}", b.name);
            assert_eq!(get(&m.machine, 0xfb00_1000), 0);
        }
        let b = &BOARDS[0];
        for memory in [64 << 20, 192 << 20, 4 << 30] {
            assert!(b.made(&Wanted { program: "arm", cpus: 2, memory, ..Wanted::default() }).is_err());
        }
        assert!(b.made(&Wanted { program: "arm", cpus: 1, memory: b.memory, ..Wanted::default() }).is_err());
    }

    /// Whether this common interrupt waits in the controller.
    fn waits(m: &Machine, irq: u32) -> bool {
        get(m, PRIVATE + 0x1200 + u64::from((irq + 32) / 32 * 4)) >> (irq % 32) & 1 != 0
    }

    #[test]
    fn a_timer_and_a_pin_reach_the_controller() {
        let m = made(&BOARDS[0]);
        let m = &m.machine;
        // The first timer of the second block, after 25 microseconds or so.
        set(m, 0xf000_9008, 100);
        set(m, 0xf000_9000, 1 << 30 | 1 << 29);
        assert!(!waits(m, 37));
        m.step(m.clock.now().after(1_000_000)).unwrap();
        assert!(waits(m, 37) && !waits(m, 32) && !waits(m, 38));
        // A pin that is high by itself.
        assert!(!waits(m, 123));
        set(m, 0xf001_7040, 1);
        assert!(waits(m, 123) && !waits(m, 122));
    }

    #[test]
    fn a_fan_turns_with_its_pulses() {
        let m = made(&BOARDS[0]);
        let m = &m.machine;
        // Output 1 of the second one, half of the time on: fan 10, that is input 0 of meter 5.
        set(m, 0xf010_4018, 99);
        set(m, 0xf010_401c, 49);
        set(m, 0xf010_4008, 0x900);
        for (at, value) in [(0xc, 0x24), (0x8, 0xff), (0xa, 1)] {
            m.door().write(Space::MEMORY, 0xf018_5000 + at, &[value]);
        }
        m.step(m.clock.now().after(1_000_000_000)).unwrap();
        assert_ne!(byte(m, 0xf018_500e) & 0x15, 0);
        assert_eq!(byte(m, 0xf018_400e), 0);
    }

    #[test]
    fn its_thermometers_answer() {
        let m = made(&BOARDS[1]);
        let bus = 0xf008_1000;
        let put = |at: u64, b: u8| m.machine.door().write(Space::MEMORY, bus + at, &[b]);
        put(0xa, 1);
        for (address, there) in [(0x5c, true), (0x48, false)] {
            put(6, 1);
            put(0, address << 1);
            assert_eq!(byte(&m.machine, bus + 2) & 0x10 == 0, there, "{address:#x}");
            put(2, 0x10);
            put(6, 2);
        }
    }
}
