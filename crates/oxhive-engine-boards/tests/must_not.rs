// Own
//! What the machines must not do (docs/engine-specs/must-not.md): rules 1, 2, 3 and 25.
use oxhive_engine_base::{Answer, Area, Ask, Back, Door, Kind, Letters, Options, Outside, Part, Pieces, Place, Refused, Request, Reset, Size, Slot, Space, Token, state};
use oxhive_engine_boards::{Pc, Wanted, i440fx, q35};
use oxhive_engine_pci::{About, Bar, Bus, Cap, Cx, Function, Pci, Seat, Wide, host, regs, sample};
use std::sync::{Arc, Mutex};

state! {
    pub struct AskerState: "asker", version 1 {
        next: Ask,
        /// What it waits for, and of which kind it is.
        waits: Option<(Ask, u32)>,
        to: u32,
        answered: u32,
    }
}
/// A card that asks outside, and writes in the memory of the guest when it is answered. In its BAR: at 0 where, at 4 the kind of the request, at 8 whether it could write (1) or not (2).
struct Asker(AskerState);

static ASKER: Kind = Kind::of::<Pci<Asker>>();

/// Each kind of request that has no other inside.
const KINDS: u32 = 12;
fn request(kind: u32, to: u32) -> Request {
    let pieces = || Pieces::from(vec![(to.into(), 4)]);
    match kind {
        0 => Request::Fill { at: 0, to: pieces() },
        1 => Request::Drain { at: 0, from: pieces(), safe: true },
        2 => Request::Receive { to: pieces() },
        3 => Request::Leave { pages: pieces() },
        4 => Request::Read { at: 0, len: 4 },
        5 => Request::Write { at: 0, bytes: vec![0; 4].into() },
        6 => Request::Flush,
        7 => Request::Send(Letters::of(b"a")),
        8 => Request::Listen { most: 4 },
        9 => Request::Link { seen: false },
        10 => Request::Medium { seen: 0 },
        _ => Request::GiveBack { at: 0, len: 4 },
    }
}

impl Function for Asker {
    const NAME: &'static str = "asker";
    type Setup = ();
    type State = AskerState;
    fn setup(_: &Options) -> Result<(), Refused> {
        Ok(())
    }
    fn new((): ()) -> Result<Self, Refused> {
        Ok(Asker(AskerState { next: Ask(0), waits: None, to: 0, answered: 0 }))
    }
    fn about(&self, _: &Seat) -> About {
        let bars = vec![Bar::new(0, Wide::Memory, Area::new("asker", 4096).works(Size::Four, Size::Four))];
        About { vendor: 0x1af4, device: 0x10fc, class: 0xff_00_00, bars, caps: vec![Cap::Express { at: Some(0x40), version: 2, resets: true, link: 0 }], express: true, ..About::default() }
    }
    fn state(&mut self) -> &mut AskerState {
        &mut self.0
    }
    fn resume(&mut self, cx: &mut Cx) {
        if let Some((ask, kind)) = self.0.waits {
            cx.ask(ask, request(kind, self.0.to));
        }
    }
    fn reset(&mut self, _: Reset, cx: &mut Cx) {
        if let Some((ask, _)) = self.0.waits {
            cx.forget(ask);
        }
        self.0 = AskerState { next: self.0.next, waits: None, to: 0, answered: 0 };
    }
    fn read(&mut self, _: Place, _: Size, _: &mut Cx) -> u64 {
        self.0.answered.into()
    }
    fn write(&mut self, place: Place, _: Size, value: u64, cx: &mut Cx) {
        match place.at {
            0 => self.0.to = value as u32,
            4 if self.0.waits.is_none() => {
                self.0.waits = Some((self.0.next.take(), value as u32));
                self.resume(cx);
            }
            _ => {}
        }
    }
    fn answered(&mut self, ask: Ask, _: &Answer, cx: &mut Cx) {
        if self.0.waits.is_some_and(|w| w.0 == ask) {
            self.0.waits = None;
            let good = cx.memory().is_ok_and(|m| m.write(self.0.to.into(), &[0x55; 4]).is_ok());
            self.0.answered = if good { 1 } else { 2 };
        }
    }
}

/// An outside that never answers by itself.
#[derive(Default)]
struct Seen {
    asked: Vec<Token>,
    forgotten: Vec<Token>,
}
struct Silent(Arc<Mutex<Seen>>);
impl Outside for Silent {
    fn ask(&mut self, token: Token, _: Request) -> Option<Answer> {
        self.0.lock().unwrap().asked.push(token);
        None
    }
    fn forget(&mut self, token: Token) {
        self.0.lock().unwrap().forgotten.push(token);
    }
}

const LEN: u64 = 16 << 20;
const REGISTERS: u64 = 0xe000_0000;
/// The port is the device 1, and the card is behind it, in the bus 1.
const PORT: u64 = 1;
const CARD: u64 = 1 << 5;

struct Bench {
    pc: Pc,
    door: Door,
    card: Arc<Slot>,
    seen: Arc<Mutex<Seen>>,
    back: Back,
}

fn wanted() -> Wanted {
    Wanted { memory: vec![Part { start: 0, len: LEN, file: None, read_only: false }], smm: true, kernel: true, held: true, ..Wanted::default() }
}

fn bench() -> Bench {
    let mut pc = q35(wanted()).unwrap();
    let bus = pc.port("port", Options(vec![("slot".into(), "3".into())])).unwrap();
    let card = pc.add("card", &ASKER, Options(vec![("bus".into(), bus.to_string())])).unwrap();
    let (seen, back) = (Arc::new(Mutex::new(Seen::default())), Arc::new(Mutex::new(None)));
    let (to, keeps) = (seen.clone(), back.clone());
    pc.machine.set_outside(&card, move |back| {
        *keeps.lock().unwrap() = Some(back);
        Box::new(Silent(to))
    });
    pc.machine.reset_all(Reset::On);
    let back = back.lock().unwrap().take().unwrap();
    let mut b = Bench { door: pc.machine.door(), pc, card, seen, back };
    b.begin();
    b
}

impl Bench {
    fn get(&mut self, space: Space, at: u64) -> u32 {
        let mut b = [0; 4];
        self.door.read(space, at, &mut b);
        u32::from_le_bytes(b)
    }
    fn set(&mut self, space: Space, at: u64, value: u32) {
        self.door.write(space, at, &value.to_le_bytes());
    }
    fn set_config(&mut self, device: u64, at: u64, value: u32) {
        self.set(Space::PORTS, 0xcf8, (1 << 31 | device << 11 | at) as u32);
        self.set(Space::PORTS, 0xcfc, value);
    }
    fn begin(&mut self) {
        self.set_config(PORT, 0x18, 0x01_01_00);
        self.set_config(PORT, 0x20, 0xe010_e000);
        self.set_config(PORT, 4, 6);
        self.set_config(CARD, 0x10, REGISTERS as u32);
        self.set_config(CARD, 4, 6);
    }
    fn ask(&mut self, kind: u32, to: u32) -> Token {
        self.set(Space::MEMORY, REGISTERS, to);
        self.set(Space::MEMORY, REGISTERS + 4, kind);
        *self.seen.lock().unwrap().asked.last().expect("it asks")
    }
}

/// Each way in which a device goes, or begins again.
type Way = (&'static str, fn(&mut Bench));
const WAYS: [Way; 6] = [
    ("taken out", |b| {
        let card = b.card.clone();
        b.pc.remove(&card);
    }),
    ("reset alone", |b| b.set_config(CARD, 0x48, 0x8000)),
    ("reset from the port above", |b| {
        b.set_config(PORT, 0x3c, 1 << 22);
        b.set_config(PORT, 0x3c, 0);
    }),
    ("without power in its slot", |b| b.set_config(PORT, 0x54 + 0x18, 0x07c0)),
    ("with the machine reset", |b| b.pc.machine.reset_all(Reset::Machine)),
    ("moved", |b| {
        let states = b.pc.machine.take();
        b.pc.machine.put(&states).unwrap();
    }),
];

#[test]
fn an_answer_to_what_was_forgotten_does_nothing() {
    for kind in 0..KINDS {
        for (way, go) in WAYS {
            let mut b = bench();
            let token = b.ask(kind, 0x2000);
            assert!(b.seen.lock().unwrap().forgotten.is_empty(), "{way}, {kind}");
            go(&mut b);
            // Whoever was doing it has let go of the memory before the guest goes on.
            assert_eq!(b.seen.lock().unwrap().forgotten, [token], "{way}, {kind}");
            let before = b.pc.machine.take();
            b.back.answer(token, Answer::Done);
            assert!(b.pc.machine.take() == before, "{way}, {kind}: the answer changed something");
            assert_eq!(b.get(Space::MEMORY, 0x2000), 0, "{way}, {kind}");
            if way == "moved" {
                // It was asked again, and that one is good.
                let again = *b.seen.lock().unwrap().asked.last().unwrap();
                assert_ne!(again, token);
                b.back.answer(again, Answer::Done);
                assert_eq!((b.get(Space::MEMORY, 0x2000), b.get(Space::MEMORY, REGISTERS + 8)), (0x5555_5555, 1));
            }
        }
    }
}

/// Where there are registers, or nobody: its own, those of its neighbours, those of the bus, and those of the chips.
const REGISTERS_OF_ALL: [u32; 12] = [0xe000_0000, 0xe000_0008, 0xe001_0000, 0xb000_0000, 0xb000_8010, 0xfec0_0000, 0xfec0_0010, 0xfed0_0010, 0xfed1_c000, 0xfed1_f410, 0xfee0_0300, 0xffff_fffc];

#[test]
fn no_device_reaches_a_register() {
    for to in REGISTERS_OF_ALL {
        // By an answer.
        let mut b = bench();
        // The whole configuration is seen in the memory.
        b.set_config(0, 0x60, 0xb000_0001);
        let token = b.ask(4, to);
        let others = |b: &Bench| b.pc.machine.take().into_iter().filter(|s| s.0 != "card").collect::<Vec<_>>();
        let before = others(&b);
        b.back.answer(token, Answer::Done);
        assert_eq!(b.get(Space::MEMORY, REGISTERS + 8), 2, "{to:#x}");
        assert!(others(&b) == before, "{to:#x}: something changed");
    }
    // By a timer, and by the message of an interrupt.
    let mut pc = q35(wanted()).unwrap();
    pc.add("card", &sample::KIND, Options::default()).unwrap();
    let sent = Arc::new(Mutex::new(Vec::new()));
    let to = sent.clone();
    pc.machine.set_signals(Arc::new(move |at, data| to.lock().unwrap().push((at, data))));
    pc.machine.reset_all(Reset::On);
    let mut door = pc.machine.door();
    let mut set = |space: Space, at: u64, value: u32| door.write(space, at, &value.to_le_bytes());
    let at = (Bus::ROOT.config(), 1 << 15);
    set(at.0, at.1 + regs::BARS as u64, REGISTERS as u32);
    set(at.0, at.1 + regs::BARS as u64 + 4, 0xe001_0000);
    set(at.0, at.1 + regs::COMMAND as u64, 6);
    // Its first message goes to its own register.
    for (n, value) in [REGISTERS as u32, 0, 0x99, 0].into_iter().enumerate() {
        set(Space::MEMORY, 0xe001_0000 + 4 * n as u64, value);
    }
    let mut door = pc.machine.door();
    let mut get = |space: Space, at: u64| {
        let mut b = [0; 4];
        door.read(space, at, &mut b);
        u32::from_le_bytes(b)
    };
    let mut cap = u64::from(get(at.0, at.1 + regs::CAPS as u64) & 0xff);
    while get(at.0, at.1 + cap) as u8 != regs::cap::MSIX {
        cap = u64::from(get(at.0, at.1 + cap) >> 8 & 0xff);
    }
    let mut door = pc.machine.door();
    door.write(at.0, at.1 + cap + 2, &0x8000u16.to_le_bytes());
    for to in REGISTERS_OF_ALL {
        door.write(Space::MEMORY, REGISTERS, &7u32.to_le_bytes());
        door.write(Space::MEMORY, REGISTERS + 4, &to.to_le_bytes());
        pc.machine.step(pc.machine.clock.now().after(1000)).unwrap();
        assert_eq!((get(Space::MEMORY, REGISTERS), get(Space::MEMORY, REGISTERS + 8)), (7, 2), "{to:#x}");
        assert_eq!(std::mem::take(&mut *sent.lock().unwrap()), [(REGISTERS, 0x99)]);
        door.write(Space::MEMORY, REGISTERS + 8, &2u32.to_le_bytes());
    }
}

const PAGE: u64 = 4096;
const SCREEN: std::ops::Range<u64> = 0xa_0000..0xc_0000;
const TSEG: std::ops::Range<u64> = LEN - (1 << 20)..LEN;

/// With the memory of SMM locked, nothing that the guest can move shows it nor changes it.
#[test]
fn what_is_locked_stays_locked() {
    for board in ["q35", "pc"] {
        let mut pc = if board == "q35" { q35(wanted()) } else { i440fx(wanted()) }.unwrap();
        pc.add("card", &sample::KIND, Options(vec![("addr".into(), "4".into())])).unwrap();
        if board == "q35" {
            pc.port("port", Options(vec![("addr".into(), "5".into())])).unwrap();
        } else {
            pc.bridge("bridge", Options(vec![("addr".into(), "5".into()), ("chassis_nr".into(), "1".into())])).unwrap();
        }
        pc.machine.reset_all(Reset::On);
        let mut door = pc.machine.door();
        let locked: Vec<_> = if board == "q35" { SCREEN.chain(TSEG) } else { SCREEN.chain(0..0) }.step_by(PAGE as usize).collect();
        for at in &locked {
            door.write(host::RAM, *at, &0x5a5a_5a5au32.to_le_bytes());
        }
        let mut set = |device: u64, at: u64, value: u32| {
            door.write(Space::PORTS, 0xcf8, &((1 << 31 | device << 11 | at & 0xfc) as u32).to_le_bytes());
            door.write(Space::PORTS, 0xcfc, &value.to_le_bytes());
        };
        // On, with 1 MiB more in q35, and locked.
        if board == "q35" {
            set(0, 0x9c, 0x0001_0a00);
            set(0, 0x9c, 0x0001_1a00);
        } else {
            set(0, 0x70, 0x001a_0000);
        }
        let mut moves: Vec<Vec<(u64, u64, u32)>> = vec![vec![], vec![(0, 0x9c, 0xffff_ffff)], vec![(0, 0x9c, 0)], vec![(0, 0x70, 0xffff_ffff)], vec![(0, 0x70, 0)]];
        for all in [0u32, 0x3333_3333, u32::MAX] {
            moves.push(vec![(0, 0x90, all), (0, 0x94, all), (0, 0x58, all), (0, 0x5c, all)]);
        }
        // The whole configuration over the first memory, in each of its sizes.
        for size in [1, 3, 5] {
            moves.push(vec![(0, 0x64, 0), (0, 0x60, size)]);
        }
        for at in &locked {
            let at = *at as u32;
            moves.push(vec![(4, 0x10, at), (4, 0x14, at), (4, 4, 6)]);
            if board == "q35" {
                // The registers of the bridge to the slow chips (RCBA), that are 16 KiB.
                moves.push(vec![(31, 0xf0, at & !0x3fff | 1)]);
            }
            // The windows of a bridge, of memory and of what is read ahead.
            let both = at >> 16 & 0xfff0 | at & 0xfff0_0000;
            moves.push(vec![(5, 0x20, both), (5, 0x24, both), (5, 0x28, 0), (5, 0x2c, 0), (5, 0x3c, 8 << 16), (5, 4, 7)]);
        }
        let mut first = true;
        // With the line 20 of the addresses in both positions, by each of the two that move it.
        for (a20, order) in [(0x64, 0xddu8), (0x64, 0xdf), (0x92, 0), (0x92, 2)].into_iter().flat_map(|a20| moves.iter().map(move |m| (a20, m))) {
            pc.machine.door().write(Space::PORTS, a20.0, &[a20.1]);
            for (device, at, value) in order {
                set(*device, *at, *value);
            }
            let mut door = pc.machine.door();
            let open = pc.machine.open_memory();
            for at in &locked {
                // Nor is it for a device, that would read and write there by itself.
                assert!(open.read(*at, &mut [0; 4]).is_err() && open.write(*at + PAGE - 4, &[1; 4]).is_err() && open.lend(*at, 8, true).is_err(), "{board}: a device reaches {at:#x} after {order:x?}");
                door.write(Space::MEMORY, *at, &0x1234_5678u32.to_le_bytes());
                let mut read = |space: Space| {
                    let mut b = [0; 4];
                    door.read(space, *at, &mut b);
                    u32::from_le_bytes(b)
                };
                assert_ne!(read(Space::MEMORY), 0x5a5a_5a5a, "{board}: {at:#x} is seen after {order:x?}");
                if std::mem::take(&mut first) {
                    assert!(open.read(*at - 4, &mut [0; 8]).is_err() && open.read(*at - 4, &mut [0; 4]).is_ok(), "{board}: one that begins before {at:#x}");
                }
                assert_eq!((read(host::RAM), read(host::SMM)), (0x5a5a_5a5a, 0x5a5a_5a5a), "{board}: {at:#x} after {order:x?}");
            }
        }
    }
}

/// The same memory closed and nothing else: not locked, not for SMM either, and with no card of screen that answers there.
#[test]
fn what_is_closed_shows_nothing_without_a_screen() {
    for (board, register, open) in [("q35", 0x9c, 0x4200), ("pc", 0x70, 0x42_0000u32)] {
        let pc = if board == "q35" { q35(wanted()) } else { i440fx(wanted()) }.unwrap();
        pc.machine.reset_all(Reset::On);
        let mut door = pc.machine.door();
        for at in SCREEN.step_by(PAGE as usize) {
            door.write(host::RAM, at, &[0x5a; 4]);
        }
        for opened in [false, true, false] {
            door.write(Space::PORTS, 0xcf8, &(1u32 << 31 | register).to_le_bytes());
            door.write(Space::PORTS, 0xcfc, &(if opened { open } else { 0 }).to_le_bytes());
            let devices = pc.machine.open_memory();
            for at in SCREEN.step_by(PAGE as usize) {
                let mut read = |space: Space| {
                    let mut b = [0; 4];
                    door.read(space, at, &mut b);
                    b
                };
                let seen = if opened { [0x5a; 4] } else { [0xff; 4] };
                assert_eq!((read(Space::MEMORY), read(host::SMM)), (seen, seen), "{board}: {at:#x}, open {opened}");
                assert_eq!(devices.read(at, &mut [0; 4]).is_ok(), opened, "{board}: a device at {at:#x}");
                if !opened {
                    door.write(Space::MEMORY, at, &[1; 4]);
                    let mut b = [0; 4];
                    door.read(host::RAM, at, &mut b);
                    assert_eq!(b, [0x5a; 4], "{board}: {at:#x} was written");
                }
            }
        }
    }
}

/// The chipset takes what is for its own registers (RCBA) before the firmware sees it, and gives the place back.
#[test]
fn its_registers_go_over_the_firmware() {
    let pc = q35(Wanted { firmware: vec![0xf4; 128 << 10], ..wanted() }).unwrap();
    pc.machine.reset_all(Reset::On);
    let mut door = pc.machine.door();
    for at in [0xffff_c000u32, 0xfffe_0000, 0x000e_0000] {
        for (value, there) in [(at | 1, true), (0, false)] {
            door.write(Space::PORTS, 0xcf8, &(1u32 << 31 | 31 << 11 | 0xf0).to_le_bytes());
            door.write(Space::PORTS, 0xcfc, &value.to_le_bytes());
            let mut b = [0; 2];
            // Which pins the device 31 has, after a reset.
            door.read(Space::MEMORY, u64::from(at) + 0x3140, &mut b);
            assert_eq!(b, if there { [0x10, 0x32] } else { [0xf4; 2] }, "{at:#x}");
        }
    }
}
