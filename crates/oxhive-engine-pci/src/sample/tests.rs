// Own
use super::*;
use crate::regs;
use std::sync::{Arc, Mutex};

#[test]
fn it_keeps_the_laws() {
    trial::laws::<Pci<Sample>>(&(SEAT, Setup { messages: 4 }));
    trial::laws::<Pci<Sample>>(&(Seat { link: Link::Root, ..SEAT }, Setup { messages: 200 }));
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<Pci<Sample>>(&(SEAT, Setup { messages: 1 }), &[include_str!("states/1.hex")]);
}

#[derive(Default)]
struct Pin(Mutex<Vec<bool>>);
impl Sink for Pin {
    fn line(&self, _: u16, high: bool) {
        self.0.lock().unwrap().push(high);
    }
}

struct Bench {
    machine: Arc<Machine>,
    slot: Arc<Slot>,
    door: Door,
    pin: Arc<Pin>,
    sent: Arc<Mutex<Vec<(u64, u32)>>>,
}

fn bench() -> Bench {
    bench_with("pci")
}
fn bench_with(link: &str) -> Bench {
    let memory = Memory::new(vec![Part { start: 0, len: 0x10000, file: None, read_only: false }]).unwrap();
    let machine = Machine::new(oxhive_engine_base::Setup { memory, held: true, nobody_in_ports: 0xff, nobody: 0 });
    // Where there is nothing of the machine, its bus is seen.
    let shows = |space| Window { space: Space::MEMORY, at: 0, len: 1 << 32, rank: -1, shows: (space, 0), read_only: false, written: None };
    machine.window(0, Some(shows(Bus::ROOT.memory())));
    let options = Options([("addr", "3"), ("messages", "70"), ("link", link)].map(|(n, v)| (n.into(), v.into())).into());
    let slot = machine.add("s", KIND.make(&options).unwrap()).unwrap();
    let pin = Arc::new(Pin::default());
    machine.join_sink(&slot, crate::FunctionLines::of(slot.shape()).unwrap().out, pin.clone(), 0);
    let sent = Arc::new(Mutex::new(Vec::new()));
    let to = sent.clone();
    machine.set_signals(Arc::new(move |at, data| to.lock().unwrap().push((at, data))));
    machine.reset(&slot, Reset::On);
    Bench { door: machine.door(), machine, slot, pin, sent }
}

const REGISTERS: u64 = 0xe000_0000;
const TABLE: u64 = 0xe001_0000;

impl Bench {
    fn config(&mut self, at: usize) -> u32 {
        let mut b = [0; 4];
        self.door.read(Bus::ROOT.config(), 3 << 15 | at as u64, &mut b);
        u32::from_le_bytes(b)
    }
    fn set_config(&mut self, at: usize, value: u32) {
        self.door.write(Bus::ROOT.config(), 3 << 15 | at as u64, &value.to_le_bytes());
    }
    fn get(&mut self, at: u64) -> u32 {
        let mut b = [0; 4];
        self.door.read(Space::MEMORY, at, &mut b);
        u32::from_le_bytes(b)
    }
    fn set(&mut self, at: u64, value: u32) {
        self.door.write(Space::MEMORY, at, &value.to_le_bytes());
    }
    fn begin(&mut self) {
        self.set_config(regs::BARS, REGISTERS as u32);
        self.set_config(regs::BARS + 4, TABLE as u32);
        self.set_config(regs::COMMAND, 6);
    }
    /// Has it read the 4 bytes at 0x100, and waits.
    fn work(&mut self) {
        self.set(REGISTERS + 4, 0x100);
        let now = self.machine.clock.now();
        self.machine.step(now.after(1000)).unwrap();
    }
    fn cap(&mut self, id: u8) -> usize {
        let mut at = self.config(regs::CAPS) as usize & 0xff;
        while at != 0 {
            let c = self.config(at);
            if c as u8 == id {
                return at;
            }
            at = (c >> 8) as usize & 0xff;
        }
        panic!("it has no capability {id}");
    }
    fn pins(&self) -> Vec<bool> {
        std::mem::take(&mut *self.pin.0.lock().unwrap())
    }
    fn sent(&self) -> Vec<(u64, u32)> {
        std::mem::take(&mut *self.sent.lock().unwrap())
    }
}

#[test]
fn what_it_is_and_how_its_bars_are_measured() {
    let mut b = bench();
    assert_eq!(b.config(0), 0x10ff_1af4);
    assert_eq!(b.config(regs::SUBSYSTEM), 0x1100_1af4);
    assert_eq!(b.config(regs::REVISION), 0xff00_0000);
    assert_eq!(b.config(regs::LINE), 0x100);
    b.set_config(regs::BARS, u32::MAX);
    assert_eq!(b.config(regs::BARS), 0xffff_f000);
    b.set_config(regs::BARS + 8, u32::MAX);
    assert_eq!(b.config(regs::BARS + 8), 0);
    // What it is cannot be changed.
    b.set_config(0, 0);
    assert_eq!(b.config(0), 0x10ff_1af4);
}

#[test]
fn it_is_where_the_guest_puts_it() {
    let mut b = bench();
    b.set(REGISTERS, 7);
    assert_eq!(b.get(REGISTERS), 0);
    b.begin();
    b.set(REGISTERS, 7);
    assert_eq!(b.get(REGISTERS), 7);
    b.set_config(regs::BARS, 0xd000_0000);
    assert_eq!((b.get(REGISTERS), b.get(0xd000_0000)), (0, 7));
    // Asleep it has only its configuration.
    let power = b.cap(regs::cap::POWER);
    b.set_config(power + 4, 3);
    assert_eq!(b.get(0xd000_0000), 0);
    b.set_config(power + 4, 1);
    assert_eq!(b.config(power + 4) & 3, 3);
    b.set_config(power + 4, 0);
    assert_eq!(b.get(0xd000_0000), 7);
    b.set_config(regs::COMMAND, 4);
    assert_eq!(b.get(0xd000_0000), 0);
}

#[test]
fn its_program_for_the_firmware() {
    let at = std::env::temp_dir().join(format!("oxhive-sample-{}", std::process::id()));
    std::fs::write(&at, [0x55, 0xaa, 1]).unwrap();
    let machine = bench().machine;
    let options = |size: &str| Options([("addr", "4"), ("romfile", at.to_str().unwrap()), ("romsize", size)].map(|(n, v)| (n.into(), v.into())).into());
    assert!(KIND.make(&options("2")).is_err());
    let slot = machine.add("rom", KIND.make(&options("65536")).unwrap()).unwrap();
    machine.reset(&slot, Reset::On);
    let mut door = machine.door();
    let mut b = [0; 4];
    let config = |at: usize| 4 << 15 | at as u64;
    door.write(Bus::ROOT.config(), config(regs::ROM), &[0xff; 4]);
    door.read(Bus::ROOT.config(), config(regs::ROM), &mut b);
    assert_eq!(u32::from_le_bytes(b), 0xffff_0001);
    door.write(Bus::ROOT.config(), config(regs::ROM), &0xd000_0001u32.to_le_bytes());
    door.write(Bus::ROOT.config(), config(regs::COMMAND), &[2]);
    door.read(Space::MEMORY, 0xd000_0000, &mut b);
    assert_eq!(b, [0x55, 0xaa, 1, 0]);
    std::fs::remove_file(at).unwrap();
}

#[test]
fn its_pin() {
    let mut b = bench();
    b.machine.memory().write(0x100, &9u32.to_le_bytes()).unwrap();
    b.begin();
    b.work();
    assert_eq!((b.get(REGISTERS), b.get(REGISTERS + 8), b.pins()), (9, READ, vec![true]));
    assert_eq!(b.config(regs::COMMAND) >> 16 & 8, 8);
    // Closed by the guest nobody sees it, but the status says that it is there.
    b.set_config(regs::COMMAND, 0x406);
    assert_eq!((b.pins(), b.config(regs::COMMAND) >> 16 & 8), (vec![false], 8));
    b.set_config(regs::COMMAND, 6);
    b.set(REGISTERS + 8, 1);
    assert_eq!((b.pins(), b.config(regs::COMMAND) >> 16 & 8), (vec![true, false], 0));
    // Without leave to be master it reads nothing.
    b.set_config(regs::COMMAND, 2);
    b.work();
    assert_eq!(b.get(REGISTERS + 8), FAILED);
}

#[test]
fn its_messages() {
    let mut b = bench();
    b.begin();
    let msi = b.cap(regs::cap::MSI);
    b.set_config(msi + 4, 0xfee0_1000);
    b.set_config(msi + 12, 0x4041);
    // It asks for more than there are.
    b.set_config(msi, 0x51 << 16);
    assert_eq!(b.config(msi) >> 16, 0x0193);
    b.work();
    assert_eq!((b.sent(), b.pins()), (vec![(0xfee0_1000, 0x4040)], vec![]));
    // Held, it waits.
    b.set_config(msi + 16, u32::MAX);
    assert_eq!(b.config(msi + 16), 3);
    b.work();
    assert_eq!((b.sent(), b.config(msi + 20)), (vec![], 1));
    b.set_config(msi + 16, 0);
    assert_eq!((b.sent(), b.config(msi + 20)), (vec![(0xfee0_1000, 0x4040)], 0));
    // One that is not master of the bus loses it.
    b.set_config(regs::COMMAND, 2);
    b.work();
    b.set_config(regs::COMMAND, 6);
    assert_eq!((b.sent(), b.config(msi + 20)), (vec![], 0));
}

#[test]
fn its_table_of_messages() {
    let mut b = bench();
    b.begin();
    let msix = b.cap(regs::cap::MSIX);
    assert_eq!((b.config(msix) >> 16, b.config(msix + 4), b.config(msix + 8)), (69, 1, 2049));
    assert_eq!(b.get(TABLE + 12), 1);
    b.set(TABLE, 0xfee0_2000);
    b.set(TABLE + 8, 0x55);
    b.set_config(msix, 0x8000 << 16);
    b.work();
    assert_eq!((b.sent(), b.get(TABLE + 2048), b.pins()), (vec![], 1, vec![]));
    b.set(TABLE + 12, 0);
    assert_eq!((b.sent(), b.get(TABLE + 2048)), (vec![(0xfee0_2000, 0x55)], 0));
    // All held at once.
    b.set_config(msix, 0xc000 << 16);
    b.work();
    assert_eq!(b.sent(), vec![]);
    b.set_config(msix, 0x8000 << 16);
    assert_eq!(b.sent(), vec![(0xfee0_2000, 0x55)]);
}

#[test]
fn a_slot_without_power_and_one_that_resets() {
    let mut b = bench();
    b.begin();
    b.set(REGISTERS, 5);
    let crate::FunctionLines { off, reset, .. } = crate::FunctionLines::of(b.slot.shape()).unwrap();
    b.machine.set_line(&b.slot, off, true);
    assert_eq!((b.config(0), b.get(REGISTERS)), (0, 0));
    b.machine.set_line(&b.slot, off, false);
    assert_eq!((b.config(0), b.config(regs::BARS)), (0x10ff_1af4, 0));
    b.begin();
    b.set(REGISTERS, 5);
    b.machine.set_line(&b.slot, reset, true);
    b.machine.set_line(&b.slot, reset, false);
    assert_eq!(b.config(regs::BARS), 0);
    b.begin();
    assert_eq!(b.get(REGISTERS), 0);
}

#[test]
fn it_is_reset_alone() {
    let mut b = bench_with("root");
    b.begin();
    b.set(REGISTERS, 5);
    let at = b.cap(regs::cap::EXPRESS);
    assert_eq!((b.config(at) >> 16, b.config(at + 4), b.config(at + 0x0c)), (0x92, 0x1000_8020, 0x411));
    b.set_config(at + 8, 0xffff_7fff);
    assert_eq!((b.config(at + 8), b.config(regs::BARS)), (0x000f, REGISTERS as u32));
    b.set_config(at + 8, 0x8000);
    assert_eq!((b.config(at + 8), b.config(regs::BARS), b.config(regs::COMMAND) & 0xffff), (0, 0, 0));
    b.begin();
    assert_eq!(b.get(REGISTERS), 0);
}

#[test]
fn what_cannot_be_is_refused() {
    let with = |change: fn(&mut About)| {
        let mut about = Sample { setup: Setup { messages: 1 }, s: NEW }.about(&SEAT);
        change(&mut about);
        crate::layout::Layout::new(about, SEAT).is_err()
    };
    assert!(!with(|_| {}));
    assert!(with(|a| a.bars[0].size = 5000));
    assert!(with(|a| a.bars[0].size = 2048));
    assert!(with(|a| a.bars[1].number = 0));
    assert!(with(|a| a.bars[0].wide = Wide::Memory64));
    assert!(with(|a| a.pin = Some(4)));
    assert!(with(|a| a.caps.push(Cap::Plain { id: 9, at: Some(0x42), bytes: vec![0; 4], mask: vec![], clears: vec![] })));
    assert!(with(|a| a.caps.push(Cap::Plain { id: 9, at: None, bytes: vec![0; 250], mask: vec![], clears: vec![] })));
    assert!(with(|a| a.extended.push(crate::Extended { id: 1, version: 1, at: 0x100, bytes: vec![], mask: vec![], clears: vec![] })));
    for (bus, addr) in [("0", "20"), ("0", "1.8"), ("0", "+1"), ("0", ""), ("5000", "1")] {
        let options = Options([("addr", addr), ("bus", bus)].map(|(n, v)| (n.into(), v.into())).into());
        assert!(KIND.make(&options).is_err(), "{bus} {addr}");
    }
}

/// One whose messages another one gives, and with a ROM. What it was told is kept outside, for the test.
type Told = Arc<Mutex<Vec<(u32, Option<(u64, u32)>)>>>;
struct Routed(Told, NothingState);
state! {
    struct NothingState: "routed", version 1 {
        nothing: bool,
    }
}
impl Function for Routed {
    const NAME: &'static str = "routed";
    type Setup = Told;
    type State = NothingState;
    const ROUTES: bool = true;
    fn setup(_: &Options) -> Result<Told, Refused> {
        Ok(Told::default())
    }
    fn new(told: Told) -> Result<Self, Refused> {
        Ok(Routed(told, NothingState { nothing: false }))
    }
    fn about(&self, _: &Seat) -> About {
        let (msix, bar) = Cap::msix_alone(1, 3);
        About { vendor: 0x1af4, device: 1, class: 0xff_00_00, bars: vec![bar], caps: vec![msix], rom: (0..3000).map(|n| n as u8).collect(), ..About::default() }
    }
    fn state(&mut self) -> &mut NothingState {
        &mut self.1
    }
    fn resume(&mut self, _: &mut Cx) {}
    fn reset(&mut self, _: Reset, _: &mut Cx) {}
    fn routed(&mut self, n: u32, to: Option<(u64, u32)>, _: &mut Cx) {
        self.0.lock().unwrap().push((n, to));
    }
}

#[test]
fn its_rom_and_where_its_messages_go() {
    trial::laws::<Pci<Routed>>(&(SEAT, Told::default()));
    let machine = Machine::new(oxhive_engine_base::Setup { memory: Memory::default(), held: true, nobody_in_ports: 0xff, nobody: 0 });
    let told = Told::default();
    let slot = machine.add("s", Made::of::<Pci<Routed>>((SEAT, told.clone())).unwrap()).unwrap();
    machine.reset(&slot, Reset::On);
    let mut door = machine.door();
    let mut set = |space, at: u64, value: u32| door.write(space, at, &value.to_le_bytes());
    let (config, memory) = (u64::from(SEAT.devfn) << 12, Bus::ROOT.memory());
    let mut look = machine.door();
    let mut get = |space, at: u64| {
        let mut b = [0; 4];
        look.read(space, at, &mut b);
        u32::from_le_bytes(b)
    };
    // The ROM has 4 KiB, and is seen only with its bit.
    let rom = config + regs::ROM as u64;
    set(Bus::ROOT.config(), rom, u32::MAX);
    assert_eq!(get(Bus::ROOT.config(), rom), 0xffff_f001);
    set(Bus::ROOT.config(), rom, 0x20_0000);
    set(Bus::ROOT.config(), config + regs::BARS as u64 + 4, 0x10_0000);
    set(Bus::ROOT.config(), config + regs::COMMAND as u64, 6);
    assert_eq!(get(memory, 0x20_0004), 0);
    set(Bus::ROOT.config(), rom, 0x20_0001);
    set(memory, 0x20_0004, 0);
    assert_eq!((get(memory, 0x20_0004), get(memory, 0x20_0ffc)), (0x0706_0504, 0));

    let now = || std::mem::take(&mut *told.lock().unwrap());
    let cap = config + u64::from(get(Bus::ROOT.config(), config + regs::CAPS as u64) & 0xff);
    for (at, value) in [(0x10, 0xfee0_1000), (0x18, 0x41), (0x1c, 0)] {
        set(memory, 0x10_0000 + at, value);
    }
    assert_eq!(now(), []);
    set(Bus::ROOT.config(), cap, 0x8000_0000);
    assert_eq!(now(), [(1, Some((0xfee0_1000, 0x41)))]);
    set(memory, 0x10_0018, 0x42);
    assert_eq!(now(), [(1, Some((0xfee0_1000, 0x42)))]);
    // Another engine is told all of it.
    machine.put(&machine.take()).unwrap();
    assert_eq!(now(), [(1, Some((0xfee0_1000, 0x42)))]);
    set(memory, 0x10_001c, 1);
    assert_eq!(now(), [(1, None)]);
    set(memory, 0x10_001c, 0);
    set(Bus::ROOT.config(), config + regs::COMMAND as u64, 2);
    assert_eq!(now().last(), Some(&(1, None)));
}
