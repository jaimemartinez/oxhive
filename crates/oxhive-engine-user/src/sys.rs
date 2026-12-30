// Public: syscall(2), futex(2), sigaction(2), sigaltstack(2); System V ABI for AMD64
//! **What asks the kernel for something with addresses of the guest.** The guest's memory is this process's, so an address that is wrong is told by the kernel (`EFAULT`), and what this program itself looks at goes by [`read`] and [`write`], that say if it could not be.
#![allow(unsafe_code)]
use std::sync::OnceLock;

// A call that may wait. If a signal came before it began, it does not begin, and gives -512.
// `pending` is looked at in the last moment; the handler knows these addresses, and takes the thread out if it is between looking and calling.
std::arch::global_asm!(
    ".globl oxhive_user_call",
    ".globl oxhive_user_call_looks",
    ".globl oxhive_user_call_after",
    ".globl oxhive_user_call_out",
    "oxhive_user_call:",
    // rdi: whether there is a signal; rsi: the number; rdx: six arguments.
    "push rbx",
    "mov rbx, rdi",
    "mov rax, rsi",
    "mov r11, rdx",
    "mov rdi, [r11]",
    "mov rsi, [r11 + 8]",
    "mov rdx, [r11 + 16]",
    "mov r10, [r11 + 24]",
    "mov r8, [r11 + 32]",
    "mov r9, [r11 + 40]",
    "oxhive_user_call_looks:",
    "cmp dword ptr [rbx], 0",
    "jne oxhive_user_call_out",
    "syscall",
    "oxhive_user_call_after:",
    "pop rbx",
    "ret",
    "oxhive_user_call_out:",
    "mov rax, -512",
    "pop rbx",
    "ret",
);

unsafe extern "C" {
    fn oxhive_user_call(pending: *const u32, n: u64, args: *const [u64; 6]) -> i64;
    fn oxhive_user_call_looks();
    fn oxhive_user_call_after();
    fn oxhive_user_call_out();
}

/// Not to be told to the guest: the call has to be made again after the signal.
pub const AGAIN: i64 = -512;

/// Makes a call as it is.
///
/// # Safety
/// It does what the guest asked for, with its memory. Those that would take away something of ours are looked at before.
pub unsafe fn call(pending: *const u32, n: i64, args: [u64; 6]) -> i64 {
    // SAFETY: `args` is there while it runs, and `pending` is of the state of this thread.
    unsafe { oxhive_user_call(pending, n as u64, &args) }
}

/// The same, for what we ask and does not wait.
///
/// # Safety
/// As [`call`].
pub unsafe fn quick(n: i64, args: [u64; 6]) -> i64 {
    static NO: u32 = 0;
    loop {
        // SAFETY: what whoever calls says.
        let r = unsafe { call(&NO, n, args) };
        // A signal came just before it: it was not done.
        if r != AGAIN {
            return r;
        }
    }
}

/// If the thread was between looking and calling, it goes out without calling.
///
/// # Safety
/// `ip` is where the kernel stopped this thread, in the context of the handler.
pub unsafe fn unstick(ip: &mut i64) {
    let (looks, after) = (oxhive_user_call_looks as *const () as i64, oxhive_user_call_after as *const () as i64);
    if (looks..after).contains(ip) {
        *ip = oxhive_user_call_out as *const () as i64;
    }
}

type Copy_ = Box<dyn Fn(*mut u8, *const u8, usize) -> usize + Send + Sync>;
static COPY: OnceLock<Copy_> = OnceLock::new();

/// Who copies and says if it could not.
pub fn set_copy(f: Copy_) {
    let _ = COPY.set(f);
}

/// Something without pointers of ours nor holes that say something: any bytes are one of it.
///
/// # Safety
/// Only for numbers, and structures with `repr(C)` of numbers without holes.
pub unsafe trait Plain: Copy {}
macro_rules! plain { ($($t:ty),*) => { $(
    // SAFETY: a number.
    unsafe impl Plain for $t {}
)* } }
plain!(u8, u16, u32, u64, i32, i64);
// SAFETY: many of the same without holes.
unsafe impl<T: Plain, const N: usize> Plain for [T; N] {}

pub fn read<T: Plain>(at: u64) -> Option<T> {
    let mut v = std::mem::MaybeUninit::<T>::uninit();
    let left = COPY.get()?(v.as_mut_ptr().cast(), at as *const u8, size_of::<T>());
    // SAFETY: all its bytes were written, and any are good.
    (left == 0).then(|| unsafe { v.assume_init() })
}

/// As many as can be read.
pub fn read_bytes(at: u64, to: &mut [u8]) -> usize {
    to.len() - COPY.get().map_or(to.len(), |c| c(to.as_mut_ptr(), at as *const u8, to.len()))
}

pub fn write<T: Plain>(at: u64, v: T) -> bool {
    COPY.get().is_some_and(|c| c(at as *mut u8, (&raw const v).cast(), size_of::<T>()) == 0)
}

pub fn write_bytes(at: u64, v: &[u8]) -> bool {
    COPY.get().is_some_and(|c| c(at as *mut u8, v.as_ptr(), v.len()) == 0)
}

/// Up to the 0, that is not in what it gives.
pub fn text(at: u64) -> Option<Vec<u8>> {
    let mut v = Vec::new();
    while v.len() < 4096 {
        match read::<u8>(at + v.len() as u64)? {
            0 => return Some(v),
            b => v.push(b),
        }
    }
    None
}

/// The memory of the guest: `mmap` with an address that is of nobody else, or that it is known who it is of.
///
/// # Safety
/// With `MAP_FIXED`, what was there is lost.
pub unsafe fn map(at: u64, len: u64, prot: i32, flags: i32, fd: i32, offset: u64) -> i64 {
    // SAFETY: what whoever calls says.
    unsafe { quick(libc::SYS_mmap, [at, len, prot as u64, flags as u64, fd as i64 as u64, offset]) }
}

pub fn protect(at: u64, len: u64, prot: i32) -> i64 {
    // SAFETY: only what a program may do with the pages of the guest changes: whoever writes in one that cannot be written gets a fault, which is the guest's.
    unsafe { quick(libc::SYS_mprotect, [at, len, prot as u64, 0, 0, 0]) }
}

pub fn wake(at: u64) {
    // SAFETY: it only wakes up whoever waits at that address.
    unsafe { quick(libc::SYS_futex, [at, libc::FUTEX_WAKE as u64, 1, 0, 0, 0]) };
}

pub fn thread_id() -> i32 {
    // SAFETY: it only gives a number.
    unsafe { quick(libc::SYS_gettid, [0; 6]) as i32 }
}

pub fn leave(code: i32) -> ! {
    // SAFETY: it ends the process.
    unsafe { libc::_exit(code) }
}

#[repr(C, align(16))]
struct Float([u32; 128]);

/// The registers of floating point of the node, as `fxsave` leaves them, and those of the x87 as new.
pub fn float_out() -> [u32; 128] {
    let mut f = Float([0; 128]);
    // SAFETY: 512 bytes at a multiple of 16. No code of ours uses the x87.
    unsafe { std::arch::asm!("fxsave64 [{}]", "fninit", in(reg) &mut f) };
    f.0
}

/// The x87 as it was. The vectors go another way, and the way of rounding stays ours.
pub fn float_in(f: [u32; 128]) {
    let mut f = Float(f);
    f.0[6] = 0x1f80;
    f.0[7] = 0xffff;
    // SAFETY: the same, and what it changes besides is said.
    unsafe {
        std::arch::asm!("fxrstor64 [{}]", in(reg) &f, out("xmm0") _, out("xmm1") _, out("xmm2") _, out("xmm3") _, out("xmm4") _, out("xmm5") _, out("xmm6") _, out("xmm7") _,
            out("xmm8") _, out("xmm9") _, out("xmm10") _, out("xmm11") _, out("xmm12") _, out("xmm13") _, out("xmm14") _, out("xmm15") _,
            out("st(0)") _, out("st(1)") _, out("st(2)") _, out("st(3)") _, out("st(4)") _, out("st(5)") _, out("st(6)") _, out("st(7)") _)
    };
}
