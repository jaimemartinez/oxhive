// Public: Documentation/virt/kvm/api.rst of Linux; signal(7), madvise(2)
//! **The only place of this crate with `unsafe`**: what is asked of the kernel with addresses, and what it leaves in the page that it shares with each processor. Why each one holds:
//!
//! - The kernel writes in the memory of the guest while there is a slot with it. The `Lent` of each slot is kept until the slot is gone or the last processor is.
//! - Of the shared page, only the part of the union that the reason of the exit says is read. The lengths and places that the kernel leaves there are held against the room that there is, before there is any slice.
//! - The signal that takes a processor out only writes a byte of that page, of its own thread, and that thread takes the address away before it lets go of the page.
//! - The allocator is only asked to give back what nobody has.
#![allow(unsafe_code)]
use kvm_bindings::*;
use kvm_ioctls::{Error, Kvm, VcpuFd, VmFd};
use oxhive_engine_base::memory::Lent;
use std::cell::Cell;
use std::os::fd::AsRawFd;
use std::sync::Once;
use std::sync::atomic::{AtomicU8, Ordering};

// ---------------------------------------------------------------- memory

/// What was let go of goes back to the system. Making a machine takes much for a moment, and the allocator would keep it for as long as the machine lives.
pub fn give_back() {
    // SAFETY: it is given no address, and any thread may ask for it at any time.
    #[cfg(target_env = "gnu")]
    unsafe {
        libc::malloc_trim(0)
    };
}

/// Tells the kernel that this piece of memory is seen at `start`; with `there` in false, that nothing is.
pub(crate) fn slot(vm: &VmFd, slot: u32, start: u64, lent: &Lent, flags: u32, there: bool) -> Result<(), Error> {
    let region = kvm_userspace_memory_region { slot, flags, guest_phys_addr: start, memory_size: if there { lent.len() as u64 } else { 0 }, userspace_addr: lent.address() as u64 };
    // SAFETY: `lent` is all of it mapped, and whoever calls keeps it while the slot is there.
    unsafe { vm.set_user_memory_region(region) }
}

/// Before there is any thread. glibc gives threads up to 8 heaps for each processor of the node, and each keeps what its threads let go of; and each time that a large piece is let go of, it keeps larger ones the next time.
/// With 64 threads for a disk that was 19 MB for nothing in each machine, that never came back.
pub fn few_heaps() {
    // SAFETY: it is given no address, only how the allocator is to behave.
    #[cfg(target_env = "gnu")]
    unsafe {
        libc::mallopt(libc::M_ARENA_MAX, 2);
        libc::mallopt(libc::M_MMAP_THRESHOLD, 128 << 10);
        libc::mallopt(libc::M_TRIM_THRESHOLD, 128 << 10);
    }
}

/// Asks for big pages for it: fewer tables and fewer faults. If it cannot be nothing is lost.
pub(crate) fn big_pages(lent: &Lent) {
    // SAFETY: it is an advice about memory that is mapped; it changes nothing of what is in it.
    unsafe { libc::madvise(lent.address().cast(), lent.len(), libc::MADV_HUGEPAGE) };
}

const fn request(way: u64, number: u64, size: usize) -> libc::c_ulong {
    way << 30 | (size as u64) << 16 | (KVMIO as u64) << 8 | number
}
const READ_WRITE: u64 = 3;
const WRITE: u64 = 1;
const READ: u64 = 2;

/// Those pages are looked at again from now on: a bit for each one, 64 pages for each number, from a page that is a multiple of 64.
pub(crate) fn clear_log(vm: &VmFd, slot: u32, first_page: u64, pages: u32, bits: &mut [u64]) -> Result<(), Error> {
    if u64::from(pages) > bits.len() as u64 * 64 {
        return Err(Error::new(libc::EINVAL));
    }
    let what = kvm_clear_dirty_log { slot, num_pages: pages, first_page, __bindgen_anon_1: kvm_clear_dirty_log__bindgen_ty_1 { dirty_bitmap: bits.as_mut_ptr().cast() } };
    // SAFETY: the kernel reads `what` and a bit for each of the pages, and there are enough.
    let done = unsafe { libc::ioctl(vm.as_raw_fd(), request(READ_WRITE, 0xc0, size_of::<kvm_clear_dirty_log>()), &what) };
    if done < 0 { Err(Error::last()) } else { Ok(()) }
}

/// What this kernel can do of Hyper-V, as leaves of CPUID.
pub(crate) fn of_hyperv(kvm: &Kvm) -> Result<CpuId, Error> {
    let mut out = CpuId::new(64).map_err(|_| Error::new(libc::ENOMEM))?;
    // SAFETY: the kernel writes no more leaves than the number that is in it, and there is room for those.
    if unsafe { libc::ioctl(kvm.as_raw_fd(), request(READ_WRITE, 0xc1, size_of::<kvm_cpuid2>()), out.as_mut_fam_struct_ptr()) } < 0 {
        return Err(Error::last());
    }
    if out.as_fam_struct_ref().nent > 64 { Err(Error::new(libc::E2BIG)) } else { Ok(out) }
}

/// What the kernel can do of machine check, as IA32_MCG_CAP says it.
pub(crate) fn checks(kvm: &Kvm) -> Result<u64, Error> {
    let mut out = 0u64;
    // SAFETY: the kernel writes one number of 64 bits.
    if unsafe { libc::ioctl(kvm.as_raw_fd(), request(READ, 0x9d, size_of::<u64>()), &mut out) } < 0 { Err(Error::last()) } else { Ok(out) }
}
pub(crate) fn set_checks(cpu: &VcpuFd, what: u64) -> Result<(), Error> {
    // SAFETY: the kernel reads one number of 64 bits.
    if unsafe { libc::ioctl(cpu.as_raw_fd(), request(WRITE, 0x9c, size_of::<u64>()), &what) } < 0 { Err(Error::last()) } else { Ok(()) }
}
/// Asks that the guests of this program may have the tiles of AMX (Documentation/arch/x86/xstate.rst): ARCH_REQ_XCOMP_GUEST_PERM. Before the first processor is made.
pub(crate) fn tiles() -> bool {
    const FOR_GUESTS: libc::c_ulong = 0x1025;
    const TILES: libc::c_ulong = 18;
    // SAFETY: it is given two numbers and no address.
    unsafe { libc::syscall(libc::SYS_arch_prctl, FOR_GUESTS, TILES) == 0 }
}

// ---------------------------------------------------------------- coming out of a processor

thread_local! {
    /// The byte that has this processor not go in, of the page of the processor of this thread.
    static NOT_IN: Cell<*mut u8> = const { Cell::new(std::ptr::null_mut()) };
}

extern "C" fn out(_: libc::c_int) {
    let at = NOT_IN.get();
    if !at.is_null() {
        // SAFETY: `Pages` keeps it only while the page is mapped, and it is of this same thread.
        unsafe { AtomicU8::from_ptr(at) }.store(1, Ordering::Relaxed);
    }
}

fn signal() -> libc::c_int {
    libc::SIGRTMIN() + 1
}

/// A processor in the thread that runs it. While it lives, `call_out` of this thread takes it out.
///
/// It has the processor itself, so that its pages are never those of another one, and the pages that the kernel shares with the processor mapped once more, of its own: `VcpuFd` gives its by references to all of it, and an address taken from one of them is not good any more once there is another.
/// The mark of the signal and the bytes of the ports go only by this one.
///
/// No test shows that: what was wrong before was only so by the rules of the language, and gave the same machine code. Miri would see it, and it cannot run a processor of KVM.
pub(crate) struct Here {
    cpu: VcpuFd,
    thread: libc::pid_t,
    pages: Pages,
}
/// `whole` bytes from `page` on.
struct Pages {
    page: *mut u8,
    whole: usize,
}

/// This thread hears the signal from now on.
fn hear() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        // SAFETY: `how` is whole, with an empty mask, and `out` does nothing that a signal may not: it writes a byte.
        unsafe {
            let mut how: libc::sigaction = std::mem::zeroed();
            how.sa_sigaction = out as extern "C" fn(libc::c_int) as usize;
            how.sa_flags = libc::SA_RESTART;
            libc::sigemptyset(&mut how.sa_mask);
            libc::sigaction(signal(), &how, std::ptr::null_mut());
        }
    });
    // Whoever started this program may have had it blocked, and that goes down to each thread.
    // SAFETY: the set is whole before it is used, and it is of this thread alone.
    unsafe {
        let mut one: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut one);
        libc::sigaddset(&mut one, signal());
        libc::pthread_sigmask(libc::SIG_UNBLOCK, &one, std::ptr::null_mut());
    }
}

impl Here {
    /// `whole`: how long those pages are, as the kernel says. If it cannot be, the processor is given back: the kernel makes no other one with its number.
    pub(crate) fn new(cpu: VcpuFd, whole: usize) -> Result<Here, (VcpuFd, Error)> {
        if whole < size_of::<kvm_run>() || !NOT_IN.get().is_null() {
            // The signal finds the page of one.
            return Err((cpu, Error::new(if whole < size_of::<kvm_run>() { libc::EINVAL } else { libc::EBUSY })));
        }
        hear();
        // SAFETY: a new mapping where the system wants, of a file that is there; nothing of ours is under it.
        let page = unsafe { libc::mmap(std::ptr::null_mut(), whole, libc::PROT_READ | libc::PROT_WRITE, libc::MAP_SHARED, cpu.as_raw_fd(), 0) };
        if page == libc::MAP_FAILED {
            return Err((cpu, Error::last()));
        }
        let page = page.cast::<u8>();
        NOT_IN.set(page.wrapping_add(std::mem::offset_of!(kvm_run, immediate_exit)));
        // SAFETY: it asks for a number.
        Ok(Here { cpu, thread: unsafe { libc::gettid() }, pages: Pages { page, whole } })
    }
    /// For what is asked of it while it is outside. It is not given to be changed: another one in its place would not be the one of these pages.
    pub(crate) fn cpu(&self) -> &VcpuFd {
        &self.cpu
    }
    /// This thread does not run it any more.
    pub(crate) fn leave(self) -> VcpuFd {
        self.cpu
    }
    pub(crate) fn thread(&self) -> libc::pid_t {
        self.thread
    }
    /// It may go in again.
    pub(crate) fn may_go_in(&self) {
        // SAFETY: that byte is inside of the mapping, that lives as long as this, and everybody here touches it as an atomic.
        unsafe { AtomicU8::from_ptr(self.pages.page.add(std::mem::offset_of!(kvm_run, immediate_exit))) }.store(0, Ordering::Relaxed);
    }
}

impl Drop for Pages {
    fn drop(&mut self) {
        NOT_IN.set(std::ptr::null_mut());
        // SAFETY: it is the mapping that `new` made, and nobody has an address of it any more: what `run` gave lives no longer than the loan of this.
        unsafe { libc::munmap(self.page.cast(), self.whole) };
    }
}

/// The processor of that thread comes out, or does not go in the next time. What it had under way ends first.
pub(crate) fn call_out(thread: libc::pid_t) {
    // SAFETY: a signal to a thread of this process. If it has ended nobody gets it, and in another one of ours it does nothing.
    unsafe { libc::syscall(libc::SYS_tgkill, libc::getpid(), thread, signal()) };
}

// ---------------------------------------------------------------- why it came out

/// Why a processor came out.
pub(crate) enum Exit<'a> {
    /// `size` bytes, once or several times one after another.
    Ports { port: u16, size: usize, write: bool, data: &'a mut [u8] },
    /// `smm`: the processor was in SMM.
    Memory { at: u64, write: bool, data: &'a mut [u8], smm: bool },
    /// It was called out, or it was waiting to be started and somebody did.
    Called,
    /// The end of an interrupt of level, when the I/O APIC is ours.
    Ended(u8),
    /// It cannot go on: a fault in the fault of a fault.
    Shutdown,
    System(u32, u64),
    /// An instruction that the kernel could not do for it.
    Emulation,
    /// Everything else, and none of it should come.
    Broken(String),
}

/// Where in the pages shared with a processor, that are `whole` bytes, the bytes of a port are. `None`: what the kernel says is not inside of them.
fn room(offset: u64, size: u8, count: u32, whole: usize) -> Option<(usize, usize)> {
    let (from, len) = (usize::try_from(offset).ok()?, usize::from(size).checked_mul(usize::try_from(count).ok()?)?);
    (matches!(size, 1 | 2 | 4) && len != 0 && from >= size_of::<kvm_run>() && from.checked_add(len)? <= whole).then_some((from, len))
}

/// Goes in, and says why it came out. What it leaves in `data` is seen by the guest when it goes in again.
#[inline]
pub(crate) fn run(here: &mut Here) -> Exit<'_> {
    let Here { cpu, pages, .. } = here;
    // Not with `VcpuFd::run`, that makes a slice with the lengths of the kernel as they come.
    // SAFETY: it has no address. What the kernel writes is the page of this processor, that nobody else has, and the memory of the guest, that is in its slots.
    if unsafe { libc::ioctl(cpu.as_raw_fd(), request(0, 0x80, 0), 0) } < 0 {
        let e = Error::last();
        return match e.errno() {
            libc::EINTR | libc::EAGAIN => Exit::Called,
            _ => Exit::Broken(format!("the kernel does not run it: {e}")),
        };
    }
    let run = cpu.get_kvm_run();
    match run.exit_reason {
        KVM_EXIT_IO => {
            // SAFETY: the reason says that this is the part of the union that was written.
            let io = unsafe { run.__bindgen_anon_1.io };
            let Some((from, len)) = room(io.data_offset, io.size, io.count, pages.whole) else {
                return Exit::Broken(format!("the kernel left {} times {} bytes of a port at {:#x}, where they cannot be", io.count, io.size, io.data_offset));
            };
            // SAFETY: `room` has them inside of the pages that are shared, after the part with the mark of the signal, and nobody else has them while the processor is outside, that is as long as `here` is lent.
            let data = unsafe { std::slice::from_raw_parts_mut(pages.page.add(from), len) };
            Exit::Ports { port: io.port, size: io.size.into(), write: u32::from(io.direction) == KVM_EXIT_IO_OUT, data }
        }
        KVM_EXIT_MMIO => {
            // SAFETY: as above.
            let m = unsafe { &mut run.__bindgen_anon_1.mmio };
            let len = (m.len as usize).min(m.data.len());
            Exit::Memory { at: m.phys_addr, write: m.is_write != 0, data: &mut m.data[..len], smm: u32::from(run.flags) & KVM_RUN_X86_SMM != 0 }
        }
        KVM_EXIT_INTR => Exit::Called,
        // SAFETY: as above.
        KVM_EXIT_IOAPIC_EOI => Exit::Ended(unsafe { run.__bindgen_anon_1.eoi }.vector),
        KVM_EXIT_SHUTDOWN => Exit::Shutdown,
        KVM_EXIT_SYSTEM_EVENT => {
            // SAFETY: as above; the first number is there also when nothing was said in it.
            let (kind, first) = unsafe { (run.__bindgen_anon_1.system_event.type_, run.__bindgen_anon_1.system_event.__bindgen_anon_1.data[0]) };
            Exit::System(kind, first)
        }
        KVM_EXIT_HYPERV => {
            // SAFETY: as above, and of its own union the part that its kind says.
            unsafe {
                let h = &mut run.__bindgen_anon_1.hyperv;
                if h.type_ == KVM_EXIT_HYPERV_HCALL {
                    h.u.hcall.result = crate::hyperv::call(h.u.hcall.input);
                }
            }
            Exit::Called
        }
        KVM_EXIT_INTERNAL_ERROR => {
            // SAFETY: as above.
            let e = unsafe { run.__bindgen_anon_1.internal };
            if e.suberror == KVM_INTERNAL_ERROR_EMULATION {
                return Exit::Emulation;
            }
            let more = &e.data[..(e.ndata as usize).min(e.data.len())];
            Exit::Broken(format!("the kernel failed inside with it ({}): {more:x?}", e.suberror))
        }
        KVM_EXIT_FAIL_ENTRY => {
            // SAFETY: as above.
            let why = unsafe { run.__bindgen_anon_1.fail_entry }.hardware_entry_failure_reason;
            Exit::Broken(format!("the processor of the node does not take its state ({why:#x})"))
        }
        other => Exit::Broken(format!("it came out for a reason that is not known ({other})")),
    }
}

// ---------------------------------------------------------------- states that the crate gives with addresses

/// XSAVE, all that this kernel has of it.
pub(crate) fn xsave(vm: &VmFd, cpu: &VcpuFd) -> Result<Vec<u8>, Error> {
    let mut area = xsave_area(vm)?;
    // SAFETY: it is as long as this kernel says that it writes.
    unsafe { cpu.get_xsave2(&mut area) }?;
    let words = area.as_fam_struct_ref().xsave.region.iter().chain(area.as_slice());
    Ok(words.flat_map(|w| w.to_le_bytes()).collect())
}
pub(crate) fn set_xsave(vm: &VmFd, cpu: &VcpuFd, bytes: &[u8]) -> Result<(), Error> {
    let mut area = xsave_area(vm)?;
    let (words, rest) = bytes.as_chunks::<4>();
    let first = size_of::<kvm_xsave>() / 4;
    // One from a node with more than this one may be longer: what does not fit has to be empty.
    if !rest.is_empty() || words.len() < first || words.iter().skip(first + area.as_slice().len()).any(|w| *w != [0; 4]) {
        return Err(Error::new(libc::EINVAL));
    }
    // SAFETY: how many there are after the first ones is not touched.
    let region = unsafe { &mut area.as_mut_fam_struct().xsave.region };
    for (to, from) in region.iter_mut().zip(words) {
        *to = u32::from_le_bytes(*from);
    }
    for (to, from) in area.as_mut_slice().iter_mut().zip(&words[first..]) {
        *to = u32::from_le_bytes(*from);
    }
    // SAFETY: it is as long as this kernel says that it reads.
    unsafe { cpu.set_xsave2(&area) }
}
fn xsave_area(vm: &VmFd) -> Result<Xsave, Error> {
    let whole = usize::try_from(vm.check_extension_raw(KVM_CAP_XSAVE2.into())).unwrap_or(0);
    Xsave::new(whole.saturating_sub(size_of::<kvm_xsave>()).div_ceil(4)).map_err(|_| Error::new(libc::ENOMEM))
}

pub(crate) fn says_entries(vm: &VmFd) -> bool {
    vm.check_extension_raw(KVM_CAP_SREGS2.into()) > 0
}
fn sregs2(cpu: &VcpuFd) -> Result<kvm_sregs2, Error> {
    let mut out = kvm_sregs2::default();
    // SAFETY: the kernel writes one of these, that is only numbers.
    if unsafe { libc::ioctl(cpu.as_raw_fd(), request(READ, 0xcc, size_of::<kvm_sregs2>()), &mut out) } < 0 { Err(Error::last()) } else { Ok(out) }
}
/// The first entries of the pages of one with PAE and without 64 bits, as it has them now.
pub(crate) fn entries(cpu: &VcpuFd) -> Result<Option<[u64; 4]>, Error> {
    sregs2(cpu).map(|s| (s.flags & u64::from(KVM_SREGS2_FLAGS_PDPTRS_VALID) != 0).then_some(s.pdptrs))
}
/// After the other registers of the system, that stay.
pub(crate) fn set_entries(cpu: &VcpuFd, entries: [u64; 4]) -> Result<(), Error> {
    let mut s = sregs2(cpu)?;
    (s.flags, s.pdptrs) = (KVM_SREGS2_FLAGS_PDPTRS_VALID.into(), entries);
    // SAFETY: the kernel only reads it.
    if unsafe { libc::ioctl(cpu.as_raw_fd(), request(WRITE, 0xcd, size_of::<kvm_sregs2>()), &s) } < 0 { Err(Error::last()) } else { Ok(()) }
}

/// What a processor holds of the machines inside of its machine; nothing if this kernel has none.
pub(crate) fn nested(vm: &VmFd, cpu: &VcpuFd) -> Result<Vec<u64>, Error> {
    let len = usize::try_from(vm.check_extension_raw(KVM_CAP_NESTED_STATE.into())).unwrap_or(0).div_ceil(8);
    if len == 0 {
        return Ok(Vec::new());
    }
    let mut out = vec![0u64; len.max(size_of::<kvm_nested_state>() / 8)];
    // The size is the second half of the first number.
    out[0] = (out.len() as u64 * 8) << 32;
    // SAFETY: the kernel writes no more than the size that it is told, and that is what there is.
    if unsafe { libc::ioctl(cpu.as_raw_fd(), request(READ_WRITE, 0xbe, size_of::<kvm_nested_state>()), out.as_mut_ptr()) } < 0 {
        return Err(Error::last());
    }
    out.truncate(((out[0] >> 32) as usize).div_ceil(8));
    Ok(out)
}
/// How far the counter of this processor (TSC) is ahead of the one of the node.
pub(crate) fn ahead(cpu: &VcpuFd) -> Result<u64, Error> {
    let mut out = 0u64;
    let what = kvm_device_attr { addr: &raw mut out as u64, ..Default::default() };
    // SAFETY: the group 0 with the number 0 of a processor is this distance: the kernel writes 8 bytes at that address, that are there.
    if unsafe { libc::ioctl(cpu.as_raw_fd(), request(WRITE, 0xe2, size_of::<kvm_device_attr>()), &what) } < 0 { Err(Error::last()) } else { Ok(out) }
}
pub(crate) fn set_ahead(cpu: &VcpuFd, ahead: u64) -> Result<(), Error> {
    let what = kvm_device_attr { addr: &raw const ahead as u64, ..Default::default() };
    // SAFETY: the same, and it reads them.
    if unsafe { libc::ioctl(cpu.as_raw_fd(), request(WRITE, 0xe1, size_of::<kvm_device_attr>()), &what) } < 0 { Err(Error::last()) } else { Ok(()) }
}

pub(crate) fn set_nested(cpu: &VcpuFd, state: &[u64]) -> Result<(), Error> {
    if state.len() * 8 < size_of::<kvm_nested_state>() || (state[0] >> 32) as usize > state.len() * 8 {
        return Err(Error::new(libc::EINVAL));
    }
    // SAFETY: the kernel reads no more than the size that is in it, which was looked at.
    if unsafe { libc::ioctl(cpu.as_raw_fd(), request(WRITE, 0xbf, size_of::<kvm_nested_state>()), state.as_ptr()) } < 0 { Err(Error::last()) } else { Ok(()) }
}

/// One of the two 8259 of the kernel.
pub(crate) fn pic(vm: &VmFd, which: u32) -> Result<[u8; 16], Error> {
    let mut c = kvm_irqchip { chip_id: which, ..Default::default() };
    vm.get_irqchip(&mut c)?;
    // SAFETY: that chip is of this kind.
    let p = unsafe { c.chip.pic };
    Ok([
        p.last_irr, p.irr, p.imr, p.isr, p.priority_add, p.irq_base, p.read_reg_select, p.poll, p.special_mask, p.init_state, p.auto_eoi, p.rotate_on_auto_eoi, p.special_fully_nested_mode, p.init4, p.elcr, p.elcr_mask,
    ])
}
pub(crate) fn set_pic(vm: &VmFd, which: u32, s: &[u8; 16]) -> Result<(), Error> {
    let pic = kvm_pic_state {
        last_irr: s[0],
        irr: s[1],
        imr: s[2],
        isr: s[3],
        priority_add: s[4],
        irq_base: s[5],
        read_reg_select: s[6],
        poll: s[7],
        special_mask: s[8],
        init_state: s[9],
        auto_eoi: s[10],
        rotate_on_auto_eoi: s[11],
        special_fully_nested_mode: s[12],
        init4: s[13],
        elcr: s[14],
        elcr_mask: s[15],
    };
    vm.set_irqchip(&kvm_irqchip { chip_id: which, chip: kvm_irqchip__bindgen_ty_1 { pic }, ..Default::default() })
}

/// The I/O APIC of the kernel: where it is, its register, its id, what is noted, and its pins.
pub(crate) type IoApic = ([u64; 4], [u64; 24]);
pub(crate) fn ioapic(vm: &VmFd) -> Result<IoApic, Error> {
    let mut c = kvm_irqchip { chip_id: KVM_IRQCHIP_IOAPIC, ..Default::default() };
    vm.get_irqchip(&mut c)?;
    // SAFETY: that chip is of this kind.
    let a = unsafe { c.chip.ioapic };
    // SAFETY: both ways to see a pin are numbers of 64 bits.
    Ok(([a.base_address, a.ioregsel.into(), a.id.into(), a.irr.into()], a.redirtbl.map(|p| unsafe { p.bits })))
}
pub(crate) fn set_ioapic(vm: &VmFd, (first, pins): &IoApic) -> Result<(), Error> {
    let ioapic = kvm_ioapic_state {
        base_address: first[0],
        ioregsel: first[1] as u32,
        id: first[2] as u32,
        irr: first[3] as u32,
        pad: 0,
        redirtbl: pins.map(|bits| kvm_ioapic_state__bindgen_ty_1 { bits }),
    };
    vm.set_irqchip(&kvm_irqchip { chip_id: KVM_IRQCHIP_IOAPIC, chip: kvm_irqchip__bindgen_ty_1 { ioapic }, ..Default::default() })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Whoever starts this may have it blocked, and a thread has what the one that made it had: nobody would come out.
    #[test]
    fn a_signal_that_was_blocked_comes_too() {
        std::thread::spawn(|| {
            // SAFETY: a set of signals of this thread, whole before it is used.
            unsafe {
                let mut all: libc::sigset_t = std::mem::zeroed();
                libc::sigemptyset(&mut all);
                libc::sigaddset(&mut all, signal());
                assert_eq!(libc::pthread_sigmask(libc::SIG_BLOCK, &all, std::ptr::null_mut()), 0);
            }
            hear();
            let mut byte = 0u8;
            NOT_IN.set(&raw mut byte);
            // SAFETY: it asks for a number.
            call_out(unsafe { libc::gettid() });
            NOT_IN.set(std::ptr::null_mut());
            // SAFETY: it is of this thread, and nobody writes in it any more.
            assert_eq!(unsafe { std::ptr::read_volatile(&raw const byte) }, 1);
        })
        .join()
        .unwrap();
    }

    /// What cannot be gives the processor back, that is the only one with its number, and each thread runs one.
    #[test]
    fn a_processor_that_cannot_begin_is_not_lost() {
        let Ok(kvm) = Kvm::new() else {
            assert!(std::env::var_os("OXHIVE_KVM_MUST").is_none(), "there is no KVM here");
            return;
        };
        let vm = kvm.create_vm().unwrap();
        let whole = kvm.get_vcpu_mmap_size().unwrap();
        let (one, other) = (vm.create_vcpu(0).unwrap(), vm.create_vcpu(1).unwrap());
        let Err((one, why)) = Here::new(one, 0) else { panic!("without pages") };
        assert_eq!(why.errno(), libc::EINVAL);
        let one = Here::new(one, whole).map_err(|e| e.1).unwrap();
        let Err((other, why)) = Here::new(other, whole) else { panic!("two in a thread") };
        assert_eq!(why.errno(), libc::EBUSY);
        // The mark is in its own page, whoever the signal finds.
        call_out(one.thread());
        let mark = std::mem::offset_of!(kvm_run, immediate_exit);
        // SAFETY: inside of the pages of this one, that are mapped.
        let marked = |h: &Here| unsafe { AtomicU8::from_ptr(h.pages.page.add(mark)) }.load(Ordering::Relaxed);
        assert_eq!(marked(&one), 1);
        one.may_go_in();
        assert_eq!(marked(&one), 0);
        drop(one.leave());
        let other = Here::new(other, whole).map_err(|e| e.1).unwrap();
        call_out(other.thread());
        assert_eq!(marked(&other), 1);
    }

    /// Whatever the kernel leaves in the page, what comes out is inside of it.
    #[test]
    fn no_length_of_the_kernel_is_believed() {
        const WHOLE: usize = 3 << 12;
        assert_eq!((room(4096, 1, 1, WHOLE), room(4096, 4, 1024, WHOLE)), (Some((4096, 1)), Some((4096, 4096))));
        assert_eq!((room(WHOLE as u64 - 4, 4, 1, WHOLE), room(WHOLE as u64 - 4, 4, 2, WHOLE)), (Some((WHOLE - 4, 4)), None));
        let places = [0, 1, size_of::<kvm_run>() as u64 - 1, size_of::<kvm_run>() as u64, 4096, WHOLE as u64 - 1, WHOLE as u64, 1 << 31, 1 << 32, 1 << 63, u64::MAX];
        for offset in places {
            for size in 0..=u8::MAX {
                for count in [0, 1, 2, 1023, 1024, 4096, 1 << 30, 1 << 31, u32::MAX] {
                    if let Some((from, len)) = room(offset, size, count, WHOLE) {
                        assert!(len != 0 && len % usize::from(size) == 0 && from >= size_of::<kvm_run>() && from + len <= WHOLE, "{offset:#x} {size} {count}");
                    }
                }
            }
        }
    }
}
