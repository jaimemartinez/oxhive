// Spec: docs/engine-specs/kvm.md
// Public: Documentation/virt/kvm/api.rst of Linux
//! One processor and its thread. What makes it come out goes to the devices by its own [`Door`], without a lock of the machine.
//!
//! **How it stops without losing anything.** Whoever wants it outside says so under the lock of `Control` and then sends a signal to its thread. Outside of KVM the signal leaves a mark that has the next entry
//! come back at once, after the kernel has finished with the access that was under way; inside, it takes it out. In both cases the thread sees `Exit::Called`, and only then does it look at what is wanted.
//! So a processor is never left with an access that was half done.
use crate::debug::{self, Asked};
use crate::hyperv::register;
use crate::state::CpuState;
use crate::sys::{self, Exit};
use crate::vm::{Controls, Event, Shared};
use crate::{lock, refused};
use kvm_bindings::{KVM_SYSTEM_EVENT_CRASH, KVM_SYSTEM_EVENT_RESET, KVM_SYSTEM_EVENT_SHUTDOWN};
use kvm_ioctls::VcpuFd;
use oxhive_engine_base::{Door, Refused, Space};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering, Ordering::SeqCst};
use std::sync::{Arc, Condvar, Mutex, mpsc};
use std::thread::JoinHandle;
use std::time::Instant;

/// Its stack. Only what is touched takes memory, and the devices need little.
const STACK: usize = 256 << 10;

type Job = Box<dyn FnOnce(&mut VcpuFd) + Send>;

#[derive(Default)]
struct Wanted {
    run: bool,
    /// Until then it does nothing, although it runs.
    rests: Option<Instant>,
    end: bool,
    jobs: VecDeque<Job>,
    /// An SMI before its next instruction. The kernel keeps no more than one, and a guest can ask for them without rest: so it is a mark, and not one more of the jobs.
    smi: bool,
    /// It is in the loop of the guest.
    inside: bool,
    /// The number of its thread, when it has begun.
    thread: Option<libc::pid_t>,
    /// The thread is no longer there.
    gone: bool,
    /// Why it never began.
    why: Option<String>,
}

#[derive(Default)]
pub(crate) struct Control {
    wanted: Mutex<Wanted>,
    bell: Condvar,
    /// How many times it came out: ports, memory, called, the rest.
    exits: [AtomicU64; 4],
    /// What a debugger asked of it.
    pub asked: Mutex<Asked>,
    /// The last writes in memory that came out.
    #[cfg(feature = "trials")]
    writes: Mutex<VecDeque<CameOut>>,
}

/// A write of the guest in memory that the engine did, as there was no piece for it in the kernel at that moment. Only for the tests.
#[cfg(feature = "trials")]
#[derive(Clone, Debug)]
pub struct CameOut {
    pub at: u64,
    pub data: Vec<u8>,
    pub came: std::time::Instant,
    /// It was in its place and marked before this.
    pub marked: std::time::Instant,
}
#[cfg(feature = "trials")]
impl CameOut {
    /// How many of the last ones there are at most.
    pub const KEPT: usize = 1 << 16;
}

impl Control {
    fn wait<'a>(&'a self, w: std::sync::MutexGuard<'a, Wanted>) -> std::sync::MutexGuard<'a, Wanted> {
        self.bell.wait(w).unwrap_or_else(|e| e.into_inner())
    }
    /// Whether the kernel was asked for something of a debugger.
    pub fn debugged(&self) -> bool {
        lock(&self.asked).any()
    }
    fn count(&self, kind: usize) {
        // Only its own thread writes here.
        self.exits[kind].store(self.exits[kind].load(Ordering::Relaxed) + 1, Ordering::Relaxed);
    }
    /// Has it look at what is wanted.
    fn call(&self, w: &Wanted) {
        match w.thread {
            Some(thread) if w.inside && !w.gone => sys::call_out(thread),
            _ => self.bell.notify_all(),
        }
    }
}

/// The way of one processor into the guest, that is closed while the memory changes.
pub(crate) struct Gate {
    thread: std::thread::Thread,
    number: libc::pid_t,
    pub inside: AtomicBool,
}

impl Gate {
    pub fn call(&self) {
        if self.inside.load(SeqCst) {
            sys::call_out(self.number);
        }
    }
    pub fn open(&self) {
        self.thread.unpark();
    }
    /// Each of the two says its part first and then looks at that of the other, so at least one of them sees it.
    fn enter(&self, shared: &Shared) {
        loop {
            self.inside.store(true, SeqCst);
            if !shared.hold.load(SeqCst) {
                return;
            }
            self.inside.store(false, SeqCst);
            while shared.hold.load(SeqCst) {
                std::thread::park();
            }
        }
    }
}

/// A processor of the machine.
pub struct Cpu {
    pub id: u32,
    control: Arc<Control>,
    thread: Option<JoinHandle<VcpuFd>>,
    /// Those of the whole machine, from which it goes away.
    all: Arc<Mutex<Controls>>,
}

impl Cpu {
    /// It begins stopped. `whole`: how much the kernel shares with it. If it cannot begin, it is given back, if it is still there: the kernel makes no other one with that number.
    pub(crate) fn new(shared: Arc<Shared>, fd: VcpuFd, id: u32, door: Door, whole: usize) -> Result<Cpu, (Refused, Option<VcpuFd>)> {
        let control = Arc::new(Control::default());
        let its = control.clone();
        let all = shared.controls.clone();
        let thread = std::thread::Builder::new()
            .name(format!("cpu{id}"))
            .stack_size(STACK)
            .spawn(move || live(shared, fd, id, door, whole, &its))
            .map_err(|e| (Refused::new(format!("the thread of a processor cannot begin: {e}")), None))?;
        let mut w = lock(&control.wanted);
        while w.thread.is_none() && !w.gone {
            w = control.wait(w);
        }
        if w.thread.is_none() {
            let why = w.why.take().unwrap_or_else(|| "its thread failed".into());
            drop(w);
            return Err((Refused::new(format!("the processor {id} cannot begin: {why}")), thread.join().ok()));
        }
        drop(w);
        lock(&all).push((id, control.clone()));
        Ok(Cpu { id, control, thread: Some(thread), all })
    }

    pub(crate) fn control(&self) -> &Arc<Control> {
        &self.control
    }
    pub(crate) fn want(&self, run: bool) {
        let mut w = lock(&self.control.wanted);
        (w.run, w.rests) = (run, None);
        self.control.call(&w);
    }
    /// Until it is outside, with nothing half done.
    pub(crate) fn wait_outside(&self) {
        let mut w = lock(&self.control.wanted);
        while w.inside && !w.gone {
            w = self.control.wait(w);
        }
    }
    /// It runs nothing until then. Whoever wants it stopped, or something of it, does not wait for that.
    pub(crate) fn rest(&self, until: Instant) {
        let mut w = lock(&self.control.wanted);
        if w.run {
            w.rests = Some(until);
            self.control.call(&w);
        }
    }
    /// The last writes in memory that came out, in their order.
    #[cfg(feature = "trials")]
    pub fn came_out(&self) -> Vec<CameOut> {
        lock(&self.control.writes).iter().cloned().collect()
    }
    /// The number that the system knows its thread by.
    pub fn thread(&self) -> i32 {
        lock(&self.control.wanted).thread.unwrap_or(0)
    }
    pub fn runs(&self) -> bool {
        lock(&self.control.wanted).run
    }
    /// How many times it came out for a port, for memory, because it was called, and for the rest.
    pub fn exits(&self) -> [u64; 4] {
        self.control.exits.each_ref().map(|n| n.load(Ordering::Relaxed))
    }

    /// Does something with it between two entries, in its own thread, whether it runs or not.
    pub(crate) fn ask<T: Send + 'static>(&self, what: impl FnOnce(&mut VcpuFd) -> T + Send + 'static) -> Result<T, Refused> {
        let (to, from) = mpsc::channel();
        {
            let mut w = lock(&self.control.wanted);
            if !w.gone {
                w.jobs.push_back(Box::new(move |cpu| {
                    let _ = to.send(what(cpu));
                }));
                self.control.call(&w);
            }
        }
        from.recv().map_err(|_| Refused::new(format!("the thread of the processor {} is gone", self.id)))
    }
}

impl Cpu {
    /// Its thread ends, and what the kernel has of it is given back, that cannot be taken away while the machine lives. `None`: the thread had failed.
    pub(crate) fn finish(mut self) -> Option<VcpuFd> {
        self.end()
    }
    fn end(&mut self) -> Option<VcpuFd> {
        {
            let mut w = lock(&self.control.wanted);
            (w.run, w.end) = (false, true);
            self.control.call(&w);
        }
        lock(&self.all).retain(|(id, _)| *id != self.id);
        self.thread.take().and_then(|t| t.join().ok())
    }
}

impl Drop for Cpu {
    fn drop(&mut self) {
        self.end();
    }
}

thread_local! {
    /// The processor whose thread this is.
    static WHO: std::cell::Cell<Option<u32>> = const { std::cell::Cell::new(None) };
}

/// Whom an SMI is for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Whom {
    /// The one that is writing now in the port of a device; the first one if it is not one of them.
    Writer,
    First,
    All,
}

impl Shared {
    /// They take it before their next instruction. It waits for nobody.
    pub(crate) fn smi(&self, whom: Whom) {
        let writer = WHO.get();
        let all = lock(&self.controls);
        let first = all.first().map(|(id, _)| *id);
        for (id, control) in all.iter() {
            let its = match whom {
                Whom::All => true,
                Whom::First => first == Some(*id),
                Whom::Writer => writer.or(first) == Some(*id),
            };
            if its {
                let mut w = lock(&control.wanted);
                if !w.gone {
                    w.smi = true;
                    control.call(&w);
                }
            }
        }
    }
}

/// Says that the thread ended, however it was.
struct Gone<'a>(&'a Control);
impl Drop for Gone<'_> {
    fn drop(&mut self) {
        let mut w = lock(&self.0.wanted);
        (w.gone, w.inside) = (true, false);
        // Whoever waits for one of these is told that nobody will do it.
        w.jobs.clear();
        self.0.bell.notify_all();
    }
}

/// The life of a processor. `shared` goes first so that it is let go of after `cpu`: it has the memory of the guest.
fn live(shared: Arc<Shared>, cpu: VcpuFd, id: u32, mut door: Door, whole: usize, control: &Control) -> VcpuFd {
    let _gone = Gone(control);
    let mut here = match sys::Here::new(cpu, whole) {
        Ok(here) => here,
        Err((cpu, e)) => {
            lock(&control.wanted).why = Some(format!("the pages that the kernel shares with it: {e}"));
            return cpu;
        }
    };
    let gate = Arc::new(Gate { thread: std::thread::current(), number: here.thread(), inside: AtomicBool::new(false) });
    lock(&shared.gates).push(gate.clone());
    WHO.set(Some(id));
    lock(&control.wanted).thread = Some(here.thread());
    loop {
        let mut w = lock(&control.wanted);
        w.inside = false;
        control.bell.notify_all();
        loop {
            if w.end {
                drop(w);
                lock(&shared.gates).retain(|g| !Arc::ptr_eq(g, &gate));
                return here.leave();
            }
            if std::mem::take(&mut w.smi) {
                // It cannot fail for a processor of a machine that has SMM.
                let _ = here.cpu().smi();
            } else if let Some(job) = w.jobs.pop_front() {
                drop(w);
                job(here.cpu());
                w = lock(&control.wanted);
            } else if w.run {
                let Some(left) = w.rests.map(|r| r.saturating_duration_since(Instant::now())).filter(|l| !l.is_zero()) else {
                    w.rests = None;
                    break;
                };
                w = control.bell.wait_timeout(w, left).unwrap_or_else(|e| e.into_inner()).0;
            } else {
                w = control.wait(w);
            }
        }
        w.inside = true;
        drop(w);
        if let Some(event) = guest(&shared, &mut here, id, &mut door, control, &gate) {
            // It does not go on by itself: whoever is told decides.
            lock(&control.wanted).run = false;
            shared.tell(event);
        }
    }
}

/// Runs the guest until somebody wants something else, or until it cannot go on.
fn guest(shared: &Shared, here: &mut sys::Here, id: u32, door: &mut Door, control: &Control, gate: &Gate) -> Option<Event> {
    loop {
        gate.enter(shared);
        let exit = sys::run(here);
        gate.inside.store(false, SeqCst);
        match exit {
            Exit::Ports { port, size, write, data } => {
                control.count(0);
                for piece in data.chunks_mut(size) {
                    if write {
                        door.write(Space::PORTS, port.into(), piece);
                    } else {
                        door.read(Space::PORTS, port.into(), piece);
                    }
                }
            }
            Exit::Memory { at, write, data, smm } => {
                control.count(1);
                let space = shared.smm.filter(|_| smm).unwrap_or(Space::MEMORY);
                if write {
                    #[cfg(feature = "trials")]
                    let came = std::time::Instant::now();
                    // The memory may have changed since it came out, or change now: this ends in what was seen when it began. First it writes and then it marks the page, and until both are done `inside`
                    // of `Wanted` stays, that is what `Vm::stop` waits for. `Shared::still` does not: it only wants nobody in the guest.
                    door.write(space, at, data);
                    #[cfg(feature = "trials")]
                    {
                        let mut writes = lock(&control.writes);
                        if writes.len() == CameOut::KEPT {
                            writes.pop_front();
                        }
                        writes.push_back(CameOut { at, data: data.to_vec(), came, marked: std::time::Instant::now() });
                    }
                } else {
                    door.read(space, at, data);
                }
            }
            Exit::Called => {
                control.count(2);
                // First the mark and then what is wanted: whoever comes in between leaves it again.
                here.may_go_in();
                let w = lock(&control.wanted);
                if !w.run || w.end || w.smi || w.rests.is_some() || !w.jobs.is_empty() {
                    return None;
                }
            }
            Exit::Ended(vector) => {
                control.count(3);
                shared.ended(vector);
            }
            Exit::Debug { exception, pc, dr6 } => {
                control.count(3);
                let came = debug::came(shared, here.cpu(), &lock(&control.asked), exception, pc, dr6);
                if let Some(event) = debug::event(id, came) {
                    return Some(event);
                }
            }
            Exit::Shutdown => {
                control.count(3);
                return Some(Event::TripleFault { cpu: id, why: registers(here.cpu(), id, "a triple fault") });
            }
            Exit::System(kind, first) => {
                control.count(3);
                return Some(match kind {
                    KVM_SYSTEM_EVENT_SHUTDOWN => Event::PowerOff,
                    KVM_SYSTEM_EVENT_RESET => Event::Restart { cpu: id },
                    KVM_SYSTEM_EVENT_CRASH => Event::Crashed { cpu: id, told: told(here.cpu()) },
                    _ => broken(here.cpu(), id, &format!("an event of the system that is not known ({kind}, {first:#x})")),
                });
            }
            Exit::Emulation => {
                control.count(3);
                // In a program of the guest it is that program's: it has already been given its exception.
                let own = here.cpu().get_sregs().is_ok_and(|s| s.cr0 & 1 != 0 && s.ss.dpl == 3);
                if !own {
                    return Some(broken(here.cpu(), id, "it came to an instruction that the kernel cannot do for it"));
                }
            }
            Exit::Broken(why) => return Some(broken(here.cpu(), id, &why)),
        }
    }
}

/// The five numbers that the system left.
fn told(cpu: &VcpuFd) -> Option<[u64; 5]> {
    let all = crate::state::read_msrs(cpu, &register::CRASH.collect::<Vec<_>>()).ok()?;
    all.iter().map(|m| m.1).collect::<Vec<_>>().try_into().ok()
}
fn broken(cpu: &VcpuFd, id: u32, why: &str) -> Event {
    Event::Broken { cpu: Some(id), why: registers(cpu, id, why) }
}
#[cold]
fn registers(cpu: &VcpuFd, id: u32, why: &str) -> String {
    let mut text = format!("processor {id}: {why}");
    if let (Ok(r), Ok(s)) = (cpu.get_regs(), cpu.get_sregs()) {
        text += &format!(
            "\nRIP={:04x}:{:016x} RFLAGS={:08x} RSP={:016x}\nRAX={:016x} RBX={:016x} RCX={:016x} RDX={:016x} RSI={:016x} RDI={:016x} RBP={:016x}\nCR0={:08x} CR2={:016x} CR3={:016x} CR4={:08x} EFER={:016x}",
            s.cs.selector, r.rip, r.rflags, r.rsp, r.rax, r.rbx, r.rcx, r.rdx, r.rsi, r.rdi, r.rbp, s.cr0, s.cr2, s.cr3, s.cr4, s.efer
        );
    }
    text
}

/// What `Vm` does with each one.
impl Cpu {
    pub(crate) fn state(&self, shared: &Arc<Shared>) -> Result<CpuState, Refused> {
        let (shared, id) = (shared.clone(), self.id);
        self.ask(move |cpu| CpuState::of(&shared.vm, cpu, id, &shared.names))?
    }
    /// `first`: it is the one that has what is of the whole machine.
    pub(crate) fn give(&self, shared: &Arc<Shared>, state: CpuState, first: bool) -> Result<(), Refused> {
        let shared = shared.clone();
        self.ask(move |cpu| state.give(&shared.vm, cpu, first))?
    }
    pub(crate) fn tsc(&self) -> Result<u64, Refused> {
        self.ask(|cpu| crate::state::tsc(cpu))?
    }
    /// How far its counter is ahead of that of the node, and at how many kHz it goes.
    pub(crate) fn counts(&self) -> Result<(u64, u32), Refused> {
        self.ask(|cpu| Ok((sys::ahead(cpu).map_err(refused("the counter of a processor"))?, cpu.get_tsc_khz().unwrap_or(0))))?
    }
    pub(crate) fn set_ahead(&self, ahead: u64) -> Result<(), Refused> {
        self.ask(move |cpu| sys::set_ahead(cpu, ahead).map_err(refused("it does not move the counter of a processor")))?
    }
    pub(crate) fn set_back(&self, by: u64) -> Result<(), Refused> {
        self.ask(move |cpu| crate::state::set_back(cpu, by))?
    }
    /// It was stopped: a guest that knows of KVM does not take it for a processor that hung. One that does not know gives an error, that is of nobody.
    pub(crate) fn was_stopped(&self) -> Result<(), Refused> {
        self.ask(|cpu| {
            let _ = cpu.kvmclock_ctrl();
        })
    }
    /// Before it is given the state of one that has just been turned on. After a triple fault in real mode some nodes (seen in an EPYC 9V74) do not run a processor again until its mode changes.
    pub(crate) fn unsettle(&self) -> Result<(), Refused> {
        self.registers(|_, s| {
            if s.cr0 & 1 == 0 {
                s.cr0 |= 1;
            } else {
                // Out of 64 bits whole: the kernel does not take a part of it.
                (s.cr0, s.cr4, s.efer, s.cs.l) = (0x10, 0, 0, 0);
            }
        })
    }
    /// The registers, for whoever starts a kernel without firmware. Only those that `change` touches.
    pub fn registers(&self, change: impl FnOnce(&mut kvm_bindings::kvm_regs, &mut kvm_bindings::kvm_sregs) + Send + 'static) -> Result<(), Refused> {
        self.ask(move |cpu| {
            let mut r = cpu.get_regs().map_err(refused("the registers"))?;
            let mut s = cpu.get_sregs().map_err(refused("the registers of the system"))?;
            change(&mut r, &mut s);
            cpu.set_sregs(&s).map_err(refused("it does not take the registers of the system"))?;
            cpu.set_regs(&r).map_err(refused("it does not take the registers"))
        })?
    }
}
