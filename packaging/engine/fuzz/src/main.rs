// Own
//! One fuzz target for all the devices: the one that DEVICE names. `moving` is what comes from another computer when a machine moves.
#![no_main]
use libfuzzer_sys::fuzz_target;
use std::sync::OnceLock;

#[allow(dead_code)]
#[path = "../../../../crates/oxhive-engine/src/moving.rs"]
mod moving;

static TRIAL: OnceLock<fn(&[u8])> = OnceLock::new();

fuzz_target!(|bytes: &[u8]| {
    let trial = TRIAL.get_or_init(|| {
        let name = std::env::var("DEVICE").expect("DEVICE=NAME");
        if name == "moving" {
            return moving::trial;
        }
        // A line for each crate of devices.
        let all = [oxhive_engine_chips::KINDS];
        all.iter().copied().flatten().find(|k| k.name == name).expect("there is no such device").trial
    });
    trial(bytes);
});
