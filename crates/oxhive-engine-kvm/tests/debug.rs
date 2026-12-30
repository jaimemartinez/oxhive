// Own
//! What a debugger asks of the processors, with guests of a few instructions of 64 bits. They need `/dev/kvm`, as those of guests.rs.
#![cfg(target_arch = "x86_64")]
use oxhive_engine_base::*;
use oxhive_engine_kvm::{CpuState, Event, Kind, Move, NotPut, Vm, Why};
use std::sync::{Arc, mpsc};
use std::time::Duration;

const CODE: u64 = 0x1000;
/// The handlers, 64 bytes for each exception, and where each one leaves the address that it was given.
const HANDLERS: u64 = 0x8000;
const SEEN: u64 = 0xa000;
const COUNT: u64 = 0x7000;
const INTERRUPT: u64 = 0x40;
/// Where the guest sees the first page of its code once more.
const AGAIN: u64 = 0x20_0000;

struct Small {
    machine: Arc<Machine>,
    vm: Vm,
    events: mpsc::Receiver<Event>,
}

impl Small {
    fn at(&self, cpu: usize) -> u64 {
        self.vm.cpus()[cpu].look().unwrap().0.rip
    }
    /// What it stopped for, with all of the machine stopped after it.
    fn why(&self) -> (u32, Why) {
        let event = self.events.recv_timeout(Duration::from_secs(5));
        self.vm.stop().unwrap();
        let event = event.unwrap_or_else(|_| {
            let seen = [1, 3, 6].map(|v| self.number(SEEN + v * 8));
            panic!("it does not stop: it is at {:#x}, has counted {}, and the handlers were given {seen:x?}", self.at(0), self.number(COUNT));
        });
        match event {
            Event::Debug { cpu, why } => (cpu, why),
            other => panic!("{other:?}"),
        }
    }
    /// The same step, of a processor that may forget it: nothing if it goes on.
    fn step_or_lost(&self) -> Option<u64> {
        self.vm.go_by(&[(0, Move::Step)], false).unwrap();
        let event = self.events.recv_timeout(Duration::from_secs(2));
        self.vm.stop().unwrap();
        event.ok().map(|e| {
            assert!(matches!(e, Event::Debug { cpu: 0, why: Why::Step }), "{e:?}");
            self.at(0)
        })
    }
    /// One instruction of the first processor, with the others stopped; where it is then.
    fn step(&self, alone: bool) -> u64 {
        self.vm.go_by(&[(0, Move::Step)], alone).unwrap();
        assert_eq!(self.why(), (0, Why::Step));
        self.at(0)
    }
    /// All of them run, also those that wait to be called by the first one.
    fn all_called(&self) {
        let mut all = self.vm.take().unwrap();
        for (_, bytes) in all.iter_mut().filter(|(name, _)| name.starts_with("cpu")) {
            let mut state = CpuState::from_bytes(bytes).unwrap();
            state.runs = 0;
            *bytes = state.to_bytes();
        }
        self.vm.put(&all).unwrap();
    }
    fn number(&self, at: u64) -> u32 {
        self.machine.memory().load_u32(at).unwrap()
    }
    fn begins(&self, cpu: usize, at: u64) {
        self.vm.cpus()[cpu]
            .registers(move |r, s| {
                (s.cr3, s.cr4, s.efer, s.cr0) = (0x1_0000, 0x20, 0x500, 0x8000_0011);
                (s.cs.base, s.cs.selector, s.cs.l, s.cs.db) = (0, 8, 1, 0);
                (s.gdt.base, s.gdt.limit) = (0x1_5000, 0xf);
                (s.idt.base, s.idt.limit) = (0x1_6000, 0xfff);
                (r.rip, r.rsp, r.rflags) = (at, 0xe00 - cpu as u64 * 0x200, 2);
            })
            .unwrap();
    }
}

fn handler(vector: u64) -> u64 {
    HANDLERS + vector * 64
}

/// `None` if there is no KVM here.
fn small(cpus: u32, code: &[u8]) -> Option<Small> {
    if !oxhive_engine_kvm::there_is() {
        assert!(std::env::var_os("OXHIVE_KVM_MUST").is_none(), "there is no KVM here");
        eprintln!("left out: there is no KVM here");
        return None;
    }
    let memory = Memory::new(vec![Part { start: 0, len: 0x8_0000, file: None, read_only: false }]).unwrap();
    let machine = Machine::new(Setup { memory: memory.clone(), held: false, nobody_in_ports: 0xff, nobody: 0 });
    let (to, events) = mpsc::channel();
    let mut vm = Vm::new(&machine, &oxhive_engine_kvm::Setup { most: 3, ..Default::default() }, move |e| drop(to.send(e))).unwrap();
    machine.reset_all(Reset::On);
    for id in 0..cpus {
        vm.add_cpu(id, &vm.leaves(id).unwrap()).unwrap();
    }
    memory.write(CODE, code).unwrap();
    let apic = 0xfee0_0000u64;
    let tables = [(0x1_0000, 0x1_1003u64), (0x1_1000, 0x1_2003), (0x1_1018, 0x1_3003), (0x1_2000, 0x83), (0x1_2008, 0x1_4003), (0x1_4000, CODE | 3), (0x1_3000 + (apic >> 21 & 511) * 8, apic | 0x93)];
    // The segment of its code.
    for (at, entry) in tables.into_iter().chain([(0x1_5008, 0x0020_9b00_0000_0000)]) {
        memory.store_u64(at, entry).unwrap();
    }
    for vector in [1, 3, 6, INTERRUPT] {
        let to = handler(vector);
        memory.store_u64(0x1_6000 + vector * 16, to & 0xffff | 8 << 16 | 0x8e00 << 32).unwrap();
        // pop rax; mov [where], rax; what an exception that is not a trap skips; push rax; iretq
        let mut code = vec![0x58, 0x48, 0x89, 0x04, 0x25];
        code.extend((SEEN as u32 + vector as u32 * 8).to_le_bytes());
        if vector == 6 {
            code.extend([0x48, 0x83, 0xc0, 0x02]);
        }
        code.push(0x50);
        if vector == 1 {
            // and dword [rsp + 16], ~0x100: once is enough
            code.extend([0x81, 0x64, 0x24, 0x10, 0xff, 0xfe, 0xff, 0xff]);
        }
        code.extend([0x48, 0xcf]);
        memory.write(to, &code).unwrap();
    }
    let s = Small { machine, vm, events };
    s.all_called();
    (0..cpus as usize).for_each(|n| s.begins(n, CODE));
    Some(s)
}

/// inc dword [COUNT]: seven bytes.
const COUNTS: [u8; 7] = [0xff, 0x04, 0x25, 0x00, 0x70, 0x00, 0x00];
fn for_ever() -> Vec<u8> {
    // again: inc dword [COUNT]; nop; jmp again
    [&COUNTS[..], &[0x90, 0xeb, 0xf6]].concat()
}

#[test]
fn one_does_one_instruction_and_the_others_stay() {
    let Some(s) = small(2, &for_ever()) else { return };
    for turn in 1..20 {
        assert_eq!(s.step(false), CODE + 7);
        assert_eq!(s.number(COUNT), turn, "only one of them, and once");
        assert_eq!(s.step(false), CODE + 8);
        assert_eq!(s.step(false), CODE);
        assert_eq!(s.at(1), CODE);
    }
    // And one goes on while the other does its step.
    s.begins(1, CODE + 8);
    s.vm.go_by(&[(0, Move::Step), (1, Move::Go)], false).unwrap();
    assert_eq!(s.why(), (0, Why::Step));
    assert_eq!(s.at(0), CODE + 7);
    // After it, all of it goes as if nobody had debugged.
    s.vm.go().unwrap();
    std::thread::sleep(Duration::from_millis(20));
    s.vm.stop().unwrap();
    assert!(s.events.try_recv().is_err() && s.number(COUNT) > 1000);
    // The second one does run: without that, that it stays shows nothing.
    let was = s.number(COUNT);
    s.vm.go_by(&[(1, Move::Go)], false).unwrap();
    std::thread::sleep(Duration::from_millis(20));
    s.vm.stop().unwrap();
    assert!(s.number(COUNT) > was.wrapping_add(1000));
}

#[test]
fn a_breakpoint_in_the_memory() {
    let Some(s) = small(2, &for_ever()) else { return };
    let vm = &s.vm;
    let byte = |at: u64| {
        let mut one = [0];
        s.machine.memory().read(at, &mut one).unwrap();
        one[0]
    };
    let (spot, other) = (CODE + 7, AGAIN + 7);
    vm.set_break(0, Kind::Program, spot, 1).unwrap();
    vm.set_break(0, Kind::Program, spot, 1).unwrap();
    // The same place by another address, and one where its tables have nothing.
    vm.set_break(0, Kind::Program, other, 1).unwrap();
    assert_eq!(vm.set_break(0, Kind::Program, 0x4000_0000, 1), Err(NotPut::Nowhere));
    assert_eq!(byte(spot), 0xcc);
    let mut seen = [0; 3];
    s.machine.memory().read(spot - 1, &mut seen).unwrap();
    vm.without_breaks(Space::MEMORY, spot - 1, &mut seen);
    assert_eq!(seen, [0, 0x90, 0xeb], "a person sees what the guest has");
    // Each time that it goes it stops there, and once it is there it does nothing more.
    for _ in 0..2 {
        vm.go_by(&[(0, Move::Go)], false).unwrap();
        assert_eq!((s.why(), s.at(0), s.number(COUNT)), ((0, Why::Program(spot)), spot, 1));
    }
    // A step does what is under it, alone, and the one that goes on stops there and does not pass.
    for turn in 2..50 {
        vm.go_by(&[(0, Move::Step), (1, Move::Go)], false).unwrap();
        assert_eq!(byte(spot), 0xcc);
        // The machine is stopped when both have.
        let mut both = [0; 2].map(|_| match s.events.recv_timeout(Duration::from_secs(5)) {
            Ok(Event::Debug { cpu, why }) => (cpu, why),
            other => panic!("in turn {turn}: {other:?}"),
        });
        vm.stop().unwrap();
        both.sort_by_key(|w| w.0);
        assert_eq!(both, [(0, Why::Step), (1, Why::Program(spot))]);
        assert_eq!((s.at(0), s.at(1), s.number(COUNT)), (CODE + 8, spot, turn));
        s.begins(0, spot);
        s.begins(1, CODE);
    }
    // For whoever copies the memory it is not there, and then it is again.
    vm.lift_breaks(true).unwrap();
    assert_eq!(byte(spot), 0x90);
    vm.lift_breaks(false).unwrap();
    assert_eq!(byte(spot), 0xcc);
    // What is written over it is what the guest will have.
    s.machine.memory().write(spot, &[0xf8]).unwrap();
    vm.wrote_over_breaks(Space::MEMORY, spot, &[0xf8]);
    assert_eq!(byte(spot), 0xcc);
    // One of the two goes, and the other one keeps it.
    assert_eq!(vm.clear_break(Kind::Program, other, 1), Ok(true));
    assert_eq!(byte(spot), 0xcc);
    assert_eq!((vm.clear_break(Kind::Program, spot, 1), byte(spot)), (Ok(true), 0xf8));
    assert_eq!(vm.clear_break(Kind::Program, spot, 1), Ok(false));
    // What the guest or a device writes over one stays, when it is taken out and also when it comes back.
    let write = |byte: u8| s.machine.door().write(Space::MEMORY, spot, &[byte]);
    vm.set_break(0, Kind::Program, spot, 1).unwrap();
    write(0xf9);
    assert_eq!((vm.clear_break(Kind::Program, spot, 1), byte(spot)), (Ok(true), 0xf9));
    vm.set_break(0, Kind::Program, spot, 1).unwrap();
    vm.set_break(0, Kind::Program, other, 1).unwrap();
    vm.lift_breaks(true).unwrap();
    write(0x90);
    vm.lift_breaks(false).unwrap();
    assert_eq!(byte(spot), 0xcc);
    // While the changes are written down, the last thing that is told of that page is the byte of the guest.
    let memory = s.machine.memory();
    vm.log(&memory, true).unwrap();
    for told in vm.changed(&memory).unwrap() {
        vm.forget(&memory, &told).unwrap();
    }
    vm.lift_breaks(true).unwrap();
    let told = vm.changed(&memory).unwrap();
    assert!(told.iter().any(|(at, bits)| spot.checked_sub(*at).is_some_and(|n| bits.get((n >> 18) as usize).is_some_and(|w| w >> (n >> 12 & 63) & 1 == 1))), "{told:x?}");
    assert_eq!(byte(spot), 0x90);
    vm.log(&memory, false).unwrap();
    vm.clear_breaks().unwrap();
    assert_eq!(byte(spot), 0x90);
    vm.go().unwrap();
    std::thread::sleep(Duration::from_millis(20));
    vm.stop().unwrap();
    assert!(s.events.try_recv().is_err());
}

#[test]
fn what_the_processor_watches_by_itself() {
    let Some(mut s) = small(1, &for_ever()) else { return };
    let watch = |s: &Small, kind, at, len| s.vm.set_break(0, kind, at, len);
    assert_eq!(watch(&s, Kind::Write, COUNT + 1, 2), Err(NotPut::Shape));
    assert_eq!(watch(&s, Kind::Write, COUNT, 3), Err(NotPut::Shape));
    watch(&s, Kind::Run, CODE + 7, 1).unwrap();
    s.vm.go().unwrap();
    assert_eq!((s.why(), s.at(0), s.number(COUNT)), ((0, Why::Run(CODE + 7)), CODE + 7, 1));
    assert_eq!(s.vm.clear_break(Kind::Run, CODE + 7, 1), Ok(true));
    // One that comes later has them too.
    let leaves = s.vm.leaves(1).unwrap();
    s.vm.add_cpu(1, &leaves).unwrap();
    s.all_called();
    s.begins(1, CODE);
    for (kind, why) in [(Kind::Write, Why::Wrote(COUNT)), (Kind::Access, Why::Touched(COUNT))] {
        watch(&s, kind, COUNT, 4).unwrap();
        for cpu in [0, 1] {
            s.begins(cpu, CODE);
            let was = s.number(COUNT);
            s.vm.go_by(&[(cpu as u32, Move::Go)], false).unwrap();
            assert_eq!((s.why(), s.at(cpu), s.number(COUNT)), ((cpu as u32, why), CODE + 7, was + 1), "after the instruction");
        }
        assert_eq!(s.vm.clear_break(kind, COUNT, 4), Ok(true));
    }
    for n in 0..4 {
        watch(&s, Kind::Write, 0x6000 + n * 8, 8).unwrap();
    }
    watch(&s, Kind::Write, 0x6000, 8).unwrap();
    assert_eq!(watch(&s, Kind::Write, 0x6020, 8), Err(NotPut::Full));
    s.vm.clear_breaks().unwrap();
    watch(&s, Kind::Write, 0x6020, 8).unwrap();
}

/// Its own breakpoints go to the guest, also while a debugger has some elsewhere.
#[test]
fn what_is_of_the_guest_goes_to_the_guest() {
    // int3; pushfq; or dword [rsp], 0x100; popfq; nop; nop; hlt: it asks to be told after one instruction. Its `int1` is not tried: on AMD the kernel gives the guest the address of that instruction and
    // not of the next one, with a debugger and without it.
    let code = [0xcc, 0x9c, 0x81, 0x0c, 0x24, 0, 1, 0, 0, 0x9d, 0x90, 0x90, 0xf4];
    for kind in [None, Some(Kind::Program), Some(Kind::Run)] {
        let Some(s) = small(1, &code) else { return };
        if let Some(kind) = kind {
            s.vm.set_break(0, kind, CODE + 12, 1).unwrap();
        }
        s.vm.go().unwrap();
        if kind.is_some() {
            assert!(matches!(s.why(), (0, Why::Program(_) | Why::Run(_))), "{kind:?}");
        } else {
            std::thread::sleep(Duration::from_millis(50));
            s.vm.stop().unwrap();
        }
        let given = [3, 1].map(|v| u64::from(s.number(SEEN + v * 8)));
        assert_eq!(given, [CODE + 1, CODE + 11], "{kind:?}: each one after its instruction");
    }
}

/// Where a step stops when its instruction makes an exception, and when an interrupt waits.
#[test]
fn a_step_that_goes_to_a_handler() {
    let mut code = vec![0x0f, 0x0b, 0xcc]; // ud2; int3
    // mov edi, its register; mov dword [rdi], value: the APIC on, and an interrupt to itself
    for (at, value) in [(0xfee0_00f0u32, 0x1ffu32), (0xfee0_0300, 0x4_4000 | INTERRUPT as u32)] {
        code.push(0xbf);
        code.extend(at.to_le_bytes());
        code.extend([0xc7, 0x07]);
        code.extend(value.to_le_bytes());
    }
    let enables = CODE + code.len() as u64;
    code.extend([0xfb, 0x90, 0x90, 0x90, 0xf4]); // sti; nop; nop; nop; hlt
    let Some(s) = small(1, &code) else { return };
    // The processor forgets the step when it goes to a handler, and remembers it when the handler ends: it stops after the first instruction, or the second, that is done back. The kernel tells nothing before.
    for (at, vector, next) in [(CODE, 6, CODE + 2), (CODE + 2, 3, CODE + 3)] {
        s.begins(0, at);
        let Some(to) = s.step_or_lost() else {
            panic!("a step at {at:#x} that goes to the handler {vector} is lost: it is at {:#x}", s.at(0));
        };
        println!("a step at {at:#x} that goes to the handler {vector} stops at {to:#x}");
        assert!(to == handler(vector) || (next + 1..enables).contains(&to), "{to:#x}");
        if to == handler(vector) {
            assert!((0..8).any(|_| s.step(false) == next), "it comes back");
        }
        assert_eq!(u64::from(s.number(SEEN + vector * 8)), if vector == 6 { CODE } else { CODE + 3 });
    }
    for alone in [true, false] {
        if alone && !s.vm.holds_interrupts() {
            println!("this kernel does not hold the interrupts of a step");
            continue;
        }
        s.begins(0, CODE + 3);
        s.vm.set_break(0, Kind::Program, enables, 1).unwrap();
        s.vm.go().unwrap();
        assert_eq!(s.why(), (0, Why::Program(enables)));
        s.vm.clear_breaks().unwrap();
        assert_eq!(s.step(alone), enables + 1);
        let next = s.step(alone);
        println!("with an interrupt that waits, held: {alone}, a step stops at {next:#x}");
        if alone {
            assert_eq!([next, s.step(true)], [enables + 2, enables + 3]);
        } else {
            // Or the handler was done whole, as above, and it stops after an instruction that comes behind it.
            let inside = (handler(INTERRUPT)..handler(INTERRUPT) + 16).contains(&next);
            assert!(inside || (enables + 2..=enables + 4).contains(&next) && s.number(SEEN + INTERRUPT * 8) != 0, "{next:#x}");
        }
    }
}

/// One that halts has done its step, although nothing wakes it: it is stopped like any other.
#[test]
fn a_step_that_does_not_end_is_stopped() {
    let Some(s) = small(2, &[0xf4, 0x90, 0xeb, 0xfd]) else { return }; // hlt; again: nop; jmp again
    s.begins(1, CODE + 1);
    s.vm.set_break(0, Kind::Program, CODE, 1).unwrap();
    s.vm.go_by(&[(0, Move::Step), (1, Move::Go)], false).unwrap();
    std::thread::sleep(Duration::from_millis(20));
    s.vm.stop().unwrap();
    println!("a step of hlt: {:?}, at {:#x}", s.events.try_recv(), s.at(0));
    assert_eq!(s.at(0), CODE + 1);
    assert_eq!(s.number(CODE) as u8, 0xcc);
}

/// Two that touch the same at once are told both, before the machine has stopped.
#[test]
fn all_that_stop_are_told() {
    let Some(s) = small(2, &for_ever()) else { return };
    s.vm.set_break(0, Kind::Write, COUNT, 4).unwrap();
    let mut both = 0;
    for _ in 0..200 {
        s.begins(0, CODE);
        s.begins(1, CODE);
        s.vm.go().unwrap();
        let mut told = vec![s.why().0];
        // Nothing is waited for here.
        told.extend(s.events.try_iter().map(|e| match e {
            Event::Debug { cpu, why: Why::Wrote(COUNT) } => cpu,
            other => panic!("{other:?}"),
        }));
        both += usize::from(told.len() == 2);
        for cpu in [0, 1] {
            assert_eq!(told.contains(&cpu), s.at(cpu as usize) == CODE + 7, "{told:?}: whoever wrote is told, and nobody else");
        }
    }
    println!("both stopped in {both} of 200");
}

/// One that goes while it does a step that does not end leaves nothing: it is stopped as any other first, and when it comes back it knows of no step, and of the breakpoints that there are.
#[test]
fn one_that_goes_in_the_middle_of_a_step() {
    let Some(mut s) = small(2, &[0xf4, 0x90, 0xeb, 0xfd]) else { return }; // hlt; again: nop; jmp again
    s.vm.go_by(&[(1, Move::Step)], false).unwrap();
    std::thread::sleep(Duration::from_millis(5));
    s.vm.stop().unwrap();
    s.vm.remove_cpu(1).unwrap();
    let _ = s.events.try_iter().count();
    s.vm.set_break(0, Kind::Run, CODE + 2, 1).unwrap();
    s.begins(0, CODE + 1);
    s.vm.go().unwrap();
    assert_eq!(s.why(), (0, Why::Run(CODE + 2)));
    let leaves = s.vm.leaves(1).unwrap();
    s.vm.add_cpu(1, &leaves).unwrap();
    s.all_called();
    s.begins(1, CODE + 1);
    s.vm.go_by(&[(1, Move::Go)], false).unwrap();
    assert_eq!((s.why(), s.at(1)), ((1, Why::Run(CODE + 2)), CODE + 2));
}
