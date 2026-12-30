// Own
//! Very small guests, of a few instructions, that see by themselves whether something is lost. They need `/dev/kvm`: without it they are left out, or fail if `OXHIVE_KVM_MUST` is there.
#![cfg(target_arch = "x86_64")]
use oxhive_engine_base::*;
use oxhive_engine_kvm::{Bell, Bells, Chips, CpuState, Event, EventFd, Hyper, Model, Route, Vm, Whom};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

state! {
    struct TellerState: "teller", version 1 {
        /// How many of each: written and read at a port, in memory, and in strings.
        written: [u32; 3],
        read: [u32; 3],
        wrong: u32,
    }
}

/// Every number that it is given has to be the next one, and it gives the next one each time. An access that is lost or done twice is seen here or in the guest.
struct Teller {
    s: TellerState,
    /// For the test: how many rounds, and how many wrong.
    seen: Arc<[AtomicU64; 2]>,
}

const IN_A_STRING: u32 = 64;

impl Device for Teller {
    const NAME: &'static str = "teller";
    type Setup = Arc<[AtomicU64; 2]>;
    type State = TellerState;
    fn setup(_: &Options) -> Result<Self::Setup, Refused> {
        Ok(Arc::default())
    }
    fn new(seen: Self::Setup) -> Result<Self, Refused> {
        Ok(Teller { s: TellerState { written: [0; 3], read: [0; 3], wrong: 0 }, seen })
    }
    fn shape(&self) -> Shape {
        let area = |name| Area::new(name, 16).accepts(Size::One, Size::Four).works(Size::Four, Size::Four);
        Shape { areas: vec![area("ports"), area("memory")], lines_in: vec![], lines_out: vec![] }
    }
    fn state(&mut self) -> &mut TellerState {
        &mut self.s
    }
    fn resume(&mut self, _: &mut Cx) {}
    fn reset(&mut self, _: Reset, _: &mut Cx) {
        self.s = TellerState { written: [0; 3], read: [0; 3], wrong: 0 };
    }
    fn read(&mut self, place: Place, _: Size, _: &mut Cx) -> u64 {
        let which = if place.at == 8 { 2 } else { usize::from(place.area) };
        self.s.read[which] += 1;
        let n = self.s.read[which];
        u64::from(if which == 2 { (n - 1) % IN_A_STRING } else { n })
    }
    fn write(&mut self, place: Place, _: Size, value: u64, _: &mut Cx) {
        if place.at == 12 {
            // The guest saw something wrong.
            self.s.wrong += 1;
        } else {
            let which = if place.at == 8 { 2 } else { usize::from(place.area) };
            self.s.written[which] += 1;
            let n = self.s.written[which];
            self.s.wrong += u32::from(value != u64::from(if which == 2 { (n - 1) % IN_A_STRING } else { n }));
        }
        self.seen[0].store(self.s.written[0].into(), Relaxed);
        self.seen[1].store(self.s.wrong.into(), Relaxed);
    }
}

const CODE: u64 = 0x1000;
const MEMORY: u64 = 0x8_0000;

struct Small {
    machine: Arc<Machine>,
    vm: Vm,
    events: mpsc::Receiver<Event>,
    seen: Arc<[AtomicU64; 2]>,
}

fn there_is() -> bool {
    let there = oxhive_engine_kvm::there_is();
    assert!(there || std::env::var_os("OXHIVE_KVM_MUST").is_none(), "there is no KVM here");
    if !there {
        eprintln!("left out: there is no KVM here");
    }
    there
}

/// One processor in real mode with 512 KiB, that begins at `CODE`.
fn small(code: &[u8], chips: Chips) -> Small {
    let memory = Memory::new(vec![Part { start: 0, len: MEMORY, file: None, read_only: false }]).unwrap();
    memory.write(CODE, code).unwrap();
    let machine = Machine::new(Setup { memory, held: false, nobody_in_ports: 0xff, nobody: 0 });
    let (to, events) = mpsc::channel();
    let mut vm = Vm::new(&machine, &oxhive_engine_kvm::Setup { chips, ..Default::default() }, move |e| drop(to.send(e))).unwrap();
    let seen: Arc<[AtomicU64; 2]> = Arc::default();
    let slot = machine.add("teller", Made::of::<Teller>(seen.clone()).unwrap()).unwrap();
    machine.place(&slot, 0, Some((Space::PORTS, 0x500)));
    machine.place(&slot, 1, Some((Space::MEMORY, 0xd_0000)));
    machine.reset_all(Reset::On);
    let leaves = vm.leaves(0).unwrap();
    vm.add_cpu(0, &leaves).unwrap();
    begin(&vm);
    Small { machine, vm, events, seen }
}

fn begin(vm: &Vm) {
    vm.cpus()[0]
        .registers(|r, s| {
            (s.cs.base, s.cs.selector) = (0, 0);
            // Its local APIC, that real mode does not reach.
            s.gs.base = 0xfee0_0000;
            (r.rip, r.rsp, r.rflags) = (CODE, 0xf00, 2);
        })
        .unwrap();
}

fn wait(what: &str, done: impl Fn() -> bool) {
    let began = Instant::now();
    while !done() {
        assert!(began.elapsed() < Duration::from_secs(20), "{what}");
        std::thread::sleep(Duration::from_micros(200));
    }
}

/// Writes and reads the next number at a port, in memory and in strings, for ever.
fn counting() -> Vec<u8> {
    let mut code = vec![
        0xfc, // cld
        0x66, 0x31, 0xdb, // xor ebx, ebx
        0xb8, 0x00, 0xd0, 0x8e, 0xe0, // mov ax, 0xd000; mov fs, ax
    ];
    let again = code.len();
    let mut bad = Vec::new();
    code.extend([0x66, 0x43, 0x66, 0x89, 0xd8]); // inc ebx; mov eax, ebx
    code.extend([0xba, 0x00, 0x05, 0x66, 0xef]); // mov dx, 0x500; out dx, eax
    code.extend([0xba, 0x04, 0x05, 0x66, 0xed]); // mov dx, 0x504; in eax, dx
    code.extend([0x66, 0x39, 0xd8, 0x75, 0]); // cmp eax, ebx; jne bad
    bad.push(code.len());
    code.extend([0x64, 0x66, 0xa3, 0x00, 0x00]); // mov fs:[0], eax
    code.extend([0x64, 0x66, 0xa1, 0x04, 0x00]); // mov eax, fs:[4]
    code.extend([0x66, 0x39, 0xd8, 0x75, 0]);
    bad.push(code.len());
    code.extend([0xba, 0x08, 0x05]); // mov dx, 0x508
    code.extend([0xbe, 0x00, 0x20, 0xb9, 0x40, 0x00, 0xf3, 0x66, 0x6f]); // mov si, 0x2000; mov cx, 64; rep outsd
    code.extend([0xbf, 0x00, 0x30, 0xb9, 0x40, 0x00, 0xf3, 0x66, 0x6d]); // mov di, 0x3000; mov cx, 64; rep insd
    code.extend([0xbe, 0x00, 0x20, 0xbf, 0x00, 0x30, 0xb9, 0x40, 0x00, 0xf3, 0x66, 0xa7, 0x75, 0]); // the same two, 64; repe cmpsd; jne bad
    bad.push(code.len());
    code.extend([0xeb, (again as i32 - code.len() as i32 - 2) as u8]); // jmp again
    for b in bad {
        code[b - 1] = (code.len() - b) as u8;
    }
    code.extend([0xba, 0x0c, 0x05, 0x66, 0xef, 0xf4, 0xeb, 0xfd]); // bad: mov dx, 0x50c; out dx, eax; hlt; jmp to the hlt
    code
}

#[test]
fn no_access_is_lost_nor_done_twice() {
    if !there_is() {
        return;
    }
    let new = || {
        let s = small(&counting(), Chips::Kernel);
        for n in 0..IN_A_STRING {
            s.machine.memory().store_u32(0x2000 + u64::from(n) * 4, n).unwrap();
        }
        s
    };
    let mut s = new();
    let mut chance = 0x9e37_79b9_7f4a_7c15u64;
    let (mut before, mut moves, mut still) = (0, 0, 0);
    let began = Instant::now();
    // Each access is an exit, and a node that is itself a machine does few of them: there it takes more rounds.
    for round in 0.. {
        if round >= 4000 && before > 100 {
            break;
        }
        assert!(began.elapsed() < Duration::from_secs(120), "in {round} rounds it did only {before}");
        chance ^= chance << 13;
        chance ^= chance >> 7;
        chance ^= chance << 17;
        s.vm.go().unwrap();
        let until = Instant::now() + Duration::from_nanos(chance % 200_000);
        while Instant::now() < until {
            std::hint::spin_loop();
        }
        s.vm.stop().unwrap();
        let now = s.seen[0].load(Relaxed);
        assert_eq!(s.seen[1].load(Relaxed), 0, "in round {round}, after {now}");
        still += u32::from(now == before);
        before = now;
        if round % 40 == 0 {
            // Everything to another machine, and this one ends.
            let to = new();
            let mut all = vec![0; MEMORY as usize];
            s.machine.memory().read(0, &mut all).unwrap();
            to.machine.memory().write(0, &all).unwrap();
            to.machine.clock.set(s.machine.clock.now()).unwrap();
            to.machine.put(&s.machine.take()).unwrap();
            let state = s.vm.take().unwrap();
            to.vm.put(&state).unwrap();
            s = to;
            moves += 1;
        }
    }
    eprintln!("{before} rounds of 260 accesses, {moves} moves, {still} stops without a whole round");
    assert!(s.events.try_recv().is_err());
}

/// Programs what `on` says, waits for interrupts with the vector `vector`, and counts them at 0x600.
fn waiting(on: &[u8], vector: u8, end: &[u8]) -> Vec<u8> {
    let at = u16::from(vector) * 4;
    let handler = CODE as u16 + 0x100;
    let mut code = vec![0xfa, 0xc7, 0x06]; // cli; mov word [at], handler
    code.extend(at.to_le_bytes().into_iter().chain(handler.to_le_bytes()));
    code.extend([0xc7, 0x06]); // mov word [at + 2], 0
    code.extend((at + 2).to_le_bytes().into_iter().chain([0, 0]));
    code.extend(on);
    code.extend([0xfe, 0x06, 0x02, 0x06, 0xfb, 0xf4, 0xeb, 0xfd]); // inc byte [0x602]; sti; hlt; jmp to the hlt
    assert!(code.len() < 0x100);
    code.resize(0x100, 0x90);
    code.extend([0xff, 0x06, 0x00, 0x06]); // inc word [0x600]
    code.extend(end);
    code.push(0xcf); // iret
    code
}

#[test]
fn interrupts_come_by_line_by_file_and_by_message() {
    if !there_is() {
        return;
    }
    // The 8259 from vector 8 on, with only its line 4.
    let on: Vec<u8> = [(0x20, 0x11), (0x21, 8), (0x21, 4), (0x21, 1), (0x21, 0xef)].iter().flat_map(|(port, v)| [0xb0, *v, 0xe6, *port]).collect();
    let s = small(&waiting(&on, 12, &[0x50, 0xb0, 0x20, 0xe6, 0x20, 0x58]), Chips::Kernel);
    let m = s.machine.memory();
    let count = || m.load_u16(0x600).unwrap();
    let from = EventFd::new(0).unwrap();
    s.vm.interrupt_from(&from, 4, true).unwrap();
    s.vm.go().unwrap();
    wait("it is not ready", || m.load_u8(0x602).unwrap() == 1);
    let lines = s.vm.lines().unwrap();
    for n in 0..100 {
        // Two devices with the same line: it goes up once.
        lines.line(4, true);
        lines.line(4, true);
        lines.line(4, false);
        wait("it did not come by the line", || count() == 2 * n + 1);
        lines.line(4, false);
        from.write(1).unwrap();
        wait("it did not come by the file", || count() == 2 * n + 2);
    }
    // One that comes while it is stopped is there when it goes on.
    s.vm.stop().unwrap();
    from.write(1).unwrap();
    std::thread::sleep(Duration::from_millis(20));
    assert_eq!(count(), 200);
    s.vm.go().unwrap();
    wait("the one of before was lost", || count() == 201);

    // Now with our own chips, and only the local APIC of the kernel. On, and at the end its own end.
    let s = small(&waiting(&[0x65, 0x66, 0xc7, 0x06, 0xf0, 0x00, 0xff, 0x01, 0x00, 0x00], 0x40, &[0x65, 0x66, 0xc7, 0x06, 0xb0, 0x00, 0, 0, 0, 0]), Chips::Split);
    assert!(s.vm.lines().is_err());
    let m = s.machine.memory();
    let count = || m.load_u16(0x600).unwrap();
    let ends: Arc<AtomicU64> = Arc::default();
    let its = ends.clone();
    s.vm.on_end(move |vector| {
        assert_eq!(vector, 0x40);
        its.fetch_add(1, Relaxed);
    });
    let gsi = s.vm.new_route();
    assert_eq!(gsi, 24);
    let level = 3 << 14;
    s.vm.set_routes(&[(gsi, Some(Route { at: 0xfee0_0000, data: 0x40 })), (4, Some(Route { at: 0xfee0_0000, data: 0x40 | level }))]).unwrap();
    assert!(s.vm.set_routes(&[(25, None)]).is_err());
    let (edge, pin) = (EventFd::new(0).unwrap(), EventFd::new(0).unwrap());
    s.vm.interrupt_from(&edge, gsi, true).unwrap();
    s.vm.interrupt_from(&pin, 4, true).unwrap();
    s.vm.go().unwrap();
    wait("it is not ready", || m.load_u8(0x602).unwrap() == 1);
    for n in 0..100 {
        edge.write(1).unwrap();
        wait("the message did not come", || count() == 2 * n + 1);
        pin.write(1).unwrap();
        wait("that of our pin did not come", || count() == 2 * n + 2);
        wait("we were not told of its end", || ends.load(Relaxed) > u64::from(n));
    }
    s.vm.interrupt_from(&edge, gsi, false).unwrap();
    s.vm.free_route(gsi).unwrap();
    assert_eq!(s.vm.new_route(), gsi);
}

#[test]
fn a_bell_rings_without_coming_out() {
    if !there_is() {
        return;
    }
    // mov dx, 0x600; mov al, 7; out dx, al; mov al, 8; out dx, al; mov byte [0x602], 1; cli; hlt
    let s = small(&[0xba, 0x00, 0x06, 0xb0, 7, 0xee, 0xb0, 8, 0xee, 0xc6, 0x06, 0x02, 0x06, 1, 0xfa, 0xf4], Chips::Kernel);
    // With O_NONBLOCK: reading one that has not rung is an error.
    let bell = EventFd::new(0o4000).unwrap();
    s.vm.bell(&bell, Space::PORTS, 0x600, Some((Size::One, 7)), true).unwrap();
    s.vm.go().unwrap();
    wait("it did not get to its end", || s.machine.memory().load_u8(0x602).unwrap() == 1);
    assert_eq!((bell.read().unwrap(), s.vm.cpus()[0].exits()[0]), (1, 1));
    // Once it is taken away the guest does not ring it any more: both writes come out.
    s.vm.bell(&bell, Space::PORTS, 0x600, Some((Size::One, 7)), false).unwrap();
    s.vm.stop().unwrap();
    s.vm.reset().unwrap();
    s.machine.memory().store_u8(0x602, 0).unwrap();
    begin(&s.vm);
    s.vm.go().unwrap();
    wait("it did not get to its end again", || s.machine.memory().load_u8(0x602).unwrap() == 1);
    assert_eq!((bell.read().is_err(), s.vm.cpus()[0].exits()[0]), (true, 3));
}

/// A guest asks for SMIs faster than another of its processors takes them: they do not pile up.
#[test]
fn smis_without_rest_take_no_memory() {
    if !there_is() {
        return;
    }
    const SMM: Space = Space(9);
    let machine = Machine::new(Setup { memory: Memory::new(vec![Part { start: 0, len: MEMORY, file: None, read_only: false }]).unwrap(), held: false, nobody_in_ports: 0xff, nobody: 0 });
    machine.window(0, Some(Window { space: SMM, at: 0, len: 1 << 32, rank: 0, shows: (Space::MEMORY, 0), read_only: false, written: None }));
    let mut vm = Vm::new(&machine, &oxhive_engine_kvm::Setup { smm: Some(SMM), ..Default::default() }, |_| {}).unwrap();
    machine.reset_all(Reset::On);
    vm.add_cpu(0, &vm.leaves(0).unwrap()).unwrap();
    // again: jmp again; and in SMM: inc word [0x700]; rsm
    machine.memory().write(CODE, &[0xeb, 0xfe]).unwrap();
    machine.memory().write(0x3_8000, &[0xff, 0x06, 0x00, 0x07, 0x0f, 0xaa]).unwrap();
    begin(&vm);
    let own = || std::fs::read_to_string("/proc/self/statm").unwrap().split(' ').nth(1).unwrap().parse::<u64>().unwrap() * 4096;
    let (go, held) = mpsc::channel::<()>();
    std::thread::scope(|t| {
        // Its thread does not get to look at them.
        t.spawn(|| vm.cpus()[0].registers(move |_, _| _ = held.recv()).unwrap());
        let (smis, before) = (vm.smis(), own());
        for _ in 0..4_000_000 {
            smis.send(Whom::All);
        }
        let more = own().saturating_sub(before);
        go.send(()).unwrap();
        assert!(more < 24 << 20, "it took {more} bytes");
    });
    vm.go().unwrap();
    wait("none of them came", || machine.memory().load_u16(0x700).unwrap() != 0);
    vm.stop().unwrap();
    // One in the kernel and one more in the mark, at most.
    assert!(machine.memory().load_u16(0x700).unwrap() <= 2);
}

#[test]
fn what_changes_is_written_down() {
    if !there_is() {
        return;
    }
    // again: inc word [0x5000]; inc word [0x9000]; jmp again
    let s = small(&[0xff, 0x06, 0x00, 0x50, 0xff, 0x06, 0x00, 0x90, 0xeb, 0xf6], Chips::Kernel);
    let of = s.machine.memory();
    s.vm.log(&of, true).unwrap();
    assert_eq!(s.vm.changed(&of).unwrap(), [(0, vec![u64::MAX; 2])], "at the beginning, all of it");
    s.vm.forget(&of, &(0, vec![u64::MAX; 2])).unwrap();
    assert_eq!(s.vm.changed(&of).unwrap(), [(0, vec![0; 2])]);
    for _ in 0..50 {
        s.vm.go().unwrap();
        let was = of.load_u16(0x9000).unwrap();
        wait("it does nothing", || of.load_u16(0x9000).unwrap().wrapping_sub(was) > 2);
        s.vm.stop().unwrap();
        // And one that is of a device.
        of.write(0x4_5fff, &[1, 2]).unwrap();
        let now = s.vm.changed(&of).unwrap().remove(0);
        // The page of the code may come too, that is only read.
        assert_eq!((now.1[0] & !(1 << 1), now.1[1]), (1 << 5 | 1 << 9, 1 << 5 | 1 << 6));
        s.vm.forget(&of, &now).unwrap();
        assert_eq!(s.vm.changed(&of).unwrap(), [(0, vec![0; 2])]);
    }
    s.vm.log(&of, false).unwrap();
    assert!(s.vm.changed(&of).is_err());
}

/// The memory of a board is in a space apart, and the guest sees it in pieces, one of them twice and one not at all.
#[test]
fn what_changes_is_told_by_its_place_in_the_board() {
    if !there_is() {
        return;
    }
    const APART: Space = Space(10);
    let part = Part { start: 0, len: 0x20_0000, file: None, read_only: false };
    let machine = Machine::new(Setup { memory: Memory::default(), held: false, nobody_in_ports: 0xff, nobody: 0 });
    machine.set_memory_of(APART, Memory::new(vec![part]).unwrap());
    let show = |n, at, len, from| machine.window(n, Some(Window { space: Space::MEMORY, at, len, rank: 0, shows: (APART, from), read_only: false, written: None }));
    // 0x10000 from 0, the one of 0x43000 at 0x20000 and at 0x35000, and what is behind 0x100000 at 0x40000.
    show(0, 0, 0x1_0000, 0);
    show(1, 0x2_0000, 0x5000, 0x4_3000);
    show(2, 0x3_5000, 0x5000, 0x4_3000);
    show(3, 0x4_0000, 0x4_0000, 0x10_0000);
    let of = machine.memory_of(APART);
    // mov ax, 0x2000; mov ds, ax; mov [0x1000], al; mov ax, 0x3000; mov ds, ax; mov [0x7000], al; mov ax, 0x4000; mov ds, ax; mov [0xf000], al; xor ax, ax; mov ds, ax; mov byte [0x600], 1; cli; hlt
    let mut code = Vec::new();
    for (segment, at) in [(0x2000u16, 0x1000u16), (0x3000, 0x7000), (0x4000, 0xf000)] {
        code.push(0xb8);
        code.extend(segment.to_le_bytes());
        code.extend([0x8e, 0xd8, 0xa2]);
        code.extend(at.to_le_bytes());
    }
    code.extend([0x31, 0xc0, 0x8e, 0xd8, 0xc6, 0x06, 0x00, 0x06, 1, 0xfa, 0xf4]);
    of.write(CODE, &code).unwrap();
    let mut vm = Vm::new(&machine, &oxhive_engine_kvm::Setup::default(), |e| panic!("{e:?}")).unwrap();
    vm.add_cpu(0, &vm.leaves(0).unwrap()).unwrap();
    vm.log(&of, true).unwrap();
    let first = vm.changed(&of).unwrap();
    vm.forget(&of, &first[0]).unwrap();
    begin(&vm);
    vm.go().unwrap();
    wait("it did not get to its end", || of.load_u8(0x600).unwrap() == 1);
    vm.stop().unwrap();
    // One that nobody sees: only a device can write there.
    of.write(0x1f_f000, &[1]).unwrap();
    // This one goes away with what was written by it.
    machine.window(2, None);
    let now = vm.changed(&of).unwrap();
    let pages: Vec<u64> = now[0].1.iter().enumerate().flat_map(|(w, bits)| (0..64).filter(move |b| bits >> b & 1 == 1).map(move |b| w as u64 * 64 + b)).filter(|p| *p != CODE / 4096).collect();
    assert_eq!((now[0].0, pages), (0, vec![0, 0x44, 0x45, 0x10f, 0x1ff]));
    vm.forget(&of, &now[0]).unwrap();
    assert_eq!(vm.changed(&of).unwrap(), [(0, vec![0; 8])]);
}

/// Everything goes to another machine while the guest runs, and it stops only for the last pages.
#[test]
fn it_moves_while_it_runs() {
    if !there_is() {
        return;
    }
    let mut s = small(&counting(), Chips::Kernel);
    for n in 0..IN_A_STRING {
        s.machine.memory().store_u32(0x2000 + u64::from(n) * 4, n).unwrap();
    }
    for turn in 0..20 {
        let to = small(&[], Chips::Kernel);
        let (of, there) = (s.machine.memory(), to.machine.memory());
        s.vm.log(&of, true).unwrap();
        s.vm.go().unwrap();
        let mut copied = 0;
        let mut copy = |vm: &Vm| {
            for now in vm.changed(&of).unwrap() {
                vm.forget(&of, &now).unwrap();
                for page in (0..MEMORY / 4096).filter(|p| now.1[(p / 64) as usize] >> (p % 64) & 1 == 1) {
                    let mut bytes = [0; 4096];
                    of.read(now.0 + page * 4096, &mut bytes).unwrap();
                    there.write(now.0 + page * 4096, &bytes).unwrap();
                    copied += 1;
                }
            }
        };
        let was = s.seen[0].load(Relaxed);
        for n in 1..=5 {
            copy(&s.vm);
            wait("it does not go on", || s.seen[0].load(Relaxed) > was + n);
        }
        s.vm.stop().unwrap();
        copy(&s.vm);
        let (mut a, mut b) = (vec![0; MEMORY as usize], vec![0; MEMORY as usize]);
        of.read(0, &mut a).unwrap();
        there.read(0, &mut b).unwrap();
        assert!(a == b, "in turn {turn} a page was missed");
        assert!((MEMORY / 4096..MEMORY / 4096 * 3).contains(&copied), "it copied {copied} pages");
        to.machine.clock.set(s.machine.clock.now()).unwrap();
        to.machine.put(&s.machine.take()).unwrap();
        to.vm.put(&s.vm.take().unwrap()).unwrap();
        s = to;
        assert_eq!(s.seen[1].load(Relaxed), 0);
    }
    s.vm.go().unwrap();
    wait("it does not go on at the end", || s.seen[0].load(Relaxed) > 100);
    assert_eq!(s.seen[1].load(Relaxed), 0);
}

/// The memory changes under a processor that runs, and it does not notice: what is taken away for a moment is seen by nobody.
#[test]
fn the_memory_changes_while_it_runs() {
    if !there_is() {
        return;
    }
    let s = small(&counting(), Chips::Kernel);
    let memory = s.machine.memory();
    for n in 0..IN_A_STRING {
        memory.store_u32(0x2000 + u64::from(n) * 4, n).unwrap();
    }
    s.vm.log(&memory, true).unwrap();
    s.vm.go().unwrap();
    // One more device over a page that it does not use, that comes and goes: the pieces of before and after it are other ones each time.
    let over = s.machine.add("over", Made::of::<Teller>(Arc::default()).unwrap()).unwrap();
    for n in 0..2000u64 {
        s.machine.place(&over, 0, (n % 2 == 0).then_some((Space::MEMORY, 0x4_0000)));
        assert_eq!(s.seen[1].load(Relaxed), 0, "after {n} changes");
        if let Ok(event) = s.events.try_recv() {
            panic!("after {n} changes: {event:?}");
        }
    }
    let before = s.seen[0].load(Relaxed);
    wait("it does not go on", || s.seen[0].load(Relaxed) > before + 10);
    s.vm.stop().unwrap();
    let changed = s.vm.changed(&memory).unwrap();
    assert!(changed.len() == 1 && changed[0].1[0] & 1 << 3 != 0, "what had changed before it went away is said too");
}

#[test]
fn it_ends_and_starts_again() {
    if !there_is() {
        return;
    }
    // lidt [0x600], that is of no length; int3
    let s = small(&[0x0f, 0x01, 0x1e, 0x00, 0x06, 0xcc], Chips::Kernel);
    for n in 0..20 {
        s.vm.go().unwrap();
        let event = s.events.recv_timeout(Duration::from_secs(5));
        if !matches!(event, Ok(Event::TripleFault { cpu: 0, .. })) {
            s.vm.stop().unwrap();
            let state = CpuState::from_bytes(&s.vm.take().unwrap()[1].1).unwrap();
            panic!("time {n}: {event:?}, exits {:?}, {:x?} {:x?}", s.vm.cpus()[0].exits(), state.registers, state.events);
        }
        s.vm.stop().unwrap();
        s.vm.reset().unwrap();
        let (to, from) = mpsc::channel();
        s.vm.cpus()[0].registers(move |r, x| to.send((r.rip, x.cs.base, x.idt.limit)).unwrap()).unwrap();
        assert_eq!(from.recv().unwrap(), (0xfff0, 0xffff_0000, 0xffff));
        begin(&s.vm);
    }
    assert!(s.vm.take().is_ok());
    s.vm.go().unwrap();
    assert!(s.vm.take().is_err() && s.vm.reset().is_err(), "not while it runs");
}

/// What a processor keeps and that is not in the memory, or is there with another value: the entries of PAE and what its banks of errors say.
#[test]
fn the_state_has_what_is_only_in_the_processor() {
    if !there_is() {
        return;
    }
    let s = small(&[0xf4], Chips::Kernel);
    let of = |vm: &Vm| CpuState::from_bytes(&vm.take().unwrap()[1].1).unwrap();
    assert_eq!(of(&s.vm).entries, None, "there are none without pages");
    let memory = s.machine.memory();
    let table = |first: u64| (0..4u64).for_each(|n| memory.write(0x3000 + n * 8, &((first + n * 0x1000) | 1).to_le_bytes()).unwrap());
    table(0x4000);
    // PAE, and then pages with protection.
    s.vm.cpus()[0].registers(|_, s| (s.cr3, s.cr4, s.cr0) = (0x3000, s.cr4 | 1 << 5, s.cr0 | 1 << 31 | 1)).unwrap();
    let mut all = s.vm.take().unwrap();
    let mut state = CpuState::from_bytes(&all[1].1).unwrap();
    let Some(entries) = state.entries else {
        eprintln!("left out: this kernel does not say the entries");
        return;
    };
    assert_eq!(entries, [0x4001, 0x5001, 0x6001, 0x7001]);

    // The first of the registers of errors after that of what is on: a fault that is written down, with its number.
    let banks = state.msrs.iter().filter(|m| m.0 >= 0x400 && m.0 < 0x480).count();
    println!("{} banks of errors", banks / 4);
    if let Some(m) = state.msrs.iter_mut().find(|m| m.0 == 0x401) {
        m.1 = 1 << 63 | 0x5a;
    }
    all[1].1 = state.to_bytes();
    // The system changed its table and did not write CR3: the processor goes on with those that it had.
    table(0x1_0000);
    for to in [&s, &small(&[0xf4], Chips::Kernel)] {
        to.machine.memory().write(0x3000, &0x2_0001u64.to_le_bytes()).unwrap();
        to.vm.put(&all).unwrap();
        let now = of(&to.vm);
        assert_eq!(now.entries, Some(entries));
        let bank = |s: &CpuState| s.msrs.iter().filter(|m| m.0 >= 0x400 && m.0 < 0x480).copied().collect::<Vec<_>>();
        assert_eq!(bank(&now), bank(&state));
    }
}

#[test]
fn what_a_model_says_that_it_can_do_stays_and_travels() {
    if !there_is() {
        return;
    }
    let memory = Memory::new(vec![Part { start: 0, len: 1 << 20, file: None, read_only: false }]).unwrap();
    let machine = Machine::new(Setup { memory, held: false, nobody_in_ports: 0xff, nobody: 0 });
    let mut vm = Vm::new(&machine, &oxhive_engine_kvm::Setup::default(), |_| {}).unwrap();
    machine.reset_all(Reset::On);
    // One thing less than this node can, in each of those that it has: what it does by itself, how it counts, and that of AMD.
    let offer = vm.offer(false).unwrap();
    let less: Vec<(u32, u64)> = offer.registers.iter().filter(|r| [0x10a, 0x345, 0xc001_1029].contains(&r.0) && r.1 != 0).map(|r| (r.0, r.1 & (r.1 - 1))).collect();
    let leaves = vm.leaves(0).unwrap();
    vm.add_model(0, &Model { leaves, registers: less.clone(), khz: None, checks: None }).unwrap();
    let told = |vm: &Vm| {
        let state = CpuState::from_bytes(&vm.take().unwrap()[1].1).unwrap();
        less.iter().map(|(n, _)| (*n, state.msrs.iter().find(|m| m.0 == *n).expect("it is in the state").1)).collect::<Vec<_>>()
    };
    assert_eq!(told(&vm), less);
    vm.reset().unwrap();
    assert_eq!(told(&vm), less, "after a reset");
}

#[test]
fn a_state_that_is_not_its_own_is_refused() {
    if !there_is() {
        return;
    }
    let s = small(&[0xf4], Chips::Kernel);
    let good = s.vm.take().unwrap();
    s.vm.put(&good).unwrap();
    assert_eq!(s.vm.take().unwrap().len(), 2);
    assert!(small(&[0xf4], Chips::Split).vm.put(&good).is_err());
    assert!(s.vm.put(&good[..1]).is_err());
    let mut more = good.clone();
    more.push(("cpu1".into(), good[1].1.clone()));
    assert!(s.vm.put(&more).is_err());
    // Bytes that are not a state give an error or something that the kernel takes, and never a panic.
    let mut chance = 7u64;
    for _ in 0..2000 {
        let mut bad = good.clone();
        chance = chance.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        let one = &mut bad[(chance >> 60) as usize & 1].1;
        let at = (chance >> 20) as usize % one.len();
        one[at] ^= 1 << (chance >> 40 & 7);
        let _ = s.vm.put(&bad);
    }
}

/// What runs in SMM has memory that nobody else sees, and the rest goes on as if nothing had happened.
#[test]
fn an_smi_has_memory_of_its_own() {
    if !there_is() {
        return;
    }
    const SMM: Space = Space(9);
    const APART: Space = Space(10);
    let part = |len| Part { start: 0, len, file: None, read_only: false };
    let new = || {
        let machine = Machine::new(Setup { memory: Memory::new(vec![part(MEMORY)]).unwrap(), held: false, nobody_in_ports: 0xff, nobody: 0 });
        machine.set_memory_of(APART, Memory::new(vec![part(0x1_0000)]).unwrap());
        machine.window(0, Some(Window { space: SMM, at: 0, len: 1 << 32, rank: 0, shows: (Space::MEMORY, 0), read_only: false, written: None }));
        machine.window(1, Some(Window { space: SMM, at: 0x3_0000, len: 0x1_0000, rank: 1, shows: (APART, 0), read_only: false, written: None }));
        let seen: Arc<[AtomicU64; 2]> = Arc::default();
        let slot = machine.add("teller", Made::of::<Teller>(seen.clone()).unwrap()).unwrap();
        // This one is only for who is in SMM.
        machine.place(&slot, 1, Some((SMM, 0xd_0000)));
        let (to, events) = mpsc::channel();
        let mut vm = Vm::new(&machine, &oxhive_engine_kvm::Setup { smm: Some(SMM), ..Default::default() }, move |e| drop(to.send(e))).unwrap();
        machine.reset_all(Reset::On);
        vm.add_cpu(0, &vm.leaves(0).unwrap()).unwrap();
        Small { machine, vm, events, seen }
    };
    let mut s = new();
    // again: inc dword [0x600]; jmp again
    s.machine.memory().write(CODE, &[0x66, 0xff, 0x06, 0x00, 0x06, 0xeb, 0xf9]).unwrap();
    // inc word [0x700]; mov ax, 0xd000; mov es, ax; xor eax, eax; mov ax, [0x700]; mov es:[0], eax; rsm
    let handler = [0xff, 0x06, 0x00, 0x07, 0xb8, 0x00, 0xd0, 0x8e, 0xc0, 0x66, 0x31, 0xc0, 0xa1, 0x00, 0x07, 0x26, 0x66, 0xa3, 0x00, 0x00, 0x0f, 0xaa];
    s.machine.memory_of(APART).write(0x8000, &handler).unwrap();
    begin(&s.vm);
    s.vm.go().unwrap();
    for turn in 0..300u16 {
        s.vm.smis().send([Whom::All, Whom::First, Whom::Writer][usize::from(turn % 3)]);
        if turn % 100 == 50 {
            // It goes to another machine, with the SMI just asked for.
            s.vm.stop().unwrap();
            let to = new();
            for (space, len) in [(Space::MEMORY, MEMORY as usize), (APART, 0x1_0000)] {
                let mut all = vec![0; len];
                s.machine.memory_of(space).read(0, &mut all).unwrap();
                to.machine.memory_of(space).write(0, &all).unwrap();
            }
            to.machine.clock.set(s.machine.clock.now()).unwrap();
            to.machine.put(&s.machine.take()).unwrap();
            to.vm.put(&s.vm.take().unwrap()).unwrap();
            s = to;
            if turn == 150 {
                // The guest puts its local APIC over the memory of SMM: whoever is in SMM goes on seeing that memory.
                s.vm.cpus()[0].registers(|_, s| s.apic_base = 0x3_8000 | s.apic_base & 0xfff).unwrap();
            }
            s.vm.go().unwrap();
        }
        let memory = s.machine.memory();
        wait("the SMI did not come", || memory.load_u16(0x700).unwrap() == turn + 1);
        let was = memory.load_u32(0x600).unwrap();
        wait("it does not go on after it", || memory.load_u32(0x600).unwrap().wrapping_sub(was) > 5);
        assert_eq!(s.seen[1].load(Relaxed), 0, "in turn {turn}");
    }
    s.vm.stop().unwrap();
    assert_eq!((s.machine.memory().load_u64(0x3_8000).unwrap(), s.machine.memory().load_u64(0x3_fef8).unwrap()), (0, 0), "only SMM sees it");
    assert!(s.events.try_recv().is_err());
}

/// A guest writes where a card shows its memory, and it may write any address: none of them ends its machine.
#[test]
fn the_memory_of_a_card_may_be_put_anywhere() {
    if !there_is() {
        return;
    }
    const CARD: Space = Space(10);
    const LEN: u64 = 0x1_0000;
    let part = |len| Part { start: 0, len, file: None, read_only: false };
    let machine = Machine::new(Setup { memory: Memory::new(vec![part(MEMORY)]).unwrap(), held: false, nobody_in_ports: 0xff, nobody: 0 });
    machine.set_memory_of(CARD, Memory::new(vec![part(LEN)]).unwrap());
    let put = |at| machine.window(0, Some(Window { space: Space::MEMORY, at, len: LEN, rank: 1, shows: (CARD, 0), read_only: false, written: None }));
    // Also before there is a processor, when the kernel has not taken its page yet.
    put(0xfedf_8000);
    let (to, events) = mpsc::channel();
    let mut vm = Vm::new(&machine, &Default::default(), move |e| drop(to.send(e))).unwrap();
    machine.reset_all(Reset::On);
    let leaves = vm.leaves(0).unwrap();
    vm.add_cpu(0, &leaves).unwrap();
    let edge = 1u64 << leaves.iter().find(|l| l.function == 0x8000_0008).unwrap().eax.to_le_bytes()[0];
    // again: inc dword [0x600]; inc dword gs:[0]; jmp again
    machine.memory().write(CODE, &[0x66, 0xff, 0x06, 0x00, 0x06, 0x65, 0x66, 0xff, 0x06, 0x00, 0x00, 0xeb, 0xf3]).unwrap();
    begin(&vm);
    let goes_on = |what: &str| {
        let was = machine.memory().load_u32(0x600).unwrap();
        wait(what, || {
            if let Ok(event) = events.try_recv() {
                panic!("{what}: {event:?}");
            }
            machine.memory().load_u32(0x600).unwrap().wrapping_sub(was) > 5
        });
    };
    vm.cpus()[0].registers(|_, s| s.gs.base = 0x7_0000).unwrap();
    vm.go().unwrap();
    for at in [edge - LEN, edge - 0x2000, edge - 0x1000, edge, edge - 0x1001, 1 << 51, 1 << 52, (1 << 52) - 0x1000, 1 << 63, u64::MAX - LEN + 1, u64::MAX - LEN, 0xfee0_0000, 0xfedf_8000, 0xfeff_c000, 0xfeff_8000, 0xffff_0000] {
        put(at);
        goes_on(&format!("with it at {at:#x}"));
    }
    // And it is seen beside the pages of the kernel, before and after.
    for (at, base) in [(0xfedf_8000, 0xfedf_f000), (0xfedf_8000, 0xfee0_1000), (0xfeff_8000, 0xfeff_b000), (0xfeff_8000, 0xff00_0000), (0xffff_0000, 0xffff_f000)] {
        put(at);
        vm.stop().unwrap();
        vm.cpus()[0].registers(move |_, s| s.gs.base = base).unwrap();
        vm.go().unwrap();
        let there = || machine.memory_of(CARD).load_u32(base - at).unwrap();
        let was = there();
        wait(&format!("{base:#x} is not seen with it at {at:#x}"), || there().wrapping_sub(was) > 5);
        goes_on("beside the pages of the kernel");
    }
    vm.stop().unwrap();
    assert!(events.try_recv().is_err());
}

/// A machine that has its memory in two: what changed in a piece before it went away is told of the one that it is of.
#[test]
fn what_changes_is_told_of_each_memory() {
    if !there_is() {
        return;
    }
    const CARD: Space = Space(10);
    // mov ax, 0x9000; mov es, ax; again: inc dword es:[0x5000]; jmp again
    let s = small(&[0xb8, 0x00, 0x90, 0x8e, 0xc0, 0x26, 0x66, 0xff, 0x06, 0x00, 0x50, 0xeb, 0xf8], Chips::Kernel);
    s.machine.set_memory_of(CARD, Memory::new(vec![Part { start: 0, len: 0x1_0000, file: None, read_only: false }]).unwrap());
    let put = |on: bool| s.machine.window(0, on.then_some(Window { space: Space::MEMORY, at: 0x9_0000, len: 0x1_0000, rank: 1, shows: (CARD, 0), read_only: false, written: None }));
    // Without the card, that goes over it.
    let (own, card) = (s.machine.memory(), s.machine.memory_of(CARD));
    put(true);
    let both = [&own, &card];
    s.vm.log_all(&both, true).unwrap();
    let first = s.vm.changed_in(&both).unwrap();
    assert_eq!(first.len(), 2);
    for (of, pages) in both.iter().zip(&first) {
        pages.iter().for_each(|p| s.vm.forget(of, p).unwrap());
    }
    s.vm.go().unwrap();
    wait("it does not write in the card", || card.load_u32(0x5000).unwrap() > 5);
    s.vm.stop().unwrap();
    put(false);
    let now = s.vm.changed_in(&both).unwrap();
    assert_eq!(now[1], [(0, vec![1 << 5])], "the page of the card, that is not seen any more");
    // One that was only read may come too, as that of the code.
    assert_eq!(now[0][0].1[0] & !(1 << (CODE / 4096)), 0, "and it is not told of the other");
}

/// Of a card with 16 pages: those from here on, as the guest sees them at 0x90000 and after.
fn shown(s: &Small, area: u16, from: u64, pages: u64, read_only: bool) {
    s.machine.window(area, (pages > 0).then_some(Window { space: Space::MEMORY, at: 0x9_0000 + from * 4096, len: pages * 4096, rank: 1, shows: (OF_A_CARD, from * 4096), read_only, written: None }));
}
const OF_A_CARD: Space = Space(10);
fn with_a_card(code: &[u8]) -> (Small, Memory) {
    let s = small(code, Chips::Kernel);
    s.machine.set_memory_of(OF_A_CARD, Memory::new(vec![Part { start: 0, len: 0x1_0000, file: None, read_only: false }]).unwrap());
    let card = s.machine.memory_of(OF_A_CARD);
    (s, card)
}

/// At the beginning all of it counts as changed, also what the guest only reads and what it does not see; and again each time that it begins.
#[test]
fn at_the_beginning_all_has_changed() {
    if !there_is() {
        return;
    }
    let (s, card) = with_a_card(&[0xf4]);
    shown(&s, 0, 0, 4, false);
    shown(&s, 1, 4, 4, true);
    for time in 0..2 {
        s.vm.log(&card, true).unwrap();
        let all = s.vm.changed(&card).unwrap();
        assert_eq!(all, [(0, vec![0xffff])], "time {time}");
        s.vm.forget(&card, &all[0]).unwrap();
        assert_eq!(s.vm.changed(&card).unwrap(), [(0, vec![0])]);
    }
}

/// What changed in a piece that is not seen any more is there for whoever asks for it, whatever was asked for before.
#[test]
fn what_changed_is_not_lost_by_asking_for_another_memory() {
    if !there_is() {
        return;
    }
    // mov ax, 0x9000; mov es, ax; again: inc dword es:[0x5000]; jmp again
    let (s, card) = with_a_card(&[0xb8, 0x00, 0x90, 0x8e, 0xc0, 0x26, 0x66, 0xff, 0x06, 0x00, 0x50, 0xeb, 0xf8]);
    shown(&s, 0, 0, 16, false);
    let own = s.machine.memory();
    s.vm.log_all(&[&own, &card], true).unwrap();
    for (of, all) in [&own, &card].into_iter().zip(s.vm.changed_in(&[&own, &card]).unwrap()) {
        all.iter().for_each(|p| s.vm.forget(of, p).unwrap());
    }
    s.vm.go().unwrap();
    wait("it does not write in the card", || card.load_u32(0x5000).unwrap() > 5);
    s.vm.stop().unwrap();
    shown(&s, 0, 0, 0, false);
    s.vm.changed(&s.machine.memory()).unwrap();
    // One more memory is written down from now on, and what there was of the others stays.
    s.vm.log(&s.machine.memory(), true).unwrap();
    assert_eq!(s.vm.changed(&card).unwrap()[0].1[0] & 1 << 5, 1 << 5);
    assert_eq!(s.vm.changed(&card).unwrap(), [(0, vec![0])], "it is told once");
}

/// Copies what changed, and forgets it.
fn copy(vm: &Vm, of: &[&Memory], to: &mut [Vec<u8>]) {
    for ((of, to), changed) in of.iter().zip(to).zip(vm.changed_in(of).unwrap()) {
        for now in changed {
            vm.forget(of, &now).unwrap();
            for page in (0..now.1.len() * 64).filter(|p| now.1[p / 64] >> (p % 64) & 1 == 1) {
                let at = now.0 as usize + page * 4096;
                of.read(at as u64, &mut to[at..at + 4096]).unwrap();
            }
        }
    }
}
/// The pages that are not as in the copy.
fn differ(of: &Memory, copy: &[u8]) -> Vec<usize> {
    let mut is = vec![0; copy.len()];
    of.read(0, &mut is).unwrap();
    (0..is.len() / 4096).filter(|p| is[p * 4096..][..4096] != copy[p * 4096..][..4096]).collect()
}
fn same(of: &Memory, copy: &[u8], when: &str) {
    let bad = differ(of, copy);
    assert!(bad.is_empty(), "{when}: the pages {bad:?} were missed");
}

/// Adds one to a number in each page of the card, one after the other: in the 16 that are seen at 0x90000, and in all of them at `HIGH`, where nothing is behind it.
#[rustfmt::skip]
const WALKS: [u8; 30] = [
    0xb8, 0x00, 0x90, 0x8e, 0xc0,             // mov ax, 0x9000; mov es, ax
    0x66, 0x81, 0xc7, 0x00, 0x10, 0x00, 0x00, // again: add edi, 0x1000
    0x66, 0x81, 0xe7, 0xff, 0xff, 0x0f, 0x00, // and edi, 0xfffff
    0x65, 0x67, 0x66, 0xff, 0x07,             // inc dword gs:[edi]
    0x26, 0x66, 0xff, 0x05,                   // inc dword es:[di]
    0xeb, 0xe7,                               // jmp again
];
const HIGH: u64 = 0xc000_0000;
const PAGES_OF_IT: u64 = 256;
fn with_a_big_card() -> (Small, Memory) {
    let s = small(&WALKS, Chips::Kernel);
    s.machine.set_memory_of(OF_A_CARD, Memory::new(vec![Part { start: 0, len: PAGES_OF_IT * 4096, file: None, read_only: false }]).unwrap());
    s.vm.cpus()[0].registers(|_, x| (x.gs.base, x.gs.limit, x.gs.g) = (HIGH, u32::MAX, 1)).unwrap();
    let card = s.machine.memory_of(OF_A_CARD);
    (s, card)
}
fn shown_high(s: &Small, from: u64, pages: u64) {
    s.machine.window(3, (pages > 0).then_some(Window { space: Space::MEMORY, at: HIGH + from * 4096, len: pages * 4096, rank: 1, shows: (OF_A_CARD, from * 4096), read_only: false, written: None }));
}

/// A processor writes in a piece at the moment when it is taken away: either it is told that it changed or the write did not come to it.
#[test]
fn a_write_while_its_piece_goes_away_is_told() {
    if !there_is() {
        return;
    }
    let (s, card) = with_a_big_card();
    let mut its = [vec![0; (PAGES_OF_IT * 4096) as usize]];
    s.vm.log(&card, true).unwrap();
    s.vm.go().unwrap();
    for time in 0..1000u32 {
        shown_high(&s, 0, PAGES_OF_IT);
        // All the pages of a new piece count as changed: only after they are forgotten does it matter that a write is seen.
        copy(&s.vm, &[&card], &mut its);
        // From nothing up to part of one turn of the pages: one that it had already written would be told anyway.
        let began = Instant::now();
        while began.elapsed().as_nanos() < u128::from(time.wrapping_mul(7919) % 100_000) {}
        shown_high(&s, 0, 0);
        #[cfg(feature = "trials")]
        let asked = Instant::now();
        copy(&s.vm, &[&card], &mut its);
        // The first look is at once, and one that ends a little later is seen too.
        let looks = Instant::now();
        while differ(&card, &its[0]).is_empty() && looks.elapsed() < Duration::from_micros(500) {}
        if differ(&card, &its[0]).is_empty() {
            continue;
        }
        // The processor does not write in it by itself now, but one that came out with a write before may be putting it still, and it is told after that. Once it has stopped nothing is under way: what is not told then was lost.
        s.vm.stop().unwrap();
        #[cfg(feature = "trials")]
        {
            // Those that the engine wrote are in its list. All the pages of a new piece are told, so any other one was written by the processor where nothing is any more.
            let writes = s.vm.cpus()[0].came_out();
            for page in differ(&card, &its[0]) {
                let value = card.load_u32(page as u64 * 4096).unwrap();
                let Some(w) = writes.iter().rev().find(|w| w.at == HIGH + page as u64 * 4096 && w.data == value.to_le_bytes() && w.marked > asked) else {
                    panic!("LOST: time {time}, page {page} has {value:#x}, {:?} after its piece went away, and the engine did not write it", looks.elapsed());
                };
                eprintln!("late: time {time}, page {page} has {value:#x}: it came out {:?} before it was marked, {:?} after the question", w.marked - w.came, w.marked - asked);
            }
        }
        copy(&s.vm, &[&card], &mut its);
        same(&card, &its[0], &format!("time {time}"));
        s.vm.go().unwrap();
    }
    assert!(card.load_u32(0).unwrap() > 0, "the guest wrote in it");
    s.vm.stop().unwrap();
    assert!(s.events.try_recv().is_err());
}

state! {
    struct LateState: "late", version 1 {
        times: u32,
    }
}
/// A write that takes as long as the test wants, and puts something in the memory of a card at its end: as that of a processor that came out with it before the memory changed.
struct Late {
    s: LateState,
    of: Arc<Waits>,
}
struct Waits {
    began: Mutex<mpsc::Sender<()>>,
    may: Mutex<mpsc::Receiver<()>>,
    memory: Memory,
}
impl Device for Late {
    const NAME: &'static str = "late";
    type Setup = Arc<Waits>;
    type State = LateState;
    fn setup(_: &Options) -> Result<Self::Setup, Refused> {
        Err(Refused::new("only for a test"))
    }
    fn new(of: Self::Setup) -> Result<Self, Refused> {
        Ok(Late { s: LateState { times: 0 }, of })
    }
    fn shape(&self) -> Shape {
        Shape { areas: vec![Area::new("memory", 16).accepts(Size::One, Size::Four).works(Size::Four, Size::Four)], lines_in: vec![], lines_out: vec![] }
    }
    fn state(&mut self) -> &mut LateState {
        &mut self.s
    }
    fn resume(&mut self, _: &mut Cx) {}
    fn reset(&mut self, _: Reset, _: &mut Cx) {}
    fn read(&mut self, _: Place, _: Size, _: &mut Cx) -> u64 {
        0
    }
    fn write(&mut self, _: Place, _: Size, _: u64, _: &mut Cx) {
        self.s.times += 1;
        self.of.began.lock().unwrap().send(()).unwrap();
        self.of.may.lock().unwrap().recv_timeout(Duration::from_secs(20)).unwrap();
        self.of.memory.store_u32(0x3000, 7).unwrap();
    }
}

/// What a processor has half done in the engine when the pages are copied is told the next time, and nobody takes the machine for stopped before it ends: so the last copy of a move, with the machine stopped, has it.
#[test]
fn a_write_that_was_under_way_is_told_after_stopping() {
    if !there_is() {
        return;
    }
    // mov ax, 0xd100; mov ds, ax; mov dword [0], 1; hlt
    let (s, card) = with_a_card(&[0xb8, 0x00, 0xd1, 0x8e, 0xd8, 0x66, 0xc7, 0x06, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0xf4]);
    let ((to, began), (go_on, may)) = (mpsc::channel(), mpsc::channel());
    let slot = s.machine.add("late", Made::of::<Late>(Arc::new(Waits { began: Mutex::new(to), may: Mutex::new(may), memory: card.clone() })).unwrap()).unwrap();
    s.machine.place(&slot, 0, Some((Space::MEMORY, 0xd_1000)));
    let mut its = [vec![0; 0x1_0000]];
    s.vm.log(&card, true).unwrap();
    s.vm.go().unwrap();
    began.recv_timeout(Duration::from_secs(20)).unwrap();
    copy(&s.vm, &[&card], &mut its);
    same(&card, &its[0], "before it writes");
    let stopped = std::sync::atomic::AtomicBool::new(false);
    std::thread::scope(|all| {
        all.spawn(|| {
            s.vm.stop().unwrap();
            stopped.store(true, Relaxed);
        });
        std::thread::sleep(Duration::from_millis(100));
        assert!(!stopped.load(Relaxed), "it is not stopped while it writes");
        go_on.send(()).unwrap();
    });
    assert_eq!(differ(&card, &its[0]), [3], "it came after the copy");
    copy(&s.vm, &[&card], &mut its);
    same(&card, &its[0], "with the machine stopped");
}

/// A move with a guest that writes without rest, while the pieces that it sees come, go, change their place and are closed to writing: at the end both have the same.
#[test]
fn it_moves_while_its_memory_comes_and_goes() {
    if !there_is() {
        return;
    }
    let (s, card) = with_a_big_card();
    // Devices write too, in what the guest sees and in what it does not.
    let own = Memory::new(vec![Part { start: 0, len: 0x1_0000, file: None, read_only: false }]).unwrap();
    s.machine.set_memory_of(Space(11), own.clone());
    let all = [&own, &card];
    let mut its = [vec![0; 0x1_0000], vec![0; (PAGES_OF_IT * 4096) as usize]];
    let mut chance = 11u64;
    let mut next = |of: u64| {
        chance = chance.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        (chance >> 33) % of
    };
    s.vm.log_all(&all, true).unwrap();
    for turn in 0..40 {
        s.vm.go().unwrap();
        for n in 0..100 {
            match next(8) {
                0 => shown(&s, 0, 0, 0, false),
                1 => shown(&s, 1, 0, 0, false),
                k => {
                    let from = next(16);
                    shown(&s, (k % 2) as u16, from, 1 + next(16 - from), k > 5);
                }
            }
            match next(4) {
                0 => shown_high(&s, 0, 0),
                1 => {
                    let from = next(PAGES_OF_IT);
                    shown_high(&s, from, 1 + next(PAGES_OF_IT - from));
                }
                _ => {}
            }
            if next(3) == 0 {
                s.machine.window(2, Some(Window { space: Space::MEMORY, at: 0x9_0000 + next(16) * 4096, len: 4096, rank: 2, shows: (Space(11), next(16) * 4096), read_only: false, written: None }));
            }
            all[next(2) as usize].store_u32(next(0x4000) * 4, n).unwrap();
            if next(10) == 0 {
                copy(&s.vm, &all, &mut its);
            }
        }
        s.vm.stop().unwrap();
        copy(&s.vm, &all, &mut its);
        for (of, copy) in all.into_iter().zip(&its) {
            same(of, copy, &format!("turn {turn}"));
        }
    }
    if let Ok(event) = s.events.try_recv() {
        panic!("{event:?}");
    }
}

/// It writes the registers of Hyper-V as a Windows does, and at the end that it cannot go on.
#[test]
fn a_guest_that_knows_of_hyper_v() {
    if !there_is() {
        return;
    }
    let mut hyperv = Hyper::default();
    for name in ["hv-relaxed", "hv-vapic", "hv-time", "hv-crash", "hv-reset", "hv-vpindex", "hv-runtime", "hv-synic", "hv-stimer", "hv-frequencies", "hv-tlbflush", "hv-ipi"] {
        assert!(hyperv.set(name, "on").unwrap());
    }
    let new = || {
        let memory = Memory::new(vec![Part { start: 0, len: MEMORY, file: None, read_only: false }]).unwrap();
        let machine = Machine::new(Setup { memory, held: false, nobody_in_ports: 0xff, nobody: 0 });
        let (to, events) = mpsc::channel();
        let mut vm = Vm::new(&machine, &oxhive_engine_kvm::Setup { hyperv: hyperv.clone(), ..Default::default() }, move |e| drop(to.send(e))).unwrap();
        machine.reset_all(Reset::On);
        vm.add_cpu(0, &vm.leaves(0).unwrap()).unwrap();
        (machine, vm, events)
    };
    let write = |register: u32, value: u64| {
        let word = |code: u8, n: u32| [&[0x66, code][..], &n.to_le_bytes()].concat();
        [word(0xb9, register), word(0xb8, value as u32), word(0xba, (value >> 32) as u32), vec![0x0f, 0x30]].concat()
    };
    let (machine, vm, events) = new();
    // Who it is, the page of calls, that of the time, and the first interrupt of the controller of messages.
    let mut code = [write(0x4000_0000, 0x8100_0000_0000_0000), write(0x4000_0001, 0x3001), write(0x4000_0021, 0x4001), write(0x4000_0080, 1), write(0x4000_0090, 0x30)].concat();
    (0..5).for_each(|n| code.extend(write(0x4000_0100 + n, 0x1_0000_0001 * u64::from(n + 7))));
    let end = write(0x4000_0105, 1 << 63);
    code.extend(&end);
    // hlt; jmp to it
    code.extend([0xf4, 0xeb, 0xfd]);
    machine.memory().write(CODE, &code).unwrap();
    begin(&vm);
    vm.go().unwrap();
    let told = Event::Crashed { cpu: 0, told: Some([7, 8, 9, 10, 11].map(|n| 0x1_0000_0001 * n)) };
    assert_eq!(events.recv_timeout(Duration::from_secs(20)).unwrap(), told);
    vm.stop().unwrap();
    assert_ne!(machine.memory().load_u32(0x3000).unwrap(), 0, "the page of calls");

    // In another machine it says it again, without having written who it is.
    let state = vm.take().unwrap();
    let mut all = vec![0; MEMORY as usize];
    machine.memory().read(0, &mut all).unwrap();
    let (other, its, events) = new();
    other.memory().write(0, &all).unwrap();
    other.memory().write(0x5000, &[&end[..], &[0xf4]].concat()).unwrap();
    other.clock.set(machine.clock.now()).unwrap();
    other.put(&machine.take()).unwrap();
    its.put(&state).unwrap();
    its.cpus()[0].registers(|r, _| r.rip = 0x5000).unwrap();
    its.go().unwrap();
    assert_eq!(events.recv_timeout(Duration::from_secs(20)).unwrap(), told);
    // And it begins again as one that is new.
    its.stop().unwrap();
    its.reset().unwrap();
    let of = |vm: &Vm| {
        let mut all = CpuState::from_bytes(&vm.take().unwrap()[1].1).unwrap().msrs;
        // But for what counts: the time, and how much this processor has run.
        all.retain(|m| (0x4000_0000..0x4000_0200).contains(&m.0) && ![0x4000_0010, 0x4000_0020].contains(&m.0));
        all
    };
    let (_other, clean, _events) = new();
    assert_eq!(of(&its), of(&clean));
}

/// All that Oxhive asks for a Windows, and what of it needs each one.
const FOR_WINDOWS: [(&str, &str, &[&str]); 12] = [
    ("hv-relaxed", "on", &[]),
    ("hv-vapic", "on", &[]),
    ("hv-spinlocks", "8191", &[]),
    ("hv-time", "on", &["hv-stimer"]),
    ("hv-vpindex", "on", &["hv-synic", "hv-stimer", "hv-tlbflush", "hv-ipi"]),
    ("hv-runtime", "on", &[]),
    ("hv-synic", "on", &["hv-stimer"]),
    ("hv-stimer", "on", &[]),
    ("hv-frequencies", "on", &[]),
    ("hv-reset", "on", &[]),
    ("hv-tlbflush", "on", &[]),
    ("hv-ipi", "on", &[]),
];

/// Code of 64 bits, piece by piece. What it finds goes to `FOUND`, one number after another.
#[derive(Default)]
struct Code {
    bytes: Vec<u8>,
    found: u32,
}
const FOUND: u64 = 0x7000;
/// Where the page of calls goes, that of the time, that of the messages, and what is given to a call.
const CALLS: u32 = 0x3000;
const TIMES: u32 = 0x4000;
const MESSAGES: u32 = 0x5000;
const GIVEN: u32 = 0x6000;
/// A page that is in one place or in another, and where that is written.
const MOVES: u32 = 0x20_0000;
const ITS_ENTRY: u32 = 0x1_4000;
const APIC: u32 = 0xfee0_0000;
impl Code {
    fn add(&mut self, code: &[u8]) -> &mut Self {
        self.bytes.extend(code);
        self
    }
    /// mov ecx, register; mov eax, low; mov edx, high; wrmsr
    fn write(&mut self, register: u32, value: u64) -> &mut Self {
        self.add(&[0xb9]).add(&register.to_le_bytes()).add(&[0xb8]).add(&(value as u32).to_le_bytes()).add(&[0xba]).add(&((value >> 32) as u32).to_le_bytes()).add(&[0x0f, 0x30])
    }
    /// mov [the next one], rax
    fn keep(&mut self) -> &mut Self {
        let at = FOUND as u32 + self.found * 8;
        self.found += 1;
        self.add(&[0x48, 0x89, 0x04, 0x25]).add(&at.to_le_bytes())
    }
    /// shl rdx, 32; or rax, rdx
    fn whole(&mut self) -> &mut Self {
        self.add(&[0x48, 0xc1, 0xe2, 0x20, 0x48, 0x09, 0xd0])
    }
    /// mov ecx, register; rdmsr
    fn read(&mut self, register: u32) -> &mut Self {
        self.add(&[0xb9]).add(&register.to_le_bytes()).add(&[0x0f, 0x32]).whole().keep()
    }
    /// mov edi, at; mov eax, [rdi]
    fn load(&mut self, at: u32) -> &mut Self {
        self.add(&[0xbf]).add(&at.to_le_bytes()).add(&[0x8b, 0x07]).keep()
    }
    /// mov edi, at; mov dword [rdi], value
    fn store(&mut self, at: u32, value: u32) -> &mut Self {
        self.add(&[0xbf]).add(&at.to_le_bytes()).add(&[0xc7, 0x07]).add(&value.to_le_bytes())
    }
    /// mov rcx, what; mov rdx, first; mov r8, second; mov eax, the page; call rax
    fn call(&mut self, what: u64, first: u64, second: u64) -> &mut Self {
        self.add(&[0x48, 0xb9]).add(&what.to_le_bytes()).add(&[0x48, 0xba]).add(&first.to_le_bytes()).add(&[0x49, 0xb8]).add(&second.to_le_bytes());
        self.add(&[0xb8]).add(&CALLS.to_le_bytes()).add(&[0xff, 0xd0]).keep()
    }
}

/// A processor in 64 bits at `code`, with all of `asked`.
fn of_windows(code: &[u8], asked: &[(&str, &str)]) -> (Arc<Machine>, Vm, mpsc::Receiver<Event>) {
    let mut hyperv = Hyper::default();
    for (name, value) in asked {
        assert!(hyperv.set(name, value).unwrap(), "{name}");
    }
    let memory = Memory::new(vec![Part { start: 0, len: MEMORY, file: None, read_only: false }]).unwrap();
    let machine = Machine::new(Setup { memory: memory.clone(), held: false, nobody_in_ports: 0xff, nobody: 0 });
    let (to, events) = mpsc::channel();
    let mut vm = Vm::new(&machine, &oxhive_engine_kvm::Setup { hyperv, ..Default::default() }, move |e| drop(to.send(e))).unwrap();
    machine.reset_all(Reset::On);
    vm.add_cpu(0, &vm.leaves(0).unwrap()).unwrap();
    memory.write(CODE, code).unwrap();
    // The first 2 MiB where they are, then a page that moves, and the local APIC.
    let apic = u64::from(APIC);
    for (at, entry) in [
        (0x1_0000, 0x1_1003u64),
        (0x1_1000, 0x1_2003),
        (0x1_1018, 0x1_3003),
        (0x1_2000, 0x83),
        (0x1_2008, u64::from(ITS_ENTRY) | 3),
        (0x1_3000 + (apic >> 21 & 511) * 8, apic | 0x93),
        (ITS_ENTRY.into(), 0x2_0003),
    ] {
        memory.store_u64(at, entry).unwrap();
    }
    vm.cpus()[0]
        .registers(|r, s| {
            (s.cr3, s.cr4, s.efer, s.cr0) = (0x1_0000, 0x20, 0x500, 0x8000_0011);
            (s.cs.base, s.cs.selector, s.cs.l, s.cs.db) = (0, 8, 1, 0);
            (r.rip, r.rsp, r.rflags) = (CODE, 0xf00, 2);
        })
        .unwrap();
    (machine, vm, events)
}

/// Each thing that a Windows is given does what the public document of it says, seen from inside and in the same list that Oxhive asks for. `hv-relaxed` only says something: that it is said is seen in `what_windows_gets`.
#[test]
fn what_a_windows_is_given_works() {
    if !there_is() {
        return;
    }
    let mut c = Code::default();
    c.write(0x4000_0000, 0x8100 << 48).write(0x4000_0001, u64::from(CALLS) | 1);
    // hv-vpindex and hv-runtime
    c.read(0x4000_0002).read(0x4000_0010);
    // hv-frequencies: of the counter of the processor, and of the timer of its APIC
    c.read(0x4000_0022).read(0x4000_0023);
    // hv-time: by its register, the counter of the processor, and by its register again; and the page that gives the same without coming out
    c.write(0x4000_0021, u64::from(TIMES) | 1).read(0x4000_0020).add(&[0x0f, 0x31]).whole().keep().read(0x4000_0020);
    // hv-vapic: the priority written by its register and read in the APIC; then an interrupt to itself, that waits there
    c.store(APIC + 0xf0, 0x1ff).write(0x4000_0072, 0x50).load(APIC + 0x80).write(0x4000_0072, 0).load(APIC + 0x230).write(0x4000_0071, 0x4_4061).load(APIC + 0x230);
    // hv-ipi: another one, to the processors of a list
    c.call(0x1_000b, 0x62, 1).load(APIC + 0x230);
    // hv-tlbflush: a page goes to another place, first all is forgotten and then only that address
    c.load(MOVES).store(ITS_ENTRY, 0x2_1003).call(2, GIVEN.into(), 0).load(MOVES);
    c.store(ITS_ENTRY, 0x2_0003).call(1 << 32 | 3, GIVEN.into(), 0).load(MOVES);
    // hv-spinlocks: it has tried for long
    c.call(0x1_0008, 8191, 0);
    // hv-synic and hv-stimer: once, 2 ms from now, by a message in the third place, with its interrupt
    c.write(0x4000_0080, 1).write(0x4000_0083, u64::from(MESSAGES) | 1).write(0x4000_0092, 0x50).write(0x4000_00b0, 2 << 16 | 1 << 3).read(0x4000_0020);
    // add rax, 20000; its two halves; to the register of when
    c.add(&[0x48, 0x05]).add(&20_000u32.to_le_bytes()).keep().add(&[0x48, 0x89, 0xc2, 0x48, 0xc1, 0xea, 0x20, 0xb9]).add(&0x4000_00b1u32.to_le_bytes()).add(&[0x0f, 0x30]);
    // again: pause; cmp dword [the message], 0; je again
    c.add(&[0xf3, 0x90, 0x83, 0x3c, 0x25]).add(&(MESSAGES + 0x200).to_le_bytes()).add(&[0, 0x74, 0xf4]);
    c.read(0x4000_0020).load(APIC + 0x220).read(0x4000_0010);
    // hv-reset
    c.write(0x4000_0003, 1).add(&[0xf4, 0xeb, 0xfd]);
    assert!(c.bytes.len() < 0x1000);

    let (machine, vm, events) = of_windows(&c.bytes, &FOR_WINDOWS.map(|(name, value, _)| (name, value)));
    let memory = machine.memory();
    // The space of addresses, no flags, the first processor, and one address.
    for (n, value) in [0x1_0000, 0, 1, u64::from(MOVES)].into_iter().enumerate() {
        memory.store_u64(u64::from(GIVEN) + n as u64 * 8, value).unwrap();
    }
    memory.store_u32(0x2_0000, 0xaaaa).unwrap();
    memory.store_u32(0x2_1000, 0xbbbb).unwrap();
    vm.go().unwrap();
    let end = events.recv_timeout(Duration::from_secs(20)).unwrap();
    let mut n = 0;
    let mut found = || {
        n += 1;
        memory.load_u64(FOUND + (n - 1) * 8).unwrap()
    };
    assert_eq!(end, Event::Restart { cpu: 0 });
    assert_eq!(found(), 0, "the number of the first processor");
    let ran = found();
    let (counter, of_apic) = (found(), found());
    assert!((100_000_000..10_000_000_000).contains(&counter) && of_apic > 1_000_000, "{counter} and {of_apic} times a second");
    let (before, count, after) = (found(), found(), found());
    assert!(before <= after);
    // A number of 0 says that the page is not to be used: so it is where the clock of the node is not that of its processor.
    let page = |at: u64| memory.load_u64(u64::from(TIMES) + at).unwrap();
    if page(0) as u32 == 0 {
        eprintln!("the page of the time is not used in this node");
    } else {
        let by_page = ((u128::from(count) * u128::from(page(8))) >> 64) as u64;
        let by_page = by_page.wrapping_add(page(16));
        // Each way rounds by itself: 1 us.
        assert!((before - 10..=after + 10).contains(&by_page), "{before} <= {by_page} <= {after}");
    }
    assert_eq!(found(), 0x50, "the priority of the processor");
    assert_eq!([found(), found()], [0, 2], "the interrupt to itself");
    assert_eq!([found(), found()], [0, 6], "the interrupt to those of a list");
    assert_eq!([found(), found(), found()], [0xaaaa, 0, 0xbbbb], "all the addresses are forgotten");
    assert_eq!([found(), found()], [1 << 32, 0xaaaa], "one address is forgotten");
    assert_eq!(found(), 0, "it says that it waits for a lock");
    let (asked, when, came) = (found(), found(), found());
    assert!(asked < when && when <= came, "{asked}, {when}, {came}");
    let message = |at: u64| memory.load_u64(u64::from(MESSAGES) + 0x200 + at).unwrap();
    assert_eq!(message(0) as u32, 0x8000_0010, "a timer has ended");
    assert_eq!((message(16) as u32, message(24)), (0, when), "which one, and for when it was");
    assert!(message(32) >= when);
    assert_eq!(found() >> 16 & 1, 1, "the interrupt of the message");
    assert!(found() > ran, "the time that it has run");
    assert_eq!(n, u64::from(c.found));
    vm.stop().unwrap();
}

/// What is not asked for is not there, for each one by itself: so what is above is given by its name, and not by the kernel to anybody.
#[test]
fn what_was_not_offered_to_a_windows_is_not_there() {
    if !there_is() {
        return;
    }
    // Whether the guest comes to its end with all of it but this one.
    let works = |code: &[u8], without: Option<&str>| {
        let gone: &[&str] = FOR_WINDOWS.iter().find(|f| Some(f.0) == without).map_or(&[], |f| f.2);
        let mut asked: Vec<_> = FOR_WINDOWS.iter().filter(|f| Some(f.0) != without && !gone.contains(&f.0)).map(|f| (f.0, f.1)).collect();
        asked.push(("hv-enforce-cpuid", "on"));
        let (machine, vm, events) = of_windows(code, &asked);
        vm.go().unwrap();
        let began = Instant::now();
        loop {
            match events.try_recv() {
                Ok(Event::TripleFault { .. }) => return false,
                Ok(other) => panic!("{without:?}: {other:?}"),
                Err(_) => {}
            }
            if machine.memory().load_u64(FOUND + 8).unwrap() == 1 {
                vm.stop().unwrap();
                return machine.memory().load_u64(FOUND).unwrap() & 0xffff == 0;
            }
            assert!(began.elapsed() < Duration::from_secs(20), "{without:?}: it does not end");
            std::thread::sleep(Duration::from_millis(1));
        }
    };
    // xor eax, eax; to what was found; mov al, 1; to the end; hlt; jmp to it
    let end = |c: &mut Code, clean: bool| {
        if clean {
            c.add(&[0x31, 0xc0]).keep();
        }
        c.add(&[0xb8, 1, 0, 0, 0]).keep().add(&[0xf4, 0xeb, 0xfd]);
    };
    for (name, register) in [
        ("hv-vapic", 0x4000_0073u32),
        ("hv-time", 0x4000_0020),
        ("hv-vpindex", 0x4000_0002),
        ("hv-runtime", 0x4000_0010),
        ("hv-synic", 0x4000_0080),
        ("hv-stimer", 0x4000_00b0),
        ("hv-frequencies", 0x4000_0022),
        ("hv-reset", 0x4000_0003),
    ] {
        let mut c = Code::default();
        c.add(&[0xb9]).add(&register.to_le_bytes()).add(&[0x0f, 0x32]);
        end(&mut c, true);
        assert!(works(&c.bytes, None), "{name} is there");
        assert!(!works(&c.bytes, Some(name)), "{name} was not asked for");
    }
    for (name, what, first, second) in [("hv-tlbflush", 2, u64::from(GIVEN), 0), ("hv-ipi", 0x1_000b, 0x62, 1)] {
        let mut c = Code::default();
        c.write(0x4000_0000, 0x8100 << 48).write(0x4000_0001, u64::from(CALLS) | 1).store(GIVEN + 8, 3).call(what, first, second);
        end(&mut c, false);
        assert!(works(&c.bytes, None), "{name} is there");
        assert!(!works(&c.bytes, Some(name)), "{name} was not asked for");
    }
}

/// The first processor counts, and starts the second one whenever it is told to; that one counts too.
#[test]
fn a_processor_comes_and_goes() {
    if !there_is() {
        return;
    }
    let memory = Memory::new(vec![Part { start: 0, len: MEMORY, file: None, read_only: false }]).unwrap();
    let machine = Machine::new(Setup { memory: memory.clone(), held: false, nobody_in_ports: 0xff, nobody: 0 });
    let (to, events) = mpsc::channel();
    let mut vm = Vm::new(&machine, &oxhive_engine_kvm::Setup { most: 2, ..Default::default() }, move |e| drop(to.send(e))).unwrap();
    machine.reset_all(Reset::On);
    vm.add_cpu(0, &vm.leaves(0).unwrap()).unwrap();
    let mut code = vec![
        0x66, 0xff, 0x06, 0x00, 0x06, // again: inc dword [0x600]
        0x80, 0x3e, 0x00, 0x07, 0x00, // cmp byte [0x700], 0
        0x74, 0xf4, // je again
        0xc6, 0x06, 0x00, 0x07, 0x00, // mov byte [0x700], 0
    ];
    // To the processor 1: begin, and at 0x2000.
    for (at, value) in [(0x310u16, 1u32 << 24), (0x300, 0x4500), (0x300, 0x4602)] {
        code.extend([0x65, 0x66, 0xc7, 0x06]); // mov dword gs:[at], value
        code.extend(at.to_le_bytes());
        code.extend(value.to_le_bytes());
    }
    code.extend([0xeb, 0xcf]); // jmp again
    memory.write(CODE, &code).unwrap();
    memory.write(0x2000, &[0x66, 0xff, 0x06, 0x04, 0x07, 0xeb, 0xf9]).unwrap(); // again: inc dword [0x704]; jmp again
    begin(&vm);
    vm.go().unwrap();
    let count = |at: u64, what: &str| {
        let was = memory.load_u32(at).unwrap();
        wait(what, || memory.load_u32(at).unwrap().wrapping_sub(was) > 1000);
    };
    assert!(vm.remove_cpu(0).is_err(), "it is running");
    for turn in 0..20 {
        count(0x600, "the first one does not run");
        assert_eq!(memory.load_u32(0x704).unwrap(), 0);
        vm.stop().unwrap();
        vm.add_cpu(1, &vm.leaves(1).unwrap()).unwrap();
        if turn % 5 == 4 {
            // As when it is turned on, with the two.
            vm.reset().unwrap();
            begin(&vm);
        }
        vm.go().unwrap();
        count(0x600, "the first one does not run with the other");
        assert_eq!(memory.load_u32(0x704).unwrap(), 0, "nobody called it");
        memory.store_u8(0x700, 1).unwrap();
        let began = Instant::now();
        while memory.load_u32(0x704).unwrap() < 1000 {
            if began.elapsed() > Duration::from_secs(20) {
                vm.stop().unwrap();
                for c in vm.cpus() {
                    c.registers(|r, s| eprintln!("at {:x}:{:x}, cr0 {:x}, its APIC {:x}", s.cs.base, r.rip, s.cr0, s.apic_base)).unwrap();
                }
                panic!("in turn {turn} the second one does not run; the call is {}, it counts {}, {:?}", memory.load_u8(0x700).unwrap(), memory.load_u32(0x704).unwrap(), events.try_recv());
            }
            std::thread::sleep(Duration::from_micros(200));
        }
        vm.stop().unwrap();
        vm.remove_cpu(1).unwrap();
        assert_eq!(vm.cpus().len(), 1);
        memory.store_u32(0x704, 0).unwrap();
        vm.go().unwrap();
    }
    vm.stop().unwrap();
    assert!(vm.remove_cpu(0).is_err() && vm.remove_cpu(7).is_err());
    assert!(events.try_recv().is_err());
}

/// Turned off with its pages on, as when a whole system starts again; and one that is taken out like that comes back.
#[test]
fn it_begins_again_from_64_bits() {
    if !there_is() {
        return;
    }
    let memory = Memory::new(vec![Part { start: 0, len: MEMORY, file: None, read_only: false }]).unwrap();
    let machine = Machine::new(Setup { memory: memory.clone(), held: false, nobody_in_ports: 0xff, nobody: 0 });
    let mut vm = Vm::new(&machine, &oxhive_engine_kvm::Setup { most: 2, ..Default::default() }, |_| ()).unwrap();
    machine.reset_all(Reset::On);
    for id in 0..2 {
        vm.add_cpu(id, &vm.leaves(id).unwrap()).unwrap();
    }
    memory.write(CODE, &[0x66, 0xff, 0x06, 0x04, 0x06, 0xeb, 0xf9]).unwrap(); // again: inc dword [0x604]; jmp again
    memory.write(0x3000, &[0xff, 0x04, 0x25, 0x00, 0x06, 0x00, 0x00, 0xeb, 0xf7]).unwrap(); // the same with 0x600, in 64 bits
    // The first 2 MiB, where they are.
    for (at, entry) in [(0x10000, 0x11003u64), (0x11000, 0x12003), (0x12000, 0x83)] {
        memory.store_u64(at, entry).unwrap();
    }
    let long = |vm: &Vm, n: usize| {
        vm.cpus()[n]
            .registers(|r, s| {
                (s.cr3, s.cr4, s.efer, s.cr0) = (0x10000, 0x20, 0x500, 0x8000_0011);
                (s.cs.base, s.cs.selector, s.cs.l, s.cs.db) = (0, 8, 1, 0);
                (r.rip, r.rsp, r.rflags) = (0x3000, 0xf00, 2);
            })
            .unwrap();
    };
    let count = |at: u64, what: &str| {
        let was = memory.load_u32(at).unwrap();
        wait(what, || memory.load_u32(at).unwrap().wrapping_sub(was) > 1000);
    };
    for _ in 0..5 {
        long(&vm, 0);
        long(&vm, 1);
        vm.go().unwrap();
        count(0x600, "it does not run in 64 bits");
        vm.stop().unwrap();
        vm.remove_cpu(1).unwrap();
        vm.add_cpu(1, &vm.leaves(1).unwrap()).unwrap();
        long(&vm, 1);
        vm.reset().unwrap();
        begin(&vm);
        vm.go().unwrap();
        count(0x604, "it does not begin again");
        vm.stop().unwrap();
    }
}

state! {
    struct RungState: "rung", version 1 {
        /// What the guest had counted when it was last told, how many times it was, and how many times it had to come out.
        last: u16,
        told: u32,
        came: u32,
    }
}
/// It is told by its line 3 that somebody rang. The guest counts each time in 0x602.
struct Rung(RungState, Arc<[AtomicU64; 3]>);
impl Device for Rung {
    const NAME: &'static str = "rung";
    type Setup = Arc<[AtomicU64; 3]>;
    type State = RungState;
    fn setup(_: &Options) -> Result<Self::Setup, Refused> {
        Ok(Arc::default())
    }
    fn new(seen: Self::Setup) -> Result<Self, Refused> {
        Ok(Rung(RungState { last: 0, told: 0, came: 0 }, seen))
    }
    fn shape(&self) -> Shape {
        Shape { areas: vec![Area::new("bell", 4)], lines_in: vec![Lines { name: "bell", first: 3, count: 1 }], lines_out: vec![] }
    }
    fn state(&mut self) -> &mut RungState {
        &mut self.0
    }
    fn resume(&mut self, _: &mut Cx) {}
    fn reset(&mut self, _: Reset, _: &mut Cx) {}
    fn read(&mut self, _: Place, _: Size, _: &mut Cx) -> u64 {
        0
    }
    fn write(&mut self, _: Place, _: Size, _: u64, _: &mut Cx) {
        self.0.came += 1;
        self.1[2].store(self.0.came.into(), Relaxed);
    }
    fn message(&mut self, line: u16, _: u64, _: u64, cx: &mut Cx) {
        assert_eq!(line, 3);
        self.0.told += 1;
        self.0.last = cx.memory().load_u16(0x602).unwrap();
        self.1[0].store(self.0.last.into(), Relaxed);
        self.1[1].store(self.0.told.into(), Relaxed);
    }
}

/// The area moves without rest while the bells come and go. When they have gone for good the kernel swallows nothing of what the guest writes there.
#[test]
fn bells_that_go_leave_nothing_behind() {
    if !there_is() {
        return;
    }
    // mov dx, 0x600; mov al, 7; again: out dx, al; jmp again
    let s = small(&[0xba, 0x00, 0x06, 0xb0, 7, 0xee, 0xeb, 0xfd], Chips::Kernel);
    let seen: Arc<[AtomicU64; 3]> = Arc::default();
    let slot = s.machine.add("rung", Made::of::<Rung>(seen.clone()).unwrap()).unwrap();
    let end = std::sync::atomic::AtomicBool::new(false);
    std::thread::scope(|t| {
        t.spawn(|| {
            while !end.load(Relaxed) {
                for port in [0x600, 0x700] {
                    s.machine.place(&slot, 0, Some((Space::PORTS, port)));
                }
            }
        });
        for _ in 0..500 {
            let bell = Bell { area: 0, at: 0, value: Some((Size::One, 7)), line: 3 };
            let bells = Bells::new(&s.vm, &s.machine, &slot, vec![bell], None).unwrap();
            std::thread::yield_now();
            drop(bells);
        }
        end.store(true, Relaxed);
    });
    s.machine.place(&slot, 0, Some((Space::PORTS, 0x600)));
    s.vm.go().unwrap();
    wait("the kernel still hears it", || seen[2].load(Relaxed) > 10);
    s.vm.stop().unwrap();
}

#[test]
fn a_device_is_told_of_its_bells() {
    if !there_is() {
        return;
    }
    // mov dx, 0x600; mov al, 7; again: inc word [0x602]; out dx, al; jmp again
    let s = small(&[0xba, 0x00, 0x06, 0xb0, 7, 0xff, 0x06, 0x02, 0x06, 0xee, 0xeb, 0xf9], Chips::Kernel);
    let seen: Arc<[AtomicU64; 3]> = Arc::default();
    let slot = s.machine.add("rung", Made::of::<Rung>(seen.clone()).unwrap()).unwrap();
    let at = |port: Option<u64>| s.machine.place(&slot, 0, port.map(|p| (Space::PORTS, p)));
    let [last, told, came] = [0, 1, 2].map(|n| move |seen: &[AtomicU64; 3]| seen[n].load(Relaxed));
    let count = || u64::from(s.machine.memory().load_u16(0x602).unwrap());
    at(Some(0x600));
    let bells = Bells::new(&s.vm, &s.machine, &slot, vec![Bell { area: 0, at: 0, value: Some((Size::One, 7)), line: 3 }], None).unwrap();
    // Many times stopped: the last one is always told before the state is taken, and nothing is told after.
    for _ in 0..200 {
        let before = told(&seen);
        bells.go();
        s.vm.go().unwrap();
        wait("nobody is told", || told(&seen) > before + 4);
        s.vm.stop().unwrap();
        bells.hold();
        let (now, n) = (last(&seen), count());
        // It may be between counting and ringing.
        assert!(now == n || now + 1 == n || now == u64::from(u16::MAX) && n == 0, "it rang {n} times, and the last one told is {now}");
        assert_eq!(s.vm.cpus()[0].exits()[0], 0, "it does not come out");
    }
    assert_eq!(came(&seen), 0);
    let was = told(&seen);
    std::thread::sleep(Duration::from_millis(20));
    assert_eq!(told(&seen), was, "it is held");

    // Where the area no longer is nothing rings, and where it is again it does. The guest runs meanwhile.
    bells.go();
    s.vm.go().unwrap();
    for _ in 0..100 {
        at(Some(0x700));
        // What rang before may still come: with the machine going, wait until it has.
        wait("it goes on ringing where it is not", || {
            let was = told(&seen);
            std::thread::sleep(Duration::from_millis(2));
            told(&seen) == was
        });
        let was = told(&seen);
        at(None);
        at(Some(0x600));
        wait("it is not heard where it is again", || told(&seen) > was);
    }
    // Without them the guest comes out as always, and nothing is told. As the area came back it may have come out some times too.
    drop(bells);
    let (was, before) = (told(&seen), came(&seen));
    wait("nobody hears the guest", || came(&seen) > before + 10);
    assert_eq!(told(&seen), was);
    s.vm.stop().unwrap();
}
