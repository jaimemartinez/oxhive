// Own
//! In place of `processors.rs` where there are no processors yet.
use crate::boards::{Board, Made, Wanted};
use crate::heard::Heard;
use oxhive_engine_base::{Machine, Memory, Refused, Slot};
use oxhive_engine_boot::linux::Start;
use std::sync::Arc;
use std::time::Duration;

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
