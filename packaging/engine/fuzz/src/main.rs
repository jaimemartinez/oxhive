// Own
//! One fuzz target for all the devices: the one that DEVICE names. With DEVICE=list it says which ones there are. `moving` is what comes from another computer when a machine moves.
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
        // Those that have a guest that knows them.
        if let Some((_, trial)) = oxhive_engine_drives::TRIALS.iter().find(|(n, _)| *n == name) {
            return *trial;
        }
        if name == "gdb" {
            // It is not a device: what comes is of who debugs.
            return oxhive_engine_gdb::trials::trial;
        }
        if name == "moving" {
            return moving::trial;
        }
        // A line for each crate of devices.
        if name == "swtpm" {
            return oxhive_engine_tpm::answers;
        }
        let all: Vec<_> = [oxhive_engine_chips::KINDS, oxhive_engine_drives::KINDS, oxhive_engine_tpm::KINDS].into_iter().flatten().copied().chain(oxhive_engine_usb::kinds()).collect();
        if name == "list" {
            all.iter().for_each(|k| println!("device {}", k.name));
            std::process::exit(0);
        }
        all.iter().find(|k| k.name == name).expect("there is no such device").trial
    });
    trial(bytes);
});
