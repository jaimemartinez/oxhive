// Own
//! The processors of a machine with KVM. The machine itself, with its devices, is the one of `oxhive-engine-base`: this gives it processors, tells the kernel where its memory is, and joins its lines to the chips of the
//! kernel. README.md says how it is used.
#![cfg(target_arch = "x86_64")]
#![deny(unsafe_code)]

mod bells;
mod cpu;
pub mod cpuid;
mod debug;
mod hyperv;
mod lines;
mod log;
mod state;
mod sys;
mod vm;

pub use bells::{Bell, Bells};
pub use cpu::{Cpu, Whom};
#[cfg(feature = "trials")]
pub use cpu::CameOut;
pub use debug::{Kind, Move, NotPut, PLACES, Why};
pub use hyperv::Hyper;
pub use lines::Route;
pub use sys::give_back;
pub use log::Pages;
pub use sys::few_heaps;
pub use state::{ChipsState, CpuState, Events, Segment};
pub use vmm_sys_util::eventfd::EventFd;
pub use vm::{Chips, Event, Setup, Smis, TAKEN, Vm, there_is};

/// What the kernel said no to, for a person.
pub(crate) fn refused(what: &'static str) -> impl Fn(kvm_ioctls::Error) -> oxhive_engine_base::Refused {
    move |e| oxhive_engine_base::Refused::new(format!("KVM: {what}: {e}"))
}

pub(crate) fn lock<T: ?Sized>(m: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}
