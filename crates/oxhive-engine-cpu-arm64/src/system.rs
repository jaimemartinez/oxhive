// Public: Arm Architecture Reference Manual for A-profile architecture (DDI 0487), parts C5, D1, D8, D11, D17 and D19; Arm Cortex-A57 MPCore Processor Technical Reference Manual (DDI 0488), 4.3; SMC Calling Convention (DEN 0028)
//! ARM64 as a system sees it: levels 0 and 1, exceptions, tables of pages, the registers that only the kernel sees, and forgetting pages and code.
//!
//! What a program can do is in the other modules, that are the same for both; here is what goes before them. An instruction that changes something out of the registers leaves the code with its own number, and [`Machine::left`] does it.
//!
//! **Not done:** levels 2 and 3, programs of 32 bits (the registers of identity say so), big-endian, counters of events, breakpoints of the processor, and what a table of pages says of the kind of memory.
use crate::{Arm, Arm64, Did, HELD, SP};
use oxhive_engine_translate::ir::*;
use oxhive_engine_translate::machine::*;
use oxhive_engine_translate::state::State;
use oxhive_engine_translate::{Guest, Homes, Step};
use std::sync::Arc;

// ------------------------------------------------------------------- the words of the state

/// Which processor it is, for whoever is outside.
pub const NUMBER: usize = 1;
/// D, A, I and F, in the bits 9 to 6 as in the manual.
pub const DAIF: usize = 2;
pub const LEVEL: usize = 3;
/// Which stack the level 1 uses: 0 that of the level 0.
pub const SPSEL: usize = 4;
/// Others were asked to forget something, and may not have done it.
const OWES: usize = 5;
/// The exception that was noted: its syndrome, and its address.
const NOTED: usize = 6;
const NOTED_AT: usize = 7;
/// The registers with a number of the manual begin here.
const FIRST: usize = 16;

/// `op0 op1 CRn CRm op2`, as they are in an instruction, from its bit 5 up.
pub const fn number(op0: u32, op1: u32, n: u32, m: u32, op2: u32) -> u32 {
    op0 << 14 | op1 << 11 | n << 7 | m << 3 | op2
}

/// How one of the registers of the system behaves.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// A word, and nothing else.
    Keep,
    /// It can only be read.
    Read,
    /// What is written changes something else: it is done outside of the code.
    Change,
}
use Kind::*;

struct Register {
    number: u32,
    kind: Kind,
}

const fn r(op0: u32, op1: u32, n: u32, m: u32, op2: u32, kind: Kind) -> Register {
    Register { number: number(op0, op1, n, m, op2), kind }
}

/// Those that are a word of the state, one after another from [`FIRST`].
static REGISTERS: [Register; 40] = [
    r(3, 0, 1, 0, 0, Change),  // SCTLR_EL1
    r(3, 0, 1, 0, 1, Keep),    // ACTLR_EL1
    r(3, 0, 1, 0, 2, Change),  // CPACR_EL1
    r(3, 0, 2, 0, 0, Change),  // TTBR0_EL1
    r(3, 0, 2, 0, 1, Change),  // TTBR1_EL1
    r(3, 0, 2, 0, 2, Change),  // TCR_EL1
    r(3, 0, 4, 0, 0, Keep),    // SPSR_EL1
    r(3, 0, 4, 0, 1, Keep),    // ELR_EL1
    r(3, 0, 4, 1, 0, Keep),    // SP_EL0
    r(3, 0, 5, 1, 0, Keep),    // AFSR0_EL1
    r(3, 0, 5, 1, 1, Keep),    // AFSR1_EL1
    r(3, 0, 5, 2, 0, Keep),    // ESR_EL1
    r(3, 0, 6, 0, 0, Keep),    // FAR_EL1
    r(3, 0, 7, 4, 0, Keep),    // PAR_EL1
    r(3, 0, 10, 2, 0, Keep),   // MAIR_EL1
    r(3, 0, 10, 3, 0, Keep),   // AMAIR_EL1
    r(3, 0, 12, 0, 0, Keep),   // VBAR_EL1
    r(3, 0, 13, 0, 1, Keep),   // CONTEXTIDR_EL1
    r(3, 0, 13, 0, 4, Keep),   // TPIDR_EL1
    r(3, 3, 13, 0, 3, Keep),   // TPIDRRO_EL0
    r(3, 0, 14, 1, 0, Change), // CNTKCTL_EL1
    r(3, 2, 0, 0, 0, Keep),    // CSSELR_EL1
    r(3, 0, 0, 0, 5, Read),    // MPIDR_EL1
    r(3, 0, 12, 0, 1, Read),   // RVBAR_EL1
    r(2, 0, 0, 2, 2, Keep),    // MDSCR_EL1
    r(2, 0, 1, 1, 4, Read),    // OSLSR_EL1
    r(2, 0, 1, 3, 4, Keep),    // OSDLR_EL1
    r(3, 0, 14, 0, 0, Keep),   // not one: the place of SP_EL1
    r(2, 0, 0, 0, 4, Keep),    // DBGBVR0_EL1 and its control, and so on
    r(2, 0, 0, 0, 5, Keep),
    r(2, 0, 0, 1, 4, Keep),
    r(2, 0, 0, 1, 5, Keep),
    r(2, 0, 0, 2, 4, Keep),
    r(2, 0, 0, 2, 5, Keep),
    r(2, 0, 0, 3, 4, Keep),
    r(2, 0, 0, 3, 5, Keep),
    r(2, 0, 0, 0, 6, Keep), // DBGWVR0_EL1
    r(2, 0, 0, 0, 7, Keep),
    r(2, 0, 0, 1, 6, Keep),
    r(2, 0, 0, 1, 7, Keep),
];

const fn place(number: u32) -> usize {
    let mut i = 0;
    while i < REGISTERS.len() {
        if REGISTERS[i].number == number {
            return FIRST + i;
        }
        i += 1;
    }
    panic!("there is no such register")
}

macro_rules! named { ($($name:ident $a:literal $b:literal $c:literal $d:literal $e:literal),* $(,)?) => { $(pub const $name: usize = place(number($a, $b, $c, $d, $e));)* } }
named! {
    SCTLR 3 0 1 0 0, CPACR 3 0 1 0 2, TTBR0 3 0 2 0 0, TTBR1 3 0 2 0 1, TCR 3 0 2 0 2, SPSR 3 0 4 0 0, ELR 3 0 4 0 1, SP_EL0 3 0 4 1 0,
    ESR 3 0 5 2 0, FAR 3 0 6 0 0, PAR 3 0 7 4 0, VBAR 3 0 12 0 0, CNTKCTL 3 0 14 1 0, CSSELR 3 2 0 0 0, MPIDR 3 0 0 0 5, OSLSR 2 0 1 1 4, SP_EL1 3 0 14 0 0,
}

/// Those that are not, by their number.
const CURRENT_EL: u32 = number(3, 0, 4, 2, 2);
const SPSEL_: u32 = number(3, 0, 4, 2, 0);
const DAIF_: u32 = number(3, 3, 4, 2, 1);
const FLAGS: u32 = number(3, 3, 4, 2, 0);
const POINT: u32 = number(3, 3, 4, 4, 0);
const POINT_STATE: u32 = number(3, 3, 4, 4, 1);
const THREAD_: u32 = number(3, 3, 13, 0, 2);
const THREAD_READ: u32 = number(3, 3, 13, 0, 3);
const CTR: u32 = number(3, 3, 0, 0, 1);
const DCZID: u32 = number(3, 3, 0, 0, 7);
const ISR: u32 = number(3, 0, 12, 1, 0);
const CCSIDR: u32 = number(3, 1, 0, 0, 0);
const CLIDR: u32 = number(3, 1, 0, 0, 1);
const AIDR: u32 = number(3, 1, 0, 0, 7);
const OSLAR: u32 = number(2, 0, 1, 0, 4);
const CNTFRQ: u32 = number(3, 3, 14, 0, 0);
const CNTPCT: u32 = number(3, 3, 14, 0, 1);
const CNTVCT: u32 = number(3, 3, 14, 0, 2);
/// TVAL, CTL and CVAL of the physical one are these and the two that follow; of the virtual one, eight more.
const CNTP_TVAL: u32 = number(3, 3, 14, 2, 0);
const CNTV_TVAL: u32 = number(3, 3, 14, 3, 0);

// ------------------------------------------------------------------- outside

/// What the machine asked by PSCI answers.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Asked {
    /// This goes to x0.
    Value(u64),
    /// 0 to x0, after it sleeps until some interrupt.
    Sleep,
    /// The processor stops: whoever runs it gets [`OFF`].
    Off,
    /// All of it: whoever runs it gets this number.
    Out(u32),
}

/// [`Core::run`] ends with this when the processor turns itself off.
pub const OFF: u32 = 1;

/// What is out of the processor and is not memory.
pub trait Outside: Send + Sync {
    /// The counter, of this moment. All the processors see the same one.
    fn count(&self) -> u64;
    fn frequency(&self) -> u64;
    /// A register of a device: those of the timers (`CNTP_CTL`, `CNTP_CVAL` and the virtual ones) and of the controller of interrupts, by its [`number`]. Nothing, if there is not one.
    fn read(&self, processor: usize, number: u32) -> Option<u64>;
    fn write(&self, processor: usize, number: u32, value: u64) -> bool;
    /// `hvc` (or `smc`) with x0 to x3, if the machine answers it.
    fn call(&self, processor: usize, smc: bool, args: [u64; 4]) -> Option<Asked>;
}

/// What a model says of itself.
pub struct Model {
    pub name: &'static str,
    /// As the tree of the machine calls it.
    pub tree: &'static str,
    pub midr: u64,
    /// The bits of a physical address.
    pub physical: u8,
    /// The registers of identity: CRm and op2 of `op0 3, op1 0, CRn 0`, that read 0 if they are not here.
    id: &'static [((u32, u32), u64)],
    ctr: u64,
    clidr: u64,
    /// By CSSELR.
    ccsidr: [u64; 3],
}

/// Those of 32 bits, big-endian, the counters of events and the levels 2 and 3 are not said, because they are not here yet.
pub static MODELS: [Model; 1] = [Model {
    name: "cortex-a57",
    tree: "arm,cortex-a57",
    midr: 0x411f_d070,
    physical: 44,
    id: &[((4, 0), 0x0011), ((5, 0), 0x1030_5006), ((6, 0), 0x0001_1120), ((7, 0), 0x0000_1024)],
    ctr: 0x8444_c004,
    clidr: 0x0a20_0023,
    ccsidr: [0x701f_e00a, 0x201f_e012, 0x70ff_e07a],
}];

pub fn model(name: &str) -> Option<&'static Model> {
    MODELS.iter().find(|m| m.name == name)
}

/// The processors of a machine: all are of the same model.
pub struct System {
    arm: Arm64,
    model: &'static Model,
    outside: Arc<dyn Outside>,
}

impl System {
    pub fn new(model: &'static Model, outside: Arc<dyn Outside>) -> System {
        System { arm: Arm64::default(), model, outside }
    }

    /// As it is after a reset, with where it begins.
    pub fn reset(&self, s: &mut State, processor: usize, mpidr: u64, pc: u64, x: [u64; 4]) {
        s.regs = [0; 64];
        s.vecs = [[0; 2]; 64];
        s.more[1..].fill(0);
        s.regs[..4].copy_from_slice(&x);
        s.regs[HELD as usize] = u64::MAX;
        s.pc = pc;
        s.flags = crate::flags_word(0) as u32;
        crate::put_control(s, 0);
        crate::put_state(s, 0);
        s.more[NUMBER] = processor as u64;
        s.more[DAIF] = MASKS;
        (s.more[LEVEL], s.more[SPSEL]) = (1, 1);
        // Its bits that are always 1.
        s.more[SCTLR] = 0x30d0_0800;
        s.more[MPIDR] = mpidr | 1 << 31;
        // Locked, as after a reset.
        s.more[OSLSR] = 0xa;
    }
}

const MASKS: u64 = 0xf << 6;

// ------------------------------------------------------------------- PSTATE and exceptions

fn pstate(s: &State) -> u64 {
    let f = s.flags as u64;
    let level = s.more[LEVEL];
    (f >> 15 & 1) << 31 | (f >> 14 & 1) << 30 | (f >> 8 & 1 ^ 1) << 29 | (f & 1) << 28 | s.more[DAIF] & MASKS | level << 2 | (level != 0) as u64 & s.more[SPSEL]
}

/// Changes the level and its stack, that in the state is a register like the others.
fn go_to(s: &mut State, level: u64, spsel: u64) {
    let bank = |s: &State| if s.more[LEVEL] == 0 || s.more[SPSEL] == 0 { SP_EL0 } else { SP_EL1 };
    let old = bank(s);
    s.more[old] = s.regs[SP as usize];
    (s.more[LEVEL], s.more[SPSEL]) = (level, spsel);
    let new = bank(s);
    s.regs[SP as usize] = s.more[new];
}

fn set_pstate(s: &mut State, v: u64) {
    s.flags = crate::flags_word((v >> 28 & 15) as u32) as u32;
    s.more[DAIF] = v & MASKS;
    go_to(s, v >> 2 & 3, v & 1);
}

/// Goes to the level 1. `kind`: 0 synchronous, 1 IRQ, 2 FIQ, 3 SError.
fn take(s: &mut State, kind: u64) {
    let from = match (s.more[LEVEL], s.more[SPSEL]) {
        (0, _) => 0x400,
        (_, 0) => 0,
        _ => 0x200,
    };
    s.more[SPSR] = pstate(s);
    s.more[ELR] = s.pc;
    s.pc = (s.more[VBAR] & !0x7ff).wrapping_add(from + kind * 0x80);
    s.more[DAIF] = MASKS;
    go_to(s, 1, 1);
}

/// An exception of an instruction. `iss` has what is said of it.
fn raise(s: &mut State, class: u64, iss: u64) {
    s.more[ESR] = class << 26 | 1 << 25 | iss;
    take(s, 0);
}

/// Notes one of memory, of the instruction that there is in the state.
fn abort(s: &mut State, address: u64, status: u64, what: Access) {
    let same = (s.more[LEVEL] != 0) as u64;
    let class = same + if what == Access::Execute { 0x20 } else { 0x24 };
    s.more[NOTED] = class << 26 | 1 << 25 | ((what == Access::Write) as u64 * WRITE) | status;
    s.more[NOTED_AT] = address;
}

/// The condition of an instruction, in a syndrome: it is always done.
const ALWAYS: u64 = 1 << 24 | 0xe << 20;
const WRITE: u64 = 1 << 6;
/// An operation of the caches, or `at`.
const BY_CACHE: u64 = 1 << 8;
const TRANSLATION: u64 = 4;
const ADDRESS_SIZE: u64 = 0;
const ACCESSED: u64 = 8;
const PERMISSION: u64 = 12;
const EXTERNAL: u64 = 0x10;
const EXTERNAL_IN_WALK: u64 = 0x14;
const ALIGNMENT: u64 = 0x21;

// ------------------------------------------------------------------- the tables of pages

/// The spaces: the level 0, also when the level 1 reads as if it were, and the level 1.
const USER: u8 = 0;
const KERNEL: u8 = 1;

/// Where an address is, or the number of the fault.
fn walk(s: &State, memory: &dyn Physical, most: u8, address: u64, user: bool, what: Access) -> Result<Page, u64> {
    let most = most as u64;
    if s.more[SCTLR] & 1 == 0 {
        // Without tables each address is its own.
        if address >> most != 0 {
            return Err(ADDRESS_SIZE);
        }
        return Ok(Page { physical: address & !4095, bits: 12, read: true, write: true });
    }
    let tcr = s.more[TCR];
    let high = address >> 55 & 1 != 0;
    let (size, granule, off, ignore, root): (u64, u64, u64, u64, u64) = if high {
        // 1 is 16 KiB, 2 is 4, 3 is 64.
        (tcr >> 16 & 63, [12, 14, 12, 16][(tcr >> 30 & 3) as usize], tcr >> 23 & 1, tcr >> 38 & 1, s.more[TTBR1])
    } else {
        (tcr & 63, [12, 16, 14, 12][(tcr >> 14 & 3) as usize], tcr >> 7 & 1, tcr >> 37 & 1, s.more[TTBR0])
    };
    let width = 64 - size.clamp(16, 39);
    // All that is above has to be as the bit that chose the half, but for the last byte if it is said.
    let above = address << (ignore * 8) >> (ignore * 8 + width);
    let ones = u64::MAX >> (ignore * 8 + width);
    if above != (if high { ones } else { 0 }) || off != 0 || granule == 14 {
        return Err(TRANSLATION);
    }
    let each = granule - 3;
    let mut level = 4 - (width - granule).div_ceil(each);
    let most = most.min([32, 36, 40, 42, 44, 48, 48, 48][(tcr >> 32 & 7) as usize]);
    let mut table = root & 0xffff_ffff_fffe;
    // What the tables above take away: nobody writes, the level 0 has nothing, it does not execute, the 1 does not.
    let (mut read_only, mut hidden, mut xn, mut pxn) = (false, false, false, false);
    loop {
        let shift = granule + each * (3 - level);
        let mask = (1u64 << each.min(width - shift)) - 1;
        if table >> most != 0 {
            return Err(ADDRESS_SIZE + level);
        }
        let d = memory.word((table & !7) + (address >> shift & mask) * 8, 3).map_err(|_| EXTERNAL_IN_WALK + level)?;
        if d & 1 == 0 || d & 2 == 0 && (level == 3 || level == 0 || level == 1 && granule != 12) {
            return Err(TRANSLATION + level);
        }
        let to = d & 0xffff_ffff_f000 & !((1 << granule) - 1);
        if level < 3 && d & 2 != 0 {
            read_only |= d >> 62 & 1 != 0;
            hidden |= d >> 61 & 1 != 0;
            xn |= d >> 60 & 1 != 0;
            pxn |= d >> 59 & 1 != 0;
            table = to;
            level += 1;
            continue;
        }
        if to >> most != 0 {
            return Err(ADDRESS_SIZE + level);
        }
        if d >> 10 & 1 == 0 {
            return Err(ACCESSED + level);
        }
        let seen = d >> 6 & 1 != 0 && !hidden;
        let writable = d >> 7 & 1 == 0 && !read_only;
        let (xn, pxn) = (xn || d >> 54 & 1 != 0, pxn || d >> 53 & 1 != 0);
        let never = s.more[SCTLR] >> 19 & 1 != 0;
        let (read, write, execute) = if user {
            (seen, seen && writable, !xn && !(never && seen && writable))
        } else {
            // What a program can write the kernel does not execute.
            (true, writable, !pxn && !(seen && writable) && !(never && writable))
        };
        let good = match what {
            Access::Read => read,
            Access::Write => write,
            Access::Execute => execute,
        };
        if !good {
            return Err(PERMISSION + level);
        }
        return Ok(Page { physical: to & !((1 << shift) - 1), bits: shift as u8, read, write });
    }
}

/// The place in the memory of the machine of an address whose page is known.
fn whole(p: &Page, address: u64) -> u64 {
    p.physical | address & ((1 << p.bits) - 1)
}

// ------------------------------------------------------------------- the translator

/// The bits of the way: the level, whether there are vectors, which stack, and what a program is allowed.
const VECTORS_ON: u32 = 1 << 2;
const WAY_SPSEL: u32 = 1 << 3;
const CTR_ALLOWED: u32 = 1 << 4;
const ZERO_ALLOWED: u32 = 1 << 5;
const CLEAN_ALLOWED: u32 = 1 << 6;
const WFI_ALLOWED: u32 = 1 << 7;
const WFE_ALLOWED: u32 = 1 << 8;
/// By its bit of SCTLR_EL1.
const ALLOWED: [(u32, u32); 5] = [(15, CTR_ALLOWED), (14, ZERO_ALLOWED), (26, CLEAN_ALLOWED), (16, WFI_ALLOWED), (18, WFE_ALLOWED)];

const NOP: u32 = 0xd503_201f;
const WFE: u32 = 0xd503_205f;
const WFI: u32 = 0xd503_207f;
const ERET: u32 = 0xd69f_03e0;

impl Arm<'_> {
    /// It is done by [`Machine::left`].
    fn outside(&mut self, word: u32) -> Did {
        self.b.finish(End::Leave { why: Why::Other, pc: self.pc, n: word });
        Did::Done
    }

    fn more(&mut self, n: usize) -> Val {
        let d = self.b.tmp();
        self.b.put(Op::More { d, n: n as u16 });
        Val::T(d)
    }
    fn set_more(&mut self, n: usize, a: Val) {
        self.b.put(Op::SetMore { n: n as u16, a });
    }

    /// Goes on, but if this word is not 0 it leaves the code first: the same instruction is seen again, by its inside.
    fn unless(&mut self, n: usize) -> Did {
        let v = self.more(n);
        self.b.finish(End::IfBits { size: B8, a: v, bits: u64::MAX, zero: true, yes: To::Out(self.pc + 4), no: To::Out(self.pc ^ INSIDE) });
        Did::Done
    }
}

/// Whether it is one of the instructions with vectors or numbers with a point, that the kernel may want to see first.
fn with_vectors(c: u32) -> bool {
    c >> 25 & 7 == 7 || c >> 25 & 5 == 4 && c >> 26 & 1 != 0 || c & 0xffdf_ffc0 == 0xd51b_4400
}

/// What only a system does, or does in another way. `None`: as a program.
fn one(a: &mut Arm, c: u32, sys: &System) -> Option<Did> {
    let way = a.b.way;
    let level = way & 3;
    // svc, hvc, smc, brk, hlt and the rest of them; eret; udf.
    if way & VECTORS_ON == 0 && with_vectors(c) || c >> 24 == 0xd4 || c == ERET || c >> 16 == 0 {
        return Some(a.outside(c));
    }
    if c >> 22 != 0xd5 << 2 {
        return None;
    }
    let (op0, op1, crn, op2, t) = (c >> 19 & 3, c >> 16 & 7, c >> 12 & 15, c >> 5 & 7, c & 31);
    match (op0, crn) {
        (0, 2) => {
            return Some(match c {
                WFE if level == 0 && way & WFE_ALLOWED == 0 => a.outside(c),
                WFI => a.outside(c),
                _ => Did::Next,
            });
        }
        (0, 3) => match op2 {
            // dsb: also until the others have forgotten what they were asked. dmb.
            4 => {
                a.b.put(Op::Fence);
                return Some(a.unless(OWES));
            }
            5 => {
                a.b.put(Op::Fence);
                return Some(Did::Next);
            }
            // isb: after it the code is looked for again.
            6 => {
                a.b.finish(End::Go(To::Out(a.pc + 4)));
                return Some(Did::Done);
            }
            _ => return None,
        },
        // msr with a number: daifset and daifclr. The others are done outside.
        (0, 4) => {
            let bits = (c >> 8 & 15) as u64;
            if level == 0 || op1 != 3 || !matches!(op2, 6 | 7) || t != 31 {
                return Some(a.outside(c));
            }
            let v = a.more(DAIF);
            if op2 == 6 {
                let v = a.b.bin(Bin::Or, B8, v, Val::C(bits << 6));
                a.set_more(DAIF, v);
                return Some(Did::Next);
            }
            let v = a.b.bin(Bin::And, B8, v, Val::C(MASKS & !(bits << 6)));
            a.set_more(DAIF, v);
            return Some(a.unless(HIGH));
        }
        // dc zva, and what does nothing because there are no caches.
        (1, _) => {
            return match c >> 5 & 0x3fff {
                0x1ba1 if level != 0 || way & ZERO_ALLOWED != 0 => None,
                // dc cvac, cvau, cvap, civac
                0x1bd1 | 0x1bd9 | 0x1be1 | 0x1bf1 if level != 0 || way & CLEAN_ALLOWED != 0 => Some(Did::Next),
                // dc ivac, isw, csw, cisw
                0x03b1 | 0x03b2 | 0x03d2 | 0x03f2 if level != 0 => Some(Did::Next),
                _ => Some(a.outside(c)),
            };
        }
        (2 | 3, _) => {}
        _ => return Some(a.outside(c)),
    }
    let (reads, which) = (c >> 21 & 1 != 0, c >> 5 & 0xffff);
    let v = match which {
        FLAGS | POINT | POINT_STATE | THREAD_ => return None,
        CTR if reads && (level != 0 || way & CTR_ALLOWED != 0) => Val::C(sys.model.ctr),
        DCZID if reads => Val::C(4 | ((level == 0 && way & ZERO_ALLOWED == 0) as u64) << 4),
        CNTFRQ if reads && level != 0 => Val::C(sys.outside.frequency()),
        // A program may only see the one that is for it.
        w if level == 0 && !(reads && w == THREAD_READ) => return Some(a.outside(c)),
        CURRENT_EL if reads => Val::C((level as u64) << 2),
        SPSEL_ if reads => Val::C((way & WAY_SPSEL != 0) as u64),
        DAIF_ if reads => a.more(DAIF),
        DAIF_ => {
            let v = a.r(t);
            let v = a.b.bin(Bin::And, B8, v, Val::C(MASKS));
            a.set_more(DAIF, v);
            return Some(a.unless(HIGH));
        }
        CLIDR if reads => Val::C(sys.model.clidr),
        AIDR if reads => ZERO,
        w => match REGISTERS.iter().position(|r| r.number == w).map(|i| (FIRST + i, REGISTERS[i].kind)) {
            Some((i, _)) if reads && i != SP_EL1 => a.more(i),
            Some((i, Keep)) if i != SP_EL1 => {
                let v = a.r(t);
                a.set_more(i, v);
                return Some(Did::Next);
            }
            // What it is.
            None if reads && w & !0x3f == number(3, 0, 0, 0, 0) => {
                let of = (w >> 3 & 7, w & 7);
                Val::C(if of == (0, 0) { sys.model.midr } else { sys.model.id.iter().find(|i| i.0 == of).map_or(0, |i| i.1) })
            }
            _ => return Some(a.outside(c)),
        },
    };
    a.set(t, v);
    Some(Did::Next)
}

impl Guest for System {
    // Two less than for programs: the accesses need them.
    const HOMES: Homes = Homes { whole: &[31, 0, 1, 2, 3, 19, 20, 4, 29], ..<Arm64 as Guest>::HOMES };
    const WHOLE: bool = true;
    const POSITIVE: bool = true;

    fn exact(&self, s: &mut State, code: &[u8]) -> bool {
        // An address that has to be aligned and is not.
        if let Some(c) = code.first_chunk::<4>().map(|c| u32::from_le_bytes(*c))
            && let Some(at) = crate::unaligned(s, c)
        {
            abort(s, at, ALIGNMENT, if c >> 22 & 1 != 0 { Access::Read } else { Access::Write });
            self.enter(s, Event::Exception);
            return false;
        }
        self.arm.exact(s, code)
    }

    fn one(&self, b: &mut Build, pc: u64, code: &[u8]) -> Step {
        if inside(pc) {
            // Something waits after the instruction: see `unless`.
            b.finish(End::Leave { why: Why::Other, pc: outside(pc).wrapping_add(4), n: NOP });
            return Step::End(4);
        }
        let Some(word) = code.first_chunk::<4>().filter(|_| pc.is_multiple_of(4)) else { return Step::Short };
        let word = u32::from_le_bytes(*word);
        let mut a = self.arm.arm(b, pc);
        a.system = true;
        let did = match one(&mut a, word, self) {
            Some(did) => did,
            None => self.arm.did(&mut a, word),
        };
        match did {
            Did::Next => Step::Next(4),
            Did::Done => Step::End(4),
            Did::Unknown => {
                a.outside(word);
                Step::End(4)
            }
        }
    }
}

impl Machine for System {
    fn walk(&self, s: &mut State, memory: &dyn Physical, address: u64, space: u8, what: Access) -> Result<Page, Noted> {
        walk(s, memory, self.model.physical, address, space == USER, what).map_err(|status| {
            abort(s, address, status, what);
            Noted
        })
    }

    fn refused(&self, s: &mut State, address: u64, what: Access) {
        abort(s, address, EXTERNAL, what);
    }

    fn enter(&self, s: &mut State, why: Event) {
        match why {
            Event::Exception => {
                (s.more[ESR], s.more[FAR]) = (s.more[NOTED], s.more[NOTED_AT]);
                take(s, 0);
            }
            Event::Interrupt(n) => take(s, 1 + n as u64),
        }
    }

    fn wanted(&self, s: &State, high: u64) -> Option<u32> {
        let open = !s.more[DAIF];
        // FIQ is told first.
        if high & 2 != 0 && open >> 6 & 1 != 0 {
            Some(1)
        } else if high & 1 != 0 && open >> 7 & 1 != 0 {
            Some(0)
        } else {
            None
        }
    }

    fn way(&self, s: &State) -> u32 {
        let level = s.more[LEVEL] as u32 & 3;
        let on = match s.more[CPACR] >> 20 & 3 {
            3 => true,
            1 => level != 0,
            _ => false,
        };
        let mut way = level | (on as u32 * VECTORS_ON);
        if level == 0 {
            for (bit, to) in ALLOWED {
                way |= (s.more[SCTLR] >> bit & 1) as u32 * to;
            }
        } else {
            way |= (s.more[SPSEL] as u32 & 1) * WAY_SPSEL;
        }
        way
    }

    fn space(&self, way: u32) -> u8 {
        if way & 3 == 0 { USER } else { KERNEL }
    }

    fn process(&self, s: &State) -> u64 {
        let from = if s.more[TCR] >> 22 & 1 != 0 { s.more[TTBR1] } else { s.more[TTBR0] };
        from >> 48 & numbers(s)
    }

    fn left(&self, s: &mut State, why: Why, around: &mut dyn Around) -> After {
        match why {
            Why::Other => return self.instruction(s, s.n, around),
            // The program counter is not aligned.
            Why::NoCode => {
                s.more[FAR] = s.pc;
                raise(s, 0x22, 0);
            }
            _ => raise(s, 0, 0),
        }
        After::Go
    }
}

/// The numbers of process that there may be: of 16 bits, or of 8.
fn numbers(s: &State) -> u64 {
    if s.more[TCR] >> 36 & 1 != 0 { 0xffff } else { 0xff }
}

impl System {
    fn instruction(&self, s: &mut State, c: u32, around: &mut dyn Around) -> After {
        let (level, way) = (s.more[LEVEL], self.way(s));
        if c == NOP {
            // It left only for this.
            if std::mem::take(&mut s.more[OWES]) != 0 {
                around.wait();
            }
            return After::Go;
        }
        let next = s.pc.wrapping_add(4);
        if way & VECTORS_ON == 0 && with_vectors(c) {
            raise(s, 7, ALWAYS);
            return After::Go;
        }
        if c >> 24 == 0xd4 {
            return self.call(s, c, next);
        }
        if c == ERET && level != 0 {
            come_back(s);
            return After::Go;
        }
        if c == WFI && (level != 0 || way & WFI_ALLOWED != 0) {
            s.pc = next;
            return After::Sleep;
        }
        if c == WFI || c == WFE {
            raise(s, 1, ALWAYS | (c == WFE) as u64);
            return After::Go;
        }
        if c >> 22 != 0xd5 << 2 {
            raise(s, 0, 0);
            return After::Go;
        }
        let which = c >> 5 & 0xffff;
        let t = (c & 31) as usize;
        let x = if t == 31 { 0 } else { s.regs[t] };
        let reads = c >> 21 & 1 != 0;
        let space = if level == 0 { USER } else { KERNEL };
        let good = match which >> 14 {
            0 => level != 0 && small(s, c),
            1 if level != 0 || c >> 5 & 0x3fff == 0x1ba9 && way & CLEAN_ALLOWED != 0 => match self.caches(s, which, x, space, around) {
                Ok(good) => good,
                Err(Noted) => {
                    self.enter(s, Event::Exception);
                    return After::Go;
                }
            },
            1 => false,
            _ if reads => {
                let v = if level == 0 { self.read_by_program(s, which) } else { self.read(s, which) };
                if let (Some(v), true) = (v, t != 31) {
                    s.regs[t] = v;
                }
                v.is_some()
            }
            _ => level != 0 && self.write(s, which, x, around),
        };
        if good {
            s.pc = next;
        } else if level == 0 && which >> 11 & 7 == 3 && which >> 14 != 0 {
            // Those with a number of the level 0 are told with what they are; the others do not exist for it.
            let iss = (c >> 19 & 3) << 20 | (c >> 5 & 7) << 17 | (c >> 16 & 7) << 14 | (c >> 12 & 15) << 10 | (c & 31) << 5 | (c >> 8 & 15) << 1 | reads as u32;
            raise(s, 0x18, iss as u64);
        } else {
            raise(s, 0, 0);
        }
        After::Go
    }

    /// svc, hvc, smc, brk, and those that are not here.
    fn call(&self, s: &mut State, c: u32, next: u64) -> After {
        let said = (c >> 5 & 0xffff) as u64;
        match (c >> 21 & 7, c & 31) {
            (0, 1) => {
                s.pc = next;
                raise(s, 0x15, said);
            }
            (0, 2 | 3) if s.more[LEVEL] != 0 => {
                let args = [s.regs[0], s.regs[1], s.regs[2], s.regs[3]];
                let Some(what) = self.outside.call(s.more[NUMBER] as usize, c & 31 == 3, args) else {
                    raise(s, 0, 0);
                    return After::Go;
                };
                s.pc = next;
                match what {
                    Asked::Value(v) => s.regs[0] = v,
                    Asked::Sleep => {
                        s.regs[0] = 0;
                        return After::Sleep;
                    }
                    Asked::Off => return After::Out(OFF),
                    Asked::Out(n) => return After::Out(n),
                }
            }
            (1, 0) => raise(s, 0x3c, said),
            _ => raise(s, 0, 0),
        }
        After::Go
    }

    /// Caches, forgetting pages, and `at`. `Err`: the address is not good, and it is noted.
    fn caches(&self, s: &mut State, which: u32, x: u64, space: u8, around: &mut dyn Around) -> Result<bool, Noted> {
        let (op1, n, m, op2) = (which >> 11 & 7, which >> 7 & 15, which >> 3 & 15, which & 7);
        match (op1, n, m, op2) {
            // ic ialluis, iallu
            (0, 7, 1 | 5, 0) => around.forget_all_code(),
            // ic ivau, by lines of 64 bytes
            (3, 7, 5, 1) => match walk(s, around.physical(), self.model.physical, x, space == USER, Access::Read) {
                Ok(p) => around.forget_code(whole(&p, x) & !63, 64),
                Err(status) => {
                    abort(s, x, status | BY_CACHE, Access::Write);
                    return Err(Noted);
                }
            },
            // at s1e1r, s1e1w, s1e0r, s1e0w
            (0, 7, 8, 0..=3) => {
                let what = if op2 & 1 != 0 { Access::Write } else { Access::Read };
                s.more[PAR] = match walk(s, around.physical(), self.model.physical, x, op2 & 2 != 0, what) {
                    // Normal memory, written back, and of all.
                    Ok(p) => 0xff << 56 | whole(&p, x) & !4095 | 1 << 11 | 3 << 7,
                    Err(status) => 1 << 11 | status << 1 | 1,
                };
            }
            // tlbi vmalle1, vae1, aside1, vaae1, vale1, vaale1: in all of them, or here.
            (0, 8, 3 | 7, 0..=3 | 5 | 7) => {
                let at = ((x << 20) as i64 >> 8) as u64 & !4095;
                let f = match op2 {
                    0 => ALL,
                    2 => Forget { at: None, process: Some(x >> 48 & numbers(s)) },
                    // Of any process: the page may be of everybody.
                    _ => Forget { at: Some((at, 4096)), process: None },
                };
                around.forget(f);
                if m == 3 {
                    around.others_forget(f);
                    s.more[OWES] = 1;
                }
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    fn read(&self, s: &State, which: u32) -> Option<u64> {
        let me = s.more[NUMBER] as usize;
        Some(match which {
            CNTVCT | CNTPCT => self.outside.count(),
            CNTP_TVAL | CNTV_TVAL => self.outside.read(me, which + 2)?.wrapping_sub(self.outside.count()) as u32 as u64,
            CCSIDR => self.model.ccsidr.get(s.more[CSSELR] as usize & 15).copied().unwrap_or(0),
            // What waits: IRQ and FIQ.
            ISR => (s.more[HIGH] & 1) << 7 | (s.more[HIGH] >> 1 & 1) << 6,
            _ => self.outside.read(me, which)?,
        })
    }

    /// The counter, if the kernel lets it be seen.
    fn read_by_program(&self, s: &State, which: u32) -> Option<u64> {
        let allowed = s.more[CNTKCTL];
        match which {
            CNTVCT if allowed & 2 != 0 => Some(self.outside.count()),
            CNTPCT if allowed & 1 != 0 => Some(self.outside.count()),
            CNTFRQ if allowed & 3 != 0 => Some(self.outside.frequency()),
            _ => None,
        }
    }

    fn write(&self, s: &mut State, which: u32, x: u64, around: &mut dyn Around) -> bool {
        let me = s.more[NUMBER] as usize;
        match which {
            SPSEL_ => {
                let level = s.more[LEVEL];
                go_to(s, level, x & 1);
            }
            OSLAR => s.more[OSLSR] = 8 | (x & 1) << 1,
            CNTFRQ => return false,
            CNTP_TVAL | CNTV_TVAL => return self.outside.write(me, which + 2, self.outside.count().wrapping_add(x as i32 as i64 as u64)),
            _ => {
                let Some(i) = REGISTERS.iter().position(|r| r.number == which && r.kind == Change) else { return self.outside.write(me, which, x) };
                let old = std::mem::replace(&mut s.more[FIRST + i], x);
                // What was kept with other tables, or without them, is not good.
                if FIRST + i == TCR && old != x || FIRST + i == SCTLR && (old ^ x) & (1 | 1 << 19) != 0 {
                    around.forget(ALL);
                }
            }
        }
        true
    }
}

/// `msr spsel` with a number.
fn small(s: &mut State, c: u32) -> bool {
    if (c >> 16 & 7, c >> 5 & 7, c & 31) != (0, 5, 31) {
        return false;
    }
    let level = s.more[LEVEL];
    go_to(s, level, (c >> 8 & 1) as u64);
    true
}

/// `eret`.
fn come_back(s: &mut State) {
    let to = s.more[SPSR];
    s.pc = s.more[ELR];
    s.regs[HELD as usize] = u64::MAX;
    // To 32 bits, to a level that there is not, or to another stack of the level 0: it stays, and the next instruction is refused.
    if !matches!(to & 0x1f, 0 | 4 | 5) {
        let keep = pstate(s) & 0x1f;
        set_pstate(s, to & !0x1f | keep);
        raise(s, 0xe, 0);
    } else {
        set_pstate(s, to);
    }
}
