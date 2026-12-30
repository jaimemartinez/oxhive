// Own
//! The language in between: what an instruction of the guest does, said with few words that any processor has.
//!
//! - **What lives longer than a block is a register of the guest** ([`Op::Get`], [`Op::Set`]), by its number: 0 to 63 are of 64 bits, 64 to 127 are vectors of 128. All the rest are [`Tmp`], that are given once and are of one block.
//! - A number of 32 bits has zeros above. What is above in one of 8 or 16 is not said: who needs it asks for [`Op::Ext`].
//! - **The flags are one thing, and there is one set of them**: those of x86-64 (N as S, Z, V as O, P, A, and C, that in a subtraction says that something was borrowed). An architecture that has the opposite C keeps it turned.
//! - **In each instruction of the guest, what can fail goes before any `Set` and before what changes the flags.** So a fault finds the registers as they were. [`Op::At`] says where each one begins.

pub type Tmp = u32;

/// The first register of the guest that is a vector.
pub const VECTORS: u8 = 64;

/// Added to an address, it is the inside of the instruction that is there: for those that repeat something. Whoever reads the memory, and whoever is told where it is, sees the address without it.
pub const INSIDE: u64 = 1 << 62;

/// Whether an address says that. In those that are good the bits 62 and 63 are equal, so it is that they are not.
pub const fn inside(pc: u64) -> bool {
    (pc ^ pc << 1) >> 63 != 0
}

/// The address without that.
pub const fn outside(pc: u64) -> u64 {
    if inside(pc) { pc ^ INSIDE } else { pc }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Val {
    T(Tmp),
    C(u64),
}

pub const ZERO: Val = Val::C(0);

impl Val {
    pub fn known(self) -> Option<u64> {
        match self {
            Val::C(c) => Some(c),
            Val::T(_) => None,
        }
    }
}

/// How many bytes, by its logarithm.
pub type Size = u8;
pub const B1: Size = 0;
pub const B2: Size = 1;
pub const B4: Size = 2;
pub const B8: Size = 3;
pub const B16: Size = 4;

pub fn mask(size: Size) -> u64 {
    u64::MAX >> (64 - (8 << size.min(3)))
}

/// Where in the memory of the guest: base, index times 1, 2, 4 or 8, and a number.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Mem {
    pub base: Val,
    pub index: Val,
    pub scale: u8,
    pub disp: i32,
}

impl Mem {
    pub fn at(base: Val) -> Mem {
        Mem { base, index: ZERO, scale: 0, disp: 0 }
    }
    pub fn plus(self, n: i32) -> Mem {
        Mem { disp: self.disp.wrapping_add(n), ..self }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum Bin {
    // The first eight are in the order of x86.
    Add,
    Or,
    Adc,
    Sbb,
    And,
    Sub,
    Xor,
    /// The low half of the product. The flags: C and O, if it did not fit with sign.
    Mul,
    Rol,
    Ror,
    Rcl,
    Rcr,
    Shl,
    Shr,
    Sar,
    /// `a + 1` and `a - 1`, that leave C as it was. The second operand is not looked at.
    Inc,
    Dec,
}

/// What an operation does with the flags.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Fl {
    /// They stay as they were.
    Keep,
    /// All are given.
    Set,
    /// Some are given, or perhaps none.
    Part,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Un {
    Not,
    /// With flags if it is asked for with [`Op::Neg`]; this one has none.
    Neg,
    Bswap,
    /// Zeros above the first one; the size if it is 0.
    Clz,
    Ctz,
    Popcnt,
}

/// An operation of vectors, by its bytes in x86: kind (0, 0x66, 0xf3, 0xf2), map and number. They mean what the manual of x86 says, whatever the node is.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub struct Vop(pub u8, pub u8, pub u8);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Locked {
    Add,
    Or,
    And,
    Xor,
    Xchg,
}

/// `fn(state, a, b, c) -> value`. It may read and change the registers of the guest, that are in the state.
pub type Helper = unsafe extern "C" fn(*mut crate::state::State, u64, u64, u64) -> u64;

#[derive(Clone, Copy, Debug)]
pub enum Op {
    Nothing,
    /// An instruction of the guest begins.
    At { pc: u64 },
    Get { d: Tmp, g: u8 },
    Set { g: u8, a: Val },
    Bin { op: Bin, size: Size, d: Tmp, a: Val, b: Val, f: Fl },
    Un { op: Un, size: Size, d: Tmp, a: Val },
    /// Low bytes of `a`, with zeros or with its sign up to 64 bits, or up to 32 with `half`.
    Ext { d: Tmp, a: Val, from: Size, sign: bool, half: bool },
    /// `a` with its low bytes, or with its second byte if `high`, changed for those of `b`.
    Put { d: Tmp, a: Val, b: Val, size: Size, high: bool },
    /// The second byte of `a`, with zeros above.
    High { d: Tmp, a: Val },
    /// The whole product, in two halves. The flags as `Mul`, but with those of x86.
    Wide { sign: bool, size: Size, lo: Tmp, hi: Tmp, a: Val, b: Val, f: Fl },
    /// Quotient and rest of `hi:lo` by `by`, that fail as x86 does, and leave any flags.
    Div { sign: bool, size: Size, q: Tmp, r: Tmp, hi: Val, lo: Val, by: Val },
    /// Quotient that never fails: by zero it is 0, and the least by -1 is the least.
    Quot { sign: bool, size: Size, q: Tmp, a: Val, by: Val },
    /// `(hi:lo) >> n`, the low half; with `left`, `(hi:lo) << n`, the high half. Flags as x86.
    Pair { left: bool, size: Size, d: Tmp, hi: Val, lo: Val, n: Val, f: Fl },
    /// C is the bit `n` of `a`; `d` is `a` with it as it was, in 1, in 0 or changed (0 to 3).
    Bit { how: u8, size: Size, d: Tmp, a: Val, n: Val },
    /// 1 if the condition is so.
    Cond { d: Tmp, cc: u8 },
    Pick { d: Tmp, cc: u8, a: Val, b: Val },
    /// `d = a` if `t` is not zero, else `b`; it does not look at the flags.
    PickIf { d: Tmp, t: Val, a: Val, b: Val },
    /// If the condition is so, the flags of `a - b` (or of `a + b` with C turned); else those of `other`, written as [`Op::GetFlags`] gives them.
    Again { cc: u8, add: bool, size: Size, a: Val, b: Val, other: u16 },
    /// All of them: O in the bit 0; C, P, A, Z, S in the bits 8, 10, 12, 14, 15; the bit 9 is 1.
    GetFlags { d: Tmp },
    SetFlags { a: Val },
    /// C: 0 to 0, 1 to 1, 2 turned.
    Carry { how: u8 },
    /// S Z C O of a comparison of floating point as ARM gives it (with C turned), of 32 or 64 bits.
    FloatCmp { size: Size, a: Val, b: Val, loud: bool },
    /// The accesses of this instruction that come after this are in another of the spaces of the machine (`machine.rs`). A program has only one.
    Space { n: u8 },
    /// One of the words that the state has for the architecture, up to [`crate::state::MORES`].
    More { d: Tmp, n: u16 },
    SetMore { n: u16, a: Val },
    Load { d: Tmp, m: Mem, size: Size, sign: bool, half: bool },
    Store { m: Mem, a: Val, size: Size },
    /// Memory op= `a`. `lock`: with nobody in between.
    Change { op: Bin, m: Mem, a: Val, size: Size, f: Fl, lock: bool },
    /// The same, and gives what there was.
    Fetch { op: Locked, d: Tmp, m: Mem, a: Val, size: Size, f: Fl },
    /// If it has `old`, `new` is put. `d` is what there was. The flags of `old - there`.
    Swap { d: Tmp, m: Mem, old: Val, new: Val, size: Size, f: Fl },
    /// The same with two numbers of 64 bits that are together, at a multiple of 16. The flags stay.
    Swap2 { lo: Tmp, hi: Tmp, m: Mem, old: [Val; 2], new: [Val; 2] },
    /// Nothing passes from one side to the other.
    Fence,
    LoadV { d: Tmp, m: Mem, size: Size },
    /// `aligned`: it fails if the address is not a multiple of 16.
    LoadA { d: Tmp, m: Mem },
    StoreV { m: Mem, a: Val, size: Size },
    StoreA { m: Mem, a: Val },
    /// `d = a op b`. The upper part of `d` comes from `a` where the operation does not say it.
    Vec { op: Vop, d: Tmp, a: Val, b: Val },
    VecN { op: Vop, d: Tmp, a: Val, b: Val, n: u8 },
    /// Shifts of vectors by a number: its operation, and the /r of the manual.
    VecS { op: u8, r: u8, d: Tmp, a: Val, n: u8 },
    /// `±(a * b) ± c`, with one rounding, for a node that has it: of one number, that leaves the rest of `c`, or of all.
    Fused { d: Tmp, a: Val, b: Val, c: Val, less_product: bool, less_sum: bool, wide: bool, all: bool, odd: bool },
    /// Those that give flags: `ucomis`, `comis`, `ptest`.
    VecF { op: Vop, a: Val, b: Val },
    /// A whole register to the low half of a vector, with zeros above; `wide` says 64 bits.
    ToVec { d: Tmp, a: Val, wide: bool },
    FromVec { d: Tmp, a: Val, wide: bool },
    /// From vector to a whole register with the operation of x86 (`cvttsd2si`, `pmovmskb`, `pextrw`...).
    VecOut { op: Vop, d: Tmp, a: Val, wide: bool, n: Option<u8> },
    /// `cvtsi2sd`, `pinsrw`... : `a` with something of a whole register.
    VecIn { op: Vop, d: Tmp, a: Val, b: Val, wide: bool, n: Option<u8> },
    /// An instruction of the node as it is, whose operand, if there is one, is memory: those of the x87 and MMX. `flags`: it gives all of them.
    Raw { op: [u8; 3], len: u8, wide: bool, reg: u8, m: Option<Mem>, rm: u8, flags: Fl },
    /// If the condition is not so, the region is left at this instruction with [`Why::Exact`] and [`crate::Guest::exact`] does it. It looks at the flags of the operation before it: for guests without flags. [`crate::Guest::BY_HAND`] has to be true.
    Must { cc: u8 },
    /// The same if `a` is zero. The flags stay.
    MustBe { a: Val },
    /// The clock of the processor.
    Clock { d: Tmp },
    /// The rounding and the flags of floating point, as x86 has them.
    GetRound { d: Tmp },
    SetRound { a: Val },
    /// A function of ours. The registers of the guest are in the state while it runs. `leaves`: it may say that the region has to be left, and the address of the instruction is in the state.
    Call { f: Helper, d: Option<Tmp>, a: [Val; 3], flags: bool, leaves: bool },
}

/// Why a region is left, besides going to another place.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u32)]
pub enum Why {
    /// A jump whose region is not known yet.
    Link = 0,
    /// The address is in the state.
    Go = 1,
    /// A call to the system; the state has the address of the next one.
    System = 2,
    /// An instruction that there is not.
    Unknown = 3,
    /// One that stops for the debugger.
    Stop = 4,
    /// The node said that an access or an operation was wrong. What it said is in the state.
    Fault = 5,
    /// A signal came.
    Signal = 6,
    /// Something of the architecture, with a number.
    Other = 7,
    /// There is nothing to execute at that address.
    NoCode = 8,
    /// Here is where a debugger wants to stop ([`crate::Engine::halt`]).
    Break = 9,
    /// The only instruction that a debugger wanted was done.
    Step = 10,
    /// Its answer is not a number, and the guest chooses which one in its own way ([`crate::Guest::exact`]).
    Exact = 11,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum To {
    Block(u32),
    Out(u64),
}

#[derive(Clone, Copy, Debug)]
pub enum End {
    /// Not finished yet.
    Open,
    Go(To),
    If { cc: u8, yes: To, no: To },
    /// Whether bits of `a` are all 0 (`zero`), or some is not. It does not look at the flags nor change them for the guest.
    IfBits { size: Size, a: Val, bits: u64, zero: bool, yes: To, no: To },
    /// To an address that is only known when it runs.
    Jump(Val),
    /// Out with a reason and a number, and the address where it goes on.
    Leave { why: Why, pc: u64, n: u32 },
}

#[derive(Debug)]
pub struct Block {
    pub pc: u64,
    pub ops: Vec<Op>,
    pub end: End,
}

/// What is known of a temporary: only its kind.
pub fn is_vector(g: u8) -> bool {
    g >= VECTORS
}

/// Writes a block, and works out what does not need to wait.
pub struct Build {
    pub ops: Vec<Op>,
    pub tmps: u32,
    pub end: End,
    /// Where it goes is not to be written with it: it is a call.
    pub far: bool,
    /// In a machine, what [`crate::machine::Machine::way`] said: the level and what else changes what an instruction is.
    pub way: u32,
    /// What each register of the guest has, if it was seen or given in this block.
    now: [Option<Val>; 128],
}

impl Default for Build {
    fn default() -> Self {
        Build { ops: Vec::new(), tmps: 0, end: End::Open, far: false, way: 0, now: [None; 128] }
    }
}

fn low(size: Size, v: u64) -> u64 {
    v & mask(size)
}

fn signed(size: Size, v: u64) -> i64 {
    let n = 64 - (8 << size);
    ((v << n) as i64) >> n
}

impl Build {
    pub fn begin(&mut self) {
        self.ops.clear();
        self.tmps = 0;
        self.end = End::Open;
        self.far = false;
        self.now = [None; 128];
    }

    pub fn tmp(&mut self) -> Tmp {
        self.tmps += 1;
        self.tmps - 1
    }

    pub fn put(&mut self, op: Op) {
        self.ops.push(op);
    }

    pub fn at(&mut self, pc: u64) {
        self.put(Op::At { pc });
    }

    pub fn get(&mut self, g: u8) -> Val {
        if let Some(v) = self.now[g as usize] {
            return v;
        }
        let d = self.tmp();
        self.put(Op::Get { d, g });
        self.now[g as usize] = Some(Val::T(d));
        Val::T(d)
    }

    pub fn set(&mut self, g: u8, a: Val) {
        if self.now[g as usize] == Some(a) {
            return;
        }
        self.put(Op::Set { g, a });
        self.now[g as usize] = Some(a);
    }

    pub fn bin_f(&mut self, op: Bin, size: Size, a: Val, b: Val, f: Fl) -> Val {
        if f == Fl::Keep
            && let Some(v) = fold(op, size, a, b)
        {
            return v;
        }
        let d = self.tmp();
        // What can be changed around has its number on the right.
        let (a, b) = if a.known().is_some() && matches!(op, Bin::Add | Bin::And | Bin::Or | Bin::Xor | Bin::Mul | Bin::Adc) { (b, a) } else { (a, b) };
        self.put(Op::Bin { op, size, d, a, b, f });
        Val::T(d)
    }

    pub fn bin(&mut self, op: Bin, size: Size, a: Val, b: Val) -> Val {
        self.bin_f(op, size, a, b, Fl::Keep)
    }
    pub fn add(&mut self, a: Val, b: Val) -> Val {
        self.bin(Bin::Add, B8, a, b)
    }
    pub fn add_n(&mut self, a: Val, n: i64) -> Val {
        self.bin(Bin::Add, B8, a, Val::C(n as u64))
    }

    pub fn un(&mut self, op: Un, size: Size, a: Val) -> Val {
        if let Val::C(v) = a {
            let v = low(size, v);
            let bits = 8 << size;
            return Val::C(low(
                size,
                match op {
                    Un::Not => !v,
                    Un::Neg => v.wrapping_neg(),
                    Un::Bswap => v.swap_bytes() >> (64 - bits),
                    Un::Clz => v.leading_zeros() as u64 - (64 - bits),
                    Un::Ctz => (v.trailing_zeros() as u64).min(bits),
                    Un::Popcnt => v.count_ones() as u64,
                },
            ));
        }
        let d = self.tmp();
        self.put(Op::Un { op, size, d, a });
        Val::T(d)
    }

    pub fn ext(&mut self, a: Val, from: Size, sign: bool, half: bool) -> Val {
        if from >= B8 {
            return a;
        }
        if let Val::C(v) = a {
            let v = if sign { signed(from, v) as u64 } else { low(from, v) };
            return Val::C(if half { v as u32 as u64 } else { v });
        }
        let d = self.tmp();
        self.put(Op::Ext { d, a, from, sign, half });
        Val::T(d)
    }

    pub fn load(&mut self, m: Mem, size: Size, sign: bool, half: bool) -> Val {
        let d = self.tmp();
        self.put(Op::Load { d, m, size, sign, half });
        Val::T(d)
    }

    pub fn store(&mut self, m: Mem, a: Val, size: Size) {
        self.put(Op::Store { m, a, size });
    }

    pub fn load_v(&mut self, m: Mem, size: Size) -> Val {
        let d = self.tmp();
        self.put(Op::LoadV { d, m, size });
        Val::T(d)
    }

    pub fn vec(&mut self, op: Vop, a: Val, b: Val) -> Val {
        let d = self.tmp();
        self.put(Op::Vec { op, d, a, b });
        Val::T(d)
    }

    pub fn vec_n(&mut self, op: Vop, a: Val, b: Val, n: u8) -> Val {
        let d = self.tmp();
        self.put(Op::VecN { op, d, a, b, n });
        Val::T(d)
    }

    pub fn vec_s(&mut self, op: u8, r: u8, a: Val, n: u8) -> Val {
        let d = self.tmp();
        self.put(Op::VecS { op, r, d, a, n });
        Val::T(d)
    }

    pub fn to_vec(&mut self, a: Val, wide: bool) -> Val {
        let d = self.tmp();
        self.put(Op::ToVec { d, a, wide });
        Val::T(d)
    }

    pub fn from_vec(&mut self, a: Val, wide: bool) -> Val {
        let d = self.tmp();
        self.put(Op::FromVec { d, a, wide });
        Val::T(d)
    }

    pub fn cond(&mut self, cc: u8) -> Val {
        let d = self.tmp();
        self.put(Op::Cond { d, cc });
        Val::T(d)
    }

    pub fn pick(&mut self, cc: u8, a: Val, b: Val) -> Val {
        if a == b {
            return a;
        }
        let d = self.tmp();
        self.put(Op::Pick { d, cc, a, b });
        Val::T(d)
    }

    /// A function that may change any register of the guest: nothing that was known of them is any more.
    pub fn call(&mut self, f: Helper, a: [Val; 3], flags: bool, leaves: bool) -> Val {
        let d = self.tmp();
        self.put(Op::Call { f, d: Some(d), a, flags, leaves });
        self.now = [None; 128];
        Val::T(d)
    }

    pub fn finish(&mut self, end: End) {
        self.end = end;
    }
}

fn fold(op: Bin, size: Size, a: Val, b: Val) -> Option<Val> {
    match (a, b) {
        (Val::C(x), Val::C(y)) => {
            let (x, y) = (low(size, x), low(size, y));
            let bits = 8u32 << size;
            let n = (y as u32) & if size == B8 { 63 } else { 31 };
            Some(Val::C(low(
                size,
                match op {
                    Bin::Add => x.wrapping_add(y),
                    Bin::Sub => x.wrapping_sub(y),
                    Bin::And => x & y,
                    Bin::Or => x | y,
                    Bin::Xor => x ^ y,
                    Bin::Mul => x.wrapping_mul(y),
                    Bin::Shl if n < bits => x << n,
                    Bin::Shr if n < bits => x >> n,
                    Bin::Sar if n < bits => (signed(size, x) >> n) as u64,
                    Bin::Ror if n < bits => x >> n | x.checked_shl(bits - n).unwrap_or(0),
                    _ => return None,
                },
            )))
        }
        // Only those of 64 bits can give back their operand as it is: the others would have to clean what is above.
        (x, Val::C(0)) if size == B8 && matches!(op, Bin::Add | Bin::Sub | Bin::Or | Bin::Xor | Bin::Shl | Bin::Shr | Bin::Sar | Bin::Ror | Bin::Rol) => Some(x),
        (Val::C(0), x) if size == B8 && matches!(op, Bin::Add | Bin::Or | Bin::Xor) => Some(x),
        (_, Val::C(0)) | (Val::C(0), _) if matches!(op, Bin::And | Bin::Mul) => Some(ZERO),
        (x, y) if x == y && matches!(op, Bin::Xor | Bin::Sub) => Some(ZERO),
        _ => None,
    }
}

impl Op {
    /// The operands, for whoever counts them. A `Mem` gives two.
    pub fn uses(&self, mut f: impl FnMut(Val)) {
        let m = |m: &Mem, f: &mut dyn FnMut(Val)| {
            f(m.base);
            f(m.index);
        };
        match self {
            Op::Nothing | Op::At { .. } | Op::Get { .. } | Op::Cond { .. } | Op::GetFlags { .. } | Op::Carry { .. } | Op::Fence | Op::Must { .. } | Op::Clock { .. } | Op::GetRound { .. } | Op::Space { .. } | Op::More { .. } => {}
            Op::Set { a, .. } | Op::SetMore { a, .. } | Op::Un { a, .. } | Op::Ext { a, .. } | Op::High { a, .. } | Op::SetFlags { a } | Op::VecS { a, .. } | Op::ToVec { a, .. } | Op::FromVec { a, .. } | Op::VecOut { a, .. } | Op::MustBe { a } | Op::SetRound { a } => f(*a),
            Op::Bin { op, a, b, .. } => {
                f(*a);
                if !matches!(op, Bin::Inc | Bin::Dec) {
                    f(*b);
                }
            }
            Op::Put { a, b, .. } | Op::Wide { a, b, .. } | Op::Pick { a, b, .. } | Op::Again { a, b, .. } | Op::FloatCmp { a, b, .. } | Op::Vec { a, b, .. } | Op::VecN { a, b, .. } | Op::VecF { a, b, .. } | Op::VecIn { a, b, .. } | Op::Quot { a, by: b, .. } | Op::Bit { a, n: b, .. } => {
                f(*a);
                f(*b);
            }
            Op::Div { hi: a, lo: b, by: c, .. } | Op::Pair { hi: a, lo: b, n: c, .. } | Op::PickIf { t: a, a: b, b: c, .. } | Op::Fused { a, b, c, .. } => {
                f(*a);
                f(*b);
                f(*c);
            }
            Op::Load { m: x, .. } | Op::LoadV { m: x, .. } | Op::LoadA { m: x, .. } => m(x, &mut f),
            Op::Store { m: x, a, .. } | Op::StoreV { m: x, a, .. } | Op::StoreA { m: x, a } | Op::Change { m: x, a, .. } | Op::Fetch { m: x, a, .. } => {
                m(x, &mut f);
                f(*a);
            }
            Op::Swap { m: x, old, new, .. } => {
                m(x, &mut f);
                f(*old);
                f(*new);
            }
            Op::Swap2 { m: x, old, new, .. } => {
                m(x, &mut f);
                old.iter().chain(new).for_each(|v| f(*v));
            }
            Op::Raw { m: x, .. } => {
                if let Some(x) = x {
                    m(x, &mut f);
                }
            }
            Op::Call { a, .. } => a.iter().for_each(|v| f(*v)),
        }
    }

    pub fn gives(&self) -> [Option<Tmp>; 2] {
        match *self {
            Op::Get { d, .. } | Op::Bin { d, .. } | Op::Un { d, .. } | Op::Ext { d, .. } | Op::Put { d, .. } | Op::High { d, .. } | Op::Quot { q: d, .. } | Op::Pair { d, .. } | Op::Bit { d, .. } | Op::Cond { d, .. } | Op::Pick { d, .. } | Op::PickIf { d, .. } => [Some(d), None],
            Op::GetFlags { d } | Op::Load { d, .. } | Op::Fetch { d, .. } | Op::Swap { d, .. } | Op::LoadV { d, .. } | Op::LoadA { d, .. } | Op::Vec { d, .. } | Op::VecN { d, .. } | Op::VecS { d, .. } | Op::ToVec { d, .. } | Op::FromVec { d, .. } | Op::VecOut { d, .. } | Op::Fused { d, .. } => [Some(d), None],
            Op::VecIn { d, .. } | Op::Clock { d } | Op::GetRound { d } | Op::More { d, .. } => [Some(d), None],
            Op::Wide { lo, hi, .. } | Op::Swap2 { lo, hi, .. } => [Some(lo), Some(hi)],
            Op::Div { q, r, .. } => [Some(q), Some(r)],
            Op::Call { d, .. } => [d, None],
            _ => [None, None],
        }
    }

    /// What it does with the flags.
    pub fn flags(&self) -> Fl {
        match *self {
            Op::Bin { f, .. } | Op::Wide { f, .. } | Op::Pair { f, .. } | Op::Change { f, .. } | Op::Fetch { f, .. } | Op::Swap { f, .. } | Op::Raw { flags: f, .. } => f,
            Op::SetFlags { .. } | Op::FloatCmp { .. } | Op::VecF { .. } | Op::Again { .. } => Fl::Set,
            // After a division nothing is promised of them.
            Op::Div { .. } => Fl::Set,
            Op::Carry { .. } | Op::Bit { .. } => Fl::Part,
            Op::Call { flags: true, .. } => Fl::Part,
            _ => Fl::Keep,
        }
    }

    pub fn reads_flags(&self) -> bool {
        match self {
            Op::Bin { op, f, .. } => matches!(op, Bin::Adc | Bin::Sbb | Bin::Rcl | Bin::Rcr) || *f == Fl::Part,
            Op::Change { op, f, .. } => matches!(op, Bin::Adc | Bin::Sbb) || *f == Fl::Part,
            Op::Must { .. } | Op::Cond { .. } | Op::Pick { .. } | Op::Again { .. } | Op::GetFlags { .. } | Op::Carry { .. } | Op::Bit { .. } => true,
            Op::Pair { f, .. } | Op::Raw { flags: f, .. } | Op::Fetch { f, .. } => *f == Fl::Part,
            Op::Call { flags, leaves, .. } => *flags || *leaves,
            _ => false,
        }
    }

    /// Whether it is an access to the memory of the guest.
    pub fn reaches(&self) -> bool {
        matches!(self, Op::Load { .. } | Op::Store { .. } | Op::Change { .. } | Op::Fetch { .. } | Op::Swap { .. } | Op::Swap2 { .. } | Op::LoadV { .. } | Op::LoadA { .. } | Op::StoreV { .. } | Op::StoreA { .. } | Op::Raw { m: Some(_), .. })
    }

    /// Whether the node may refuse it: then the registers of the guest are looked at. Those of vectors only do it if the guest asked to be told of each odd number, and then the flags are not promised.
    pub fn may_fail(&self) -> bool {
        matches!(self, Op::Load { .. } | Op::Store { .. } | Op::Change { .. } | Op::Fetch { .. } | Op::Swap { .. } | Op::Swap2 { .. } | Op::LoadV { .. } | Op::LoadA { .. } | Op::StoreV { .. } | Op::StoreA { .. } | Op::Raw { .. } | Op::Div { .. } | Op::Call { .. } | Op::Must { .. } | Op::MustBe { .. } | Op::Fused { odd: true, .. })
    }

    /// Whether it does something besides giving its value.
    pub fn does_more(&self) -> bool {
        self.flags() != Fl::Keep || matches!(self, Op::At { .. } | Op::Space { .. } | Op::SetMore { .. } | Op::Set { .. } | Op::Load { .. } | Op::Store { .. } | Op::Change { .. } | Op::Fetch { .. } | Op::Swap { .. } | Op::Swap2 { .. } | Op::Fence | Op::LoadV { .. } | Op::LoadA { .. } | Op::StoreV { .. } | Op::StoreA { .. } | Op::Div { .. } | Op::Raw { .. } | Op::Must { .. } | Op::MustBe { .. } | Op::SetRound { .. } | Op::Call { .. } | Op::Vec { .. } | Op::VecN { .. } | Op::VecIn { .. } | Op::VecOut { .. } | Op::Fused { .. })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_known_is_worked_out() {
        let mut b = Build::default();
        let c = |v: u64| Val::C(v);
        assert_eq!(b.bin(Bin::Add, B4, c(0xffff_ffff), c(1)), c(0));
        assert_eq!(b.bin(Bin::Sar, B1, c(0x80), c(3)), c(0xf0));
        assert_eq!(b.bin(Bin::Ror, B4, c(1), c(1)), c(0x8000_0000));
        assert_eq!(b.un(Un::Clz, B4, c(1)), c(31));
        assert_eq!(b.un(Un::Bswap, B4, c(0x1234_5678)), c(0x7856_3412));
        assert_eq!(b.ext(c(0x80), B1, true, true), c(0xffff_ff80));
        assert!(b.ops.is_empty());
        // A register that was given is not asked for again.
        b.set(3, c(7));
        assert_eq!(b.get(3), c(7));
        let x = b.get(4);
        assert_eq!(b.add_n(x, 0), x);
        // One of 32 bits has to be cleaned above.
        assert_ne!(b.bin(Bin::Add, B4, x, c(0)), x);
    }
}
