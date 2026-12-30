// Public: sigaction(2), signal(7), sigreturn(2); Intel SDM volume 3, 18.3 (single step)
//! What to do when the kernel stops a thread that runs code of the guest: it said something wrong, or somebody sends it a signal. Nothing here asks for memory. The only lock is that of the engine, that a thread never has while it runs that code. It does have it while it copies what it is going to translate, with a stub that is beside that code: for the stubs [`Engine::place`] does not take it.
#![allow(unsafe_code)]
use crate::engine::{Engine, Place};
use crate::ir::Why;
use crate::state::{Fault, State, from_eflags};
use crate::x64::{Flags, Map};
use crate::Guest;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Seen {
    /// It is done: the handler returns.
    Done,
    /// It was not the guest's, nor something that is known: a fault of ours.
    Ours,
}

const STEP: i64 = 0x100;
/// `SEGV_ACCERR`.
const NOT_ALLOWED: i32 = 2;
/// `FPE_FLTINV`, and its bit in MXCSR.
const NOT_VALID: i32 = 7;
const MASKED: u32 = 0x80;

/// Those of the node in the order of its numbers.
const NAMES: [i32; 16] = [
    libc::REG_RAX, libc::REG_RCX, libc::REG_RDX, libc::REG_RBX, libc::REG_RSP, libc::REG_RBP, libc::REG_RSI, libc::REG_RDI, libc::REG_R8, libc::REG_R9, libc::REG_R10, libc::REG_R11, libc::REG_R12, libc::REG_R13, libc::REG_R14, libc::REG_R15,
];

/// Takes the registers of the guest to the state, and makes the thread come out for `why` when the handler returns.
///
/// # Safety
/// `s` is the state of this thread, that was stopped in the code of the guest, and `uc` what the kernel gave.
unsafe fn come_out<G: Guest>(e: &Engine<G>, s: *mut State, uc: *mut libc::ucontext_t, at: &Place, why: Why) {
    // SAFETY: what whoever calls says.
    unsafe {
        let regs = &mut (*uc).uc_mcontext.gregs;
        let map = Map::new(G::HOMES);
        for (g, r) in map.pairs() {
            (*s).regs[g as usize] = regs[NAMES[r as usize] as usize] as u64;
        }
        let fp = (*uc).uc_mcontext.fpregs;
        for (g, r) in map.pairs_v() {
            let x = (*fp)._xmm[r as usize].element;
            (*s).vecs[g as usize - 64] = [x[0] as u64 | (x[1] as u64) << 32, x[2] as u64 | (x[3] as u64) << 32];
        }
        if at.flags == Flags::Node {
            (*s).flags = from_eflags(regs[libc::REG_EFL as usize] as u64);
        }
        (*s).pc = at.pc;
        (*s).why = why as u32;
        (*s).stepping = 0;
        regs[libc::REG_EFL as usize] &= !STEP;
        regs[libc::REG_RSP as usize] = s as i64;
        regs[libc::REG_RIP as usize] = e.stub(e.stubs.leave_raw) as i64;
    }
}

/// A fault that the kernel tells: an access, an operation, or the step that was asked for. `write` is asked, if a page could not be written, whether it was us that took that permission away; then it gives it back, tells [`Engine::changed`] and says yes.
///
/// # Safety
/// From a handler with all signals blocked, with what the kernel gave to it, and the state of this thread or null.
pub unsafe fn fault<G: Guest>(e: &Engine<G>, signal: i32, info: *mut libc::siginfo_t, uc: *mut libc::c_void, s: *mut State, write: impl FnOnce(u64) -> bool) -> Seen {
    // SAFETY: what whoever calls says.
    unsafe {
        let uc = uc.cast::<libc::ucontext_t>();
        let ip = (*uc).uc_mcontext.gregs[libc::REG_RIP as usize] as u64;
        let within = e.within(ip);
        if s.is_null() {
            return Seen::Ours;
        }
        if signal == libc::SIGTRAP && (*s).turning != 0 {
            turn(s, uc);
            if (*s).stepping == 0 {
                (*uc).uc_mcontext.gregs[libc::REG_EFL as usize] &= !STEP;
                return Seen::Done;
            }
        }
        // It is done again without telling, by itself, and then what it gave is looked at.
        if G::POSITIVE && signal == libc::SIGFPE && (*info).si_code == NOT_VALID && within.is_some() {
            (*s).turning = ip;
            if let Some(o) = look(ip, s, uc) {
                (*s).before = [(*(*uc).uc_mcontext.fpregs)._xmm[o.reg].element, o.second];
            }
            (*(*uc).uc_mcontext.fpregs).mxcsr |= MASKED;
            (*uc).uc_mcontext.gregs[libc::REG_EFL as usize] |= STEP;
            return Seen::Done;
        }
        if signal == libc::SIGTRAP && (*s).stepping != 0 {
            step(e, s, uc);
            return Seen::Done;
        }
        let address = (*info).si_addr() as u64;
        let writes = (*uc).uc_mcontext.gregs[libc::REG_ERR as usize] & 2 != 0;
        let given = signal == libc::SIGSEGV && writes && (*info).si_code == NOT_ALLOWED && write(address);
        let Some(at) = within else { return if given { Seen::Done } else { Seen::Ours } };
        if at == e.stubs.copy_fault {
            if !given {
                (*uc).uc_mcontext.gregs[libc::REG_RIP as usize] = e.stub(e.stubs.copy_out) as i64;
            }
            return Seen::Done;
        }
        if at == e.stubs.waiting && signal == libc::SIGILL {
            // As if the signal had come right after that function.
            let regs = &mut (*uc).uc_mcontext.gregs;
            let sp = regs[libc::REG_RSP as usize];
            regs[libc::REG_RIP as usize] = *(sp as *const i64);
            regs[libc::REG_RSP as usize] = sp + 8;
            (*s).stepping = 1;
            step(e, s, uc);
            return Seen::Done;
        }
        let Some(place) = e.place(at) else { return Seen::Ours };
        if G::BY_HAND && signal == libc::SIGILL {
            come_out(e, s, uc, &place, Why::Exact);
            return Seen::Done;
        }
        if given {
            if place.gone {
                come_out(e, s, uc, &place, Why::Go);
            }
            return Seen::Done;
        }
        (*s).fault = Fault { signal, code: (*info).si_code, address, write: writes };
        come_out(e, s, uc, &place, Why::Fault);
        Seen::Done
    }
}

/// A signal for the guest came, and whoever calls has kept it. The thread comes out with [`Why::Signal`] as soon as an instruction of the guest is whole.
///
/// # Safety
/// As [`fault`].
pub unsafe fn came<G: Guest>(e: &Engine<G>, uc: *mut libc::c_void, s: *mut State) {
    // SAFETY: what whoever calls says.
    unsafe {
        if s.is_null() {
            return;
        }
        (*s).pending = 1;
        let uc = uc.cast::<libc::ucontext_t>();
        let ip = (*uc).uc_mcontext.gregs[libc::REG_RIP as usize] as u64;
        if e.within(ip).is_some() && (*s).stepping == 0 {
            (*s).stepping = 1;
            // In the middle of one that is done again, the step that ends it goes on.
            if (*s).turning == 0 {
                step(e, s, uc);
            }
        }
    }
}

/// An operation of the node with a point: its code, the size of what it reads and of what it gives, how many, the register that it writes, and its second operand.
struct Odd {
    op: u8,
    from: bool,
    wide: bool,
    all: bool,
    reg: usize,
    second: [u32; 4],
}

unsafe fn look(ip: u64, s: *const State, uc: *const libc::ucontext_t) -> Option<Odd> {
    // SAFETY: what whoever calls says; the address is that of an instruction of ours, that is there whole. Its operands are registers, or are in the state.
    unsafe {
        let mut at = ip as *const u8;
        let mut next = || {
            let b = *at;
            at = at.add(1);
            b
        };
        let mut b = next();
        let kind = if matches!(b, 0x66 | 0xf2 | 0xf3) { std::mem::replace(&mut b, next()) } else { 0 };
        let rex = if b & 0xf0 == 0x40 { std::mem::replace(&mut b, next()) } else { 0 };
        if b != 0x0f {
            return None;
        }
        let op = next();
        if !matches!(op, 0x51 | 0x58 | 0x59 | 0x5a | 0x5c | 0x5e) {
            return None;
        }
        let m = next();
        let fp = &*(*uc).uc_mcontext.fpregs;
        let second = if m >> 6 == 3 {
            fp._xmm[(m & 7 | (rex & 1) << 3) as usize].element
        } else {
            if m & 7 != 4 || next() & 0x3f != 0x24 {
                return None;
            }
            let far = match m >> 6 {
                1 => next() as i8 as i32,
                2 => i32::from_le_bytes([next(), next(), next(), next()]),
                _ => 0,
            };
            s.cast::<u8>().offset(far as isize).cast::<[u32; 4]>().read_unaligned()
        };
        let from = matches!(kind, 0x66 | 0xf2);
        Some(Odd { op, from, wide: from != (op == 0x5a), all: kind & 0xf0 != 0xf0, reg: (m >> 3 & 7 | (rex >> 2 & 1) << 3) as usize, second })
    }
}

/// Gives what the guest gives when there is no answer: the first operand that is loud, or the first that is not a number, and if there is none one without sign.
unsafe fn turn(s: *mut State, uc: *mut libc::ucontext_t) {
    // SAFETY: what whoever calls says.
    unsafe {
        let ip = std::mem::take(&mut (*s).turning);
        let fp = &mut *(*uc).uc_mcontext.fpregs;
        fp.mxcsr &= !MASKED;
        let Some(o) = look(ip, s, uc) else { return };
        let get = |v: &[u32; 4], wide: bool, i: usize| if wide { v[2 * i] as u64 | (v[2 * i + 1] as u64) << 32 } else { v[i] as u64 };
        let odd = |v: u64, wide: bool| if wide { v << 1 > 0xffe0_0000_0000_0000 } else { v << 33 > 0xff00_0000_0000_0000 };
        let quiet = |wide: bool| if wide { 1u64 << 51 } else { 1 << 22 };
        let x = &mut fp._xmm[o.reg].element;
        for i in 0..if !o.all { 1 } else if o.wide && o.from { 2 } else { 4 } {
            let now = get(x, o.wide, i);
            if !odd(now, o.wide) {
                continue;
            }
            let [a, b] = (*s).before.map(|v| get(&v, o.from, i));
            let list = if matches!(o.op, 0x51 | 0x5a) { [b, b] } else { [a, b] };
            let loud = list.iter().find(|v| odd(**v, o.from) && **v & quiet(o.from) == 0);
            let v = match loud.or_else(|| list.iter().find(|v| odd(**v, o.from))) {
                Some(_) if o.op == 0x5a => now,
                Some(v) => v | quiet(o.wide),
                None if o.wide => 0x7ff8_0000_0000_0000,
                None => 0x7fc0_0000,
            };
            if o.wide {
                (x[2 * i], x[2 * i + 1]) = (v as u32, (v >> 32) as u32);
            } else {
                x[i] = v as u32;
            }
        }
    }
}

/// Where it is now: out if an instruction is whole, one more step if not, and nothing if it is on its way out already.
unsafe fn step<G: Guest>(e: &Engine<G>, s: *mut State, uc: *mut libc::ucontext_t) {
    // SAFETY: what whoever calls says.
    unsafe {
        let t = &e.stubs;
        let ip = (*uc).uc_mcontext.gregs[libc::REG_RIP as usize] as u64;
        let go_on = match e.within(ip) {
            None => false,
            Some(at) => match e.place(at) {
                Some(p) if p.whole && (p.flags != Flags::Lost || !G::HOMES.flags) => return come_out(e, s, uc, &p, Why::Signal),
                Some(_) => true,
                None => (t.enter..t.leave_link).contains(&at) || (t.helper_back..t.waiting).contains(&at),
            },
        };
        let flags = &mut (*uc).uc_mcontext.gregs[libc::REG_EFL as usize];
        if go_on {
            *flags |= STEP;
        } else {
            *flags &= !STEP;
            (*s).stepping = 0;
        }
    }
}
