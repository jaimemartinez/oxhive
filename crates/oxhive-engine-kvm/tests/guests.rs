// Own
//! Very small guests, of a few instructions, that see by themselves whether something is lost. They need `/dev/kvm`: without it they are left out, or fail if `OXHIVE_KVM_MUST` is there.
#![cfg(target_arch = "x86_64")]
use oxhive_engine_base::*;
use oxhive_engine_kvm::{Bell, Bells, Chips, CpuState, Event, EventFd, Hyper, Model, Route, Vm, Whom};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, mpsc};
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
/// Writes a number that grows in one page after another of 0x90000 to 0x9ffff, with a pause after each one, for ever.
const WALKS: [u8; 30] = [
    0xb8, 0x00, 0x90, 0x8e, 0xc0, // mov ax, 0x9000; mov es, ax
    0x31, 0xff, 0x66, 0x31, 0xdb, // xor di, di; xor ebx, ebx
    0x66, 0x43, 0x26, 0x66, 0x89, 0x1d, // again: inc ebx; mov es:[di], ebx
    0x81, 0xc7, 0x00, 0x10, // add di, 0x1000
    0xb9, 0x00, 0x04, // mov cx, 0x400
    0x49, 0x75, 0xfd, // pause: dec cx; jnz pause
    0xeb, 0xee, // jmp again
    0x90, 0x90,
];

/// A processor writes in a piece at the moment when it is taken away: either it is told that it changed or the write did not come to it.
#[test]
fn a_write_while_its_piece_goes_away_is_told() {
    if !there_is() {
        return;
    }
    let (s, card) = with_a_card(&WALKS);
    let mut its = [vec![0; 0x1_0000]];
    s.vm.log(&card, true).unwrap();
    s.vm.go().unwrap();
    for time in 0..4000u32 {
        shown(&s, 0, 0, 16, false);
        (0..time.wrapping_mul(7919) % 20_000).for_each(|_| std::hint::spin_loop());
        shown(&s, 0, 0, 0, false);
        copy(&s.vm, &[&card], &mut its);
        if differ(&card, &its[0]).is_empty() {
            continue;
        }
        // The processor does not write in it by itself now, but one that came out with a write before may be putting it still, and it is told after that. Once it has stopped nothing is under way: what is not told then was lost.
        s.vm.stop().unwrap();
        copy(&s.vm, &[&card], &mut its);
        same(&card, &its[0], &format!("time {time}"));
        s.vm.go().unwrap();
    }
    assert!(card.load_u32(0).unwrap() > 0, "the guest wrote in it");
    s.vm.stop().unwrap();
    assert!(s.events.try_recv().is_err());
}

/// A move with a guest that writes without rest, while the pieces that it sees come, go, change their place and are closed to writing: at the end both have the same.
#[test]
fn it_moves_while_its_memory_comes_and_goes() {
    if !there_is() {
        return;
    }
    let (s, card) = with_a_card(&WALKS);
    // Devices write too, in what the guest sees and in what it does not.
    let own = Memory::new(vec![Part { start: 0, len: 0x1_0000, file: None, read_only: false }]).unwrap();
    s.machine.set_memory_of(Space(11), own.clone());
    let all = [&own, &card];
    let mut its = [vec![0; 0x1_0000], vec![0; 0x1_0000]];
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
