// Public: Documentation/virt/kvm/api.rst of Linux; Intel SDM, volume 3
//! What a processor has, and what the chips of the kernel have, as states of the engine. All of it is asked of the kernel and given back whole: a register that the kernel names and that we do not know goes with
//! the rest, and one that the other kernel does not take is an error and not a loss.
use crate::hyperv::register::{self, WHO};
use crate::refused;
use crate::sys;
use kvm_bindings::*;
use kvm_ioctls::{VcpuFd, VmFd};
use oxhive_engine_base::{Refused, state};

state! {
    /// `kinds`: the type in bits 0 to 3, S 4, the level 5 and 6, present 7, AVL 8, L 9, DB 10, G 11, and 12 if it cannot be used.
    pub struct Segment: "segment", version 1 { pub base: u64, pub limit: u32, pub selector: u16, pub kinds: u16 }
}

state! {
    /// What was on its way to a processor. The bytes are in the order of `kvm_vcpu_events`.
    pub struct Events: "events", version 1 {
        pub exception: [u8; 4],
        pub error_code: u32,
        pub interrupt: [u8; 4],
        pub nmi: [u8; 3],
        pub sipi: u32,
        pub flags: u32,
        pub smi: [u8; 4],
        pub triple_fault: u8,
        pub payload: Option<u64>,
    }
}

state! {
    /// A whole processor.
    pub struct CpuState: "processor", version 1 {
        pub id: u32,
        /// In kHz.
        pub tsc: u32,
        /// RAX, RBX, RCX, RDX, RSI, RDI, RSP, RBP, R8 to R15, RIP, RFLAGS.
        pub registers: [u64; 18],
        /// CS, DS, ES, FS, GS, SS, TR, LDT.
        pub segments: [Segment; 8],
        /// GDT and IDT: where, and their limit.
        pub tables: [(u64, u16); 2],
        /// CR0, CR2, CR3, CR4, CR8, EFER, and the base of the APIC.
        pub control: [u64; 7],
        /// The four first entries of its pages, that one with PAE and without 64 bits reads only when CR3 is written: those of the memory may be others since. `None` if there are none, or if the kernel does not say it.
        pub entries: Option<[u64; 4]>,
        /// The interrupts that it had taken and not begun.
        pub taken: [u64; 4],
        pub xsave: Vec<u8>,
        pub xcrs: Vec<(u32, u64)>,
        pub msrs: Vec<(u32, u64)>,
        pub events: Events,
        /// Whether it runs, halted, or waits to be started.
        pub runs: u32,
        /// DR0 to DR3, DR6, DR7, and their flags.
        pub debug: [u64; 7],
        pub apic: [u8; 1024],
        pub nested: Vec<u64>,
    }
}

state! {
    pub struct Counter: "counter", version 1 {
        pub count: u32,
        pub latched: u16,
        /// Whether the count and the status are latched, the status, how it is read and written, what was written, the way of reading, its mode, BCD and its gate.
        pub rest: [u8; 10],
        /// On the clock of the machine; one that began before the machine is less than 0.
        pub loaded: i64,
    }
}

state! {
    /// The chips that the kernel has for the whole machine.
    pub struct ChipsState: "kernel", version 1 {
        /// Its clock for the guest.
        pub clock: u64,
        /// It goes by the counter of the node, that is the same in all of its processors.
        pub steady: bool,
        /// The two 8259. Empty if they are ours.
        pub pics: Vec<[u8; 16]>,
        /// The I/O APIC: where, its register, its id, what is noted; and its pins. Empty if it is ours.
        pub ioapic: Vec<([u64; 4], [u64; 24])>,
        pub timer: Vec<Counter>,
        pub timer_flags: u32,
    }
}

const FEATURE_CONTROL: u32 = 0x3a;
const TSC_DEADLINE: u32 = 0x6e0;
const PERF_GLOBAL: u32 = 0x38f;

fn segment(s: &kvm_segment) -> Segment {
    let bit = |v: u8, n: u32| u16::from(v & 1) << n;
    let kinds = u16::from(s.type_ & 15) | bit(s.s, 4) | u16::from(s.dpl & 3) << 5 | bit(s.present, 7) | bit(s.avl, 8) | bit(s.l, 9) | bit(s.db, 10) | bit(s.g, 11) | bit(s.unusable, 12);
    Segment { base: s.base, limit: s.limit, selector: s.selector, kinds }
}
fn to_segment(s: &Segment) -> kvm_segment {
    let bit = |n: u32| (s.kinds >> n & 1) as u8;
    kvm_segment {
        base: s.base,
        limit: s.limit,
        selector: s.selector,
        type_: (s.kinds & 15) as u8,
        present: bit(7),
        dpl: (s.kinds >> 5 & 3) as u8,
        db: bit(10),
        s: bit(4),
        l: bit(9),
        g: bit(11),
        avl: bit(8),
        unusable: bit(12),
        padding: 0,
    }
}

fn events(e: &kvm_vcpu_events) -> Events {
    Events {
        exception: [e.exception.injected, e.exception.nr, e.exception.has_error_code, e.exception.pending],
        error_code: e.exception.error_code,
        interrupt: [e.interrupt.injected, e.interrupt.nr, e.interrupt.soft, e.interrupt.shadow],
        nmi: [e.nmi.injected, e.nmi.pending, e.nmi.masked],
        sipi: e.sipi_vector,
        flags: e.flags,
        smi: [e.smi.smm, e.smi.pending, e.smi.smm_inside_nmi, e.smi.latched_init],
        triple_fault: e.triple_fault.pending,
        payload: (e.exception_has_payload != 0).then_some(e.exception_payload),
    }
}
fn to_events(e: &Events) -> kvm_vcpu_events {
    let mut out = kvm_vcpu_events::default();
    [out.exception.injected, out.exception.nr, out.exception.has_error_code, out.exception.pending] = e.exception;
    out.exception.error_code = e.error_code;
    [out.interrupt.injected, out.interrupt.nr, out.interrupt.soft, out.interrupt.shadow] = e.interrupt;
    [out.nmi.injected, out.nmi.pending, out.nmi.masked] = e.nmi;
    out.sipi_vector = e.sipi;
    // Without these two an NMI that waits, and where one that is being started begins, are left as they were.
    out.flags = e.flags | KVM_VCPUEVENT_VALID_NMI_PENDING | KVM_VCPUEVENT_VALID_SIPI_VECTOR;
    [out.smi.smm, out.smi.pending, out.smi.smm_inside_nmi, out.smi.latched_init] = e.smi;
    out.triple_fault.pending = e.triple_fault;
    out.exception_has_payload = e.payload.is_some().into();
    out.exception_payload = e.payload.unwrap_or(0);
    out
}

impl CpuState {
    /// Of a processor that is outside. The order is that of docs/engine-specs/kvm.md: asking whether it runs may change where it is.
    pub(crate) fn of(vm: &VmFd, cpu: &VcpuFd, id: u32, names: &[u32]) -> Result<CpuState, Refused> {
        let e = cpu.get_vcpu_events().map_err(refused("what was on its way to a processor"))?;
        let runs = cpu.get_mp_state().map_err(refused("whether a processor runs"))?.mp_state;
        let r = cpu.get_regs().map_err(refused("the registers"))?;
        let xsave = sys::xsave(vm, cpu).map_err(refused("the big registers"))?;
        let x = cpu.get_xcrs().map_err(refused("XCR0"))?;
        let s = cpu.get_sregs().map_err(refused("the registers of the system"))?;
        let entries = if sys::says_entries(vm) { sys::entries(cpu).map_err(refused("the first entries of the pages"))? } else { None };
        let mut msrs = read_msrs(cpu, names)?;
        // The kernel does not name the banks of errors: how many there are is said by the processor.
        let banks = read_msrs(cpu, &[MCG_CAP])?.first().map_or(0, |m| m.1 as u32 & 0xff);
        msrs.extend(read_msrs(cpu, &(BANKS..BANKS + banks * 4).filter(|n| !names.contains(n)).collect::<Vec<_>>())?);
        let apic = cpu.get_lapic().map_err(refused("the local APIC"))?.regs.map(|b| b as u8);
        let d = cpu.get_debug_regs().map_err(refused("the registers for debugging"))?;
        let nested = sys::nested(vm, cpu).map_err(refused("the machines inside of it"))?;
        Ok(CpuState {
            id,
            tsc: cpu.get_tsc_khz().unwrap_or(0),
            registers: [r.rax, r.rbx, r.rcx, r.rdx, r.rsi, r.rdi, r.rsp, r.rbp, r.r8, r.r9, r.r10, r.r11, r.r12, r.r13, r.r14, r.r15, r.rip, r.rflags],
            segments: [&s.cs, &s.ds, &s.es, &s.fs, &s.gs, &s.ss, &s.tr, &s.ldt].map(segment),
            tables: [(s.gdt.base, s.gdt.limit), (s.idt.base, s.idt.limit)],
            control: [s.cr0, s.cr2, s.cr3, s.cr4, s.cr8, s.efer, s.apic_base],
            entries,
            taken: s.interrupt_bitmap,
            xsave,
            xcrs: x.xcrs.iter().take(x.nr_xcrs as usize).map(|x| (x.xcr, x.value)).collect(),
            msrs,
            events: events(&e),
            runs,
            debug: [d.db[0], d.db[1], d.db[2], d.db[3], d.dr6, d.dr7, d.flags],
            apic,
            nested,
        })
    }

    /// Gives it to a processor that is outside and that has the same leaves of CPUID. What is of the whole machine goes only with the first one.
    pub(crate) fn give(&self, vm: &VmFd, cpu: &VcpuFd, first: bool) -> Result<(), Refused> {
        self.frequency(cpu)?;
        let only = |n: u32| self.msrs.iter().filter(|m| m.0 == n).copied().collect::<Vec<_>>();
        // First, so that one that is reset is no longer in VMX.
        write_msrs(cpu, &only(FEATURE_CONTROL))?;
        // The page of calls of Hyper-V is not taken away once nobody is inside.
        if first && self.msrs.contains(&(WHO, 0)) {
            write_msrs(cpu, &only(WHO + 1))?;
        }
        let [cs, ds, es, fs, gs, ss, tr, ldt] = self.segments.each_ref().map(to_segment);
        let [cr0, cr2, cr3, cr4, cr8, efer, apic_base] = self.control;
        let table = |t: (u64, u16)| kvm_dtable { base: t.0, limit: t.1, ..Default::default() };
        let (gdt, idt) = (table(self.tables[0]), table(self.tables[1]));
        cpu.set_sregs(&kvm_sregs { cs, ds, es, fs, gs, ss, tr, ldt, gdt, idt, cr0, cr2, cr3, cr4, cr8, efer, apic_base, interrupt_bitmap: self.taken }).map_err(refused("it does not take the registers of the system"))?;
        if let Some(entries) = self.entries
            && sys::says_entries(vm)
        {
            sys::set_entries(cpu, entries).map_err(refused("it does not take the first entries of the pages"))?;
        }
        if !self.nested.is_empty() {
            sys::set_nested(cpu, &self.nested).map_err(refused("it does not take the machines inside of it"))?;
        }
        let [rax, rbx, rcx, rdx, rsi, rdi, rsp, rbp, r8, r9, r10, r11, r12, r13, r14, r15, rip, rflags] = self.registers;
        cpu.set_regs(&kvm_regs { rax, rbx, rcx, rdx, rsi, rdi, rsp, rbp, r8, r9, r10, r11, r12, r13, r14, r15, rip, rflags }).map_err(refused("it does not take the registers"))?;
        sys::set_xsave(vm, cpu, &self.xsave).map_err(refused("it does not take the big registers"))?;
        let mut x = kvm_xcrs { nr_xcrs: self.xcrs.len() as u32, ..Default::default() };
        if self.xcrs.len() > x.xcrs.len() {
            return Err(Refused::new("the state has more registers of the kind of XCR0 than there can be"));
        }
        for (to, (xcr, value)) in x.xcrs.iter_mut().zip(&self.xcrs) {
            *to = kvm_xcr { xcr: *xcr, reserved: 0, value: *value };
        }
        cpu.set_xcrs(&x).map_err(refused("it does not take XCR0"))?;
        // The counters begin when everything about them is there.
        let late = [FEATURE_CONTROL, PERF_GLOBAL, TSC_DEADLINE];
        write_msrs(cpu, &self.msrs.iter().filter(|m| !late.contains(&m.0) && (first || !register::of_the_machine(m.0))).copied().collect::<Vec<_>>())?;
        write_msrs(cpu, &only(PERF_GLOBAL))?;
        cpu.set_lapic(&kvm_lapic_state { regs: self.apic.map(|b| b as _) }).map_err(refused("it does not take the local APIC"))?;
        cpu.set_vcpu_events(&to_events(&self.events)).map_err(refused("it does not take what was on its way"))?;
        cpu.set_mp_state(kvm_mp_state { mp_state: self.runs }).map_err(refused("it does not take whether it runs"))?;
        // It means something once the timer of the APIC is in that mode.
        write_msrs(cpu, &only(TSC_DEADLINE))?;
        let [a, b, c, d, dr6, dr7, flags] = self.debug;
        cpu.set_debug_regs(&kvm_debugregs { db: [a, b, c, d], dr6, dr7, flags, ..Default::default() }).map_err(refused("it does not take the registers for debugging"))
    }

    /// If this node counts at another speed and cannot say it otherwise, it only goes on when nobody would notice.
    fn frequency(&self, cpu: &VcpuFd) -> Result<(), Refused> {
        let own = cpu.get_tsc_khz().unwrap_or(0);
        if self.tsc == 0 || self.tsc == own || cpu.set_tsc_khz(self.tsc).is_ok() {
            return Ok(());
        }
        if u64::from(self.tsc.abs_diff(own)) * 1_000_000 < u64::from(own) * 250 {
            return Ok(());
        }
        Err(Refused::new(format!("TSC frequency mismatch between VM ({} kHz) and host ({own} kHz), and TSC scaling unavailable", self.tsc)))
    }
}

/// The values of those that this processor has. One that the kernel names for all and that this one does not have is not there.
pub(crate) fn read_msrs(cpu: &VcpuFd, names: &[u32]) -> Result<Vec<(u32, u64)>, Refused> {
    let mut out = Vec::with_capacity(names.len());
    let mut left = names;
    while !left.is_empty() {
        let entries: Vec<_> = left.iter().take(KVM_MAX_MSR_ENTRIES).map(|index| kvm_msr_entry { index: *index, ..Default::default() }).collect();
        let mut msrs = Msrs::from_entries(&entries).map_err(|_| Refused::new("KVM: too many registers"))?;
        let n = cpu.get_msrs(&mut msrs).map_err(refused("the registers of the model"))?;
        out.extend(msrs.as_slice().iter().take(n).map(|m| (m.index, m.data)));
        // It stops at the first one that it cannot read.
        left = &left[(n + usize::from(n < entries.len())).min(left.len())..];
    }
    Ok(out)
}

/// All of them, or it says which one cannot be. One that already has that value needs no writing.
fn write_msrs(cpu: &VcpuFd, all: &[(u32, u64)]) -> Result<(), Refused> {
    let mut left = all;
    while !left.is_empty() {
        let entries: Vec<_> = left.iter().take(KVM_MAX_MSR_ENTRIES).map(|(index, data)| kvm_msr_entry { index: *index, data: *data, ..Default::default() }).collect();
        let msrs = Msrs::from_entries(&entries).map_err(|_| Refused::new("KVM: too many registers"))?;
        let n = cpu.set_msrs(&msrs).map_err(refused("it does not take the registers of the model"))?;
        left = &left[n.min(left.len())..];
        if n < entries.len()
            && let Some((index, data)) = left.first()
        {
            if read_msrs(cpu, &[*index])?.first() != Some(&(*index, *data)) {
                return Err(Refused::new(format!("KVM: this node does not take the register {index:#x} of a processor with {data:#x}")));
            }
            left = &left[1..];
        }
    }
    Ok(())
}

pub(crate) fn counter(c: &kvm_pit_channel_state, ahead: i64) -> Counter {
    Counter {
        count: c.count,
        latched: c.latched_count,
        rest: [c.count_latched, c.status_latched, c.status, c.read_state, c.write_state, c.write_latch, c.rw_mode, c.mode, c.bcd, c.gate],
        loaded: c.count_load_time.wrapping_add(ahead),
    }
}
pub(crate) fn to_counter(c: &Counter, ahead: i64) -> kvm_pit_channel_state {
    let [count_latched, status_latched, status, read_state, write_state, write_latch, rw_mode, mode, bcd, gate] = c.rest;
    kvm_pit_channel_state {
        count: c.count,
        latched_count: c.latched,
        count_latched,
        status_latched,
        status,
        read_state,
        write_state,
        write_latch,
        rw_mode,
        mode,
        bcd,
        gate,
        count_load_time: c.loaded.wrapping_sub(ahead),
    }
}

pub(crate) const TSC: u32 = 0x10;
/// How many banks of errors a processor has, and the first of the four registers of each one.
const MCG_CAP: u32 = 0x179;
const BANKS: u32 = 0x400;

/// Its counter goes back that much, and with it the moment when the timer of its APIC goes off, that is said in the same count. If it went off while the processor was stopped it comes early, once.
pub(crate) fn set_back(cpu: &VcpuFd, by: u64) -> Result<(), Refused> {
    let ahead = sys::ahead(cpu).map_err(refused("the counter of a processor"))?;
    let deadline = read_msrs(cpu, &[TSC_DEADLINE])?;
    sys::set_ahead(cpu, ahead.wrapping_sub(by)).map_err(refused("it does not move the counter of a processor"))?;
    if deadline.iter().any(|d| d.1 != 0) { write_msrs(cpu, &deadline) } else { Ok(()) }
}
pub(crate) fn tsc(cpu: &VcpuFd) -> Result<u64, Refused> {
    read_msrs(cpu, &[TSC])?.first().map(|m| m.1).ok_or_else(|| Refused::new("KVM: a processor without TSC"))
}
