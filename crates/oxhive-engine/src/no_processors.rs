// Own
//! In place of `processors.rs` where there are no processors yet.
use crate::boards::{Board, Made, Wanted};
use crate::heard::Heard;
use oxhive_engine_base::{Machine, Refused, Slot};
use oxhive_engine_boot::linux::Start;
use std::sync::Arc;

pub fn own() -> Vec<[u32; 6]> {
    Vec::new()
}
pub fn few_heaps() {}
pub fn give_back() {}

pub enum Kvm {}
impl Kvm {
    pub fn find(_: Option<&str>) -> Result<Kvm, String> {
        Err(format!("processors of {} are not there yet", std::env::consts::ARCH))
    }
}

pub enum Processors {}
impl Processors {
    pub fn make(_: &Board, _: &Wanted, kvm: &Kvm, _: &Heard) -> Result<(Made, Option<Processors>), Refused> {
        match *kvm {}
    }
    pub fn hear(&self, _: &Arc<Machine>, _: &Arc<Slot>, _: impl FnOnce() -> Option<oxhive_engine_disk::Ends>, _: bool) -> Result<(), Refused> {
        match *self {}
    }
    pub fn taken(&self) -> (u64, u64) {
        match *self {}
    }
    pub fn model(&self) -> &oxhive_engine_models::Processor {
        match *self {}
    }
    pub fn node(&self) -> &oxhive_engine_models::Node {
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
    pub fn sees(&self, _: usize, _: u64, _: usize) -> Result<Vec<Option<u64>>, Refused> {
        match *self {}
    }
    pub fn nmi(&self) -> Result<usize, Refused> {
        match *self {}
    }
    pub fn list(&self) -> Vec<u32> {
        match *self {}
    }
}
