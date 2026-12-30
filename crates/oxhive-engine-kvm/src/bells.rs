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
use std::os::fd::AsRawFd;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::{Arc, Condvar, Mutex, PoisonError, Weak};
use std::thread::JoinHandle;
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
    /// Rings when the thread has to end.
    last: EventFd,
    /// Nothing is told. Whoever tells has the lock meanwhile.
    held: Mutex<bool>,
    goes: Condvar,
    end: AtomicBool,
}

impl Rings {
    /// Tells of those that rang.
    fn tell(&self, machine: &Weak<Machine>, slot: &Weak<Slot>, which: impl Iterator<Item = usize>) {
        let (Some(machine), Some(slot)) = (machine.upgrade(), slot.upgrade()) else { return };
        for ring in which.filter_map(|n| self.all.get(n)) {
            // Before telling: one that rings meanwhile is told again.
            if ring.file.read().is_ok() {
                machine.message(&slot, ring.bell.line, 0, 0);
            }
        }
    }
    fn serve(&self, epoll: &Epoll, machine: &Weak<Machine>, slot: &Weak<Slot>) {
        let mut events = [EpollEvent::default(); 32];
        while !self.end.load(SeqCst) {
            // A signal is no reason to end.
            let n = epoll.wait(-1, &mut events).unwrap_or(0);
            let mut held = lock(&self.held);
            while *held && !self.end.load(SeqCst) {
                held = self.goes.wait(held).unwrap_or_else(PoisonError::into_inner);
            }
            if !self.end.load(SeqCst) {
                self.tell(machine, slot, events.iter().take(n).filter_map(|e| usize::try_from(e.data()).ok()));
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
    pub fn new(vm: &Vm, machine: &Arc<Machine>, slot: &Arc<Slot>, bells: Vec<Bell>) -> Result<Bells, Refused> {
        let system = |e: std::io::Error| Refused::new(format!("the bells of a device: {e}"));
        let file = || EventFd::new(EFD_NONBLOCK | EFD_CLOEXEC).map_err(system);
        let all = bells.into_iter().map(|bell| Ok(Ring { bell, file: file()?, heard: Mutex::new(Some(Vec::new())) })).collect::<Result<Vec<_>, Refused>>()?;
        let rings = Arc::new(Rings { vm: vm.file(), all, last: file()?, held: Mutex::new(true), goes: Condvar::new(), end: AtomicBool::new(false) });
        let epoll = Epoll::new().map_err(system)?;
        for (n, ring) in rings.all.iter().enumerate() {
            epoll.ctl(ControlOperation::Add, ring.file.as_raw_fd(), EpollEvent::new(EventSet::IN, n as u64)).map_err(system)?;
        }
        epoll.ctl(ControlOperation::Add, rings.last.as_raw_fd(), EpollEvent::new(EventSet::IN, u64::MAX)).map_err(system)?;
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

    /// With the processors stopped, and before taking the state: what has rung is told now, and nothing after.
    pub fn hold(&self) {
        let mut held = lock(&self.rings.held);
        if !*held {
            self.rings.tell(&self.machine, &self.slot, 0..self.rings.all.len());
            *held = true;
        }
    }
    pub fn go(&self) {
        *lock(&self.rings.held) = false;
        self.rings.goes.notify_all();
    }
}

impl Drop for Bells {
    fn drop(&mut self) {
        {
            // With the lock, so that it is not between looking and waiting.
            let _held = lock(&self.rings.held);
            self.rings.end.store(true, SeqCst);
        }
        self.rings.goes.notify_all();
        let _ = self.rings.last.write(1);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        for ring in &self.rings.all {
            ring.over(&self.rings.vm);
        }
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
