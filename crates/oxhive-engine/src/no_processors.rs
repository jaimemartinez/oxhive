// Own
//! In place of `processors.rs` where there are no processors yet: only what is heard from the devices.
use crate::boards::{Board, Made, Wanted};
use oxhive_engine_base::{Machine, Memory, Refused, Slot};
use oxhive_engine_boot::linux::Start;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering::SeqCst};
use std::sync::mpsc::Sender;
use std::time::Duration;

#[derive(Debug)]
#[allow(dead_code)]
pub enum What {
    Restart,
    PowerOff,
    Watchdog,
    TripleFault(String),
    Crashed(Option<[u64; 5]>),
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
    left: Arc<AtomicU64>,
}

impl Heard {
    pub fn new(to: Sender<(u64, What)>) -> Heard {
        Heard { to, at: Arc::default(), left: Arc::default() }
    }
    pub fn say(&self, what: What) {
        self.left.fetch_add(1, SeqCst);
        let _ = self.to.send((self.at.load(SeqCst), what));
    }
    pub fn waits(&self) -> bool {
        self.left.load(SeqCst) != 0
    }
    pub fn one(&self) -> One {
        One(self.left.clone())
    }
}

pub struct One(Arc<AtomicU64>);
impl Drop for One {
    fn drop(&mut self) {
        self.0.fetch_sub(1, SeqCst);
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
    pub fn about(&self) -> Result<Vec<(String, String)>, Refused> {
        match *self {}
    }
    pub fn take(&self) -> Result<Vec<(String, Vec<u8>)>, Refused> {
        match *self {}
    }
    pub fn put(&self, _: &[(String, Vec<u8>)]) -> Result<(), Refused> {
        match *self {}
    }
    pub fn log(&self, _: &[&Memory], _: bool) -> Result<(), Refused> {
        match *self {}
    }
    pub fn changed(&self, _: &[&Memory]) -> Result<Vec<Vec<(u64, Vec<u64>)>>, Refused> {
        match *self {}
    }
    pub fn forget(&self, _: &Memory, _: &(u64, Vec<u64>)) -> Result<(), Refused> {
        match *self {}
    }
    pub fn rest(&self, _: Duration) {
        match *self {}
    }
    pub fn list(&self) -> Vec<u32> {
        match *self {}
    }
}
