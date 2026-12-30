// Spec: docs/engine-specs/kvm.md
// Public: Documentation/virt/kvm/api.rst of Linux
//! A machine in the kernel: its memory, its chips, its clocks and its processors, for a [`Machine`] of the engine.
use crate::cpu::{Control, Cpu, Gate, Whom};
use crate::cpuid::{self, Leaf, Offer};
use crate::hyperv::{Hyper, register};
use crate::log::{self, Gone, PAGE, Pages};
use crate::lines::{LINES, Pins, Route, Routes, message};
use crate::state::{ChipsState, CpuState, TSC, counter, frequency, to_counter, write_msrs};
use crate::{lock, refused, sys};
use kvm_bindings::*;
use kvm_ioctls::{Cap, IoEventAddress, Kvm, NoDatamatch, VcpuFd, VmFd};
use oxhive_engine_base::memory::Lent;
use oxhive_engine_base::{Machine, Memory, Ns, Refused, Sink, Size, Space, State};
use std::cmp::Ordering::{Equal, Greater, Less};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::{Arc, Mutex};
use vmm_sys_util::eventfd::EventFd;

/// Who has the interrupt controllers. The local APICs are always of the kernel.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Chips {
    /// The 8259, the I/O APIC and the 8254 too.
    Kernel,
    /// Those are ours (`kernel-irqchip=split`).
    Split,
}

pub struct Setup {
    pub device: PathBuf,
    pub chips: Chips,
    /// The kernel answers for the port 0x61 too, without sound. Not if there is a loudspeaker.
    pub port_61: bool,
    /// The most processors that it will ever have.
    pub most: u32,
    /// What a processor sees while it is in SMM. `None`: there is no SMM.
    pub smm: Option<Space>,
    /// What is said to Windows.
    pub hyperv: Hyper,
}

impl Default for Setup {
    fn default() -> Self {
        Setup { device: "/dev/kvm".into(), chips: Chips::Kernel, port_61: false, most: 1, smm: None, hyperv: Hyper::default() }
    }
}

/// What a processor says that is not for a device. The one that says it is stopped.
#[derive(Clone, PartialEq, Debug)]
pub enum Event {
    /// The kernel was asked for the machine to start again.
    Restart { cpu: u32 },
    /// A fault while a fault was being told: the processor stopped, and a PC starts again by itself. It is told apart because hardly any guest does it on purpose. With the registers, that some nodes (AMD) have
    /// already put as when it is turned on.
    TripleFault { cpu: u32, why: String },
    PowerOff,
    /// The system said that it ends here, and what it left written, if it is as in Hyper-V.
    Crashed { cpu: u32, told: Option<[u64; 5]> },
    /// It cannot go on, and why, with the registers if it is of one processor.
    Broken { cpu: Option<u32>, why: String },
}

/// The processors, by their identity.
pub(crate) type Controls = Vec<(u32, Arc<Control>)>;
type OnEnd = Arc<dyn Fn(u8) + Send + Sync>;

/// What the threads of the processors have too. The memory goes last, so that it is there while the machine is.
pub(crate) struct Shared {
    pub vm: Arc<VmFd>,
    /// The registers of the model that this kernel has.
    pub names: Mutex<Vec<u32>>,
    events: Box<dyn Fn(Event) + Send + Sync>,
    on_end: Mutex<Option<OnEnd>>,
    slots: Mutex<Slots>,
    pub smm: Option<Space>,
    pub controls: Arc<Mutex<Controls>>,
    /// Nobody goes into the guest while the memory changes.
    pub hold: AtomicBool,
    pub gates: Mutex<Vec<Arc<Gate>>>,
    /// How many bytes the kernel shares with each processor.
    pub page: usize,
    /// The first address that no processor of this node can reach.
    beyond: u64,
    /// How many pieces of memory the kernel takes.
    pieces: usize,
}

/// How many pages are forgotten in one call: 1 GiB. The kernel does not let others change the memory meanwhile.
const MOST_AT_ONCE: u64 = 1 << 18;

/// Where a local APIC is when it is turned on. The kernel has a page of its own there, for all the processors.
const APIC: (u64, u64) = (0xfee0_0000, PAGE);

/// What of a piece of memory can be given to the kernel: whole pages, from which address and up to which one. What is left out is still there, and it is reached by coming out. The guest chooses where a card shows its
/// memory, so no address of it may be refused: neither beyond what a processor reaches nor where the kernel has pages of its own.
fn given(start: u64, len: u64, beyond: u64) -> impl Iterator<Item = (u64, u64)> {
    let end = start.saturating_add(len).min(beyond) & !(PAGE - 1);
    // Both in their order.
    let (a, b) = (APIC, TAKEN);
    let from = start.min(end).next_multiple_of(PAGE);
    [(from, end.min(a.0)), (from.max(a.0 + a.1), end.min(b.0)), (from.max(b.0 + b.1), end)].into_iter().filter(|(from, end)| from < end)
}

/// What the guest sees by itself, by the number that the kernel knows it by.
#[derive(Default)]
struct Slots {
    slots: Vec<Option<Slot>>,
    log: bool,
    /// What had changed in those that went away, and at the beginning all of it.
    gone: Gone,
}

#[derive(Clone)]
struct Slot {
    start: u64,
    lent: Lent,
    read_only: bool,
    /// Only for a processor in SMM.
    smm: bool,
}

impl Slot {
    /// Its number for the kernel: those of SMM are in another space of addresses.
    fn number(&self, n: u32) -> u32 {
        n | u32::from(self.smm) << 16
    }
    fn is(&self, other: &Slot) -> bool {
        self.smm == other.smm && (self.start, self.lent.address(), self.lent.len(), self.read_only) == (other.start, other.lent.address(), other.lent.len(), other.read_only)
    }
    fn over(&self, other: &Slot) -> bool {
        self.smm == other.smm && self.start < other.start + other.lent.len() as u64 && other.start < self.start + self.lent.len() as u64
    }
}

impl Shared {
    pub fn tell(&self, event: Event) {
        (self.events)(event);
    }
    pub fn ended(&self, vector: u8) {
        let to = lock(&self.on_end).clone();
        if let Some(to) = to {
            to(vector);
        }
    }

    fn slot(&self, n: u32, s: &Slot, log: bool, there: bool) -> Result<(), kvm_ioctls::Error> {
        let flags = if s.read_only {
            KVM_MEM_READONLY
        } else if log {
            KVM_MEM_LOG_DIRTY_PAGES
        } else {
            0
        };
        sys::slot(&self.vm, s.number(n), s.start, &s.lent, flags, there)
    }
    /// The machine has this memory from now on. What is only to read the guest reads by itself, and its writes come out to the devices.
    fn sees(&self, memory: &Memory, smm: bool) {
        let mut wanted = Vec::new();
        for (start, lent, read_only) in memory.pieces() {
            for (from, end) in given(start, lent.len() as u64, self.beyond) {
                // Nor does the kernel take one whose pages do not begin where those of the engine do.
                if let Ok(lent) = memory.lend(from, (end - from) as usize, false)
                    && (lent.address() as u64).is_multiple_of(PAGE)
                {
                    wanted.push(Slot { start: from, lent, read_only, smm });
                }
            }
        }
        let mut all = lock(&self.slots);
        let goes: Vec<usize> = (0..all.slots.len()).filter(|n| all.slots[*n].as_ref().is_some_and(|s| s.smm == smm && !wanted.iter().any(|w| w.is(s)))).collect();
        wanted.retain(|w| !all.slots.iter().flatten().any(|s| s.is(w)));
        // Between taking a piece away and putting another one in its place there would be nothing there, and a processor could see it. And what it wrote between asking what changed and taking the piece away would be told by nobody.
        let still = goes.iter().filter_map(|n| all.slots[*n].as_ref()).any(|s| all.log && !s.read_only || wanted.iter().any(|w| w.over(s))).then(|| self.still());
        if let Err(e) = self.change(&mut all, &goes, wanted) {
            let has = all.slots.iter().flatten().count();
            self.tell(Event::Broken { cpu: None, why: format!("KVM: it does not take one more piece of the memory of the machine, that has {has} of the {} that there can be: {e}", self.pieces) });
        }
        drop(still);
    }
    fn change(&self, all: &mut Slots, goes: &[usize], comes: Vec<Slot>) -> Result<(), kvm_ioctls::Error> {
        for n in goes {
            let Some(s) = all.slots[*n].clone() else { continue };
            if all.log && !s.read_only {
                let bits = self.vm.get_dirty_log(s.number(*n as u32), s.lent.len())?;
                all.gone.add(log::run(&s.lent), &bits);
            }
            self.slot(*n as u32, &s, false, false)?;
            all.slots[*n] = None;
        }
        for s in comes {
            sys::big_pages(&s.lent);
            let n = all.slots.iter().position(Option::is_none).unwrap_or(all.slots.len());
            if n == all.slots.len() {
                all.slots.push(None);
            }
            self.slot(n as u32, &s, all.log, true)?;
            all.slots[n] = Some(s);
        }
        Ok(())
    }
    /// Until what it gives is let go of, no processor is in the guest. One of them may ask for it, from a device: those that wait for that device are not in the guest either.
    fn still(&self) -> Still<'_> {
        self.hold.store(true, SeqCst);
        let gates = lock(&self.gates).clone();
        gates.iter().for_each(|g| g.call());
        for g in &gates {
            while g.inside.load(SeqCst) {
                std::thread::yield_now();
            }
        }
        Still(self)
    }
}

/// While it lives no processor goes into the guest.
struct Still<'a>(&'a Shared);
impl Drop for Still<'_> {
    fn drop(&mut self) {
        self.0.hold.store(false, SeqCst);
        lock(&self.0.gates).iter().for_each(|g| g.open());
    }
}

struct Quiet {
    vm: Arc<VmFd>,
    on: Arc<Mutex<bool>>,
}
impl Sink for Quiet {
    fn line(&self, _line: u16, high: bool) {
        let mut on = lock(&self.on);
        // If the machine is stopped it is told again when it goes on.
        if *on != high
            && let Ok(mut t) = self.vm.get_pit2()
        {
            t.flags = t.flags & !KVM_PIT_FLAGS_HPET_LEGACY | if high { KVM_PIT_FLAGS_HPET_LEGACY } else { 0 };
            let _ = self.vm.set_pit2(&t);
        }
        *on = high;
    }
}

/// The way by which an SMI is asked for. It may be used with the lock of a device held.
#[derive(Clone)]
pub struct Smis(Arc<Shared>);
impl Smis {
    /// It does nothing if the machine has no SMM.
    pub fn send(&self, whom: Whom) {
        if self.0.smm.is_some() {
            self.0.smi(whom);
        }
    }
}

/// What was running and has to go on from where it was.
struct Stopped {
    clock: u64,
    steady: bool,
    timer: Option<kvm_pit_state2>,
    /// The counter of the first processor when the clock was that. The others go with it.
    tsc: u64,
}

pub struct Vm {
    // They end before the rest.
    cpus: Vec<Cpu>,
    /// Those that were taken out or could not begin, and how each one was when it was made. `None`: it has not been told yet what it is.
    parked: Vec<(u32, VcpuFd, Option<CpuState>)>,
    /// The processor 0, if somebody asked something of it before it was added.
    begun: Option<VcpuFd>,
    /// How each one was asked for, by its number.
    asked: BTreeMap<u32, Model>,
    shared: Arc<Shared>,
    machine: Arc<Machine>,
    kvm: Kvm,
    chips: Chips,
    most: u32,
    /// What is given of Hyper-V, and what the kernel can do of it.
    hyperv: Option<(Hyper, Vec<Leaf>)>,
    routes: Mutex<Routes>,
    pins: Arc<Pins>,
    stopped: Mutex<Option<Stopped>>,
    /// An HPET has the place of the 8254.
    quiet: Arc<Mutex<bool>>,
    /// How everything was when it was made, for when the machine starts again.
    fresh: ChipsState,
    fresh_cpus: Vec<CpuState>,
}

/// A processor as it is asked for.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Model {
    pub leaves: Vec<Leaf>,
    /// The registers that tell what it can do, with their values.
    pub registers: Vec<(u32, u64)>,
    /// The speed of its TSC in kHz, if it is not the one of the node.
    pub khz: Option<u32>,
    /// Its machine check, as IA32_MCG_CAP says it.
    pub checks: Option<u64>,
}
/// The registers of a bank of machine check: 0x400 the control of the first one, and four in each.
const BANKS: u32 = 0x400;

/// The pages of the kernel's own: the guest has to be told that this memory is taken.
pub const TAKEN: (u64, u64) = (0xfeff_c000, 0x4000);

impl Vm {
    /// A machine in the kernel for this one, that sees its memory from now on, without processors yet, and stopped. `tell` is given what happens in it, by the thread that it happened to: it may not wait for a processor.
    pub fn new(machine: &Arc<Machine>, setup: &Setup, tell: impl Fn(Event) + Send + Sync + 'static) -> Result<Vm, Refused> {
        let path = std::ffi::CString::new(setup.device.as_os_str().as_encoded_bytes()).map_err(|_| Refused::new("the name of the device of KVM has a zero in it"))?;
        let kvm = Kvm::new_with_path(path).map_err(|e| Refused::new(format!("Could not access KVM kernel module: {}", std::io::Error::from_raw_os_error(e.errno()))))?;
        match kvm.get_api_version() {
            12 => {}
            ..12 => return Err(Refused::new("kvm version too old")),
            _ => return Err(Refused::new("kvm version not supported")),
        }
        let can = kvm.get_max_vcpus();
        if setup.most as usize > can {
            return Err(Refused::new(format!("Number of SMP cpus requested ({}) exceeds the maximum cpus supported by KVM ({can})", setup.most)));
        }
        let needed = [
            (KVM_CAP_IMMEDIATE_EXIT, "KVM_CAP_IMMEDIATE_EXIT"),
            (KVM_CAP_SIGNAL_MSI, "KVM_CAP_SIGNAL_MSI"),
            (KVM_CAP_IRQFD, "KVM_CAP_IRQFD"),
            (KVM_CAP_IOEVENTFD, "KVM_CAP_IOEVENTFD"),
            (KVM_CAP_READONLY_MEM, "KVM_CAP_READONLY_MEM"),
            (KVM_CAP_XSAVE2, "KVM_CAP_XSAVE2"),
            (KVM_CAP_MANUAL_DIRTY_LOG_PROTECT2, "KVM_CAP_MANUAL_DIRTY_LOG_PROTECT2"),
            if setup.chips == Chips::Split { (KVM_CAP_SPLIT_IRQCHIP, "KVM_CAP_SPLIT_IRQCHIP") } else { (KVM_CAP_PIT2, "KVM_CAP_PIT2") },
        ];
        if setup.smm.is_some() && (kvm.check_extension_raw(KVM_CAP_X86_SMM.into()) <= 0 || kvm.check_extension_raw(KVM_CAP_MULTI_ADDRESS_SPACE.into()) < 2) {
            return Err(Refused::new("kvm does not support KVM_CAP_X86_SMM"));
        }
        if let Some((_, name)) = needed.iter().find(|(cap, _)| kvm.check_extension_raw((*cap).into()) <= 0) {
            return Err(Refused::new(format!("kvm does not support {name}")));
        }
        let hyperv = if setup.hyperv.any() {
            // An old kernel cannot say it before there is a processor.
            Some((setup.hyperv.clone(), sys::of_hyperv(&kvm).map_err(refused("what it has of Hyper-V"))?.as_slice().to_vec()))
        } else {
            None
        };
        let vm = Arc::new(kvm.create_vm().map_err(refused("it does not make a machine"))?);
        let turn_on = |cap: u32, first: u64| vm.enable_cap(&kvm_enable_cap { cap, args: [first, 0, 0, 0], ..Default::default() });
        vm.set_identity_map_address(TAKEN.0).map_err(refused("its page of identity"))?;
        vm.set_tss_address(TAKEN.0 as usize + 0x1000).map_err(refused("its pages for real mode"))?;
        // A page is looked at again only when we say, and at the beginning all of them count as changed.
        turn_on(KVM_CAP_MANUAL_DIRTY_LOG_PROTECT2, (KVM_DIRTY_LOG_MANUAL_PROTECT_ENABLE | KVM_DIRTY_LOG_INITIALLY_SET).into()).map_err(refused("the log of what changes"))?;
        for cap in [KVM_CAP_EXCEPTION_PAYLOAD, KVM_CAP_X86_TRIPLE_FAULT_EVENT] {
            // Without them that part of the state is told in the way of before.
            let _ = turn_on(cap, 1);
        }
        let mut routes = Routes { chips: setup.chips == Chips::Kernel, ..Routes::default() };
        match setup.chips {
            Chips::Kernel => {
                vm.create_irq_chip().map_err(refused("its chips of interrupts"))?;
                vm.create_pit2(kvm_pit_config { flags: if setup.port_61 { KVM_PIT_SPEAKER_DUMMY } else { 0 }, ..Default::default() }).map_err(refused("its timer"))?;
                routes.give(&vm)?;
            }
            Chips::Split => {
                turn_on(KVM_CAP_SPLIT_IRQCHIP, LINES.into()).map_err(refused("the interrupts divided between it and us"))?;
                (routes.messages, routes.taken) = (vec![None; LINES as usize], vec![true; LINES as usize]);
            }
        }
        let names = kvm.get_msr_index_list().map_err(refused("which registers of the model there are"))?.as_slice().to_vec();
        let names = names.into_iter().filter(|n| !register::ALL.contains(n) || hyperv.is_some() && !register::OF_OTHERS.contains(n)).collect::<Vec<_>>();
        let page = kvm.get_vcpu_mmap_size().map_err(refused("how much it shares with a processor"))?;
        let beyond = cpuid::beyond(&kvm)?;
        let pins = Arc::new(Pins { vm: vm.clone(), high: Default::default() });
        let to = vm.clone();
        machine.set_signals(Arc::new(move |at, data| message(&to, Route { at, data })));
        let shared = Arc::new(Shared { vm, names: Mutex::new(names), events: Box::new(tell), on_end: Mutex::default(), slots: Mutex::default(), smm: setup.smm, controls: Arc::default(), hold: AtomicBool::new(false), gates: Mutex::default(), page, beyond, pieces: kvm.get_nr_memslots() });
        let its = shared.clone();
        machine.watch_memory(Space::MEMORY, Arc::new(move |memory| its.sees(memory, false)));
        if let Some(space) = setup.smm {
            let its = shared.clone();
            machine.watch_memory(space, Arc::new(move |memory| its.sees(memory, true)));
        }
        let mut made = Vm {
            cpus: Vec::new(),
            shared,
            machine: machine.clone(),
            kvm,
            chips: setup.chips,
            most: setup.most,
            hyperv,
            routes: Mutex::new(routes),
            pins,
            quiet: Arc::default(),
            stopped: Mutex::new(Some(Stopped { clock: 0, steady: false, timer: None, tsc: 0 })),
            fresh: ChipsState { clock: 0, steady: false, pics: Vec::new(), ioapic: Vec::new(), timer: Vec::new(), timer_flags: 0 },
            fresh_cpus: Vec::new(),
            parked: Vec::new(),
            begun: None,
            asked: BTreeMap::new(),
        };
        lock(&made.stopped).as_mut().unwrap().timer = made.timer()?;
        made.fresh = made.chips_state()?;
        Ok(made)
    }

    // ------------------------------------------------------------ memory

    /// Whether what the processors change in the memory is written down. At the beginning all of it counts as changed.
    pub fn log(&self, of: &Memory, on: bool) -> Result<(), Refused> {
        self.log_all(&[of], on)
    }
    /// As `log`, of a machine that has its memory in several.
    pub fn log_all(&self, of: &[&Memory], on: bool) -> Result<(), Refused> {
        let mut all = lock(&self.shared.slots);
        of.iter().try_for_each(|m| m.log(on))?;
        if !on || !all.log {
            all.gone = Gone::default();
        }
        all.log = on;
        for (n, s) in (0..).zip(&all.slots) {
            if let Some(s) = s {
                self.shared.slot(n, s, on, true).map_err(refused("it does not log a piece of memory"))?;
            }
        }
        if on {
            // The kernel says it only of what the guest may write in: there is also what it only reads, and what it does not see now.
            of.iter().flat_map(|m| m.pieces()).for_each(|(_, lent, _)| all.gone.add_all(log::run(&lent)));
        }
        Ok(())
    }
    /// From which address of `of` on, and a bit for each page that changed since it was forgotten, by a processor or by a device. `of` is any memory where the pages are: a board that has its memory in a space
    /// apart gives that one, and then those that the guest does not see now are told too. A page that was only read may come. What the devices wrote is forgotten by this alone.
    /// While the machine runs, a write that came out of the guest may end after this in a piece that is not seen any more. It is marked after it is written, so the next question tells it; whoever wants the last word asks after `stop`.
    pub fn changed(&self, of: &Memory) -> Result<Vec<Pages>, Refused> {
        Ok(self.changed_in(&[of])?.pop().unwrap_or_default())
    }
    /// As `changed`, for each one of several. What changed in a piece before it went away is told only once, and what is of a memory that is not in `of` waits for whoever asks for that one.
    pub fn changed_in(&self, of: &[&Memory]) -> Result<Vec<Vec<Pages>>, Refused> {
        let mut all = lock(&self.shared.slots);
        if !all.log {
            return Err(Refused::new("what changes in the memory is not being written down"));
        }
        let mut out: Vec<_> = of.iter().map(|of| log::none_of(of)).collect();
        // First those who can fail: they tell it again, and the others only once.
        for (n, s) in (0..).zip(&all.slots) {
            if let Some(s) = s.as_ref().filter(|s| !s.read_only) {
                let bits = self.shared.vm.get_dirty_log(s.number(n), s.lent.len()).map_err(refused("what changed in a piece of memory"))?;
                out.iter_mut().flatten().for_each(|((_, to), at)| log::join(to, *at, &bits, log::run(&s.lent)));
            }
        }
        for (n, of) in of.iter().enumerate() {
            for ((start, lent, _), (first, bits)) in of.pieces().zip(of.changed()) {
                // By their address, that here is that of `of`.
                let its = (first / PAGE, bits.len() as u64 * 64);
                for ((at, to), (_, pages)) in &mut out[n] {
                    log::join(to, (*at / PAGE, *pages), &bits, its);
                }
                // The notes are told once, and another one of them may be the same memory: it is told too, by its address in the engine.
                let whole = bits.len() as u64 * 64;
                let own = log::run(&lent).0;
                // If a page does not begin in the engine where it does for the guest, it is a part of two.
                let next = match (start % PAGE).cmp(&(lent.address() as u64 % PAGE)) {
                    Less => own + 1,
                    Equal => own,
                    Greater => own - 1,
                };
                for ((_, to), at) in out.iter_mut().enumerate().filter(|(m, _)| *m != n).flat_map(|(_, o)| o) {
                    log::join(to, *at, &bits, (own, whole));
                    log::join(to, *at, &bits, (next, whole));
                }
            }
        }
        all.gone.take(&mut out);
        Ok(out.into_iter().map(|one| one.into_iter().map(|(pages, _)| pages).collect()).collect())
    }
    /// Forgets those pages, that `changed` gave of the same memory. Whoever copies them does it after this. Those that the guest does not see any more have nothing to forget.
    pub fn forget(&self, of: &Memory, (start, bits): &Pages) -> Result<(), Refused> {
        let Some(at) = of.pieces().find(|(s, ..)| s / PAGE * PAGE == *start).map(|(_, lent, _)| log::run(&lent)) else { return Ok(()) };
        let all = lock(&self.shared.slots);
        for (n, s) in (0..).zip(&all.slots) {
            let Some(s) = s.as_ref().filter(|s| !s.read_only) else { continue };
            let its = log::run(&s.lent);
            let (from, end) = (at.0.max(its.0), (at.0 + at.1).min(its.0 + its.1));
            if from >= end {
                continue;
            }
            // The kernel takes them by 64, from the beginning of its piece on, up to its end; those without a bit stay as they were.
            let first = (from - its.0) / 64 * 64;
            let pages = (end - its.0).next_multiple_of(64).min(its.1) - first;
            for from in (first..first + pages).step_by(MOST_AT_ONCE as usize) {
                let pages = (first + pages - from).min(MOST_AT_ONCE);
                let mut these = vec![0; pages.div_ceil(64) as usize];
                log::join(&mut these, (its.0 + from, pages), bits, at);
                if these.iter().any(|w| *w != 0) {
                    sys::clear_log(&self.shared.vm, s.number(n), from, pages as u32, &mut these).map_err(refused("it does not forget what changed"))?;
                }
            }
        }
        Ok(())
    }

    // ------------------------------------------------------------ interrupts and bells

    /// The lines 0 to 23 of a PC, for `Machine::join_sink`, if the kernel has the chips.
    pub fn lines(&self) -> Result<Arc<dyn Sink>, Refused> {
        match self.chips {
            Chips::Kernel => Ok(self.pins.clone()),
            Chips::Split => Err(Refused::new("the chips of interrupts are ours: the lines go to them")),
        }
    }
    /// Where the line of an HPET goes that takes the place of the 8254: while it is high that of the kernel is quiet. For one line.
    pub fn quiet(&self) -> Arc<dyn Sink> {
        Arc::new(Quiet { vm: self.shared.vm.clone(), on: self.quiet.clone() })
    }
    /// How a chip asks for an SMI.
    pub fn smis(&self) -> Smis {
        Smis(self.shared.clone())
    }
    /// The end of each interrupt with a vector that a pin of level has, when the I/O APIC is ours. If one that is not of level has the same vector, its end is told too. It is called by a processor, that waits.
    pub fn on_end(&self, what: impl Fn(u8) + Send + Sync + 'static) {
        *lock(&self.shared.on_end) = Some(Arc::new(what));
    }
    /// A number for an interrupt that is a message and that is given from a file.
    pub fn new_route(&self) -> u32 {
        let mut r = lock(&self.routes);
        let n = r.taken.iter().position(|t| !t).unwrap_or(r.taken.len());
        if n == r.taken.len() {
            r.taken.push(false);
            r.messages.push(None);
        }
        r.taken[n] = true;
        r.first() + n as u32
    }
    /// Where those interrupts go; with `None`, nowhere. The kernel is told once for all of them. With the chips divided, 0 to 23 are the pins of our I/O APIC.
    pub fn set_routes(&self, all: &[(u32, Option<Route>)]) -> Result<(), Refused> {
        let mut r = lock(&self.routes);
        let first = r.first();
        let before = r.messages.clone();
        for (gsi, to) in all {
            let n = gsi.checked_sub(first).map(|n| n as usize).filter(|n| r.taken.get(*n) == Some(&true));
            let Some(n) = n else {
                r.messages = before;
                return Err(Refused::new(format!("there is no interrupt {gsi}")));
            };
            r.messages[n] = *to;
        }
        if r.messages == before {
            return Ok(());
        }
        r.give(&self.shared.vm).inspect_err(|_| r.messages = before)
    }
    pub fn free_route(&self, gsi: u32) -> Result<(), Refused> {
        self.set_routes(&[(gsi, None)])?;
        let mut r = lock(&self.routes);
        let n = (gsi - r.first()) as usize;
        r.taken[n] = false;
        Ok(())
    }
    /// Whoever writes in `from` gives that interrupt without coming through us.
    pub fn interrupt_from(&self, from: &EventFd, gsi: u32, on: bool) -> Result<(), Refused> {
        let vm = &self.shared.vm;
        if on { vm.register_irqfd(from, gsi) } else { vm.unregister_irqfd(from, gsi) }.map_err(refused("an interrupt from a file"))
    }
    /// A write of the guest there rings `to`, and the processor goes on without coming out. With `value`, only that one of that size.
    pub fn bell(&self, to: &EventFd, space: Space, at: u64, value: Option<(Size, u64)>, on: bool) -> Result<(), Refused> {
        bell(&self.shared.vm, to, space, at, value, on)
    }
    /// The machine in the kernel, for what goes on without this.
    pub(crate) fn file(&self) -> Arc<VmFd> {
        self.shared.vm.clone()
    }

    // ------------------------------------------------------------ processors

    /// What this node can give to the processor `id`.
    pub fn leaves(&self, id: u32) -> Result<Vec<Leaf>, Refused> {
        let mut leaves = cpuid::like_the_node(&self.kvm, id, self.most)?;
        self.leaves_for_windows(&mut leaves)?;
        Ok(leaves)
    }
    /// Adds what is given of Hyper-V to the leaves of a processor, and moves those of KVM; nothing if nothing was asked for.
    pub fn leaves_for_windows(&self, leaves: &mut Vec<Leaf>) -> Result<(), Refused> {
        self.hyperv.as_ref().map_or(Ok(()), |(h, kernel)| h.put(leaves, kernel))
    }
    /// What this node can give of each thing, for whoever makes a model of it. `tiles`: those of AMX are asked for, for the whole program; before there is any processor.
    pub fn offer(&self, tiles: bool) -> Result<Offer, Refused> {
        Offer::of(&self.kvm, tiles)
    }
    /// The speed of the TSC of a processor of here, in kHz.
    pub fn khz(&mut self) -> Result<Option<u32>, Refused> {
        if self.begun.is_none() && self.cpus.is_empty() {
            self.begun = Some(self.shared.vm.create_vcpu(0).map_err(refused("it does not make a processor"))?);
        }
        Ok(self.begun.as_ref().and_then(|fd| fd.get_tsc_khz().ok()).filter(|n| *n != 0))
    }
    /// One more processor, with its number in the APIC and its leaves of CPUID, with the machine stopped. The first one runs when the machine does, and the others wait to be called. One that was there before
    /// and comes back has the leaves that it had.
    pub fn add_cpu(&mut self, id: u32, leaves: &[Leaf]) -> Result<(), Refused> {
        self.add_model(id, &Model { leaves: leaves.to_vec(), ..Model::default() })
    }
    /// The same, with all that a model says.
    pub fn add_model(&mut self, id: u32, model: &Model) -> Result<(), Refused> {
        if self.cpus.iter().any(|c| c.id == id) {
            return Err(Refused::new(format!("there is already a processor {id}")));
        }
        if lock(&self.stopped).is_none() {
            return Err(Refused::new("a processor is added with the machine stopped"));
        }
        // The kernel makes no other one with the same number: whatever fails from here on, it is kept for the next time.
        if self.parked.iter().any(|p| p.0 == id && p.2.is_some()) && self.asked.get(&id) != Some(model) {
            return Err(Refused::new(format!("the processor {id} comes back as another one than it was, and the kernel does not let it change")));
        }
        let begun = if id == 0 { self.begun.take() } else { None };
        let (fd, fresh) = match self.parked.iter().position(|p| p.0 == id) {
            Some(n) => {
                let (_, fd, fresh) = self.parked.swap_remove(n);
                (fd, fresh)
            }
            None => (begun.map_or_else(|| self.shared.vm.create_vcpu(id.into()), Ok).map_err(refused("it does not make a processor"))?, None),
        };
        let comes_back = fresh.is_some();
        let fresh = match fresh.map_or_else(|| self.first_state(&fd, id, model), Ok) {
            Ok(fresh) => fresh,
            Err(why) => {
                self.parked.push((id, fd, None));
                return Err(why);
            }
        };
        self.asked.insert(id, model.clone());
        let cpu = match Cpu::new(self.shared.clone(), fd, id, self.machine.door(), self.shared.page) {
            Ok(cpu) => cpu,
            Err((why, fd)) => {
                self.parked.extend(fd.map(|fd| (id, fd, Some(fresh))));
                return Err(why);
            }
        };
        if let Err(why) = self.joins(&cpu, &fresh, comes_back) {
            self.parked.extend(cpu.finish().map(|fd| (id, fd, Some(fresh))));
            return Err(why);
        }
        self.fresh_cpus.push(fresh);
        self.cpus.push(cpu);
        Ok(())
    }
    /// What a new processor is told once, and how it is then.
    fn first_state(&self, fd: &VcpuFd, id: u32, model: &Model) -> Result<CpuState, Refused> {
        frequency(fd, model.khz.unwrap_or(0))?;
        let leaves = CpuId::from_entries(&model.leaves).map_err(|_| Refused::new("a processor has too many leaves of CPUID"))?;
        fd.set_cpuid2(&leaves).map_err(refused("it does not take the leaves of a processor"))?;
        if let Some((h, kernel)) = &self.hyperv {
            let turn_on = |cap: u32, first: u64| fd.enable_cap(&kvm_enable_cap { cap, args: [first, 0, 0, 0], ..Default::default() });
            if h.synic(kernel) {
                turn_on(KVM_CAP_HYPERV_SYNIC2, 0).map_err(refused("it does not turn on the controller of messages of Hyper-V"))?;
            }
            if h.enforce {
                turn_on(KVM_CAP_HYPERV_ENFORCE_CPUID, 1).map_err(refused("it does not hold the guest to what it was offered of Hyper-V"))?;
            }
        }
        {
            // All that is given has to be in the state too, or a reset and a move would lose it. The kernel does not name these for all.
            let mut names = lock(&self.shared.names);
            let banks = model.checks.map_or(0, |c| c as u32 & 0xff) * 4;
            let more: Vec<u32> = (BANKS..BANKS + banks).chain(model.registers.iter().map(|r| r.0)).filter(|n| !names.contains(n)).collect();
            names.extend(more);
        }
        if let Some(checks) = model.checks {
            sys::set_checks(fd, checks).map_err(refused("it does not take its machine check"))?;
        }
        write_msrs(fd, &model.registers)?;
        CpuState::of(&self.shared.vm, fd, id, &lock(&self.shared.names))
    }
    fn joins(&self, cpu: &Cpu, fresh: &CpuState, comes_back: bool) -> Result<(), Refused> {
        if comes_back {
            cpu.unsettle()?;
        }
        if comes_back || !self.cpus.is_empty() {
            // Its own state again: a kernel does not deliver to the APIC of a processor that came after the others ran until somebody sets it.
            cpu.give(&self.shared, fresh.clone(), false)?;
        }
        match self.cpus.first() {
            // They count together, however late one comes.
            Some(first) => cpu.set_ahead(first.counts()?.0)?,
            None => {
                let tsc = cpu.tsc()?;
                if let Some(s) = &mut *lock(&self.stopped) {
                    s.tsc = tsc;
                }
            }
        }
        Ok(())
    }
    /// Takes a processor out, with the machine stopped: its system has let it go. The first one stays.
    pub fn remove_cpu(&mut self, id: u32) -> Result<(), Refused> {
        if lock(&self.stopped).is_none() {
            return Err(Refused::new("a processor is taken out with the machine stopped"));
        }
        let n = self.cpus.iter().position(|c| c.id == id).filter(|n| *n > 0).ok_or_else(|| Refused::new(format!("the processor {id} cannot be taken out")))?;
        let (cpu, fresh) = (self.cpus.remove(n), self.fresh_cpus.remove(n));
        // The kernel cannot let go of it: it is kept for when it comes back.
        self.parked.extend(cpu.finish().map(|fd| (id, fd, Some(fresh))));
        Ok(())
    }
    pub fn cpus(&self) -> &[Cpu] {
        &self.cpus
    }

    /// The processors and the clocks go on.
    pub fn go(&self) -> Result<(), Refused> {
        let mut stopped = lock(&self.stopped);
        let Some(s) = &mut *stopped else { return Ok(()) };
        let vm = &self.shared.vm;
        if let Some(timer) = &mut s.timer {
            // Its times are on the clock of the machine until now.
            let ahead = self.ahead();
            timer.channels.iter_mut().for_each(|c| c.count_load_time = c.count_load_time.wrapping_sub(ahead));
            let quiet = lock(&self.quiet);
            timer.flags = timer.flags & !KVM_PIT_FLAGS_HPET_LEGACY | if *quiet { KVM_PIT_FLAGS_HPET_LEGACY } else { 0 };
            vm.set_pit2(timer).map_err(refused("it does not take its timer"))?;
        }
        vm.set_clock(&kvm_clock_data { clock: s.clock, ..Default::default() }).map_err(refused("it does not take its clock"))?;
        if let Some(first) = self.cpus.first() {
            // The counters went on by themselves. They go back to where they would be if they had stopped with the clock.
            let (clock, tsc, _) = self.both()?;
            let since = u128::from(clock.saturating_sub(s.clock)) * u128::from(first.counts()?.1) / 1_000_000;
            let by = tsc.wrapping_sub(s.tsc.wrapping_add(since as u64));
            for c in &self.cpus {
                c.set_back(by)?;
                c.was_stopped()?;
            }
        }
        self.machine.clock.start();
        *stopped = None;
        self.cpus.iter().for_each(|c| c.want(true));
        Ok(())
    }
    /// The processors do nothing for that time, and the clocks go on: a guest that writes faster than its memory can go to another computer is held back so.
    pub fn rest(&self, time: std::time::Duration) {
        let until = std::time::Instant::now() + time;
        self.cpus.iter().for_each(|c| c.rest(until));
    }
    /// All of it stops, with nothing half done, and the time of the guest too. It waits for each processor to end what it came out with, a write in memory and its mark too: `changed` after this tells all of them.
    pub fn stop(&self) -> Result<(), Refused> {
        let mut stopped = lock(&self.stopped);
        if stopped.is_some() {
            return Ok(());
        }
        self.cpus.iter().for_each(|c| c.want(false));
        self.cpus.iter().for_each(Cpu::wait_outside);
        self.machine.clock.stop();
        let (clock, tsc, steady) = self.both()?;
        *stopped = Some(Stopped { clock, steady, timer: self.timer()?, tsc });
        Ok(())
    }
    /// The clock of KVM and the counter of the first processor, at the same moment, and whether the clock goes by the counter of the node.
    fn both(&self) -> Result<(u64, u64, bool), Refused> {
        let c = self.shared.vm.get_clock().map_err(refused("its clock"))?;
        let steady = c.flags & KVM_CLOCK_TSC_STABLE != 0;
        let Some(first) = self.cpus.first() else { return Ok((c.clock, 0, steady)) };
        let (ahead, speed) = first.counts()?;
        // The kernel gives the counter of the node of that same moment, if its own clock goes by it. That of the guest is that and a distance, if it goes at the same speed.
        if c.flags & KVM_CLOCK_HOST_TSC != 0 && self.fresh_cpus.first().is_some_and(|f| f.tsc == speed) {
            return Ok((c.clock, c.host_tsc.wrapping_add(ahead), steady));
        }
        // If not, one after the other.
        Ok((c.clock, first.tsc()?, steady))
    }
    /// How far the clock of the machine is ahead of the one that the kernel counts its timer with.
    fn ahead(&self) -> i64 {
        let t = rustix::time::clock_gettime(rustix::time::ClockId::Monotonic);
        (self.machine.clock.now().0 as i64).wrapping_sub(t.tv_sec.wrapping_mul(Ns::SECOND as i64).wrapping_add(t.tv_nsec))
    }
    /// The timer of the kernel with its times on the clock of the machine.
    fn timer(&self) -> Result<Option<kvm_pit_state2>, Refused> {
        if self.chips == Chips::Split {
            return Ok(None);
        }
        let mut t = self.shared.vm.get_pit2().map_err(refused("its timer"))?;
        let ahead = self.ahead();
        t.channels.iter_mut().for_each(|c| c.count_load_time = c.count_load_time.wrapping_add(ahead));
        Ok(Some(t))
    }

    // ------------------------------------------------------------ states

    fn chips_state(&self) -> Result<ChipsState, Refused> {
        let stopped = lock(&self.stopped);
        let s = stopped.as_ref().ok_or_else(running)?;
        let vm = &self.shared.vm;
        let ours = self.chips == Chips::Split;
        Ok(ChipsState {
            clock: s.clock,
            steady: s.steady,
            pics: if ours { Vec::new() } else { [KVM_IRQCHIP_PIC_MASTER, KVM_IRQCHIP_PIC_SLAVE].iter().map(|n| sys::pic(vm, *n)).collect::<Result<_, _>>().map_err(refused("its 8259"))? },
            ioapic: if ours { Vec::new() } else { vec![sys::ioapic(vm).map_err(refused("its I/O APIC"))?] },
            timer: s.timer.iter().flat_map(|t| t.channels.iter().map(|c| counter(c, 0))).collect(),
            timer_flags: s.timer.as_ref().map_or(0, |t| t.flags),
        })
    }
    /// The states of the processors and of the kernel, of a machine that is stopped. Those of the devices are given by `Machine::take`.
    pub fn take(&self) -> Result<Vec<(String, Vec<u8>)>, Refused> {
        let mut out = vec![("kernel".to_string(), self.chips_state()?.to_bytes())];
        let tsc = lock(&self.stopped).as_ref().ok_or_else(running)?.tsc;
        let first = self.cpus.first().map_or(Ok((0, 0)), Cpu::counts)?.0;
        for c in &self.cpus {
            let mut state = c.state(&self.shared)?;
            // That of the moment when it stopped: it goes on counting.
            let own = tsc.wrapping_add(c.counts()?.0.wrapping_sub(first));
            state.msrs.iter_mut().filter(|m| m.0 == TSC).for_each(|m| m.1 = own);
            out.push((format!("cpu{}", c.id), state.to_bytes()));
        }
        Ok(out)
    }
    /// Puts them back in a machine that is stopped and has the same processors, after the devices have theirs. All are read before anything changes; if the kernel refuses one, this machine does not serve any more.
    pub fn put(&self, states: &[(String, Vec<u8>)]) -> Result<(), Refused> {
        if lock(&self.stopped).is_none() {
            return Err(running());
        }
        let of = |name: &str| states.iter().find(|(n, _)| n == name).map(|(_, s)| &s[..]).ok_or_else(|| Refused::new(format!("the state of {name} is missing")));
        let known = |n: &str| n == "kernel" || self.cpus.iter().any(|c| n == format!("cpu{}", c.id));
        if let Some((name, _)) = states.iter().find(|(n, _)| !known(n)) {
            return Err(Refused::new(format!("there is a state of {name}, and this machine has none")));
        }
        let chips = ChipsState::from_bytes(of("kernel")?)?;
        let kernel = usize::from(self.chips == Chips::Kernel);
        if (chips.pics.len(), chips.ioapic.len(), chips.timer.len()) != (2 * kernel, kernel, 3 * kernel) {
            return Err(Refused::new("the state is of a machine with its chips of interrupts in another place"));
        }
        let cpus = self.cpus.iter().map(|c| CpuState::from_bytes(of(&format!("cpu{}", c.id))?)).collect::<Result<Vec<_>, _>>()?;
        self.give(&chips, &cpus)
    }
    fn give(&self, chips: &ChipsState, cpus: &[CpuState]) -> Result<(), Refused> {
        let vm = &self.shared.vm;
        for (n, p) in (0..).zip(&chips.pics) {
            sys::set_pic(vm, n, p).map_err(refused("it does not take its 8259"))?;
        }
        for a in &chips.ioapic {
            sys::set_ioapic(vm, a).map_err(refused("it does not take its I/O APIC"))?;
        }
        let mut timer = None;
        if let [a, b, c] = &chips.timer[..] {
            timer = Some(kvm_pit_state2 { channels: [a, b, c].map(|c| to_counter(c, 0)), flags: chips.timer_flags, ..Default::default() });
        }
        for (n, (c, state)) in self.cpus.iter().zip(cpus).enumerate() {
            c.give(&self.shared, state.clone(), n == 0)?;
        }
        let tsc = cpus.first().and_then(|c| c.msrs.iter().find(|m| m.0 == TSC)).map_or(0, |m| m.1);
        *lock(&self.stopped) = Some(Stopped { clock: chips.clock, steady: chips.steady, timer, tsc });
        Ok(())
    }
    /// The processors and the chips of the kernel as when they were turned on, with the machine stopped. The devices are reset by `Machine::reset_all`.
    pub fn reset(&self) -> Result<(), Refused> {
        let clock = lock(&self.stopped).as_ref().ok_or_else(running)?.clock;
        for c in &self.cpus {
            c.unsettle()?;
        }
        // The time goes on.
        self.give(&ChipsState { clock, ..self.fresh.clone() }, &self.fresh_cpus)
    }
}

fn running() -> Refused {
    Refused::new("the machine is running")
}

/// Whether this node can have a machine at all.
pub fn there_is() -> bool {
    Kvm::new().is_ok_and(|k| k.check_extension(Cap::Irqchip))
}

/// See [`Vm::bell`].
pub(crate) fn bell(vm: &VmFd, to: &EventFd, space: Space, at: u64, value: Option<(Size, u64)>, on: bool) -> Result<(), Refused> {
    let at = match space {
        Space::PORTS => IoEventAddress::Pio(at),
        Space::MEMORY => IoEventAddress::Mmio(at),
        _ => return Err(Refused::new("a bell is in the memory or in the ports")),
    };
    macro_rules! ring {
        ($v:expr) => {
            if on { vm.register_ioevent(to, &at, $v) } else { vm.unregister_ioevent(to, &at, $v) }
        };
    }
    match value {
        None => ring!(NoDatamatch),
        Some((Size::One, v)) => ring!(v as u8),
        Some((Size::Two, v)) => ring!(v as u16),
        Some((Size::Four, v)) => ring!(v as u32),
        Some((Size::Eight, v)) => ring!(v),
    }
    .map_err(refused("a bell"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use oxhive_engine_base::memory::Part;

    const OF_A_CARD: Space = Space(10);
    const OF_ANOTHER: Space = Space(11);
    /// A machine with 64 KiB, and a card with as many that the guest does not see. `None`: there is no KVM here.
    fn with_a_card() -> Option<(Arc<Machine>, Vm, Memory, Memory)> {
        if !crate::there_is() {
            assert!(std::env::var_os("OXHIVE_KVM_MUST").is_none(), "there is no KVM here");
            return None;
        }
        let some = || Memory::new(vec![Part { start: 0, len: 0x1_0000, file: None, read_only: false }]).unwrap();
        let machine = Machine::new(oxhive_engine_base::Setup { memory: some(), held: false, nobody_in_ports: 0xff, nobody: 0 });
        machine.set_memory_of(OF_A_CARD, some());
        let vm = Vm::new(&machine, &Setup { most: 2, ..Setup::default() }, |e| panic!("{e:?}")).unwrap();
        let (own, card) = (machine.memory(), machine.memory_of(OF_A_CARD));
        Some((machine, vm, own, card))
    }
    /// It is written down from now on, and nothing has changed yet.
    fn begin(vm: &Vm, of: &[&Memory]) {
        vm.log_all(of, true).unwrap();
        for (of, all) in of.iter().zip(vm.changed_in(of).unwrap()) {
            all.iter().for_each(|p| vm.forget(of, p).unwrap());
        }
        assert!(vm.changed_in(of).unwrap().iter().flatten().all(|(_, b)| b.iter().all(|w| *w == 0)));
    }

    /// If the kernel does not say what changed in one piece, what is told only once waits for the next time.
    #[test]
    fn what_is_told_once_is_not_lost_when_the_kernel_fails() {
        let Some((_machine, vm, own, card)) = with_a_card() else { return };
        let of = [&own, &card];
        begin(&vm, &of);
        card.store_u8(0x3001, 1).unwrap();
        let first = log::run(&card.lend(0, 0x1_0000, false).unwrap()).0;
        let slot = {
            let mut all = lock(&vm.shared.slots);
            all.gone.add((first + 5, 1), &[1]);
            all.slots[0].clone().unwrap()
        };
        // One of which it writes nothing down.
        vm.shared.slot(0, &slot, false, true).unwrap();
        assert!(vm.changed_in(&of).unwrap_err().to_string().contains("what changed in a piece of memory"));
        vm.shared.slot(0, &slot, true, true).unwrap();
        assert_eq!(vm.changed_in(&of).unwrap()[1], [(0, vec![1 << 3 | 1 << 5])]);
        assert_eq!(vm.changed_in(&of).unwrap()[1], [(0, vec![0])], "and once");
    }

    /// The same memory in two places, whole and in part: a write in it is told of each one, whoever is asked first.
    #[test]
    fn a_memory_that_is_in_two_places_is_told_in_both() {
        let Some((machine, vm, own, card)) = with_a_card() else { return };
        machine.set_memory_of(OF_ANOTHER, card.clone());
        // Pages 4 to 7 of it, where its own would be 8 to 11.
        machine.window(0, Some(oxhive_engine_base::Window { space: Space::MEMORY, at: 0x8000, len: 0x4000, rank: 1, shows: (OF_A_CARD, 0x4000), read_only: false, written: None }));
        let its = [card, machine.memory_of(OF_ANOTHER), machine.memory()];
        for (card, twice, seen) in [(0, 1, 2), (1, 2, 0), (2, 0, 1), (2, 1, 0)] {
            let mut of = [&own; 3];
            (of[card], of[twice], of[seen]) = (&its[0], &its[1], &its[2]);
            begin(&vm, &of);
            of[twice].store_u8(0x5000, 1).unwrap();
            of[card].store_u8(0xf000, 1).unwrap();
            of[seen].store_u8(0x1000, 1).unwrap();
            let all = vm.changed_in(&of).unwrap();
            assert_eq!((&all[card], &all[twice]), (&vec![(0, vec![1 << 5 | 1 << 15])], &vec![(0, vec![1 << 5 | 1 << 15])]), "{card} {twice} {seen}");
            let of_it = |at: u64| all[seen].iter().find(|(s, _)| *s == at).unwrap().1[0];
            assert_eq!((of_it(0), of_it(0x8000), of_it(0xc000)), (0b10, 0b10, 0));
        }
    }

    /// The kernel makes no other processor with the same number: the one that could not begin is there for the next time.
    #[test]
    fn a_processor_that_cannot_begin_is_kept() {
        let Some((machine, mut vm, ..)) = with_a_card() else { return };
        let fd = vm.shared.vm.create_vcpu(0).unwrap();
        let Err((why, Some(fd))) = Cpu::new(vm.shared.clone(), fd, 0, machine.door(), 0) else { panic!("it has begun without its pages") };
        assert!(why.to_string().contains("the processor 0 cannot begin: the pages"), "{why}");
        assert!(lock(&vm.shared.controls).is_empty());
        assert!(vm.shared.vm.create_vcpu(0).is_err());
        let fresh = CpuState::of(&vm.shared.vm, &fd, 0, &lock(&vm.shared.names)).unwrap();
        vm.parked.push((0, fd, Some(fresh)));
        vm.asked.insert(0, Model::default());
        vm.add_cpu(0, &[]).unwrap();
        assert_eq!(vm.cpus().len(), 1);
        // One that the kernel had made already when something else was refused.
        let many = vec![Leaf::default(); 10_000];
        for _ in 0..2 {
            assert_eq!(vm.add_cpu(1, &many).unwrap_err().to_string(), "a processor has too many leaves of CPUID");
        }
        assert!(vm.shared.vm.create_vcpu(1).is_err());
        let leaves = vm.leaves(1).unwrap();
        for _ in 0..2 {
            vm.add_cpu(1, &leaves).unwrap();
            vm.remove_cpu(1).unwrap();
        }
        assert!(vm.add_cpu(1, &[]).is_err());
        vm.add_cpu(1, &leaves).unwrap();
        assert_eq!((vm.cpus().len(), vm.parked.len()), (2, 0));
    }

    #[test]
    fn no_address_of_a_guest_is_given_that_the_kernel_refuses() {
        const BEYOND: u64 = 1 << 46;
        let given = |start, len| given(start, len, BEYOND).collect::<Vec<_>>();
        // Up to the edge, over it, from it on, and at the end of all.
        assert_eq!(given(BEYOND - 0x2000, 0x2000), [(BEYOND - 0x2000, BEYOND)]);
        assert_eq!(given(BEYOND - 0x2000, 0x2001), [(BEYOND - 0x2000, BEYOND)]);
        assert_eq!(given(BEYOND - 0x2000, u64::MAX), [(BEYOND - 0x2000, BEYOND)]);
        for (start, len) in [(BEYOND, 1), (BEYOND, 0x1_0000), (1 << 52, 0x1_0000), (u64::MAX - 0xfff, 0x1000), (u64::MAX - 0xffff, 0x1_0000), (u64::MAX, 1)] {
            assert!(given(start, len).is_empty(), "{len:#x} at {start:#x}");
        }
        // Only whole pages.
        assert_eq!(given(0x1001, 0x2fff), [(0x2000, 0x4000)]);
        assert!(given(0x1001, 0x1ffe).is_empty() && given(0x1000, 0).is_empty());
        // The pages of the kernel.
        assert_eq!(given(0, 1 << 32), [(0, 0xfee0_0000), (0xfee0_1000, 0xfeff_c000), (0xff00_0000, 1 << 32)]);
        assert!(given(0xfee0_0000, 0x1000).is_empty() && given(0xfeff_d000, 0x1000).is_empty());
        assert_eq!(given(0xfedf_f000, 0x3000), [(0xfedf_f000, 0xfee0_0000), (0xfee0_1000, 0xfee0_2000)]);
        assert_eq!(given(0xfeff_d000, 0x4000), [(0xff00_0000, 0xff00_1000)]);
        assert_eq!(given(0xffff_0000, 0x1_0000), [(0xffff_0000, 1 << 32)]);
    }
}
