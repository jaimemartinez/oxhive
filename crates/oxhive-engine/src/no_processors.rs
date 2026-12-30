// Own
//! In place of `processors.rs` where there are no processors yet: only what is heard from the devices.
use crate::boards::{Board, Made, Wanted};
use oxhive_engine_base::{Machine, Refused, Slot};
use oxhive_engine_boot::linux::Start;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering::SeqCst};
use std::sync::mpsc::Sender;

#[derive(Debug)]
#[allow(dead_code)]
pub enum What {
    Restart,
    PowerOff,
    Watchdog,
    TripleFault(String),
    Crashed(Option<[u64; 5]>),
    CrashLoaded,
    Down,
    End(u8),
    Broken(String),
    NoMemory(String),
    Drive(Trouble),
}

#[derive(Debug)]
pub struct Trouble {
    pub drive: String,
    pub writing: bool,
    pub full: bool,
    pub text: String,
}

#[derive(Clone)]
pub struct Heard {
    to: Sender<(u64, What)>,
    pub at: Arc<AtomicU64>,
}

impl Heard {
    pub fn new(to: Sender<(u64, What)>) -> Heard {
        Heard { to, at: Arc::default() }
    }
    pub fn say(&self, what: What) {
        let _ = self.to.send((self.at.load(SeqCst), what));
    }
}

pub fn few_heaps() {}
pub fn give_back() {}

pub enum Kvm {}
impl Kvm {
    pub fn find(_: Option<&str>, _: Option<String>) -> Result<Kvm, String> {
        Err(format!("processors of {} are not there yet", std::env::consts::ARCH))
    }
}

pub enum Processors {}
impl Processors {
    pub fn make(_: &Board, _: &Wanted, kvm: &Kvm, _: &Heard) -> Result<(Made, Option<Processors>), Refused> {
        match *kvm {}
    }
    pub fn hear(&self, _: &Arc<Machine>, _: &Arc<Slot>) -> Result<(), Refused> {
        match *self {}
    }
    pub fn taken(&self) -> (u64, u64) {
        match *self {}
    }
    pub fn says(&self) -> Result<[u32; 2], Refused> {
        match *self {}
    }
    pub fn begin(&self, _: Start) -> Result<(), Refused> {
        match *self {}
    }
    pub fn go(&self) -> Result<(), Refused> {
        match *self {}
    }
    pub fn stop(&self) -> Result<(), Refused> {
        match *self {}
    }
    pub fn reset(&self) -> Result<(), Refused> {
        match *self {}
    }
    pub fn list(&self) -> Vec<u32> {
        match *self {}
    }
}
