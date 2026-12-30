// Spec: docs/engine-specs/gdb.md
// Public: Documentation/virt/kvm/api.rst of Linux (KVM_SET_GUEST_DEBUG, KVM_TRANSLATE); Intel SDM volume 3, "Debug, Branch Profile, TSC..." (DR6 and DR7)
//! What a debugger needs of the processors: to do one instruction, and to stop at a place or when something is touched. While nobody debugs, none of it is asked of the kernel.
//!
//! A breakpoint of program is a byte that is put in the memory of the guest (`int3`), and whoever reads the memory for a person is given the one that was there. It is of a place in the memory, and not of an address:
//! the tables of the guest may change later, and it is taken away from where it was put.
//! What the guest or a device writes over one stays. Known: if what they write there is that same byte, it is taken for ours, and it goes away with the breakpoint.
//!
//! Several processors may stop at once, and each one tells it: when [`Vm::stop`] comes back, all of them have. One that is at a breakpoint stops there again if it goes on, so only those of a step and of what was touched
//! have to be kept by whoever tells them one by one.
use crate::cpu::Cpu;
use crate::vm::{Event, Shared, Vm};
use crate::{lock, refused};
use kvm_bindings::*;
use kvm_ioctls::VcpuFd;
use oxhive_engine_base::{Memory, Refused, Space};
use std::time::{Duration, Instant};

/// What one processor does when the machine goes on.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Move {
    Stay,
    Go,
    /// One instruction. It may never end: one that halts waits for its interrupt. One that goes to a handler (a page that is not there, say) is told when the handler has ended, after the instruction is done, or one or two of
    /// those that come next: the kernel says nothing of the handler. Who wants to be in it puts a breakpoint there.
    Step,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    /// A byte in the memory: as many as one wants.
    Program,
    /// Those that the processor looks for by itself are four in all.
    Run,
    Write,
    /// To read or to write. A processor of a PC has none for reading alone.
    Access,
}

/// Why a processor stopped for a debugger. The addresses are linear: with the beginning of the segment.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Why {
    Step,
    /// The instruction there has not been done.
    Program(u64),
    Run(u64),
    /// Done already, by the instruction before.
    Wrote(u64),
    Touched(u64),
}

/// Why a breakpoint was not put.
#[derive(Clone, PartialEq, Debug)]
pub enum NotPut {
    /// The four that there are have been given.
    Full,
    /// It cannot watch that length, or that address with it.
    Shape,
    /// There is no memory there that can be written, as that processor sees it.
    Nowhere,
    Failed(Refused),
}

const INT3: u8 = 0xcc;
/// How many the processor has.
pub const PLACES: usize = 4;
/// How long the others wait for one that has to do alone the instruction that is under a breakpoint. One that halts has done it by then.
const ALONE: Duration = Duration::from_millis(100);

struct Program {
    at: u64,
    len: u64,
    space: Space,
    place: u64,
    /// The memory where it was put, wherever the board shows it later.
    memory: Memory,
    was: u8,
}

#[derive(Clone, Copy, PartialEq)]
struct Hard {
    kind: Kind,
    at: u64,
    len: u64,
}

#[derive(Default)]
pub(crate) struct Breaks {
    program: Vec<Program>,
    hard: Vec<Hard>,
    /// The bytes of the guest are in their places, for whoever copies the memory.
    lifted: bool,
    /// And in this one, while a processor does alone what is there.
    over: Option<(Space, u64)>,
}

impl Breaks {
    fn is_there(&self, space: Space, place: u64) -> bool {
        !self.lifted && self.over != Some((space, place)) && self.program.iter().any(|p| (p.space, p.place) == (space, place))
    }
    /// The bytes of the guest in their places, or ours again, of those that `of` says. What is there when ours come is of the guest, whoever wrote it meanwhile.
    fn show(&mut self, guest: bool, of: impl Fn(&Program) -> bool) {
        if guest {
            self.program.iter().filter(|p| of(p)).for_each(Program::take_out);
            return;
        }
        for n in 0..self.program.len() {
            if !of(&self.program[n]) {
                continue;
            }
            let its = |p: &Program| (p.space, p.place);
            let place = its(&self.program[n]);
            // Two addresses may be the same place, and it is read before the first one is there.
            let was = self.program[..n].iter().find(|p| its(p) == place).map(|p| p.was);
            let p = &mut self.program[n];
            match was {
                Some(was) => p.was = was,
                None => {
                    let mut is = [p.was];
                    let _ = p.memory.read(p.place, &mut is);
                    p.was = is[0];
                    let _ = p.memory.write(p.place, &[INT3]);
                }
            }
        }
    }
    /// What has to be asked of the kernel for a processor that does this.
    fn asks(&self, how: Move, alone: bool) -> kvm_guest_debug {
        let mut d = kvm_guest_debug::default();
        // Also for a step: the `int3` of the guest comes here first and is given to it. A Xeon 6975P-C that goes to its handler by itself forgets the step, and the guest runs on.
        if !self.program.is_empty() || how == Move::Step {
            d.control |= KVM_GUESTDBG_USE_SW_BP;
        }
        if !self.hard.is_empty() {
            d.control |= KVM_GUESTDBG_USE_HW_BP;
            // The bit that is always one, and to be told exactly where.
            let mut control = 1u64 << 10 | 1 << 9;
            for (n, h) in self.hard.iter().enumerate() {
                let what = match h.kind {
                    Kind::Write => 1,
                    Kind::Access => 3,
                    _ => 0u64,
                };
                let len = match h.len {
                    2 => 1,
                    4 => 3,
                    8 => 2,
                    _ => 0u64,
                };
                control |= 2 << (2 * n) | (what | len << 2) << (16 + 4 * n);
                d.arch.debugreg[n] = h.at;
            }
            d.arch.debugreg[7] = control;
        }
        if how == Move::Step {
            d.control |= KVM_GUESTDBG_SINGLESTEP | if alone { KVM_GUESTDBG_BLOCKIRQ } else { 0 };
        }
        if d.control != 0 {
            d.control |= KVM_GUESTDBG_ENABLE;
        }
        d
    }
}

/// What the kernel was asked for one processor. Only its own thread changes it.
#[derive(Default)]
pub(crate) struct Asked(kvm_guest_debug);

/// `None`: that was not of the debugger but of the guest, and it has been given to it.
pub(crate) fn came(shared: &Shared, cpu: &VcpuFd, asked: &Asked, exception: u32, pc: u64, dr6: u64) -> Result<Option<Why>, Refused> {
    const BREAKPOINT: u32 = 3;
    const ONE_STEP: u64 = 1 << 14;
    let given = |bit: u32| {
        let mut d = asked.0;
        d.control |= KVM_GUESTDBG_ENABLE | bit;
        cpu.set_guest_debug(&d).map_err(refused("it does not give the guest its own breakpoint"))?;
        // Asked for once: with the next one it would be given again.
        cpu.set_guest_debug(&asked.0).map_err(refused("what a debugger asks of it"))?;
        Ok(None)
    };
    let breaks = lock(&shared.breaks);
    if exception == BREAKPOINT {
        return match place(shared, cpu, pc)? {
            Some((space, at)) if breaks.is_there(space, at) => Ok(Some(Why::Program(pc))),
            _ => given(KVM_GUESTDBG_INJECT_BP),
        };
    }
    if asked.0.control & KVM_GUESTDBG_USE_HW_BP != 0
        && let Some(h) = breaks.hard.iter().enumerate().find(|(n, _)| dr6 >> n & 1 == 1).map(|(_, h)| h)
    {
        return Ok(Some(match h.kind {
            Kind::Write => Why::Wrote(h.at),
            Kind::Access => Why::Touched(h.at),
            _ => Why::Run(h.at),
        }));
    }
    if asked.0.control & KVM_GUESTDBG_SINGLESTEP != 0 && dr6 & ONE_STEP != 0 {
        return Ok(Some(Why::Step));
    }
    given(KVM_GUESTDBG_INJECT_DB)
}

/// Where in the memory that address is, as this processor sees it now. `None`: its tables have nothing there.
fn place(shared: &Shared, cpu: &VcpuFd, at: u64) -> Result<Option<(Space, u64)>, Refused> {
    let t = cpu.translate_gva(at).map_err(refused("where an address of the guest is"))?;
    if t.valid == 0 {
        return Ok(None);
    }
    let space = match shared.smm {
        Some(smm) if cpu.get_vcpu_events().map_err(refused("whether it is in SMM"))?.smi.smm != 0 => smm,
        _ => Space::MEMORY,
    };
    Ok(Some((space, t.physical_address)))
}

fn set(cpu: &VcpuFd, asked: &mut Asked, wants: kvm_guest_debug) -> Result<(), Refused> {
    if (asked.0.control, asked.0.arch.debugreg) != (wants.control, wants.arch.debugreg) {
        cpu.set_guest_debug(&wants).map_err(refused("what a debugger asks of it"))?;
        asked.0 = wants;
    }
    Ok(())
}

impl Vm {
    /// Whether a step can leave the interrupts for later.
    pub fn holds_interrupts(&self) -> bool {
        self.kvm().check_extension_raw(KVM_CAP_SET_GUEST_DEBUG2.into()) as u32 & KVM_GUESTDBG_BLOCKIRQ != 0
    }
    fn of_id(&self, id: u32) -> Result<&Cpu, Refused> {
        self.cpus().iter().find(|c| c.id == id).ok_or_else(|| Refused::new(format!("there is no processor {id}")))
    }
    /// Where an address is in the memory, as that processor sees it, with the machine stopped. `None`: its tables have nothing there.
    pub fn place_of(&self, cpu: u32, at: u64) -> Result<Option<(Space, u64)>, Refused> {
        let shared = self.shared().clone();
        self.of_id(cpu)?.ask(move |fd| place(&shared, fd, at))?
    }

    /// With the machine stopped. It is for all the processors, also for those that come later; `cpu` is the one whose tables say where a `Kind::Program` is. What is there already is not put twice.
    pub fn set_break(&self, cpu: u32, kind: Kind, at: u64, len: u64) -> Result<(), NotPut> {
        self.is_stopped().map_err(NotPut::Failed)?;
        if kind != Kind::Program {
            if !matches!(len, 1 | 2 | 4 | 8) || !at.is_multiple_of(len) || kind == Kind::Run && len != 1 {
                return Err(NotPut::Shape);
            }
            let mut breaks = lock(&self.shared().breaks);
            let one = Hard { kind, at, len };
            if !breaks.hard.contains(&one) {
                if breaks.hard.len() == PLACES {
                    return Err(NotPut::Full);
                }
                breaks.hard.push(one);
            }
            return Ok(());
        }
        let Some((space, place)) = self.place_of(cpu, at).map_err(NotPut::Failed)? else { return Err(NotPut::Nowhere) };
        let mut breaks = lock(&self.shared().breaks);
        if breaks.program.iter().any(|p| (p.at, p.len) == (at, len)) {
            return Ok(());
        }
        let memory = self.machine().memory_of(space);
        if !memory.inside(place, 1, true) {
            return Err(NotPut::Nowhere);
        }
        let mut was = [0];
        memory.read(place, &mut was).map_err(|_| NotPut::Nowhere)?;
        // Two addresses may be the same place.
        if let Some(other) = breaks.program.iter().find(|p| (p.space, p.place) == (space, place)) {
            was[0] = other.was;
        } else if !breaks.lifted {
            memory.write(place, &[INT3]).map_err(|_| NotPut::Nowhere)?;
        }
        breaks.program.push(Program { at, len, space, place, memory, was: was[0] });
        Ok(())
    }
    /// The one that was put with those numbers, wherever that address leads by now. `false`: there was none.
    pub fn clear_break(&self, kind: Kind, at: u64, len: u64) -> Result<bool, Refused> {
        self.is_stopped()?;
        let mut breaks = lock(&self.shared().breaks);
        if kind != Kind::Program {
            let had = breaks.hard.len();
            breaks.hard.retain(|h| *h != Hard { kind, at, len });
            return Ok(breaks.hard.len() != had);
        }
        let Some(n) = breaks.program.iter().position(|p| (p.at, p.len) == (at, len)) else { return Ok(false) };
        let p = breaks.program.remove(n);
        if !breaks.is_there(p.space, p.place) && !breaks.lifted {
            p.take_out();
        }
        Ok(true)
    }
    pub fn clear_breaks(&self) -> Result<(), Refused> {
        self.lift_breaks(true)?;
        *lock(&self.shared().breaks) = Breaks::default();
        Ok(())
    }
    /// With the machine stopped, the memory has the bytes of the guest and none of ours, until it is said that it goes on: for whoever takes it to another computer or to a file.
    pub fn lift_breaks(&self, lifted: bool) -> Result<(), Refused> {
        self.is_stopped()?;
        let mut breaks = lock(&self.shared().breaks);
        if breaks.lifted != lifted {
            breaks.lifted = lifted;
            breaks.show(lifted, |_| true);
        }
        Ok(())
    }
    /// `bytes` were read from `at` on for a person: those of ours are changed for those of the guest.
    pub fn without_breaks(&self, space: Space, at: u64, bytes: &mut [u8]) {
        for p in &lock(&self.shared().breaks).program {
            if p.space == space
                && let Some(b) = p.place.checked_sub(at).and_then(|n| bytes.get_mut(usize::try_from(n).ok()?))
                && *b == INT3
            {
                *b = p.was;
            }
        }
    }
    /// `bytes` were written from `at` on by the debugger: those under a breakpoint are the ones that the guest will have, and the breakpoint stays.
    pub fn wrote_over_breaks(&self, space: Space, at: u64, bytes: &[u8]) {
        let mut breaks = lock(&self.shared().breaks);
        if !breaks.lifted {
            breaks.show(false, |p| p.space == space && p.place.checked_sub(at).is_some_and(|n| n < bytes.len() as u64));
        }
    }

    /// The machine goes on, each processor in its own way; one that is not named stays. `alone`: the interrupts wait while one does a step, if [`Vm::holds_interrupts`]. Whoever steps is told by `Event::Debug`, and the
    /// machine is stopped by whoever hears it. A step goes over a breakpoint of program that is there, and with it those that go on wait until it has been done.
    pub fn go_by(&self, how: &[(u32, Move)], alone: bool) -> Result<(), Refused> {
        self.is_stopped()?;
        let alone = alone && self.holds_interrupts();
        let of = |id: u32| how.iter().find(|h| h.0 == id).map_or(Move::Stay, |h| h.1);
        let mut over = Vec::new();
        for c in self.cpus().iter().filter(|c| of(c.id) == Move::Step) {
            let shared = self.shared().clone();
            let at = c.ask(move |fd| {
                let (r, s) = (fd.get_regs().map_err(refused("the registers"))?, fd.get_sregs().map_err(refused("the registers of the system"))?);
                place(&shared, fd, if s.cs.l != 0 { r.rip } else { s.cs.base.wrapping_add(r.rip) })
            })??;
            if let Some((space, place)) = at
                && lock(&self.shared().breaks).is_there(space, place)
            {
                over.push((c.id, space, place));
            }
        }
        self.ready(of, alone)?;
        let first = || {
            for (id, space, place) in &over {
                let Some(c) = self.cpus().iter().find(|c| c.id == *id) else { continue };
                self.show_at(*space, *place, true);
                c.want(true);
                let began = Instant::now();
                while c.runs() && began.elapsed() < ALONE {
                    std::thread::sleep(Duration::from_micros(20));
                }
                self.show_at(*space, *place, false);
            }
        };
        self.go_with(first, |c| of(c.id) != Move::Stay && !over.iter().any(|o| o.0 == c.id))
    }
    fn show_at(&self, space: Space, place: u64, guest: bool) {
        let mut breaks = lock(&self.shared().breaks);
        breaks.over = guest.then_some((space, place));
        breaks.show(guest, |p| (p.space, p.place) == (space, place));
    }
    /// Each processor is asked for what it needs, if that is not what it has.
    pub(crate) fn ready(&self, of: impl Fn(u32) -> Move, alone: bool) -> Result<(), Refused> {
        for c in self.cpus() {
            let wants = lock(&self.shared().breaks).asks(of(c.id), alone);
            c.debug(wants)?;
        }
        Ok(())
    }
}

impl Program {
    /// The byte of the guest is back. What the guest or a device wrote there meanwhile stays.
    fn take_out(&self) {
        let mut is = [0];
        if self.memory.read(self.place, &mut is).is_ok() && is[0] == INT3 {
            let _ = self.memory.write(self.place, &[self.was]);
        }
    }
}

impl Cpu {
    pub(crate) fn debug(&self, wants: kvm_guest_debug) -> Result<(), Refused> {
        let control = self.control().clone();
        if wants.control == 0 && !control.debugged() {
            return Ok(());
        }
        self.ask(move |cpu| set(cpu, &mut lock(&control.asked), wants))?
    }
    /// What GDB calls the wide ones: those of the x87 and the first sixteen of SSE.
    pub fn wide(&self) -> Result<kvm_fpu, Refused> {
        self.ask(|cpu| cpu.get_fpu().map_err(refused("its wide registers")))?
    }
    pub fn set_wide(&self, wide: kvm_fpu) -> Result<(), Refused> {
        self.ask(move |cpu| cpu.set_fpu(&wide).map_err(refused("it does not take its wide registers")))?
    }
    /// Its registers now.
    pub fn look(&self) -> Result<(kvm_regs, kvm_sregs), Refused> {
        self.ask(|cpu| Ok((cpu.get_regs().map_err(refused("the registers"))?, cpu.get_sregs().map_err(refused("the registers of the system"))?)))?
    }
}

impl Asked {
    pub(crate) fn any(&self) -> bool {
        self.0.control != 0
    }
}

pub(crate) fn event(id: u32, came: Result<Option<Why>, Refused>) -> Option<Event> {
    match came {
        Ok(why) => why.map(|why| Event::Debug { cpu: id, why }),
        Err(e) => Some(Event::Broken { cpu: Some(id), why: e.to_string() }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_the_kernel_is_asked() {
        let mut b = Breaks::default();
        assert_eq!((b.asks(Move::Go, true).control, b.asks(Move::Stay, true).control), (0, 0), "nothing while nobody debugs");
        assert_eq!(b.asks(Move::Step, false).control, 0x1_0003);
        assert_eq!(b.asks(Move::Step, true).control, 0x11_0003);
        b.hard = vec![Hard { kind: Kind::Run, at: 0x1000, len: 1 }, Hard { kind: Kind::Write, at: 0x2000, len: 8 }, Hard { kind: Kind::Access, at: 0x3004, len: 4 }, Hard { kind: Kind::Write, at: 0x3006, len: 2 }];
        let d = b.asks(Move::Go, false);
        assert_eq!((d.control, &d.arch.debugreg[..4]), (0x2_0001, &[0x1000, 0x2000, 0x3004, 0x3006][..]));
        // From the last one: two bytes to write, four to touch, eight to write, one to run; and the four are on.
        assert_eq!(d.arch.debugreg[7], 0x5f90_06aa);
    }
}
