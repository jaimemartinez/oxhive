// Own
//! What becomes of a write of the guest when the piece of memory where it goes is taken away at that moment. It needs `/dev/kvm`: without it it is left out, or fails if `OXHIVE_KVM_MUST` is there.
//! `OXHIVE_TURNS` says how many times it is taken away.
#![cfg(all(target_arch = "x86_64", feature = "trials"))]
use oxhive_engine_base::*;
use oxhive_engine_kvm::{CameOut, Pages, Vm};
use std::sync::atomic::{AtomicU32, Ordering::SeqCst};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

const CARD: Space = Space(10);
const HIGH: u64 = 0xc000_0000;
const CODE: u64 = 0x1000;
/// How long the memory is looked at after its piece went away, with the processor going on.
const LOOKS: Duration = Duration::from_micros(500);

/// Writes a number that is another each time in one page after the other of the 256 that there are at `HIGH`, for ever.
#[rustfmt::skip]
const WALKS: [u8; 29] = [
    0x66, 0x31, 0xdb,                         // xor ebx, ebx
    0x66, 0x31, 0xff,                         // xor edi, edi
    0x66, 0x43,                               // again: inc ebx
    0x65, 0x67, 0x66, 0x89, 0x1f,             // mov gs:[edi], ebx
    0x66, 0x81, 0xc7, 0x00, 0x10, 0x00, 0x00, // add edi, 0x1000
    0x66, 0x81, 0xe7, 0xff, 0xff, 0x0f, 0x00, // and edi, 0xfffff
    0xeb, 0xe9,                               // jmp again
];

fn is_told(told: &[Pages], page: usize) -> bool {
    told.iter().any(|(at, bits)| page.checked_sub((at / 4096) as usize).is_some_and(|n| bits.get(n / 64).is_some_and(|w| w >> (n % 64) & 1 == 1)))
}
fn copy(card: &Memory, told: &[Pages], to: &mut [u8]) {
    for page in (0..to.len() / 4096).filter(|p| is_told(told, *p)) {
        card.read(page as u64 * 4096, &mut to[page * 4096..][..4096]).unwrap();
    }
}
fn differ(card: &Memory, copy: &[u8]) -> Vec<usize> {
    let mut is = vec![0; copy.len()];
    card.read(0, &mut is).unwrap();
    (0..is.len() / 4096).filter(|p| is[p * 4096..][..4096] != copy[p * 4096..][..4096]).collect()
}

/// What the copy does not have after the piece went away can only be of a write that came out to the engine and was marked after the question. The next question tells it, by the notes of the engine and not by the kernel.
/// One that the processor did by itself and nobody told is a page that a move would lose. If one that ended late falls on that same page in that same turn it hides it: this sees those that are lost, but for that.
#[test]
fn what_is_not_in_the_copy_is_a_write_that_ended_late() {
    // Less than it takes to go over all the pages: one that was already written would be told anyway.
    trial(256, true, |turn| Duration::from_nanos((turn.wrapping_mul(7919) % 100_000).into()));
}

/// The same with few pages and nothing between their coming and their going. All of them are told each time, as in any new piece, so here nothing that the processor did by itself can be missing: only what ended late.
#[test]
fn a_piece_that_goes_as_soon_as_it_comes() {
    trial(16, false, |turn| Duration::from_nanos((turn.wrapping_mul(7919) % 400_000).into()));
}

/// The machine, what tells what happens in it, its processor that has not begun, and the card.
struct Small {
    machine: Arc<Machine>,
    vm: Vm,
    events: mpsc::Receiver<oxhive_engine_kvm::Event>,
    card: Memory,
    pages: usize,
}
impl Small {
    fn show(&self, yes: bool) {
        self.machine.window(3, yes.then_some(Window { space: Space::MEMORY, at: HIGH, len: self.pages as u64 * 4096, rank: 1, shows: (CARD, 0), read_only: false, written: None }));
    }
}

/// `None` if there is no KVM here.
fn small(pages: usize) -> Option<Small> {
    if !oxhive_engine_kvm::there_is() {
        assert!(std::env::var_os("OXHIVE_KVM_MUST").is_none(), "there is no KVM here");
        eprintln!("left out: there is no KVM here");
        return None;
    }
    let memory = Memory::new(vec![Part { start: 0, len: 0x8_0000, file: None, read_only: false }]).unwrap();
    let mut code = WALKS;
    // How far it goes before it begins again.
    code[23..27].copy_from_slice(&(pages as u32 * 4096 - 1).to_le_bytes());
    memory.write(CODE, &code).unwrap();
    let machine = Machine::new(Setup { memory, held: false, nobody_in_ports: 0xff, nobody: 0 });
    let (to, events) = mpsc::channel();
    let mut vm = Vm::new(&machine, &oxhive_engine_kvm::Setup::default(), move |e| drop(to.send(e))).unwrap();
    machine.set_memory_of(CARD, Memory::new(vec![Part { start: 0, len: pages as u64 * 4096, file: None, read_only: false }]).unwrap());
    let card = machine.memory_of(CARD);
    machine.reset_all(Reset::On);
    let leaves = vm.leaves(0).unwrap();
    vm.add_cpu(0, &leaves).unwrap();
    vm.cpus()[0]
        .registers(|r, s| {
            (s.cs.base, s.cs.selector) = (0, 0);
            (s.gs.base, s.gs.limit, s.gs.g) = (HIGH, u32::MAX, 1);
            (r.rip, r.rsp, r.rflags) = (CODE, 0xf00, 2);
        })
        .unwrap();
    Some(Small { machine, vm, events, card, pages })
}

fn trial(pages: usize, forget: bool, wait: impl Fn(u32) -> Duration) {
    let Some(s) = small(pages) else { return };
    let (vm, card, show) = (&s.vm, &s.card, |yes| s.show(yes));
    let turns: u32 = std::env::var("OXHIVE_TURNS").map_or(1000, |n| n.parse().unwrap());
    let mut its = vec![0; pages * 4096];
    let (mut late, mut unsaid) = (0, 0);
    vm.log(card, true).unwrap();
    vm.go().unwrap();
    for turn in 0..turns {
        show(true);
        if forget {
            // All the pages of a new piece count as changed: only after they are forgotten does it matter that a write is seen.
            let told = vm.changed(card).unwrap();
            told.iter().for_each(|t| vm.forget(card, t).unwrap());
            copy(card, &told, &mut its);
        }
        let (began, wait) = (Instant::now(), wait(turn));
        while began.elapsed() < wait {}
        let hides = Instant::now();
        show(false);
        let asked = Instant::now();
        let told = vm.changed(card).unwrap();
        copy(card, &told, &mut its);
        // Nothing is to change now, but for what ends late: one that takes its time is waited for.
        while differ(card, &its).is_empty() && asked.elapsed() < LOOKS {}
        if differ(card, &its).is_empty() {
            continue;
        }
        vm.stop().unwrap();
        let writes = vm.cpus()[0].came_out();
        // First what the engine noted by itself, and then all the rest, that is of the kernel.
        let ours = card.changed();
        let kernel = vm.changed(card).unwrap();
        for page in differ(card, &its) {
            let value = card.load_u32(page as u64 * 4096).unwrap();
            let by = (is_told(&ours, page), is_told(&kernel, page));
            let what = format!("turn {turn}, page {page}, that has {value:#x}; told by the next question: by the engine {}, by the kernel {}", by.0, by.1);
            let of_it = writes.iter().rev().find(|w| w.at == HIGH + page as u64 * 4096 && w.data == value.to_le_bytes());
            // While nothing is there each write comes out, and only the last ones are kept. If those of the moment when it went away are no longer there, nothing can be said of this one.
            if of_it.is_none() && writes.len() == CameOut::KEPT && writes.first().is_some_and(|w| w.came > hides) {
                eprintln!("not known: {what}; too many writes came out after it");
                unsaid += 1;
                continue;
            }
            let Some(w) = of_it else {
                panic!("LOST: {what}; no write of it came out: the processor did it by itself, and the question before did not tell it");
            };
            let when = |t: Instant| t.checked_duration_since(asked).map_or_else(|| format!("{:?} before", asked - t), |d| format!("{d:?} after"));
            eprintln!("late: {what}; it came out {} the question and was marked {} it", when(w.came), when(w.marked));
            assert!(w.marked > asked, "LOST: {what}; it was marked before the question, that did not tell it");
            assert!(by.0, "LOST: {what}; it came out and has no mark");
            late += 1;
        }
        copy(card, &ours, &mut its);
        assert_eq!(differ(card, &its), [0; 0], "turn {turn}: with what the next question told, both are the same");
        vm.go().unwrap();
    }
    vm.stop().unwrap();
    eprintln!("{turns} turns, {late} writes that ended late, {unsaid} of which nothing can be said, none seen to be lost");
    assert!(unsaid <= 1 + turns / 1000, "of {unsaid} nothing can be said");
    let mut last = [0; 4];
    card.read(0, &mut last).unwrap();
    assert_ne!(last, [0; 4], "the guest wrote in it");
    assert!(s.events.try_recv().is_err());
}

fn until(step: &AtomicU32, n: u32) {
    let began = Instant::now();
    while step.load(SeqCst) < n {
        assert!(began.elapsed() < Duration::from_secs(20), "it does not come to {n}");
        std::thread::sleep(Duration::from_micros(50));
    }
}

/// The way by which a write ends late, step by step: it comes out while the piece is not there, looks when it is, and goes on when it is gone and copied.
#[test]
fn a_write_that_looked_before_the_piece_went_away() {
    let Some(s) = small(16) else { return };
    // 1: hold the next one before it looks. 2: it is held. 3: it may look. 4: it has looked, and is held. 5: it may go on.
    let step = Arc::new(AtomicU32::new(0));
    let its = step.clone();
    let hook = move |space: Space, at: u64, writes: bool, looked: bool| {
        let (from, to) = if looked { (3, 4) } else { (1, 2) };
        if space == Space::MEMORY && at >= HIGH && writes && its.compare_exchange(from, to, SeqCst, SeqCst).is_ok() {
            until(&its, to + 1);
        }
    };
    assert!(s.machine.on_access.set(Box::new(hook)).is_ok());
    let mut its = vec![0; 16 * 4096];
    s.vm.log(&s.card, true).unwrap();
    s.vm.go().unwrap();
    for turn in 0..50 {
        step.store(1, SeqCst);
        until(&step, 2);
        s.show(true);
        step.store(3, SeqCst);
        until(&step, 4);
        s.show(false);
        let asked = Instant::now();
        let told = s.vm.changed(&s.card).unwrap();
        copy(&s.card, &told, &mut its);
        assert_eq!(differ(&s.card, &its), [0; 0], "turn {turn}: nobody has written yet");
        std::thread::scope(|threads| {
            let stops = threads.spawn(|| s.vm.stop().unwrap());
            std::thread::sleep(Duration::from_millis(5));
            assert!(!stops.is_finished(), "turn {turn}: it does not stop with a write half done");
            step.store(5, SeqCst);
        });
        let late = differ(&s.card, &its);
        assert_eq!(late.len(), 1, "turn {turn}: that write is not in the copy");
        let value = s.card.load_u32(late[0] as u64 * 4096).unwrap();
        let all = s.vm.cpus()[0].came_out();
        assert!(all.iter().any(|w| w.at == HIGH + late[0] as u64 * 4096 && w.data == value.to_le_bytes() && w.came < asked && w.marked > asked), "turn {turn}: it is the one that was held");
        let ours = s.card.changed();
        assert!(is_told(&ours, late[0]), "turn {turn}: the next question tells it");
        copy(&s.card, &ours, &mut its);
        assert_eq!(differ(&s.card, &its), [0; 0]);
        s.vm.go().unwrap();
    }
    s.vm.stop().unwrap();
    assert!(s.events.try_recv().is_err());
}
