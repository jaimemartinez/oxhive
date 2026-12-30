// Public: sigaction(2), signal(7), sigreturn(2); Intel SDM volume 3, 18.3 (single step)
//! What to do when the kernel stops a thread that runs code of the guest: it said something wrong, or somebody sends it a signal. Nothing here asks for memory. The only lock is that of the engine, that a thread never has while it runs that code.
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
            turn(e, s, uc);
            if (*s).stepping == 0 {
                (*uc).uc_mcontext.gregs[libc::REG_EFL as usize] &= !STEP;
                return Seen::Done;
            }
        }
        // It is done again without telling, by itself, and then what it gave is looked at.
        if G::POSITIVE && signal == libc::SIGFPE && (*info).si_code == NOT_VALID && within.is_some() {
            (*s).turning = ip;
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

/// What the instruction left, if it is what x86 makes when there is no answer, goes without sign.
unsafe fn turn<G: Guest>(e: &Engine<G>, s: *mut State, uc: *mut libc::ucontext_t) {
    // SAFETY: what whoever calls says; the address is that of an instruction of ours, that is there whole.
    unsafe {
        let mut at = std::mem::take(&mut (*s).turning) as *const u8;
        debug_assert!(e.within(at as u64).is_some());
        let fp = &mut *(*uc).uc_mcontext.fpregs;
        fp.mxcsr &= !MASKED;
        let mut next = || {
            let b = *at;
            at = at.add(1);
            b
        };
        let (mut wide, mut up) = (false, 0);
        let mut b = next();
        let op;
        if b == 0xc4 {
            // The only ones are those of a product and a sum.
            up = (!next() >> 7 & 1) << 3;
            wide = next() >> 7 != 0;
            op = next();
        } else {
            if matches!(b, 0x66 | 0xf2 | 0xf3) {
                wide = b != 0xf3;
                b = next();
            }
            if b & 0xf0 == 0x40 {
                up = (b >> 2 & 1) << 3;
                next();
            }
            op = next();
            // From one size to another.
            wide ^= op == 0x5a;
        }
        if !matches!(op, 0x51 | 0x58..=0x5e | 0xb8..=0xbf) {
            return;
        }
        let x = &mut fp._xmm[(next() >> 3 & 7 | up) as usize].element;
        for i in 0..4 {
            if wide && i % 2 == 0 && x[i] == 0 && x[i + 1] == 0xfff8_0000 {
                x[i + 1] = 0x7ff8_0000;
            } else if !wide && x[i] == 0xffc0_0000 {
                x[i] = 0x7fc0_0000;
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
                Some(p) if p.whole && p.flags != Flags::Lost => return come_out(e, s, uc, &p, Why::Signal),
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
