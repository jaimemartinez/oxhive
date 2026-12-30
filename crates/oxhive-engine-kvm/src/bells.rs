// Own
//! The registers of a device in which a guest only says "look": the kernel hears them by itself, the processor goes on without coming out, and a thread tells the device.
//!
//! - A bell is where the guest sees its register and nowhere else: when the area moves, whoever moves it does not go on until the kernel has changed it. One that had rung just before
//!   still comes to the device, that looks at its own state: a notice that comes late is as one too many.
//! - What rang before a stop is told before [`Bells::hold`] returns, so that it goes in the state that is taken after. From then on nothing is told until [`Bells::go`].
//! - What the kernel does not want is not lost: the guest comes out there, as without this.
use crate::lock;
use crate::vm::{Vm, bell};
use kvm_ioctls::VmFd;
use oxhive_engine_base::{Machine, Refused, Shown, Size, Slot, Space};
use std::fs::File;
use std::io::Read;
use std::os::fd::AsRawFd;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use vmm_sys_util::epoll::{ControlOperation, Epoll, EpollEvent, EventSet};
use vmm_sys_util::eventfd::{EFD_CLOEXEC, EFD_NONBLOCK, EventFd};

/// One of a device.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Bell {
    /// Where its register is: which area, and where in it.
    pub area: u16,
    pub at: u64,
    /// Only what is written with this size and this value rings it; if there is none, anything does.
    pub value: Option<(Size, u64)>,
    /// The line of the device by which it is told, with [`Machine::message`].
    pub line: u16,
}

/// Something else that the same thread does for the device, when there is something to read in the file: with no lock, and also while the bells are held.
/// It says whether there was anything, and is also called when the file says nothing.
pub type Also = (File, Box<dyn Fn() -> bool + Send + Sync>);

/// What a device is told when its queue is looked at again soon, whether the guest rings or not. When nobody looks any more it is told 0.
pub const NEAR: u64 = 1;

/// The numbers of what is no bell.
const LAST: u64 = u64::MAX;
const ALSO: u64 = u64::MAX - 1;

struct Ring {
    bell: Bell,
    file: EventFd,
    /// Where the kernel hears it now. `None` once it is over: whoever still comes to say that the area moved puts it nowhere.
    heard: Mutex<Option<Vec<(Space, u64)>>>,
}

impl Ring {
    /// Where it is in what is seen of its area.
    fn places(&self, shown: &[Shown]) -> Vec<(Space, u64)> {
        let last = self.bell.value.map_or(0, |(size, _)| size.bytes() as u64 - 1);
        let of = |s: &Shown| {
            let inside = self.bell.at.checked_sub(s.from)?;
            let first = s.first.checked_add(inside)?;
            (first.checked_add(last)? <= s.last).then_some((s.space, first))
        };
        shown.iter().filter_map(of).collect()
    }
    /// It is called with the map of the machine held: it waits for nobody.
    fn follow(&self, vm: &VmFd, shown: &[Shown]) {
        let now = self.places(shown);
        let mut heard = lock(&self.heard);
        let Some(heard) = &mut *heard else { return };
        heard.retain(|p| now.contains(p) || bell(vm, &self.file, p.0, p.1, self.bell.value, false).is_err());
        for p in now {
            if !heard.contains(&p) && bell(vm, &self.file, p.0, p.1, self.bell.value, true).is_ok() {
                heard.push(p);
            }
        }
    }
    /// The kernel hears it no more, wherever the area goes.
    fn over(&self, vm: &VmFd) {
        for p in lock(&self.heard).take().unwrap_or_default() {
            let _ = bell(vm, &self.file, p.0, p.1, self.bell.value, false);
        }
    }
}

struct Rings {
    vm: Arc<VmFd>,
    all: Vec<Ring>,
    also: Option<Also>,
    /// Rings when the thread has to end.
    last: EventFd,
    /// Nothing is told. Whoever tells has the lock meanwhile.
    held: Mutex<bool>,
    /// Somebody waits for `held`: who takes it over and over lets it go.
    wants: AtomicBool,
    end: AtomicBool,
}

/// How long it looks before it sleeps, that follows what it finds: it is worth it only if what comes next comes before it would have slept and woken up.
#[derive(Clone, Copy, Default)]
struct Patience(Duration);
impl Patience {
    const MOST: Duration = Duration::from_micros(50);
    const LEAST: Duration = Duration::from_micros(4);
    /// Since the last thing it did, so long passed until there was another.
    fn after(self, passed: Duration) -> Patience {
        if passed < Self::MOST {
            return Patience((self.0 * 2).max(passed * 2).clamp(Self::LEAST, Self::MOST));
        }
        // In vain: half, and soon nothing.
        Patience(if self.0 / 2 < Self::LEAST { Duration::ZERO } else { self.0 / 2 })
    }
}

impl Rings {
    /// Tells of those queues. With `NEAR` they are looked at again soon. True if there was something in any.
    fn tell(&self, machine: &Weak<Machine>, slot: &Weak<Slot>, which: impl Iterator<Item = usize>, how: u64) -> bool {
        let (Some(machine), Some(slot)) = (machine.upgrade(), slot.upgrade()) else { return false };
        which.filter_map(|n| self.all.get(n)).fold(false, |any, ring| machine.message(&slot, ring.bell.line, how, 0) | any)
    }
    fn take(&self) -> MutexGuard<'_, bool> {
        self.wants.store(true, SeqCst);
        let held = lock(&self.held);
        self.wants.store(false, SeqCst);
        held
    }
    fn all(&self) -> std::ops::Range<usize> {
        0..self.all.len()
    }
    /// Notes in `near` those that rang, and the files are as they were before.
    fn heard(&self, events: &[EpollEvent], near: &mut Vec<usize>) {
        for e in events {
            if e.data() == ALSO {
                // It is looked at whatever it says.
                let _ = self.also.as_ref().map(|(file, _)| (&mut &*file).read(&mut [0; 8]));
            } else if let Some(ring) = usize::try_from(e.data()).ok().and_then(|n| self.all.get(n)) {
                // Before telling: one that rings meanwhile is told again.
                let _ = ring.file.read();
                let n = e.data() as usize;
                if !near.contains(&n) {
                    near.push(n);
                }
            }
        }
    }
    fn serve(&self, epoll: &Epoll, machine: &Weak<Machine>, slot: &Weak<Slot>) {
        let mut events = [EpollEvent::default(); 32];
        // The queues that are looked at, whose guest does not ring; and those of the last time.
        let (mut near, mut before) = (Vec::new(), Vec::new());
        let mut patience = Patience::default();
        let mut last = Instant::now();
        while !self.end.load(SeqCst) {
            // A signal is no reason to end.
            let n = epoll.wait(-1, &mut events).unwrap_or(0);
            patience = patience.after(last.elapsed());
            self.heard(&events[..n], &mut near);
            if near.is_empty() {
                // Something else ended: the guest will most likely ask for more where it did.
                near.append(&mut before);
            }
            last = Instant::now();
            while !self.end.load(SeqCst) {
                let mut any = self.also.as_ref().is_some_and(|(_, does)| does());
                while self.wants.load(SeqCst) && !self.end.load(SeqCst) {
                    std::thread::yield_now();
                }
                let held = lock(&self.held);
                if *held {
                    // `hold` has told them all, and nobody rings: only what else there is goes on.
                    near.clear();
                    drop(held);
                    if any {
                        continue;
                    }
                    break;
                }
                any |= self.tell(machine, slot, near.iter().copied(), NEAR);
                if any {
                    last = Instant::now();
                    continue;
                }
                if last.elapsed() < patience.0 {
                    drop(held);
                    // The other queues ring, and somebody may want this to end.
                    let n = epoll.wait(0, &mut events).unwrap_or(0);
                    self.heard(&events[..n], &mut near);
                    continue;
                }
                // From here on the guest rings. What it left meanwhile is found now.
                any = self.tell(machine, slot, near.iter().copied(), 0);
                if !any {
                    before = std::mem::take(&mut near);
                    break;
                }
                last = Instant::now();
            }
        }
    }
}

/// The bells of a device, while this lives.
pub struct Bells {
    rings: Arc<Rings>,
    machine: Weak<Machine>,
    slot: Weak<Slot>,
    thread: Option<JoinHandle<()>>,
}

impl Bells {
    /// It is made held.
    pub fn new(vm: &Vm, machine: &Arc<Machine>, slot: &Arc<Slot>, bells: Vec<Bell>, also: Option<Also>) -> Result<Bells, Refused> {
        let system = |e: std::io::Error| Refused::new(format!("the bells of a device: {e}"));
        let file = || EventFd::new(EFD_NONBLOCK | EFD_CLOEXEC).map_err(system);
        let all = bells.into_iter().map(|bell| Ok(Ring { bell, file: file()?, heard: Mutex::new(Some(Vec::new())) })).collect::<Result<Vec<_>, Refused>>()?;
        let rings = Arc::new(Rings { vm: vm.file(), all, also, last: file()?, held: Mutex::new(true), wants: AtomicBool::new(false), end: AtomicBool::new(false) });
        let epoll = Epoll::new().map_err(system)?;
        for (n, ring) in rings.all.iter().enumerate() {
            epoll.ctl(ControlOperation::Add, ring.file.as_raw_fd(), EpollEvent::new(EventSet::IN, n as u64)).map_err(system)?;
        }
        epoll.ctl(ControlOperation::Add, rings.last.as_raw_fd(), EpollEvent::new(EventSet::IN, LAST)).map_err(system)?;
        if let Some((file, _)) = &rings.also {
            epoll.ctl(ControlOperation::Add, file.as_raw_fd(), EpollEvent::new(EventSet::IN, ALSO)).map_err(system)?;
        }
        let (r, m, s) = (rings.clone(), Arc::downgrade(machine), Arc::downgrade(slot));
        let thread = std::thread::Builder::new().name("bells".into()).spawn(move || r.serve(&epoll, &m, &s)).map_err(system)?;
        // From here on `drop` ends the thread.
        let this = Bells { rings, machine: Arc::downgrade(machine), slot: Arc::downgrade(slot), thread: Some(thread) };
        let mut areas: Vec<u16> = this.rings.all.iter().map(|r| r.bell.area).collect();
        areas.sort_unstable();
        areas.dedup();
        for area in areas {
            let rings = Arc::downgrade(&this.rings);
            machine.watch_area(
                slot,
                area,
                Arc::new(move |shown| {
                    if let Some(rings) = rings.upgrade() {
                        rings.all.iter().filter(|r| r.bell.area == area).for_each(|r| r.follow(&rings.vm, shown));
                    }
                }),
            );
        }
        Ok(this)
    }

    /// Whether they are those of this device.
    pub fn are_of(&self, slot: &Arc<Slot>) -> bool {
        std::ptr::eq(self.slot.as_ptr(), Arc::as_ptr(slot))
    }
    /// With the processors stopped, and before taking the state: what has rung is told now, and nothing after.
    pub fn hold(&self) {
        let mut held = self.rings.take();
        if !*held {
            // All of them, also those that nobody rang: from here on the guest rings again.
            self.rings.tell(&self.machine, &self.slot, self.rings.all(), 0);
            *held = true;
        }
    }
    pub fn go(&self) {
        *self.rings.take() = false;
        // What came by another way meanwhile.
        let _ = self.rings.all.iter().try_for_each(|r| r.file.write(1));
    }
}

impl Drop for Bells {
    fn drop(&mut self) {
        self.rings.end.store(true, SeqCst);
        let _ = self.rings.last.write(1);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        for ring in &self.rings.all {
            ring.over(&self.rings.vm);
        }
        // Whoever was looked at has to ring again.
        self.rings.tell(&self.machine, &self.slot, self.rings.all(), 0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_looks_only_while_it_is_worth_it() {
        let us = Duration::from_micros;
        let mut p = Patience::default();
        for _ in 0..3 {
            p = p.after(us(10));
        }
        assert_eq!(p.0, us(50));
        // A drive that is slower than sleeping: four times in vain, and never more.
        let all: Vec<Duration> = (0..6).map(|_| (p = p.after(us(80)), p.0).1).collect();
        assert_eq!(all, [us(25), us(12) + us(1) / 2, us(6) + us(1) / 4, us(0), us(0), us(0)]);
        assert_eq!(Patience::default().after(Duration::from_secs(1)).0, us(0), "at rest it does not look");
    }

    /// Whoever comes to say that the area moved, when the bell is already over, puts nothing in the kernel: two equal ones do not fit there, so another one tells whether it is free.
    #[test]
    fn one_that_is_over_goes_back_nowhere() {
        let Ok(vm) = kvm_ioctls::Kvm::new().and_then(|k| k.create_vm()) else {
            assert!(std::env::var_os("OXHIVE_KVM_MUST").is_none(), "there is no KVM here");
            return println!("NOT TRIED, there is no KVM here");
        };
        let file = || EventFd::new(EFD_NONBLOCK).unwrap();
        let value = Some((Size::Two, 1));
        let ring = Ring { bell: Bell { area: 0, at: 4, value, line: 0 }, file: file(), heard: Mutex::new(Some(Vec::new())) };
        let at = |first| [Shown { space: Space::PORTS, first, last: first + 15, from: 0 }];
        let other = file();
        let free = |place| {
            let is = bell(&vm, &other, Space::PORTS, place, value, true).is_ok();
            if is {
                bell(&vm, &other, Space::PORTS, place, value, false).unwrap();
            }
            is
        };
        ring.follow(&vm, &at(0x600));
        assert!(!free(0x604) && free(0x704));
        ring.follow(&vm, &at(0x700));
        assert!(free(0x604) && !free(0x704), "it goes with its area");
        ring.over(&vm);
        ring.follow(&vm, &at(0x600));
        assert!(lock(&ring.heard).is_none() && free(0x604) && free(0x704));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Whoever comes to say that the area moved, when the bell is already over, puts nothing in the kernel: two equal ones do not fit there, so another one tells whether it is free.
    #[test]
    fn one_that_is_over_goes_back_nowhere() {
        let Ok(vm) = kvm_ioctls::Kvm::new().and_then(|k| k.create_vm()) else {
            assert!(std::env::var_os("OXHIVE_KVM_MUST").is_none(), "there is no KVM here");
            return println!("NOT TRIED, there is no KVM here");
        };
        let file = || EventFd::new(EFD_NONBLOCK).unwrap();
        let value = Some((Size::Two, 1));
        let ring = Ring { bell: Bell { area: 0, at: 4, value, line: 0 }, file: file(), heard: Mutex::new(Some(Vec::new())) };
        let at = |first| [Shown { space: Space::PORTS, first, last: first + 15, from: 0 }];
        let other = file();
        let free = |place| {
            let is = bell(&vm, &other, Space::PORTS, place, value, true).is_ok();
            if is {
                bell(&vm, &other, Space::PORTS, place, value, false).unwrap();
            }
            is
        };
        ring.follow(&vm, &at(0x600));
        assert!(!free(0x604) && free(0x704));
        ring.follow(&vm, &at(0x700));
        assert!(free(0x604) && !free(0x704), "it goes with its area");
        ring.over(&vm);
        ring.follow(&vm, &at(0x600));
        assert!(lock(&ring.heard).is_none() && free(0x604) && free(0x704));
    }
}
