// Own
//! From the blocks of a region to instructions of the node: which register each thing is in, and where the flags are.
//!
//! The registers of the guest that have a home never leave it. What is in between uses four whole registers and three of vectors, and goes to the state when they do not reach. One pass forward, after one backward that says when each thing
//! is used for the last time and whether somebody can still see the flags.
use super::asm::*;
use super::{FREE, Homes, Map, NOWHERE};
use crate::ir::*;
use crate::state::*;

/// Words outside of the code that every region uses; the jumps of each one come after.
#[repr(u32)]
#[derive(Clone, Copy)]
pub enum Fixed {
    Helper,
    LeaveLink,
    LeaveGo,
    Leave,
    /// Only in a machine: what looks for a page that is not known.
    Slow,
    Count,
}

/// Where the flags of the guest are.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum At {
    /// In those of the node.
    Node,
    /// In the state.
    Slot,
    Both,
    /// Nowhere, for nobody can see them.
    Lost,
}

/// From this place of the code on, until the next one, it is this instruction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Point {
    pub host: u32,
    pub pc: u64,
    pub flags: At,
    /// Nothing of this instruction has been done yet, exactly here.
    pub whole: bool,
}

pub struct Input<'a> {
    pub blocks: &'a mut [Block],
    /// How many temporaries each block has.
    pub tmps: &'a [u32],
    /// Whether the node has BMI1 and BMI2.
    pub bmi: bool,
    /// In a machine, the space of its accesses if they do not say another.
    pub space: u8,
}

/// What an access to the memory of a machine does.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum How {
    Read,
    /// With what this register has.
    Write(Reg),
    WriteV(Reg),
    /// Reads and writes at once.
    Both,
}

/// What is done, out of the way, when the page of an access is not known.
struct Slow {
    here: Label,
    /// Where it is looked for, where it is accessed, and what comes after a write.
    again: Label,
    access: Label,
    after: Label,
    t: Reg,
    how: How,
    what: u32,
    pc: u64,
    flags: At,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Loc {
    No,
    Reg(u8),
    /// The home of this register of the guest.
    Home(u8),
    /// The place in the state of one that has no home.
    Mem(u8),
    Spill(u8),
}

#[derive(Clone, Copy)]
pub(super) struct Info {
    pub loc: Loc,
    pub last: u32,
    /// The register of the guest that it will be put in, when it can be worked out there.
    pub hint: u8,
    /// This register of the guest, without a home, has the same in the state.
    pub also: u8,
}

const NOBODY: u32 = u32::MAX;
pub(super) const V: u8 = 16;
const FREE_V: [u8; 3] = [V + 13, V + 14, V + 15];

/// Writes regions. It keeps its memory from one to the next.
pub struct Lower {
    pub a: Asm,
    pub(super) map: Map,
    pub(super) t: Vec<Info>,
    /// Who is in each register that is free to use.
    pub(super) who: [u32; 32],
    pub(super) lock: u32,
    /// Registers read by the operation of now, homes too.
    pub(super) used: u32,
    spills: u32,
    spills_v: u32,
    alias: Vec<(u8, Tmp)>,
    pub(super) i: u32,
    pub(super) f: At,
    /// Whether the flags are looked at after each operation.
    need: Vec<bool>,
    need_in: Vec<bool>,
    want: Vec<At>,
    labels: Vec<Label>,
    stubs: Vec<(Label, bool, To)>,
    /// The jumps out: their address, and the label of each one.
    pub links: Vec<(u64, Label)>,
    /// Where the number of each jump goes, for the engine to write it.
    pub numbers: Vec<(u32, u32)>,
    /// Where the code of each jump that is not known yet begins.
    pub misses: Vec<u32>,
    pub points: Vec<Point>,
    pub(super) pc: u64,
    pub(super) bmi: bool,
    ends: Vec<Val>,
    /// Whether the memory of the guest is that of a machine, with its own pages.
    pub(super) machine: bool,
    space: u8,
    space_first: u8,
    slows: Vec<Slow>,
    /// The page of the region: in a machine nothing jumps out of it directly.
    page: u64,
    /// The registers for what is in between.
    free: Vec<Reg>,
}

impl Lower {
    pub fn new(homes: Homes, machine: bool) -> Lower {
        assert!(!machine || !homes.flags_in_node, "in a machine each access changes the flags of the node");
        let left = &super::HOMES[homes.whole.len()..];
        assert!(!machine || left.len() >= 2, "the accesses of a machine need two registers more");
        Lower {
            machine,
            space: 0,
            space_first: 0,
            slows: Vec::new(),
            page: 0,
            free: FREE.iter().chain(left).copied().collect(),
            a: Asm::default(),
            map: Map::new(homes),
            t: Vec::new(),
            who: [NOBODY; 32],
            lock: 0,
            used: 0,
            spills: 0,
            spills_v: 0,
            alias: Vec::new(),
            i: 0,
            f: At::Slot,
            need: Vec::new(),
            need_in: Vec::new(),
            want: Vec::new(),
            labels: Vec::new(),
            stubs: Vec::new(),
            links: Vec::new(),
            numbers: Vec::new(),
            misses: Vec::new(),
            points: Vec::new(),
            pc: 0,
            bmi: false,
            ends: Vec::new(),
        }
    }

    /// Where the flags are at the door of every region.
    fn door(&self) -> At {
        if self.map.homes.flags_in_node { At::Node } else { At::Slot }
    }

    /// Leaves them where every region looks for them.
    fn at_door(&mut self) {
        match self.door() {
            _ if !self.map.homes.flags => {}
            At::Slot => self.in_slot(),
            _ => self.in_node(),
        }
    }

    /// Writes the region that begins at the first block. What it leaves is in the public fields.
    pub fn region(&mut self, input: Input) {
        self.a.clear();
        self.links.clear();
        self.numbers.clear();
        self.misses.clear();
        self.points.clear();
        self.stubs.clear();
        self.labels.clear();
        self.bmi = input.bmi;
        self.space_first = input.space;
        self.slows.clear();
        self.page = outside(input.blocks[0].pc) >> 12;
        let blocks = input.blocks;
        for _ in 0..blocks.len() {
            let l = self.a.label();
            self.labels.push(l);
        }
        self.look_at_flags(blocks);
        // What goes in by the door.
        self.f = self.door();
        self.points.push(Point { host: 0, pc: outside(blocks[0].pc), flags: self.f, whole: true });
        self.pc = outside(blocks[0].pc);
        self.who = [NOBODY; 32];
        self.settle(0);
        // One after another, beginning with what comes after when a condition is not so.
        let mut done = vec![false; blocks.len()];
        let mut left = vec![0u32];
        while let Some(b) = left.pop() {
            let mut b = b;
            while !done[b as usize] {
                done[b as usize] = true;
                let next = follow(&blocks[b as usize].end, &done, &mut left);
                self.block(&mut blocks[b as usize], b, input.tmps[b as usize], next);
                match next {
                    Some(n) => b = n,
                    None => break,
                }
            }
        }
        (self.who, self.lock) = ([NOBODY; 32], 0);
        let mut k = 0;
        while k < self.stubs.len() {
            let (l, save, to) = self.stubs[k];
            self.a.put(l);
            self.pc = 0;
            if save { self.save_flags() } else { self.load_flags() }
            self.jump(to);
            k += 1;
        }
        for k in 0..self.links.len() {
            let (to, l) = self.links[k];
            self.a.put(l);
            if self.near(to) {
                self.a.jmp_word(Fixed::Count as u32 + k as u32);
            } else {
                self.a.mov_imm(RCX, to);
                self.by_table();
            }
        }
        for k in 0..self.links.len() {
            self.misses.push(self.a.here());
            self.a.ins(enc(0, 0, 0xc7), 0, Rm::M(Addr::at(RSP, LINK)));
            self.numbers.push((self.a.here(), k as u32));
            self.a.imm32(0);
            self.a.jmp_word(Fixed::LeaveLink as u32);
        }
        for s in std::mem::take(&mut self.slows) {
            self.slow(s);
        }
        self.a.close();
    }

    // ---------------------------------------------------------------- flags

    /// Which blocks want them, and where they will be at the door of each one.
    fn look_at_flags(&mut self, blocks: &[Block]) {
        let n = blocks.len();
        self.need_in.clear();
        // They are needed until something else is known: in a loop that neither reads nor writes them they are kept, for whoever stops it.
        self.need_in.resize(n, self.map.homes.flags);
        loop {
            let mut same = true;
            for b in (0..n).rev() {
                let mut need = self.need_out(&blocks[b].end);
                for op in blocks[b].ops.iter().rev() {
                    need = needs(op, need, self.map.homes.flags);
                }
                if need != self.need_in[b] {
                    self.need_in[b] = need;
                    same = false;
                }
            }
            if same {
                break;
            }
        }
        self.want.clear();
        self.want.resize(n, At::Node);
        // How each block leaves them: `None`, as they came.
        let how: Vec<Option<At>> = blocks
            .iter()
            .map(|b| {
                if matches!(b.end, End::IfBits { .. }) {
                    return Some(At::Slot);
                }
                b.ops.iter().rev().find_map(|op| match op {
                    Op::Call { .. } => Some(At::Slot),
                    _ if op.flags() != Fl::Keep => Some(At::Node),
                    _ if self.breaks(op) => Some(At::Slot),
                    _ => None,
                })
            })
            .collect();
        loop {
            let mut came = vec![0u32; n];
            let mut slot = vec![false; n];
            for b in 0..n {
                let out = how[b].unwrap_or(self.want[b]);
                each(&blocks[b].end, |to| {
                    if let To::Block(t) = to {
                        came[t as usize] += 1;
                        slot[t as usize] |= out != At::Node;
                    }
                });
            }
            let mut same = true;
            for b in 0..n {
                let w = if came[b] == 0 {
                    self.door()
                } else if slot[b] {
                    At::Slot
                } else {
                    At::Node
                };
                // Only downwards, so that it ends.
                if w != self.want[b] && (self.want[b] == At::Node || came[b] == 0) {
                    self.want[b] = w;
                    same = false;
                }
            }
            if same {
                break;
            }
        }
    }

    /// Whether a jump to this address may be direct.
    pub fn near(&self, to: u64) -> bool {
        !self.machine || outside(to) >> 12 == self.page
    }

    /// Whether the instructions that write it will probably destroy the flags of the node. Being wrong only costs a conversion.
    fn breaks(&self, op: &Op) -> bool {
        if self.machine && op.reaches() {
            return true;
        }
        match op {
            Op::Bin { op, size, b, f: Fl::Keep, .. } => match op {
                Bin::Add | Bin::Sub | Bin::Adc | Bin::Sbb => *size < B4 && !matches!(op, Bin::Add),
                Bin::Shl | Bin::Shr | Bin::Sar => !self.bmi || *size < B4,
                Bin::Ror | Bin::Rol => !self.bmi || *size < B4 || b.known().is_none(),
                _ => true,
            },
            Op::Un { op, .. } => !matches!(op, Un::Not | Un::Bswap | Un::Neg),
            Op::Wide { f: Fl::Keep, sign, .. } => *sign || !self.bmi,
            Op::Quot { .. } | Op::PickIf { .. } | Op::Swap2 { .. } => true,
            Op::Pair { f: Fl::Keep, .. } | Op::Change { f: Fl::Keep, .. } | Op::Swap { f: Fl::Keep, .. } => true,
            Op::Fetch { op, f: Fl::Keep, .. } => *op != Locked::Xchg,
            _ => false,
        }
    }

    fn need_out(&self, end: &End) -> bool {
        match end {
            End::If { .. } => true,
            End::Open | End::Jump(_) | End::Leave { .. } | End::Go(To::Out(_)) => self.map.homes.flags,
            End::Go(To::Block(b)) => self.need_in[*b as usize],
            End::IfBits { yes, no, .. } => [yes, no].into_iter().any(|t| match t {
                To::Block(b) => self.need_in[*b as usize],
                To::Out(_) => self.map.homes.flags,
            }),
        }
    }

    /// Here the instruction is left for [`crate::Guest::exact`]; `good` is the jump that goes over it.
    pub(super) fn by_hand(&mut self, good: u32) {
        // An instruction that there is not: `signal.rs` knows.
        self.a.byte(0x0f);
        self.a.byte(0x0b);
        self.a.short_end(good);
    }

    /// Before writing something that destroys them.
    pub(super) fn clobber(&mut self) {
        if self.f == At::Node && self.need[self.i as usize] {
            self.save_flags();
            self.place();
        }
        self.f = if matches!(self.f, At::Slot | At::Both) { At::Slot } else { At::Lost };
    }

    /// Whether something that destroys them would cost.
    pub(super) fn careful(&self) -> bool {
        self.f == At::Node && self.need[self.i as usize]
    }

    /// The operation of now gave them.
    pub(super) fn gave(&mut self) {
        self.f = At::Node;
    }

    pub(super) fn in_node(&mut self) {
        if !matches!(self.f, At::Node | At::Both) {
            self.load_flags();
            self.place();
        }
    }

    pub(super) fn in_slot(&mut self) {
        if self.f == At::Node {
            self.save_flags();
            self.place();
        }
    }

    fn with_ax(&mut self, f: impl FnOnce(&mut Asm)) {
        let busy = self.who[0] != NOBODY || self.lock & 1 != 0;
        if busy {
            self.a.store(Addr::at(RSP, KEEP_AX), RAX);
        }
        f(&mut self.a);
        if busy {
            self.a.load(RAX, Addr::at(RSP, KEEP_AX));
        }
    }

    fn save_flags(&mut self) {
        self.with_ax(|a| {
            a.flags_to_ax();
            a.ins(enc(0, 0, 0x89), RAX, Rm::M(Addr::at(RSP, FLAGS)));
        });
        self.f = At::Both;
    }

    fn load_flags(&mut self) {
        self.with_ax(|a| {
            a.ins(enc(0, 0, 0x8b), RAX, Rm::M(Addr::at(RSP, FLAGS)));
            a.ax_to_flags();
        });
        self.f = At::Both;
    }

    /// Notes that the flags are somewhere else from here on.
    fn place(&mut self) {
        let p = Point { host: self.a.here(), pc: self.pc, flags: self.f, whole: false };
        self.points.push(p);
    }

    // ---------------------------------------------------------------- blocks and jumps

    fn wanted(&self, to: To) -> Option<At> {
        match to {
            To::Out(_) => self.map.homes.flags.then(|| self.door()),
            To::Block(b) => self.need_in[b as usize].then(|| self.want[b as usize]),
        }
    }

    /// Leaves the flags where this block will look for them.
    fn settle(&mut self, b: u32) {
        match self.wanted(To::Block(b)) {
            Some(At::Slot) => self.in_slot(),
            Some(_) => self.in_node(),
            None => {}
        }
    }

    fn label_of(&mut self, to: To) -> Label {
        match to {
            To::Block(b) => self.labels[b as usize],
            To::Out(pc) => {
                if let Some(l) = self.links.iter().find(|l| l.0 == pc) {
                    return l.1;
                }
                let l = self.a.label();
                self.links.push((pc, l));
                l
            }
        }
    }

    fn jump(&mut self, to: To) {
        let l = self.label_of(to);
        self.a.jmp(l);
    }

    /// The label to jump to with a condition: that of the place, or that of some code that puts the flags in their place before.
    fn edge(&mut self, to: To) -> Label {
        let save = match (self.wanted(to), self.f) {
            (Some(At::Slot), At::Node) => true,
            (Some(At::Node), At::Slot) => false,
            _ => return self.label_of(to),
        };
        if let Some(s) = self.stubs.iter().find(|s| s.1 == save && s.2 == to) {
            return s.0;
        }
        let l = self.a.label();
        self.stubs.push((l, save, to));
        l
    }

    /// Goes on at `to`, that may be what comes right after.
    fn go(&mut self, to: To, next: Option<u32>) {
        match self.wanted(to) {
            Some(At::Slot) => self.in_slot(),
            Some(_) => self.in_node(),
            None => {}
        }
        if next.map(To::Block) != Some(to) {
            self.jump(to);
        }
    }

    fn fork(&mut self, cc: u8, yes: To, no: To, next: Option<u32>) {
        if next.map(To::Block) == Some(yes) && yes != no {
            let l = self.edge(no);
            self.a.jcc(cc ^ 1, l);
            self.go(yes, next);
        } else {
            let l = self.edge(yes);
            self.a.jcc(cc, l);
            self.go(no, next);
        }
    }

    fn block(&mut self, block: &mut Block, b: u32, tmps: u32, next: Option<u32>) {
        self.prepare(block, tmps);
        self.f = match self.wanted(To::Block(b)) {
            Some(At::Slot) => At::Slot,
            Some(_) => At::Node,
            None => At::Lost,
        };
        self.a.put(self.labels[b as usize]);
        self.pc = outside(block.pc);
        self.who = [NOBODY; 32];
        self.spills = 0;
        self.spills_v = 0;
        self.alias.clear();
        self.place();
        for (i, op) in block.ops.iter().enumerate() {
            self.i = i as u32;
            self.lock = 0;
            self.used = 0;
            self.op(op);
            self.after(op);
        }
        self.i = block.ops.len() as u32;
        self.lock = 0;
        self.used = 0;
        match block.end {
            End::Open => unreachable!("a block without an end"),
            End::Go(to) => self.go(to, next),
            End::If { cc, yes, no } => {
                self.in_node();
                self.fork(cc, yes, no, next);
            }
            End::IfBits { size, a, bits, zero, yes, no } => {
                let rm = self.rm(a);
                self.clobber();
                let cc = self.bits(size, rm, bits, zero);
                self.fork(cc, yes, no, next);
            }
            End::Jump(to) => self.go_by_table(to),
            End::Leave { why, pc, n } => {
                self.a.mov_imm(RAX, pc);
                self.a.store(Addr::at(RSP, PC), RAX);
                self.put32(WHY, why as u32);
                self.put32(N, n);
                self.at_door();
                self.a.jmp_word(Fixed::Leave as u32);
            }
        }
    }

    pub(super) fn put32(&mut self, field: i32, v: u32) {
        self.a.ins(enc(0, 0, 0xc7), 0, Rm::M(Addr::at(RSP, field)));
        self.a.imm32(v);
    }

    /// Looks for the address in the table of the thread. Nothing of it touches the flags.
    fn go_by_table(&mut self, to: Val) {
        self.into(RCX, to);
        self.at_door();
        self.by_table();
    }

    fn by_table(&mut self) {
        let a = &mut self.a;
        a.store(Addr::at(RSP, PC), RCX);
        if self.machine {
            // The table is of the way in which the processor is. The flags are in the state.
            a.mov32(RDX, RCX);
            if self.map.homes.shift != 0 {
                a.shift_imm(5, B4, Rm::R(RDX), self.map.homes.shift);
            }
            a.alu_imm(4, B4, Rm::R(RDX), WAY as i32 - 1);
            a.shift_imm(4, B4, Rm::R(RDX), 4);
            a.alu(0, B8, RDX, Rm::M(Addr::at(RSP, WAYS)));
            a.alu(7, B8, RCX, Rm::M(Addr::at(RDX, 0)));
            let hit = a.short(0x74);
            a.jmp_word(Fixed::LeaveGo as u32);
            a.short_end(hit);
            a.jmp_rm(Rm::M(Addr::at(RDX, 8)));
            return;
        }
        if self.map.homes.shift != 0 {
            a.mov32(RDX, RCX);
            a.shift_imm(5, 2, Rm::R(RDX), self.map.homes.shift);
            a.ins(enc(0, 1, 0xb7), RDX, Rm::R(RDX));
        } else {
            a.ins(enc(0, 1, 0xb7), RDX, Rm::R(RCX));
        }
        let t = |disp| Addr { base: Some(RSP), index: Some(RDX), scale: 3, disp };
        a.load(RAX, t(TAGS));
        a.lea(true, RCX, Addr { base: Some(RCX), index: Some(RAX), scale: 0, disp: 0 });
        let hit = a.short(0xe3);
        a.jmp_word(Fixed::LeaveGo as u32);
        a.short_end(hit);
        a.jmp_rm(Rm::M(t(HOSTS)));
    }

    /// Takes out what nobody uses, and notes the last use of each thing and what can be worked out in its home.
    fn prepare(&mut self, block: &mut Block, tmps: u32) {
        let ops = &mut block.ops;
        let mut need = self.need_out(&block.end);
        self.need.clear();
        self.need.resize(ops.len() + 1, need);
        self.t.clear();
        self.t.resize(tmps as usize, Info { loc: Loc::No, last: NOBODY, hint: NOWHERE, also: NOWHERE });
        self.ends.clear();
        match block.end {
            End::IfBits { a, .. } | End::Jump(a) => self.ends.push(a),
            _ => {}
        }
        let last = |t: &mut Vec<Info>, v: Val, i: u32| {
            if let Val::T(x) = v
                && t[x as usize].last == NOBODY
            {
                t[x as usize].last = i;
            }
        };
        for v in &self.ends {
            last(&mut self.t, *v, ops.len() as u32);
        }
        // Whether something that may fail comes later in the same instruction: then nothing goes home early. By register: what will be put in it.
        let (mut later, mut turn) = ([(NOBODY, 0u32); 128], 0);
        for i in (0..ops.len()).rev() {
            self.need[i] = need;
            if !need {
                match &mut ops[i] {
                    Op::Bin { f, .. } | Op::Wide { f, .. } | Op::Pair { f, .. } | Op::Change { f, .. } | Op::Fetch { f, .. } | Op::Swap { f, .. } => *f = Fl::Keep,
                    op @ (Op::SetFlags { .. } | Op::FloatCmp { .. } | Op::Again { .. } | Op::Carry { .. }) => *op = Op::Nothing,
                    _ => {}
                }
            }
            let used = ops[i].gives().iter().flatten().any(|d| self.t[*d as usize].last != NOBODY);
            if !used && (!ops[i].does_more() || matches!(ops[i], Op::Bit { .. }) && !need) {
                ops[i] = Op::Nothing;
                continue;
            }
            need = needs(&ops[i], need, self.map.homes.flags);
            for d in ops[i].gives().iter().flatten() {
                let info = &mut self.t[*d as usize];
                if info.last == NOBODY {
                    info.last = i as u32;
                }
                // One that may be wrong after it was written does not go home either.
                if info.hint != NOWHERE && (later[info.hint as usize] != (*d, turn) || matches!(ops[i], Op::Fused { odd: true, .. })) {
                    info.hint = NOWHERE;
                }
            }
            match ops[i] {
                Op::At { .. } => turn += 1,
                Op::Get { g, .. } => later[g as usize].0 = NOBODY,
                Op::Set { g, a: Val::T(x) } => {
                    later[g as usize] = (x, turn);
                    self.t[x as usize].hint = g;
                }
                Op::Set { g, .. } => later[g as usize].0 = NOBODY,
                _ if ops[i].may_fail() => turn += 1,
                _ => {}
            }
            let t = &mut self.t;
            ops[i].uses(|v| last(t, v, i as u32));
        }
    }

    // ---------------------------------------------------------------- registers

    fn live(&self, x: Tmp) -> bool {
        self.t[x as usize].last > self.i
    }

    fn after(&mut self, op: &Op) {
        let i = self.i;
        let end = |s: &mut Self, x: Tmp| {
            let info = s.t[x as usize];
            if info.last <= i {
                match info.loc {
                    Loc::Reg(r) if s.who[r as usize] == x => s.who[r as usize] = NOBODY,
                    Loc::Spill(k) => {
                        if k >= 32 {
                            s.spills_v &= !(1 << (k - 32))
                        } else {
                            s.spills &= !(1 << k)
                        }
                    }
                    _ => {}
                }
                s.t[x as usize].loc = Loc::No;
            }
        };
        op.uses(|v| {
            if let Val::T(x) = v {
                end(self, x);
            }
        });
        for d in op.gives().into_iter().flatten() {
            end(self, d);
        }
    }

    fn slot(k: u8) -> Addr {
        if k >= 32 { Addr::at(RSP, SPILL_V + (k as i32 - 32) * 16) } else { Addr::at(RSP, SPILL + k as i32 * 8) }
    }

    /// Takes whoever is there to the state.
    fn evict(&mut self, r: u8) {
        let x = self.who[r as usize];
        if x == NOBODY {
            return;
        }
        self.who[r as usize] = NOBODY;
        let info = &mut self.t[x as usize];
        if info.also != NOWHERE {
            info.loc = Loc::Mem(info.also);
            return;
        }
        let k = if r >= V {
            let k = self.spills_v.trailing_ones() as u8;
            self.spills_v |= 1 << k;
            k + 32
        } else {
            let k = self.spills.trailing_ones() as u8;
            self.spills |= 1 << k;
            k
        };
        assert!(k & 31 < SPILLS as u8, "too many things at once");
        self.t[x as usize].loc = Loc::Spill(k);
        let at = Self::slot(k);
        if r >= V { self.a.movaps_store(at, r - V) } else { self.a.store(at, r) }
    }

    /// A register for something new. It is of the operation of now until it ends.
    pub(super) fn fresh(&mut self, vector: bool) -> Reg {
        let list: &[u8] = if vector { &FREE_V } else { &self.free };
        let mut all = [0; 16];
        let all = &mut all[..list.len()];
        all.copy_from_slice(list);
        let free = all.iter().copied().find(|r| self.lock >> r & 1 == 0 && self.who[*r as usize] == NOBODY);
        let r = free.unwrap_or_else(|| {
            let r = all.iter().copied().filter(|r| self.lock >> r & 1 == 0).max_by_key(|r| self.t[self.who[*r as usize] as usize].last).expect("an operation with too many operands");
            self.evict(r);
            r
        });
        self.lock |= 1 << r;
        self.used |= 1 << r;
        if vector { r - V } else { r }
    }

    /// Of all those of the operation of now, only this one is still in use.
    pub(super) fn only(&mut self, r: u8) {
        self.lock = 1 << r;
    }

    /// This register and no other. Whoever was there goes somewhere else.
    pub(super) fn take(&mut self, r: Reg) {
        if self.who[r as usize] != NOBODY {
            debug_assert!(self.lock >> r & 1 == 0, "it is in use");
            let x = self.who[r as usize];
            let to = self.free.iter().copied().find(|o| *o != r && self.lock >> o & 1 == 0 && self.who[*o as usize] == NOBODY);
            if let (Some(to), true) = (to, self.t[x as usize].also == NOWHERE) {
                self.a.mov(to, r);
                self.who[to as usize] = x;
                self.who[r as usize] = NOBODY;
                self.t[x as usize].loc = Loc::Reg(to);
            } else {
                self.evict(r);
            }
        }
        self.lock |= 1 << r;
        self.used |= 1 << r;
    }

    /// The same with this inside, to be destroyed.
    pub(super) fn into(&mut self, r: Reg, v: Val) {
        if let Val::T(x) = v
            && self.who[r as usize] == x
            && !self.live(x)
        {
            self.lock |= 1 << r;
            self.used |= 1 << r;
            return;
        }
        self.take(r);
        self.copy(r, v);
    }

    /// `d = v`, for whole registers. The flags stay.
    pub(super) fn copy(&mut self, d: Reg, v: Val) {
        match v {
            Val::C(c) => self.a.mov_imm(d, c),
            Val::T(x) => match self.t[x as usize].loc {
                Loc::Reg(r) => self.a.mov(d, r),
                Loc::Home(g) => self.a.mov(d, self.map.home[g as usize]),
                Loc::Mem(g) => self.a.load(d, Addr::at(RSP, of(g))),
                Loc::Spill(k) => self.a.load(d, Self::slot(k)),
                Loc::No => panic!("something that was not given: {x}"),
            },
        }
    }

    pub(super) fn copy_v(&mut self, d: Reg, v: Val) {
        let Val::T(x) = v else { panic!("a number is not a vector") };
        match self.t[x as usize].loc {
            Loc::Reg(r) => self.a.movaps(d, r - V),
            Loc::Home(g) => self.a.movaps(d, self.map.home[g as usize] - V),
            Loc::Mem(g) => self.a.movaps_load(d, Addr::at(RSP, of(g))),
            Loc::Spill(k) => self.a.movaps_load(d, Self::slot(k)),
            Loc::No => panic!("something that was not given: {x}"),
        }
    }

    fn see(&mut self, r: u8) {
        self.used |= 1 << r;
        if self.who[r as usize] != NOBODY {
            self.lock |= 1 << r;
        }
    }

    /// In a register, that is only to be read.
    pub(super) fn reg(&mut self, v: Val) -> Reg {
        let Val::T(x) = v else {
            let r = self.fresh(false);
            self.copy(r, v);
            return r;
        };
        match self.t[x as usize].loc {
            Loc::Reg(r) => {
                self.see(r);
                r
            }
            Loc::Home(g) => {
                let r = self.map.home[g as usize];
                self.used |= 1 << r;
                r
            }
            loc => {
                let r = self.fresh(false);
                self.copy(r, v);
                self.moved(x, loc, r);
                r
            }
        }
    }

    fn moved(&mut self, x: Tmp, from: Loc, r: u8) {
        match from {
            Loc::Mem(g) => self.t[x as usize].also = g,
            Loc::Spill(k) if k >= 32 => self.spills_v &= !(1 << (k - 32)),
            Loc::Spill(k) => self.spills &= !(1 << k),
            _ => {}
        }
        self.t[x as usize].loc = Loc::Reg(r);
        self.who[r as usize] = x;
    }

    pub(super) fn reg_v(&mut self, v: Val) -> Reg {
        let Val::T(x) = v else { panic!("a number is not a vector") };
        match self.t[x as usize].loc {
            Loc::Reg(r) => {
                self.see(r);
                r - V
            }
            Loc::Home(g) => {
                let r = self.map.home[g as usize];
                self.used |= 1 << r;
                r - V
            }
            loc => {
                let r = self.fresh(true);
                self.copy_v(r, v);
                self.moved(x, loc, r + V);
                r
            }
        }
    }

    /// Where it is, register or memory. A number goes to a register.
    pub(super) fn rm(&mut self, v: Val) -> Rm {
        if let Val::T(x) = v {
            match self.t[x as usize].loc {
                Loc::Mem(g) => return Rm::M(Addr::at(RSP, of(g))),
                Loc::Spill(k) => return Rm::M(Self::slot(k)),
                _ => {}
            }
        }
        Rm::R(self.reg(v))
    }

    pub(super) fn rm_v(&mut self, v: Val) -> Rm {
        if let Val::T(x) = v {
            match self.t[x as usize].loc {
                Loc::Mem(g) => return Rm::M(Addr::at(RSP, of(g))),
                Loc::Spill(k) => return Rm::M(Self::slot(k)),
                _ => {}
            }
        }
        Rm::R(self.reg_v(v))
    }

    pub(super) fn addr(&mut self, m: &Mem) -> Addr {
        let far = |disp: i64| i32::try_from(disp).ok();
        let (base, index, add) = match (m.base, m.index) {
            (Val::C(b), Val::C(i)) => {
                let whole = b.wrapping_add(i << m.scale).wrapping_add(m.disp as i64 as u64);
                return match far(whole as i64) {
                    Some(disp) => Addr { base: None, index: None, scale: 0, disp },
                    None => Addr::at(self.reg(Val::C(whole)), 0),
                };
            }
            (Val::C(b), i) => (None, Some(i), b),
            (b, Val::C(i)) => (Some(b), None, i << m.scale),
            (b, i) => (Some(b), Some(i), 0),
        };
        let disp = far((m.disp as i64).wrapping_add(add as i64));
        let index = index.map(|i| self.reg(i));
        match (base, disp) {
            (Some(b), Some(disp)) => Addr { base: Some(self.reg(b)), index, scale: m.scale, disp },
            (None, Some(disp)) => Addr { base: None, index, scale: m.scale, disp },
            (None, None) => {
                let r = self.reg(Val::C(add.wrapping_add(m.disp as i64 as u64)));
                Addr { base: Some(r), index, scale: m.scale, disp: 0 }
            }
            (Some(b), None) => {
                // A number that does not fit: it goes with the base.
                let r = self.fresh(false);
                self.a.mov_imm(r, add.wrapping_add(m.disp as i64 as u64));
                let b = self.reg(b);
                self.a.lea(true, r, Addr { base: Some(r), index: Some(b), scale: 0, disp: 0 });
                Addr { base: Some(r), index, scale: m.scale, disp: 0 }
            }
        }
    }

    /// The accesses that follow in this instruction are in this space.
    pub(super) fn in_space(&mut self, n: u8) {
        self.space = n & 7;
    }

    /// Where the memory of the guest is in this process. In a machine, its page is looked for in the table of the thread; what is not there is done apart, by [`Lower::slow`]. The flags of the node are lost.
    ///
    /// Between this and the access itself nothing may be put in a register but by instructions that do no harm if they are done twice; what is written has to be in its register before.
    pub(super) fn reach(&mut self, m: &Mem, size: Size, how: How) -> Addr {
        let before = self.lock;
        let at = self.addr(m);
        if !self.machine {
            return at;
        }
        self.clobber();
        let t = self.fresh(false);
        self.a.lea(true, t, at);
        self.lock = before | 1 << t;
        if let How::Write(r) = how {
            self.lock |= 1 << r;
        }
        let (i, p) = (self.fresh(false), self.fresh(false));
        let [here, again, access, after] = [(); 4].map(|()| self.a.label());
        self.a.put(again);
        self.a.mov(i, t);
        self.a.shift_imm(5, B8, Rm::R(i), 12 - ENTRY_BITS);
        self.a.alu_imm(4, B4, Rm::R(i), (PAGES as i32 - 1) << ENTRY_BITS);
        self.a.alu(0, B8, i, Rm::M(Addr::at(RSP, TABLES + self.space as i32 * 8)));
        // The page of its last byte: one that crosses to another page is not equal.
        self.a.lea(true, p, Addr::at(t, (1 << size) - 1));
        self.a.alu_imm(4, B8, Rm::R(p), -4096);
        self.a.alu(7, B8, p, Rm::M(Addr::at(i, if how == How::Read { 0 } else { 8 })));
        self.a.jcc(cc::NE, here);
        self.a.alu(0, B8, t, Rm::M(Addr::at(i, 16)));
        self.a.put(access);
        self.lock &= !(1 << i | 1 << p);
        let what = size as u32 | ((how != How::Read) as u32 * WRITES) | ((how == How::Both) as u32 * AT_ONCE) | (self.space as u32) << 8;
        self.slows.push(Slow { here, again, access, after, t, how, what, pc: self.pc, flags: self.f });
        Addr::at(t, 0)
    }

    /// Right after an access that only writes.
    pub(super) fn wrote(&mut self) {
        if self.machine
            && let Some(s) = self.slows.last()
        {
            self.a.put(s.after);
        }
    }

    fn slow(&mut self, s: Slow) {
        self.a.put(s.here);
        self.points.push(Point { host: self.a.here(), pc: s.pc, flags: s.flags, whole: false });
        let bounce = Addr::at(RSP, BOUNCE);
        self.a.store(Addr::at(RSP, ADDRESS), s.t);
        self.put32(ACCESS, s.what);
        match s.how {
            How::Write(r) => self.a.store(bounce, r),
            How::WriteV(r) => self.a.movaps_store(bounce, r),
            _ => {}
        }
        // call [word]
        self.a.buf.extend_from_slice(&[0xff, 0x15]);
        let at = self.a.here();
        self.a.words.push((at, Fixed::Slow as u32));
        self.a.imm32(0);
        // Either the page is known now, or the access is done.
        self.a.alu_imm(7, B4, Rm::M(Addr::at(RSP, DID)), 0);
        self.a.jcc(cc::E, s.again);
        match s.how {
            How::Read => {
                self.a.lea(true, s.t, bounce);
                self.a.jmp(s.access);
            }
            How::Write(_) | How::WriteV(_) => self.a.jmp(s.after),
            How::Both => self.a.jmp(s.again),
        }
    }

    /// Whether what is worked out for `d` can go straight to its home, without `avoid`.
    fn home_for(&mut self, d: Tmp, avoid: u32) -> Option<u8> {
        let g = self.t[d as usize].hint;
        if g == NOWHERE {
            return None;
        }
        let r = self.map.home[g as usize];
        if r == NOWHERE || avoid >> r & 1 != 0 {
            return None;
        }
        // Somebody that is still needed has what was there.
        if self.alias.iter().any(|(h, x)| *h == g && self.t[*x as usize].loc == Loc::Home(g) && self.live(*x)) {
            return None;
        }
        Some(g)
    }

    fn own(&mut self, d: Tmp, r: u8) {
        let old = self.who[r as usize];
        if old != NOBODY && old != d {
            debug_assert!(!self.live(old));
            self.t[old as usize].loc = Loc::No;
        }
        self.who[r as usize] = d;
        self.t[d as usize].loc = Loc::Reg(r);
        self.lock |= 1 << r;
        self.used |= 1 << r;
    }

    /// The register `r`, that was taken, has now the value of `d`.
    pub(super) fn is_in(&mut self, d: Tmp, r: Reg) {
        self.own(d, r);
    }

    fn at_home(&mut self, d: Tmp, g: u8) -> u8 {
        self.t[d as usize].loc = Loc::Home(g);
        self.alias.push((g, d));
        let r = self.map.home[g as usize];
        self.used |= 1 << r;
        r
    }

    /// Where to write `d`, that is given all at once: no operand is in it.
    pub(super) fn give(&mut self, d: Tmp) -> Reg {
        if let Some(g) = self.home_for(d, self.used) {
            return self.at_home(d, g);
        }
        let r = self.fresh(false);
        self.own(d, r);
        r
    }

    /// The same, when it may be one of the operands: it is written by the last instruction, that reads them.
    pub(super) fn new_over(&mut self, d: Tmp) -> Reg {
        if let Some(g) = self.home_for(d, 0) {
            return self.at_home(d, g);
        }
        let r = self.fresh(false);
        self.own(d, r);
        r
    }

    pub(super) fn new_v(&mut self, d: Tmp) -> Reg {
        if let Some(g) = self.home_for(d, self.used) {
            return self.at_home(d, g) - V;
        }
        let r = self.fresh(true);
        self.own(d, r + V);
        r
    }

    /// Where to write `d = a op ...`, with `a` already in it. The other operands have to have been looked for before.
    pub(super) fn start(&mut self, d: Tmp, a: Val) -> Reg {
        self.start_any(d, a, false)
    }
    pub(super) fn start_v(&mut self, d: Tmp, a: Val) -> Reg {
        self.start_any(d, a, true) - V
    }

    fn start_any(&mut self, d: Tmp, a: Val, vector: bool) -> u8 {
        let at = match a {
            Val::T(x) => match self.t[x as usize].loc {
                Loc::Reg(r) => r,
                Loc::Home(g) => self.map.home[g as usize],
                _ => NOWHERE,
            },
            _ => NOWHERE,
        };
        // Its own home is no obstacle if it is `a` that is there.
        let avoid = if at == NOWHERE { self.used } else { self.used & !(1 << at) };
        let home = self.home_for(d, avoid);
        if let Some(g) = home {
            let r = self.map.home[g as usize];
            if r != at {
                if vector { self.copy_v(r - V, a) } else { self.copy(r, a) }
            }
            return self.at_home(d, g);
        }
        if let Val::T(x) = a
            && let Loc::Reg(r) = self.t[x as usize].loc
            && !self.live(x)
        {
            self.own(d, r);
            return r;
        }
        let r = self.fresh(vector);
        if vector {
            self.copy_v(r, a);
            self.own(d, r + V);
            r + V
        } else {
            self.copy(r, a);
            self.own(d, r);
            r
        }
    }

    // ---------------------------------------------------------------- the registers of the guest

    pub(super) fn begin(&mut self, pc: u64) {
        self.pc = pc;
        self.space = self.space_first;
        let p = Point { host: self.a.here(), pc, flags: self.f, whole: true };
        self.points.push(p);
    }

    pub(super) fn get(&mut self, d: Tmp, g: u8) {
        let loc = if self.map.home[g as usize] == NOWHERE { Loc::Mem(g) } else { Loc::Home(g) };
        self.t[d as usize].loc = loc;
        self.alias.push((g, d));
    }

    /// Those that count on what `g` has and will still be looked at take it somewhere else.
    fn rescue(&mut self, g: u8) {
        let mut k = 0;
        while k < self.alias.len() {
            let (h, x) = self.alias[k];
            if h != g {
                k += 1;
                continue;
            }
            self.alias.swap_remove(k);
            let info = self.t[x as usize];
            if info.also == g {
                self.t[x as usize].also = NOWHERE;
            }
            if matches!(info.loc, Loc::Home(h) | Loc::Mem(h) if h == g) && self.live(x) {
                if is_vector(g) {
                    let r = self.fresh(true);
                    self.copy_v(r, Val::T(x));
                    self.own(x, r + V);
                } else {
                    let r = self.fresh(false);
                    self.copy(r, Val::T(x));
                    self.own(x, r);
                }
            }
        }
    }

    pub(super) fn set(&mut self, g: u8, v: Val) {
        let home = self.map.home[g as usize];
        if let Val::T(x) = v
            && self.t[x as usize].loc == Loc::Home(g)
        {
            return;
        }
        let vector = is_vector(g);
        // The value may itself be what is in the way.
        if let Val::T(x) = v
            && matches!(self.t[x as usize].loc, Loc::Mem(h) if h == g)
        {
            return;
        }
        self.rescue(g);
        if home == NOWHERE {
            let at = Addr::at(RSP, of(g));
            match v {
                Val::C(c) if c as i32 as i64 as u64 == c => self.a.store_imm(at, c as i32),
                _ if vector => {
                    let r = self.reg_v(v);
                    self.a.movaps_store(at, r);
                }
                _ => {
                    let r = self.reg(v);
                    self.a.store(at, r);
                }
            }
            if let Val::T(x) = v
                && self.live(x)
                && matches!(self.t[x as usize].loc, Loc::Reg(_))
                && self.t[x as usize].also == NOWHERE
            {
                self.t[x as usize].also = g;
                self.alias.push((g, x));
            }
            return;
        }
        if vector { self.copy_v(home - V, v) } else { self.copy(home, v) }
        if let Val::T(x) = v
            && self.live(x)
        {
            // From now on it is at home, and its register is free.
            match self.t[x as usize].loc {
                Loc::Reg(r) => self.who[r as usize] = NOBODY,
                Loc::Spill(k) if k >= 32 => self.spills_v &= !(1 << (k - 32)),
                Loc::Spill(k) => self.spills &= !(1 << k),
                _ => return,
            }
            self.at_home(x, g);
        }
    }

    /// Before a function of ours: all that will be looked at later goes to the state, and nothing counts on the registers of the guest.
    pub(super) fn empty(&mut self) {
        for k in 0..self.alias.len() {
            let (g, x) = self.alias[k];
            if self.t[x as usize].also == g {
                self.t[x as usize].also = NOWHERE;
            }
        }
        for k in 0..self.alias.len() {
            let (g, x) = self.alias[k];
            if matches!(self.t[x as usize].loc, Loc::Home(h) | Loc::Mem(h) if h == g) && self.live(x) {
                self.lock = 0;
                if is_vector(g) {
                    let r = self.fresh(true);
                    self.copy_v(r, Val::T(x));
                    self.own(x, r + V);
                } else {
                    let r = self.fresh(false);
                    self.copy(r, Val::T(x));
                    self.own(x, r);
                }
            }
        }
        self.alias.clear();
        self.lock = 0;
        for k in 0..self.free.len() + FREE_V.len() {
            let r = self.free.get(k).copied().unwrap_or_else(|| FREE_V[k - self.free.len()]);
            let x = self.who[r as usize];
            if x != NOBODY {
                if self.live(x) { self.evict(r) } else { self.who[r as usize] = NOBODY }
            }
        }
    }
}

/// `guest`: whether the guest has them, so that whoever sees a fault or a function of ours may look at them.
fn needs(op: &Op, after: bool, guest: bool) -> bool {
    if !guest {
        let reads = if let Op::Call { flags, .. } = op { *flags } else { op.reads_flags() };
        return reads || after && op.flags() != Fl::Set;
    }
    match op.flags() {
        // Not looked at before, unless it may fail or reads them.
        Fl::Set => op.may_fail() || op.reads_flags(),
        Fl::Part => after || op.may_fail() || matches!(op, Op::Call { .. }),
        Fl::Keep => after || op.may_fail() || op.reads_flags(),
    }
}

fn each(end: &End, mut f: impl FnMut(To)) {
    match end {
        End::Go(to) => f(*to),
        End::If { yes, no, .. } | End::IfBits { yes, no, .. } => {
            f(*yes);
            f(*no);
        }
        _ => {}
    }
}

/// The block to write after this one; the others that it goes to are left for later.
fn follow(end: &End, done: &[bool], left: &mut Vec<u32>) -> Option<u32> {
    let mut next = None;
    each(end, |to| {
        if let To::Block(b) = to
            && !done[b as usize]
            && let Some(n) = next.replace(b)
        {
            left.push(n);
        }
    });
    next
}
