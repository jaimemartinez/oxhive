// Spec: docs/engine-specs/plugins.md
// Public: "QEMU TCG Plugins", in the manual of QEMU; dlopen(3)
//! The libraries that are told of what the guest executes, with the interface that they were built for. They look for the functions `qemu_plugin_...` in this program, that `build.rs` exports.
//!
//! All that they ask for in a block is written in it ([`oxhive_engine_translate::watch`]). A number for each processor is in a [`Board`], that never moves: it has room from the beginning for all the processors that there can be, and the kernel gives memory only for those that are used.
#![allow(unsafe_code)]
// What the names of the interface ask of who calls them is in its manual.
#![allow(clippy::missing_safety_doc)]
use crate::arch::{Arch, Register};
use crate::process::Process;
use crate::{log, sys};
use oxhive_engine_translate::ir::Helper;
use oxhive_engine_translate::state::State;
use oxhive_engine_translate::watch::{Act, DATUM, One, PROCESSOR, SIGN, Seen, WRITES, Watcher};
use std::cell::Cell;
use std::ffi::{CStr, CString, OsString, c_char, c_int, c_void};
use std::os::unix::ffi::OsStrExt;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock, RwLock, RwLockReadGuard};

/// How many processors may have been at once. The numbers of the processes of Linux are not more, if nobody changed it.
const MOST: usize = 1 << 15;

/// What a plugin wants to be told of. The function is kept as a number, 0 for none.
#[derive(Clone, Copy, PartialEq, Eq)]
enum On {
    Begin,
    End,
    Idle,
    Resume,
    Block,
    Flush,
    Call,
    Return,
    Exit,
}

struct Plugin {
    id: u64,
    library: usize,
    /// By the number of [`On`], and what is given to the last one.
    on: [AtomicUsize; 9],
    data: AtomicUsize,
    gone: AtomicBool,
}

/// Asked for with `reset` or `uninstall`, to be done when nobody runs.
struct Asked {
    id: u64,
    then: usize,
    out: bool,
}

#[derive(Default)]
struct Processors {
    /// The state of each one, or 0 if its number is free.
    of: Vec<usize>,
    /// One more than the greatest number that there was.
    most: u32,
}

/// What does not depend on the architecture, for the functions of the interface.
struct Guest {
    path: CString,
    code: [u64; 3],
    registers: &'static [Register],
    read: fn(&State, usize, &mut Vec<u8>),
}

static PLUGINS: OnceLock<Vec<Plugin>> = OnceLock::new();
static ASKED: Mutex<Vec<Asked>> = Mutex::new(Vec::new());
static WANTED: AtomicBool = AtomicBool::new(false);
static ENDED: AtomicBool = AtomicBool::new(false);
static PROCESSORS: Mutex<Processors> = Mutex::new(Processors { of: Vec::new(), most: 0 });
static GUEST: OnceLock<Guest> = OnceLock::new();
/// Read by who calls a plugin out of the code of the guest: nobody may be there when one goes.
static BUSY: RwLock<()> = RwLock::new(());
static LOGS: AtomicBool = AtomicBool::new(false);

thread_local! {
    static SELF: Cell<*mut State> = const { Cell::new(std::ptr::null_mut()) };
}

fn held<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}
fn busy() -> RwLockReadGuard<'static, ()> {
    BUSY.read().unwrap_or_else(|e| e.into_inner())
}
fn all() -> impl Iterator<Item = &'static Plugin> {
    PLUGINS.get().into_iter().flatten().filter(|p| !p.gone.load(Ordering::Acquire))
}
fn by(id: u64) -> Option<&'static Plugin> {
    all().find(|p| p.id == id)
}
pub fn any() -> bool {
    PLUGINS.get().is_some()
}

impl Plugin {
    fn told(&self, what: On) -> Option<usize> {
        Some(self.on[what as usize].load(Ordering::Acquire)).filter(|f| *f != 0)
    }
    fn nothing(&self) {
        self.on.iter().for_each(|f| f.store(0, Ordering::Release));
    }
}

/// What the plugin has of ours, for as long as it is being told of a block.
unsafe fn of<'a, T>(p: *const T) -> &'a T {
    // SAFETY: whoever calls gives back what was given to it.
    unsafe { &*p }
}
unsafe fn mine<'a, T>(p: *mut T) -> &'a mut T {
    // SAFETY: the same, and only one thread at a time has it.
    unsafe { &mut *p }
}

type OnProcessor = unsafe extern "C" fn(u64, u32);
type Installed = unsafe extern "C" fn(u64, *const Info, c_int, *mut *mut c_char) -> c_int;

#[repr(C)]
struct Info {
    name: *const c_char,
    versions: [c_int; 2],
    system: bool,
    processors: [c_int; 2],
}

fn why() -> String {
    // SAFETY: it gives a text of its own, or nothing.
    unsafe {
        let t = libc::dlerror();
        if t.is_null() { String::new() } else { CStr::from_ptr(t).to_string_lossy().into_owned() }
    }
}

/// What `-plugin` says: the path, and what is for the plugin.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Asks {
    pub path: String,
    pub args: Vec<String>,
}

/// Adds one of those. A path that is there already gets more options.
pub fn asks(list: &mut Vec<Asks>, text: &str) -> Result<(), String> {
    let mut now = None;
    for (i, part) in text.split(',').enumerate() {
        let path = match part.split_once('=') {
            Some(("file", p)) => Some(p),
            None if i == 0 => Some(part),
            _ => None,
        };
        if let Some(path) = path {
            if path.is_empty() {
                return Err("requires a non-empty argument".into());
            }
            now = Some(list.iter().position(|a| a.path == path).unwrap_or_else(|| {
                list.push(Asks { path: path.into(), args: Vec::new() });
                list.len() - 1
            }));
            continue;
        }
        let Some(k) = now else { return Err("missing earlier '-plugin file=' option".into()) };
        list[k].args.push(match part.split_once('=') {
            Some(("arg", x)) if x.contains('=') => x.into(),
            Some(("arg", x)) => format!("{x}=on"),
            Some(_) => part.into(),
            None => format!("{part}=on"),
        });
    }
    Ok(())
}

/// Opens them. Before any thread of the guest begins.
pub fn open<A: Arch>(p: &'static Process<A>, code: [u64; 3], list: &[Asks], logs: bool) -> Result<(), String> {
    if list.is_empty() {
        return Ok(());
    }
    LOGS.store(logs, Ordering::Relaxed);
    let path = CString::new(p.program.as_bytes()).unwrap_or_default();
    let _ = GUEST.set(Guest { path, code, registers: A::REGISTERS, read: A::register });
    std::hint::black_box(names());
    let mut plugins = Vec::new();
    let mut install = Vec::new();
    for (i, a) in list.iter().enumerate() {
        let fail = |t: String| format!("Could not load plugin {}: {t}", a.path);
        let path = CString::new(a.path.as_str()).map_err(|e| fail(e.to_string()))?;
        // SAFETY: the user asked for this library: what it does when it is opened is what the user wants. The names have the types that the interface gives to them.
        let (library, begin) = unsafe {
            let library = libc::dlopen(path.as_ptr(), libc::RTLD_NOW);
            if library.is_null() {
                return Err(fail(why()));
            }
            let begin = libc::dlsym(library, c"qemu_plugin_install".as_ptr());
            if begin.is_null() {
                return Err(fail(why()));
            }
            let version = libc::dlsym(library, c"qemu_plugin_version".as_ptr());
            if version.is_null() {
                return Err(fail(format!("plugin does not declare API version {}", why())));
            }
            match *version.cast::<c_int>() {
                v if v < 2 => return Err(fail(format!("plugin requires API version {v}, but this QEMU supports only a minimum version of 2"))),
                v if v > 4 => return Err(fail(format!("plugin requires API version {v}, but this QEMU supports only up to version 4"))),
                _ => {}
            }
            (library as usize, std::mem::transmute::<*mut c_void, Installed>(begin))
        };
        plugins.push(Plugin { id: i as u64 + 1, library, on: Default::default(), data: AtomicUsize::new(0), gone: AtomicBool::new(false) });
        install.push((begin, a));
    }
    let _ = PLUGINS.set(plugins);
    let name = CString::new(A::NAME).unwrap_or_default();
    let info = Info { name: name.as_ptr(), versions: [2, 4], system: false, processors: [0, 0] };
    for (i, (begin, a)) in install.into_iter().enumerate() {
        // They stay for as long as the plugin, that is until the end.
        let mut args: Vec<*mut c_char> = a.args.iter().map(|t| CString::new(t.as_str()).unwrap_or_default().into_raw()).collect();
        args.push(std::ptr::null_mut());
        let args = args.leak();
        // SAFETY: as its manual says it; `info` is there during the call.
        let r = unsafe { begin(i as u64 + 1, &info, args.len() as c_int - 1, args.as_mut_ptr()) };
        if r != 0 {
            return Err(format!("Could not load plugin {}: qemu_plugin_install returned error code {r}", a.path));
        }
    }
    p.engine.watch(Box::new(Blocks));
    Ok(())
}

// ---------------------------------------------------------------- what this program tells

/// The thread that calls is a new processor.
pub fn begins(s: *mut State) {
    if !any() {
        return;
    }
    let n = {
        let mut p = held(&PROCESSORS);
        let n = p.of.iter().position(|s| *s == 0).unwrap_or(p.of.len());
        if n == p.of.len() {
            p.of.push(0);
        }
        p.of[n] = s as usize;
        p.most = p.most.max(n as u32 + 1);
        n
    };
    assert!(n < MOST, "there are too many processors for the plugins");
    SELF.set(s);
    // SAFETY: the state is of this thread.
    unsafe { (*s).regs[PROCESSOR as usize] = n as u64 };
    on_processor(On::Begin, n as u32);
}

fn on_processor(what: On, n: u32) {
    if ENDED.load(Ordering::Acquire) {
        return;
    }
    let _here = busy();
    for p in all() {
        if let Some(f) = p.told(what) {
            // SAFETY: the function that the plugin gave for this.
            unsafe { std::mem::transmute::<usize, OnProcessor>(f)(p.id, n) };
        }
    }
}

fn number() -> u32 {
    let s = SELF.get();
    // SAFETY: it is that of this thread, or none.
    if s.is_null() { 0 } else { unsafe { (*s).regs[PROCESSOR as usize] as u32 } }
}

pub fn ends() {
    if any() {
        let n = number();
        on_processor(On::End, n);
        held(&PROCESSORS).of[n as usize] = 0;
        SELF.set(std::ptr::null_mut());
    }
}

/// In the child of a `fork` only this one is left, with its number.
pub fn alone() {
    if any() {
        let n = number() as usize;
        held(&PROCESSORS).of.iter_mut().enumerate().for_each(|(i, s)| if i != n { *s = 0 });
    }
}

pub fn called(n: i64, args: &[u64; 6]) {
    type F = unsafe extern "C" fn(u64, u32, i64, u64, u64, u64, u64, u64, u64, u64, u64);
    let _here = busy();
    for p in all() {
        if let Some(f) = p.told(On::Call) {
            // SAFETY: the function that the plugin gave for this.
            unsafe { std::mem::transmute::<usize, F>(f)(p.id, number(), n, args[0], args[1], args[2], args[3], args[4], args[5], 0, 0) };
        }
    }
}

pub fn answered(n: i64, r: i64) {
    type F = unsafe extern "C" fn(u64, u32, i64, i64);
    let _here = busy();
    for p in all() {
        if let Some(f) = p.told(On::Return) {
            // SAFETY: the function that the plugin gave for this.
            unsafe { std::mem::transmute::<usize, F>(f)(p.id, number(), n, r) };
        }
    }
}

/// The functions of the program, for who asks where an instruction is.
static NAMES: std::sync::OnceLock<Vec<(u64, u64, CString)>> = std::sync::OnceLock::new();

pub fn set_names(names: Vec<(u64, u64, CString)>) {
    let _ = NAMES.set(names);
}

fn name(pc: u64) -> Option<&'static CString> {
    let all = NAMES.get()?;
    let (at, len, name) = &all[..all.partition_point(|f| f.0 <= pc)].last()?;
    // One that does not say how long it is goes up to the next.
    (*len == 0 || pc - at < *len).then_some(name)
}

/// Whether one of them asked to begin again, or to go.
pub fn wanted() -> bool {
    WANTED.load(Ordering::Acquire)
}

/// Does it. Whoever calls is not in the code of the guest.
pub fn serve<A: Arch>(p: &Process<A>) {
    p.engine.alone(crate::signals::out_of_there, || {
        let asked = std::mem::take(&mut *held(&ASKED));
        WANTED.store(false, Ordering::Release);
        if asked.is_empty() {
            return;
        }
        p.engine.forget();
        let _nobody = BUSY.write().unwrap_or_else(|e| e.into_inner());
        for a in asked {
            let Some(plugin) = by(a.id) else { continue };
            plugin.nothing();
            if a.then != 0 {
                // SAFETY: the function that the plugin gave for this.
                unsafe { std::mem::transmute::<usize, unsafe extern "C" fn(u64)>(a.then)(a.id) };
            }
            if a.out {
                plugin.gone.store(true, Ordering::Release);
                // SAFETY: nothing of it is called any more: all that was translated is thrown away, and nobody runs.
                unsafe { libc::dlclose(plugin.library as *mut c_void) };
            }
        }
    });
}

/// The end of the program, by whatever thread: only the first one that comes tells them, and the others wait for the end of the process.
pub fn end<A: Arch>(p: &Process<A>) {
    if !any() {
        return;
    }
    if ENDED.swap(true, Ordering::AcqRel) {
        loop {
            std::thread::park();
        }
    }
    if wanted() {
        serve(p);
    }
    p.engine.alone(crate::signals::out_of_there, || {
        for plugin in all() {
            let f = plugin.told(On::Exit);
            plugin.nothing();
            if let Some(f) = f {
                // SAFETY: the function that the plugin gave for this, with what it gave for it.
                unsafe { std::mem::transmute::<usize, unsafe extern "C" fn(u64, *mut c_void)>(f)(plugin.id, plugin.data.load(Ordering::Acquire) as *mut c_void) };
            }
        }
        // Nobody goes in again: the process ends here.
        p.engine.close();
    });
}

struct Blocks;

impl Watcher for Blocks {
    fn block(&self, seen: &mut Seen) {
        for p in all() {
            if let Some(f) = p.told(On::Block) {
                // SAFETY: the function that the plugin gave for this. The block is there during the call, and nobody else has it.
                unsafe { std::mem::transmute::<usize, unsafe extern "C" fn(u64, *mut Seen)>(f)(p.id, seen) };
            }
        }
    }
}

// ---------------------------------------------------------------- what is called from the blocks

type Run = unsafe extern "C" fn(u32, *mut c_void);
type Touch = unsafe extern "C" fn(u32, u32, u64, *mut c_void);

/// A call with a condition. They are never given back: they are as many as what is translated.
struct If {
    f: Run,
    data: usize,
    how: c_int,
    entry: Entry,
    number: u64,
}
struct Access {
    f: Touch,
    data: usize,
}

unsafe extern "C" fn runs(s: *mut State, f: u64, data: u64, _: u64) -> u64 {
    // SAFETY: the function that the plugin gave; the state is of this thread.
    unsafe { std::mem::transmute::<u64, Run>(f)((*s).regs[PROCESSOR as usize] as u32, data as *mut c_void) };
    0
}

unsafe extern "C" fn runs_if(s: *mut State, c: u64, _: u64, _: u64) -> u64 {
    // SAFETY: what `exec_if` put, that stays; the state is of this thread.
    unsafe {
        let c = &*(c as *const If);
        let n = (*s).regs[PROCESSOR as usize] as u32;
        let v = c.entry.at(n).read();
        let yes = match c.how {
            1 => true,
            2 => v == c.number,
            3 => v != c.number,
            4 => v < c.number,
            5 => v <= c.number,
            6 => v > c.number,
            7 => v >= c.number,
            _ => false,
        };
        if yes {
            (c.f)(n, c.data as *mut c_void);
        }
    }
    0
}

unsafe extern "C" fn touches(s: *mut State, c: u64, address: u64, info: u64) -> u64 {
    // SAFETY: what `qemu_plugin_register_vcpu_mem_cb` put, that stays; the state is of this thread.
    unsafe {
        let c = &*(c as *const Access);
        (c.f)((*s).regs[PROCESSOR as usize] as u32, info as u32, address, c.data as *mut c_void);
    }
    0
}

fn act(f: Helper, a: u64, b: u64) -> Act {
    Act::Call { f, a, b }
}

/// Numbers for each processor.
pub struct Board {
    at: usize,
    size: usize,
}

#[derive(Clone, Copy)]
#[repr(C)]
pub struct Entry {
    board: *const Board,
    offset: usize,
}

impl Entry {
    /// # Safety
    /// The board has not been given back.
    unsafe fn at(&self, processor: u32) -> *mut u64 {
        // SAFETY: what whoever calls says; the offset is inside of an entry, by the interface.
        unsafe { (((*self.board).at + processor as usize * (*self.board).size) + self.offset) as *mut u64 }
    }

    unsafe fn act(&self, operation: c_int, n: u64) -> Act {
        // SAFETY: as in `at`.
        let (at, step) = unsafe { (self.at(0) as u64, (*self.board).size as u64) };
        if operation == 0 { Act::Add { at, step, n } } else { Act::Put { at, step, n } }
    }
}

unsafe fn exec_if(list: &mut Vec<Act>, f: Option<Run>, how: c_int, entry: Entry, number: u64, data: *mut c_void) {
    if let Some(f) = f.filter(|_| how != 0) {
        list.push(act(runs_if, Box::into_raw(Box::new(If { f, data: data as usize, how, entry, number })) as u64, 0));
    }
}

/// What one of the interface was given as a function, as a number.
fn put(id: u64, what: On, f: usize) {
    if let Some(p) = by(id) {
        p.on[what as usize].store(f, Ordering::Release);
    }
}

fn ask(id: u64, then: usize, out: bool) {
    held(&ASKED).push(Asked { id, then, out });
    WANTED.store(true, Ordering::Release);
    let s = SELF.get();
    if !s.is_null() {
        // SAFETY: the state is of this thread. With this it comes out before the next region.
        unsafe { (*s).pending = 1 };
    }
}

/// The functions of GLib that a plugin brings: ours does not have it.
fn glib(name: &CStr) -> Option<usize> {
    for p in all() {
        // SAFETY: it only looks for a name, in the library and in those that it brought.
        let f = unsafe { libc::dlsym(p.library as *mut c_void, name.as_ptr()) };
        if !f.is_null() {
            return Some(f as usize);
        }
    }
    None
}

#[repr(C)]
pub struct Described {
    handle: *mut c_void,
    name: *const c_char,
    group: *const c_char,
}

#[repr(C)]
pub struct Datum {
    kind: c_int,
    value: [u64; 2],
}

/// Exports each function with its name, and makes a list of all of them, so that the linker does not take them away.
macro_rules! interface {
    ($(fn $name:ident($($a:ident: $t:ty),* $(,)?) $(-> $r:ty)? $body:block)*) => {
        $(
            // SAFETY: nobody else has names that begin so.
            #[unsafe(no_mangle)]
            pub unsafe extern "C" fn $name($($a: $t),*) $(-> $r)? {
                // SAFETY: what the plugin gives is what the manual of the interface says, and it is in this process because the user asked for it.
                #[allow(unused_unsafe)]
                unsafe { $body }
            }
        )*
        fn names() -> Vec<usize> {
            vec![$($name as *const () as usize),*]
        }
    };
}

interface! {
    fn qemu_plugin_register_vcpu_init_cb(id: u64, f: usize) { put(id, On::Begin, f) }
    fn qemu_plugin_register_vcpu_exit_cb(id: u64, f: usize) { put(id, On::End, f) }
    fn qemu_plugin_register_vcpu_idle_cb(id: u64, f: usize) { put(id, On::Idle, f) }
    fn qemu_plugin_register_vcpu_resume_cb(id: u64, f: usize) { put(id, On::Resume, f) }
    fn qemu_plugin_register_vcpu_tb_trans_cb(id: u64, f: usize) { put(id, On::Block, f) }
    fn qemu_plugin_register_flush_cb(id: u64, f: usize) { put(id, On::Flush, f) }
    fn qemu_plugin_register_vcpu_syscall_cb(id: u64, f: usize) { put(id, On::Call, f) }
    fn qemu_plugin_register_vcpu_syscall_ret_cb(id: u64, f: usize) { put(id, On::Return, f) }
    fn qemu_plugin_register_atexit_cb(id: u64, f: usize, data: usize) {
        if let Some(p) = by(id) {
            p.data.store(data, Ordering::Release);
        }
        put(id, On::Exit, f)
    }
    fn qemu_plugin_reset(id: u64, f: usize) { ask(id, f, false) }
    fn qemu_plugin_uninstall(id: u64, f: usize) { ask(id, f, true) }

    fn qemu_plugin_tb_n_insns(tb: *const Seen) -> usize { of(tb).ones.len() }
    fn qemu_plugin_tb_vaddr(tb: *const Seen) -> u64 { of(tb).pc }
    fn qemu_plugin_tb_get_insn(tb: *mut Seen, n: usize) -> *mut One { mine(tb).ones.get_mut(n).map_or(std::ptr::null_mut(), |o| o) }
    fn qemu_plugin_insn_data(insn: *const One, to: *mut u8, most: usize) -> usize {
        let bytes = &of(insn).bytes;
        let n = bytes.len().min(most);
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), to, n);
        n
    }
    fn qemu_plugin_insn_size(insn: *const One) -> usize { of(insn).bytes.len() }
    fn qemu_plugin_insn_vaddr(insn: *const One) -> u64 { of(insn).pc }
    fn qemu_plugin_insn_haddr(insn: *const One) -> *mut c_void { of(insn).pc as *mut c_void }
    // There are no texts for the instructions yet: their bytes, that are a text of its own for each one.
    fn qemu_plugin_insn_disas(insn: *const One) -> *mut c_char {
        let t: String = of(insn).bytes.iter().map(|b| format!("{b:02x}")).collect();
        libc::strdup(CString::new(t).unwrap_or_default().as_ptr())
    }
    fn qemu_plugin_insn_symbol(insn: *const One) -> *const c_char { name(of(insn).pc).map_or(std::ptr::null(), |n| n.as_ptr()) }

    fn qemu_plugin_register_vcpu_tb_exec_cb(tb: *mut Seen, f: Option<Run>, _flags: c_int, data: *mut c_void) {
        if let Some(f) = f { mine(tb).before.push(act(runs, f as usize as u64, data as u64)) }
    }
    fn qemu_plugin_register_vcpu_insn_exec_cb(insn: *mut One, f: Option<Run>, _flags: c_int, data: *mut c_void) {
        if let Some(f) = f { mine(insn).before.push(act(runs, f as usize as u64, data as u64)) }
    }
    fn qemu_plugin_register_vcpu_tb_exec_cond_cb(tb: *mut Seen, f: Option<Run>, _flags: c_int, how: c_int, entry: Entry, number: u64, data: *mut c_void) {
        exec_if(&mut mine(tb).before, f, how, entry, number, data)
    }
    fn qemu_plugin_register_vcpu_insn_exec_cond_cb(insn: *mut One, f: Option<Run>, _flags: c_int, how: c_int, entry: Entry, number: u64, data: *mut c_void) {
        exec_if(&mut mine(insn).before, f, how, entry, number, data)
    }
    fn qemu_plugin_register_vcpu_tb_exec_inline_per_vcpu(tb: *mut Seen, operation: c_int, entry: Entry, number: u64) { mine(tb).before.push(entry.act(operation, number)) }
    fn qemu_plugin_register_vcpu_insn_exec_inline_per_vcpu(insn: *mut One, operation: c_int, entry: Entry, number: u64) { mine(insn).before.push(entry.act(operation, number)) }
    fn qemu_plugin_register_vcpu_mem_cb(insn: *mut One, f: Option<Touch>, _flags: c_int, which: c_int, data: *mut c_void) {
        if let Some(f) = f {
            let a = Box::into_raw(Box::new(Access { f, data: data as usize }));
            mine(insn).access.push((which as u8, act(touches, a as u64, 0)))
        }
    }
    fn qemu_plugin_register_vcpu_mem_inline_per_vcpu(insn: *mut One, which: c_int, operation: c_int, entry: Entry, number: u64) { mine(insn).access.push((which as u8, entry.act(operation, number))) }

    fn qemu_plugin_mem_size_shift(info: u32) -> u32 { info & 15 }
    fn qemu_plugin_mem_is_sign_extended(info: u32) -> bool { info & SIGN != 0 }
    fn qemu_plugin_mem_is_big_endian(_info: u32) -> bool { false }
    fn qemu_plugin_mem_is_store(info: u32) -> bool { info & WRITES != 0 }
    fn qemu_plugin_mem_get_value(info: u32) -> Datum {
        let r = &(*SELF.get()).regs;
        Datum { kind: (info & 15) as c_int, value: [r[DATUM as usize], r[DATUM as usize + 1]] }
    }
    fn qemu_plugin_get_hwaddr(_info: u32, _address: u64) -> *mut c_void { std::ptr::null_mut() }
    fn qemu_plugin_hwaddr_is_io(_h: *const c_void) -> bool { false }
    fn qemu_plugin_hwaddr_phys_addr(_h: *const c_void) -> u64 { 0 }
    fn qemu_plugin_hwaddr_device_name(_h: *const c_void) -> *const c_char { std::ptr::null() }

    fn qemu_plugin_scoreboard_new(size: usize) -> *mut Board {
        let size = size.next_multiple_of(8);
        let at = libc::mmap(std::ptr::null_mut(), (size * MOST).max(4096), libc::PROT_READ | libc::PROT_WRITE, libc::MAP_PRIVATE | libc::MAP_ANONYMOUS | libc::MAP_NORESERVE, -1, 0);
        assert!(at != libc::MAP_FAILED, "there is no room for the numbers of a plugin");
        Box::into_raw(Box::new(Board { at: at as usize, size }))
    }
    fn qemu_plugin_scoreboard_free(board: *mut Board) {
        if !board.is_null() {
            let b = Box::from_raw(board);
            libc::munmap(b.at as *mut c_void, (b.size * MOST).max(4096));
        }
    }
    fn qemu_plugin_scoreboard_find(board: *const Board, processor: u32) -> *mut c_void { ((*board).at + (*board).size * processor as usize) as *mut c_void }
    fn qemu_plugin_u64_add(entry: Entry, processor: u32, n: u64) {
        let at = entry.at(processor);
        at.write(at.read().wrapping_add(n))
    }
    fn qemu_plugin_u64_get(entry: Entry, processor: u32) -> u64 { entry.at(processor).read() }
    fn qemu_plugin_u64_set(entry: Entry, processor: u32, n: u64) { entry.at(processor).write(n) }
    fn qemu_plugin_u64_sum(entry: Entry) -> u64 { (0..qemu_plugin_num_vcpus() as u32).fold(0, |n: u64, i| n.wrapping_add(entry.at(i).read())) }

    fn qemu_plugin_num_vcpus() -> c_int { held(&PROCESSORS).most as c_int }
    fn qemu_plugin_vcpu_for_each(id: u64, f: Option<OnProcessor>) {
        let list: Vec<usize> = held(&PROCESSORS).of.clone();
        if let Some(f) = f {
            list.iter().enumerate().filter(|(_, s)| **s != 0).for_each(|(n, _)| f(id, n as u32))
        }
    }
    fn qemu_plugin_get_registers() -> *mut c_void {
        type New = unsafe extern "C" fn(c_int, c_int, u32) -> *mut c_void;
        type More = unsafe extern "C" fn(*mut c_void, *const c_void, u32) -> *mut c_void;
        let (Some(new), Some(more), Some(g)) = (glib(c"g_array_new"), glib(c"g_array_append_vals"), GUEST.get()) else { return std::ptr::null_mut() };
        let (new, more): (New, More) = (std::mem::transmute::<usize, New>(new), std::mem::transmute::<usize, More>(more));
        // The names, with their 0, once.
        static NAMES: OnceLock<Vec<(CString, CString)>> = OnceLock::new();
        let names = NAMES.get_or_init(|| g.registers.iter().map(|r| (CString::new(r.name).unwrap_or_default(), CString::new(r.group).unwrap_or_default())).collect());
        let list = new(0, 0, size_of::<Described>() as u32);
        for (i, (name, group)) in names.iter().enumerate() {
            let d = Described { handle: (i + 1) as *mut c_void, name: name.as_ptr(), group: group.as_ptr() };
            more(list, (&raw const d).cast(), 1);
        }
        list
    }
    fn qemu_plugin_read_register(handle: *mut c_void, bytes: *mut c_void) -> c_int {
        type More = unsafe extern "C" fn(*mut c_void, *const u8, u32) -> *mut c_void;
        let (s, n) = (SELF.get(), handle as usize);
        let (Some(more), Some(g)) = (glib(c"g_byte_array_append"), GUEST.get()) else { return -1 };
        if s.is_null() || n == 0 || n > g.registers.len() {
            return -1;
        }
        let mut v = Vec::new();
        (g.read)(&*s, n - 1, &mut v);
        std::mem::transmute::<usize, More>(more)(bytes, v.as_ptr(), v.len() as u32);
        v.len() as c_int
    }
    fn qemu_plugin_read_memory_vaddr(address: u64, bytes: *mut *mut u8, size: usize) -> bool {
        type Sized = unsafe extern "C" fn(*mut c_void, u32) -> *mut c_void;
        let Some(set) = glib(c"g_byte_array_set_size") else { return false };
        let mut v = vec![0; size];
        if sys::read_bytes(address, &mut v) != size {
            return false;
        }
        std::mem::transmute::<usize, Sized>(set)(bytes.cast(), size as u32);
        // The first field of a `GByteArray` is where its bytes are.
        std::ptr::copy_nonoverlapping(v.as_ptr(), *bytes, size);
        true
    }

    fn qemu_plugin_outs(text: *const c_char) {
        if LOGS.load(Ordering::Relaxed) && !text.is_null() {
            log::write(CStr::from_ptr(text).to_bytes())
        }
    }
    fn qemu_plugin_bool_parse(_name: *const c_char, value: *const c_char, to: *mut bool) -> bool {
        let yes = match CStr::from_ptr(value).to_bytes() {
            b"on" | b"yes" | b"true" | b"y" => true,
            b"off" | b"no" | b"false" | b"n" => false,
            _ => return false,
        };
        to.write(yes);
        true
    }
    // To be freed by who asks.
    fn qemu_plugin_path_to_binary() -> *mut c_char { GUEST.get().map_or(std::ptr::null_mut(), |g| libc::strdup(g.path.as_ptr())) }
    fn qemu_plugin_start_code() -> u64 { GUEST.get().map_or(0, |g| g.code[0]) }
    fn qemu_plugin_end_code() -> u64 { GUEST.get().map_or(0, |g| g.code[1]) }
    fn qemu_plugin_entry_code() -> u64 { GUEST.get().map_or(0, |g| g.code[2]) }
    fn qemu_plugin_request_time_control() -> *const c_void {
        static GIVEN: AtomicU32 = AtomicU32::new(0);
        if GIVEN.swap(1, Ordering::AcqRel) == 0 { (&raw const GIVEN).cast() } else { std::ptr::null() }
    }
    fn qemu_plugin_update_ns(_handle: *const c_void, _time: i64) {}
}

/// What `-plugin help` says.
pub fn help() -> OsString {
    "Plugin options\n  file=<str>\n  arg=<str>\n".into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_asked_for() {
        let mut l = Vec::new();
        asks(&mut l, "a.so,inline=true,x").unwrap();
        asks(&mut l, "file=b.so").unwrap();
        asks(&mut l, "file=a.so,arg=y,arg=z=2").unwrap();
        assert_eq!(l[0].args, ["inline=true", "x=on", "y=on", "z=2"]);
        assert_eq!((l.len(), l[1].path.as_str()), (2, "b.so"));
        assert_eq!(asks(&mut l, "").unwrap_err(), "requires a non-empty argument");
        assert_eq!(asks(&mut l, "x=1").unwrap_err(), "missing earlier '-plugin file=' option");
    }
}
