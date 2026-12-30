// Own
//! A machine with a processor that is made up, small enough to be read whole: 16 registers, a table of pages of one level, a device that notes what it is asked, and one interrupt.
#![cfg(all(target_arch = "x86_64", target_os = "linux"))]
use oxhive_engine_translate::ir::*;
use oxhive_engine_translate::machine::*;
use oxhive_engine_translate::state::State;
use oxhive_engine_translate::{Engine, Guest, Homes, Limits, Step};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Once};
use std::time::Duration;

// The words of the state: where the table is, the address and the kind of the last exception, where it was, where it goes, whether interrupts wait, and the process.
const TABLE: usize = 1;
const ADDRESS: usize = 2;
const KIND: usize = 3;
const WAS: usize = 4;
const VECTOR: usize = 5;
const MASKED: usize = 6;
const PROCESS: usize = 7;

const R: u64 = 1;
const W: u64 = 2;
const X: u64 = 4;
/// Of 64 KiB.
const LARGE: u64 = 8;

struct Toy;

impl Guest for Toy {
    const HOMES: Homes = Homes { whole: &[0, 1, 2, 3, 4, 5, 6, 7, 8], vectors: &[64, 65], flags: false, flags_in_node: false, shift: 2 };
    const WHOLE: bool = true;

    fn one(&self, b: &mut Build, pc: u64, code: &[u8]) -> Step {
        let Some(c) = code.first_chunk::<4>().map(|c| u32::from_le_bytes(*c)) else { return Step::Short };
        let (op, d, a, n) = (c >> 24, (c >> 20 & 15) as u8, (c >> 16 & 15) as u8, c as u16 as i16 as i64);
        let far = pc.wrapping_add((n * 4) as u64);
        let other = c as u8 & 15;
        match op {
            1 => b.set(d, Val::C(n as u64)),
            2 => {
                let v = b.get(d);
                let v = b.bin(Bin::Shl, B8, v, Val::C(16));
                let v = b.bin(Bin::Or, B8, v, Val::C(n as u16 as u64));
                b.set(d, v);
            }
            3 => {
                let v = b.get(a);
                let v = b.add_n(v, n);
                b.set(d, v);
            }
            4 => {
                let (x, y) = (b.get(a), b.get(other));
                let v = b.add(x, y);
                b.set(d, v);
            }
            0x10..=0x13 | 0x18 => {
                if op == 0x18 {
                    b.put(Op::Space { n: 1 });
                }
                let m = Mem::at(b.get(a)).plus(n as i32);
                let v = b.load(m, if op == 0x18 { B8 } else { (op & 3) as Size }, false, false);
                b.set(d, v);
            }
            0x14..=0x17 => {
                let m = Mem::at(b.get(a)).plus(n as i32);
                let v = b.get(d);
                b.store(m, v, (op & 3) as Size);
            }
            0x20 => {
                let m = Mem::at(b.get(a)).plus(n as i32);
                let v = b.load_v(m, B16);
                b.set(64 + (d & 3), v);
            }
            0x21 => {
                let m = Mem::at(b.get(a)).plus(n as i32);
                let v = b.get(64 + (d & 3));
                b.put(Op::StoreV { m, a: v, size: B16 });
            }
            0x22 => {
                let m = Mem::at(b.get(a));
                let (v, r) = (b.get(other), b.tmp());
                b.put(Op::Fetch { op: Locked::Add, d: r, m, a: v, size: B8, f: Fl::Keep });
                b.set(d, Val::T(r));
            }
            0x30 => {
                let v = b.get(d);
                b.finish(End::IfBits { size: B8, a: v, bits: u64::MAX, zero: true, yes: To::Out(pc + 4), no: To::Out(far) });
                return Step::End(4);
            }
            0x31 => {
                b.finish(End::Go(To::Out(far)));
                return Step::End(4);
            }
            0x32 => {
                let v = b.get(a);
                b.finish(End::Jump(v));
                return Step::End(4);
            }
            0x40 => {
                b.finish(End::Leave { why: Why::System, pc: pc + 4, n: n as u32 });
                return Step::End(4);
            }
            _ => {
                b.finish(End::Leave { why: Why::Unknown, pc, n: 0 });
                return Step::End(4);
            }
        }
        Step::Next(4)
    }
}

fn note(s: &mut State, address: u64, what: Access) {
    s.more[ADDRESS] = address;
    s.more[KIND] = 1 + what as u64;
}

impl Machine for Toy {
    fn walk(&self, s: &mut State, memory: &dyn Physical, address: u64, space: u8, what: Access) -> Result<Page, Noted> {
        let bad = |s: &mut State| {
            note(s, address, what);
            Noted
        };
        if address >> 24 != 0 {
            return Err(bad(s));
        }
        let Ok(e) = memory.word(s.more[TABLE] + (address >> 12) * 8, 3) else { return Err(bad(s)) };
        let need = match what {
            Access::Read => R,
            Access::Write => W,
            Access::Execute => X,
        };
        // The space 1 may read all that is there.
        if e & need == 0 && !(space == 1 && e != 0) {
            return Err(bad(s));
        }
        let bits = if e & LARGE != 0 { 16 } else { 12 };
        Ok(Page { physical: e & !4095, bits, read: e & R != 0 || space == 1, write: e & W != 0 })
    }
    fn refused(&self, s: &mut State, address: u64, what: Access) {
        note(s, address, what);
        s.more[KIND] += 10;
    }
    fn enter(&self, s: &mut State, why: Event) {
        if let Event::Interrupt(_) = why {
            s.more[KIND] = 100;
        }
        s.more[WAS] = s.pc;
        s.more[MASKED] = 1;
        s.pc = s.more[VECTOR];
    }
    fn wanted(&self, s: &State, high: u64) -> Option<u32> {
        (high & 1 != 0 && s.more[MASKED] == 0).then_some(0)
    }
    fn way(&self, _: &State) -> u32 {
        0
    }
    fn space(&self, _: u32) -> u8 {
        0
    }
    fn process(&self, s: &State) -> u64 {
        s.more[PROCESS]
    }
    fn left(&self, s: &mut State, why: Why, around: &mut dyn Around) -> After {
        if why != Why::System {
            return After::Out(1000 + why as u32);
        }
        match s.n {
            0 => return After::Out(s.regs[0] as u32),
            // Goes back.
            1 => {
                s.pc = s.more[WAS];
                s.more[MASKED] = 0;
            }
            2 => (s.more[TABLE], s.more[PROCESS]) = (s.regs[1], s.regs[2]),
            3 => {
                let f = Forget { at: Some((s.regs[1], 1)), process: None };
                around.forget(f);
                around.others_forget(f);
                around.wait();
            }
            4 => s.more[MASKED] = 0,
            5 => return After::Sleep,
            6 => around.forget_code(s.regs[1], s.regs[2]),
            7 => (s.regs[12], s.regs[13], s.regs[14]) = (s.more[ADDRESS], s.more[KIND], s.more[WAS]),
            8 => s.more[WAS] += 4,
            _ => return After::Out(999),
        }
        After::Go
    }
}

const MEMORY: usize = 4 << 20;
const DEVICE: u64 = 0x1000_0000;
/// Whoever writes here lowers the interrupt.
const LOWER: u64 = DEVICE + 0x800;

struct Ram {
    at: *mut u8,
    asked: Mutex<Vec<(u64, u8, Option<u64>)>>,
    lines: Mutex<Vec<Arc<Line>>>,
}
unsafe impl Send for Ram {}
unsafe impl Sync for Ram {}

unsafe impl Physical for Ram {
    fn page(&self, physical: u64) -> Option<Host> {
        (physical < MEMORY as u64).then(|| Host { at: self.at as u64 + physical, write: true })
    }
    fn read(&self, physical: u64, size: u8) -> Result<u64, Refused> {
        if physical >> 12 != DEVICE >> 12 {
            return Err(Refused);
        }
        self.asked.lock().unwrap().push((physical - DEVICE, size, None));
        Ok(0x1122_3344_5566_7788)
    }
    fn write(&self, physical: u64, size: u8, value: u64) -> Result<(), Refused> {
        if physical == LOWER {
            self.lines.lock().unwrap().iter().for_each(|l| l.set(0, false));
            return Ok(());
        }
        if physical >> 12 != DEVICE >> 12 {
            return Err(Refused);
        }
        self.asked.lock().unwrap().push((physical - DEVICE, size, Some(value)));
        Ok(())
    }
}

impl Ram {
    fn new() -> Arc<Ram> {
        static ONCE: Once = Once::new();
        ONCE.call_once(|| signals(libc::SIGUSR1).unwrap());
        // SAFETY: a new place, that is never given back.
        let at = unsafe { libc::mmap(std::ptr::null_mut(), MEMORY, libc::PROT_READ | libc::PROT_WRITE, libc::MAP_PRIVATE | libc::MAP_ANONYMOUS, -1, 0) };
        assert!(at != libc::MAP_FAILED);
        Arc::new(Ram { at: at.cast(), asked: Mutex::default(), lines: Mutex::default() })
    }
    fn word(&self, at: u64) -> &AtomicU64 {
        assert!(at < MEMORY as u64 && at.is_multiple_of(8));
        // SAFETY: inside, and aligned.
        unsafe { &*(self.at.add(at as usize) as *const AtomicU64) }
    }
    fn code(&self, at: u64, code: &[u32]) {
        for (i, c) in code.iter().enumerate() {
            // SAFETY: the tests write inside.
            unsafe { (self.at.add(at as usize + i * 4) as *mut u32).write_volatile(*c) };
        }
    }
    /// The table is at 1 MiB.
    fn map(&self, address: u64, physical: u64, what: u64) {
        self.word(T + (address >> 12) * 8).store(physical | what, Ordering::SeqCst);
    }
}

const T: u64 = 1 << 20;

const fn i(op: u32, d: u32, a: u32, n: i32) -> u32 {
    op << 24 | d << 20 | a << 16 | n as u16 as u32
}
const fn li(d: u32, n: i32) -> u32 {
    i(1, d, 0, n)
}
const fn low(d: u32, n: i32) -> u32 {
    i(2, d, 0, n)
}
const fn sys(n: i32) -> u32 {
    i(0x40, 0, 0, n)
}
const EXIT: u32 = sys(0);

struct Whole {
    ram: Arc<Ram>,
    engine: Arc<Engine<Toy>>,
    group: Arc<Group>,
}

impl Whole {
    /// Code at 0x1000 and what goes with the exceptions at 0x2000, both in the same place of the memory.
    fn new(code: &[u32], handler: &[u32]) -> Whole {
        let ram = Ram::new();
        ram.map(0x1000, 0x1000, R | X);
        ram.map(0x2000, 0x2000, R | X);
        ram.code(0x1000, code);
        ram.code(0x2000, handler);
        Whole { ram, engine: Arc::new(Engine::machine(Toy, Limits::default()).unwrap()), group: Arc::default() }
    }
    fn core(&self) -> Core<Toy> {
        let mut c = Core::new(self.engine.clone(), self.ram.clone(), self.group.clone()).unwrap();
        self.ram.lines.lock().unwrap().push(c.line());
        let s = c.state();
        s.pc = 0x1000;
        s.more[TABLE] = T;
        s.more[VECTOR] = 0x2000;
        s.more[MASKED] = 1;
        c
    }
}

/// Takes note of the exception and ends.
const TELL: [u32; 2] = [sys(7), EXIT];

#[test]
fn reads_and_writes_by_its_pages() {
    // r1 = 0x5000; one of each size, there and back.
    let code = [li(1, 0x5000), li(2, -2), i(0x17, 2, 1, 0), i(0x16, 1, 1, 8), i(0x15, 2, 1, 12), i(0x14, 1, 1, 14), i(0x13, 3, 1, 0), i(0x12, 4, 1, 0), i(0x11, 5, 1, 0), i(0x10, 6, 1, 0), i(0x13, 9, 1, 8), i(0x20, 0, 1, 0), i(0x21, 0, 1, 32), i(0x13, 10, 1, 32), i(0x22, 11, 1, 2), i(0x13, 7, 1, 0), EXIT];
    let w = Whole::new(&code, &TELL);
    w.ram.map(0x5000, 0x9000, R | W);
    let mut c = w.core();
    assert_eq!(c.run(), Some(0));
    let r = c.state().regs;
    assert_eq!((r[3], r[4], r[5], r[6]), (!1, 0xffff_fffe, 0xfffe, 0xfe));
    assert_eq!(r[9], 0x0000_fffe_0000_5000);
    assert_eq!((r[10], r[11], r[7]), (!1, !1, !3));
    assert_eq!(w.ram.word(0x9000).load(Ordering::SeqCst), !3);
}

#[test]
fn an_exception_is_exact() {
    // (what is done, the address of the exception, its kind). The table: 0x5000 good, 0x6000 only read, 0x7000 missing, 0x8000 where nobody is.
    let tries = [
        (i(0x13, 3, 1, 0x2000), 0x7000, 1),
        (i(0x17, 3, 1, 0x1000), 0x6000, 2),
        (i(0x17, 3, 1, 0x0ffc), 0x6000, 2),
        (i(0x13, 3, 1, 0x1ffc), 0x7000, 1),
        (i(0x20, 0, 1, 0x1ff1), 0x7000, 1),
        (i(0x21, 0, 1, 0x0ff1), 0x6000, 2),
        (i(0x10, 3, 1, 0x3001), 0x8001, 11),
        (i(0x17, 3, 1, 0x3000), 0x8000, 12),
        (i(0x22, 3, 4, 2), 0x6000, 2),
        (i(0x32, 0, 1, 0), 0x5000, 3),
        (i(0x32, 0, 5, 0), 1 << 62, 3),
    ];
    for (what, address, kind) in tries {
        let w = Whole::new(&[li(1, 0x5000), li(3, 77), li(4, 0x5ffc), low(5, 0), what, EXIT], &TELL);
        w.ram.map(0x5000, 0x9000, R | W);
        w.ram.map(0x6000, 0xa000, R);
        w.ram.map(0x8000, 0x2000_0000, R | W);
        let mut c = w.core();
        c.state().regs[5] = 1 << 46;
        assert_eq!(c.run(), Some(0));
        let r = c.state().regs;
        assert_eq!((r[12], r[13]), (address, kind), "{what:x}");
        // A jump is exact at where it goes.
        assert_eq!(r[14], if kind == 3 { address } else { 0x1010 }, "{what:x}");
        assert_eq!((r[1], r[3], r[4]), (0x5000, 77, 0x5ffc), "{what:x}");
        // Nothing was written in the first of two pages.
        assert_eq!(w.ram.word(0x9ff8).load(Ordering::SeqCst), 0, "{what:x}");
    }
}

#[test]
fn an_access_may_be_of_two_pages() {
    let w = Whole::new(&[li(1, 0x5ffc), low(2, 0x1234), i(0x17, 2, 1, 0), i(0x13, 3, 1, 0), i(0x21, 0, 1, -5), i(0x20, 1, 1, 0), EXIT], &TELL);
    // The second one is not after the first in the memory.
    w.ram.map(0x5000, 0x9000, R | W);
    w.ram.map(0x6000, 0x4000, R | W);
    let mut c = w.core();
    c.state().regs[2] = 0x1122_3344_5566;
    c.state().vecs[0] = [0; 2];
    assert_eq!(c.run(), Some(0));
    assert_eq!(c.state().regs[3], 0x1122_3344_5566_1234);
    // The vector of zeros was put over it.
    assert_eq!(w.ram.word(0x9ff8).load(Ordering::SeqCst), 0);
    assert_eq!(c.state().vecs[1], [0, 0]);
}

#[test]
fn a_device_sees_each_access_once() {
    let w = Whole::new(&[li(1, 0x5000), li(2, 0x77), i(0x14, 2, 1, 1), i(0x12, 3, 1, 4), i(0x17, 1, 1, 8), i(0x21, 0, 1, 16), i(0x10, 4, 1, 3), EXIT], &TELL);
    w.ram.map(0x5000, DEVICE, R | W);
    let mut c = w.core();
    c.state().vecs[0] = [5, 6];
    assert_eq!(c.run(), Some(0));
    assert_eq!(*w.ram.asked.lock().unwrap(), [(1, 0, Some(0x77)), (4, 2, None), (8, 3, Some(0x5000)), (16, 3, Some(5)), (24, 3, Some(6)), (3, 0, None)]);
    assert_eq!((c.state().regs[3], c.state().regs[4]), (0x5566_7788, 0x88));
}

#[test]
fn a_space_is_another_table() {
    // The page cannot be read in the space 0; in the 1 it can. After it the 0 still cannot.
    let w = Whole::new(&[li(1, 0x5000), i(0x18, 3, 1, 0), i(0x13, 4, 1, 0), EXIT], &TELL);
    w.ram.map(0x5000, 0x9000, X);
    w.ram.word(0x9000).store(55, Ordering::SeqCst);
    let mut c = w.core();
    assert_eq!(c.run(), Some(0));
    let r = c.state().regs;
    assert_eq!((r[3], r[12], r[13], r[14]), (55, 0x5000, 1, 0x1008));
}

#[test]
fn each_process_has_its_pages() {
    // Goes to another table of pages and back, and reads the same address each time.
    let code = [li(1, 0x5000), i(0x13, 3, 1, 0), i(3, 1, 9, 0), li(2, 1), sys(2), li(1, 0x5000), i(0x13, 4, 1, 0), i(3, 1, 10, 0), li(2, 0), sys(2), li(1, 0x5000), i(0x13, 5, 1, 0), EXIT];
    let w = Whole::new(&code, &TELL);
    let two = T + 0x8000;
    w.ram.word(two + 8).store(0x1000 | R | X, Ordering::SeqCst);
    w.ram.word(two + 5 * 8).store(0xa000 | R, Ordering::SeqCst);
    w.ram.map(0x5000, 0x9000, R);
    w.ram.word(0x9000).store(1, Ordering::SeqCst);
    w.ram.word(0xa000).store(2, Ordering::SeqCst);
    let mut c = w.core();
    (c.state().regs[9], c.state().regs[10]) = (two, T);
    assert_eq!(c.run(), Some(0));
    let r = c.state().regs;
    assert_eq!((r[3], r[4], r[5]), (1, 2, 1));
}

#[test]
fn what_is_forgotten_is_asked_again() {
    // Reads a page, changes its entry, says so, and reads again. Then the same with one piece of a large one, whose other pieces go too.
    let code = [li(1, 0x5000), i(0x13, 3, 1, 0), i(0x17, 9, 8, 5 * 8), sys(3), i(0x13, 4, 1, 0), i(0x13, 5, 7, 0x1000), i(0x17, 9, 8, 0x21 * 8), i(3, 1, 7, 0x3000), sys(3), i(0x13, 6, 7, 0x1000), EXIT];
    let w = Whole::new(&code, &TELL);
    w.ram.map(0x5000, 0x9000, R);
    for n in 0..16 {
        w.ram.map(0x20000 + n * 0x1000, 0x30000, R | LARGE);
    }
    // The table is seen by the guest at 0x40000.
    w.ram.map(0x40000, T, R | W);
    w.ram.word(0x9000).store(1, Ordering::SeqCst);
    w.ram.word(0xa000).store(2, Ordering::SeqCst);
    w.ram.word(0x31000).store(3, Ordering::SeqCst);
    let mut c = w.core();
    (c.state().regs[7], c.state().regs[8], c.state().regs[9]) = (0x20000, 0x40000, 0xa000 | R);
    assert_eq!(c.run(), Some(0));
    let r = c.state().regs;
    assert_eq!((r[3], r[4], r[5], r[6]), (1, 2, 3, 2));
}

#[test]
fn code_that_changes_by_another_address() {
    // At 0x3000 there is a function that gives 1; it is written at 0x6000, that is the same page.
    let code = [li(1, 0x3000), li(6, 0x100c), i(0x32, 0, 1, 0), i(3, 3, 0, 0), i(3, 1, 11, 0), i(0x16, 9, 7, 0), sys(6), li(6, 0x1024), i(0x32, 0, 10, 0), EXIT];
    let w = Whole::new(&code, &TELL);
    w.ram.map(0x3000, 0x9000, R | X);
    w.ram.map(0x6000, 0x9000, R | W);
    w.ram.code(0x9000, &[li(0, 1), i(0x32, 0, 6, 0)]);
    let mut c = w.core();
    let s = c.state();
    // `sys 6` wants the place in the memory, and how much.
    (s.regs[2], s.regs[7], s.regs[9], s.regs[10], s.regs[11]) = (4096, 0x6000, li(0, 2) as u64, 0x3000, 0x9000);
    assert_eq!(c.run(), Some(2));
    assert_eq!(c.state().regs[3], 1);
}

#[test]
fn a_loop_goes_from_page_to_page() {
    // It begins at the end of a page, and its other half is in the next one.
    let w = Whole::new(&[EXIT], &TELL);
    w.ram.map(0x3000, 0x9000, R | X);
    w.ram.map(0x4000, 0x7000, R | X);
    w.ram.code(0x9ff8, &[i(3, 2, 2, 1), i(3, 1, 1, -1)]);
    w.ram.code(0x7000, &[i(0x30, 1, 0, -2), i(3, 0, 2, 0), EXIT]);
    let mut c = w.core();
    (c.state().pc, c.state().regs[1]) = (0x3ff8, 100_000);
    assert_eq!(c.run(), Some(100_000));
}

/// Goes back after it lowers the interrupt and counts it in r15.
const COUNT: [u32; 5] = [li(14, 0x7800), i(0x17, 14, 14, 0), i(3, 15, 15, 1), sys(1), EXIT];

#[test]
fn an_interrupt_comes_in_any_place() {
    // Adds and stores in a loop, with an interrupt each few microseconds: nothing of it may be done twice or be missing.
    let code = [sys(4), li(1, 0x5000), i(0x13, 3, 1, 0), i(3, 3, 3, 1), i(0x17, 3, 1, 0), i(0x20, 0, 1, 0), i(0x22, 4, 1, 5), i(3, 2, 2, -1), i(0x30, 2, 0, -6), i(0x13, 0, 1, 0), EXIT];
    let w = Whole::new(&code, &COUNT);
    w.ram.map(0x5000, 0x9000, R | W);
    w.ram.map(0x7000, DEVICE, R | W);
    let mut c = w.core();
    const N: u64 = 3_000_000;
    (c.state().regs[2], c.state().regs[5]) = (N, 2);
    let (line, end) = (c.line(), Arc::new(AtomicBool::new(false)));
    let other = std::thread::spawn({
        let end = end.clone();
        move || {
            let mut n = 0u64;
            while !end.load(Ordering::SeqCst) {
                line.set(0, true);
                n += 1;
                std::thread::sleep(Duration::from_micros(20));
            }
            n
        }
    });
    assert_eq!(c.run(), Some(N as u32 * 3));
    end.store(true, Ordering::SeqCst);
    let n = other.join().unwrap();
    let seen = c.state().regs[15];
    assert!(seen > 0 && seen <= n, "{seen} of {n}");
}

#[test]
fn it_sleeps_until_an_interrupt() {
    let w = Whole::new(&[sys(5), sys(4), li(0, 5), EXIT], &COUNT);
    w.ram.map(0x7000, DEVICE, R | W);
    let mut c = w.core();
    let line = c.line();
    let t = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(50));
        line.set(0, true);
    });
    let began = std::time::Instant::now();
    assert_eq!(c.run(), Some(5));
    assert!(began.elapsed() >= Duration::from_millis(40));
    assert_eq!(c.state().regs[15], 1);
    t.join().unwrap();
}

#[test]
fn another_processor_does_not_see_an_old_page() {
    // One changes the page of 0x5000 between two places, and when all have forgotten it writes 0 in the old one, and then 1 again. The other reads there without rest, and must not see a 0.
    #[rustfmt::skip]
    let one = [
        // r9 and r10 are the two entries, r8 the table, r5 and r6 the two places by themselves, r11 a 1.
        li(1, 0x5000),
        i(0x17, 9, 8, 5 * 8), sys(3), i(0x17, 7, 6, 0), i(0x17, 11, 6, 0),
        i(0x17, 10, 8, 5 * 8), sys(3), i(0x17, 7, 5, 0), i(0x17, 11, 5, 0),
        i(3, 2, 2, -1), i(0x30, 2, 0, -9), EXIT,
    ];
    let w = Whole::new(&one, &TELL);
    w.ram.map(0x3000, 0x3000, R | X);
    w.ram.code(0x3000, &[li(1, 0x5000), i(0x13, 3, 1, 0), i(0x30, 3, 0, -1), li(0, 9), EXIT]);
    w.ram.map(0x5000, 0x9000, R | W);
    w.ram.map(0x40000, T, R | W);
    w.ram.map(0x6000, 0x9000, R | W);
    w.ram.map(0x7000, 0xa000, R | W);
    w.ram.word(0x9000).store(1, Ordering::SeqCst);
    w.ram.word(0xa000).store(1, Ordering::SeqCst);
    let mut readers = Vec::new();
    for _ in 0..3 {
        let mut c = w.core();
        c.state().pc = 0x3000;
        let line = c.line();
        readers.push((line, std::thread::spawn(move || c.run())));
    }
    let mut c = w.core();
    let s = c.state();
    s.regs[2] = 3000;
    (s.regs[5], s.regs[6], s.regs[7], s.regs[8]) = (0x6000, 0x7000, 0, 0x40000);
    (s.regs[9], s.regs[10], s.regs[11]) = (0x9000 | R | W, 0xa000 | R | W, 1);
    // The two places: when the page is the first one, the second is written, and the other way round.
    assert_eq!(c.run(), Some(0));
    for (line, t) in readers {
        line.stop();
        assert_eq!(t.join().unwrap(), None);
    }
}

#[test]
fn two_processors_add_in_the_same_place() {
    let code = [li(1, 0x5000), i(0x22, 3, 1, 4), i(3, 2, 2, -1), i(0x30, 2, 0, -2), EXIT];
    let w = Whole::new(&code, &TELL);
    w.ram.map(0x5000, 0x9000, R | W);
    let all: Vec<_> = (0..4)
        .map(|_| {
            let mut c = w.core();
            (c.state().regs[2], c.state().regs[4]) = (200_000, 3);
            std::thread::spawn(move || c.run())
        })
        .collect();
    for t in all {
        assert_eq!(t.join().unwrap(), Some(0));
    }
    assert_eq!(w.ram.word(0x9000).load(Ordering::SeqCst), 4 * 3 * 200_000);
}
