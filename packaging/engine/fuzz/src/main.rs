// Own
//! One fuzz target for all the devices: the one that DEVICE names.
#![no_main]
use libfuzzer_sys::fuzz_target;
use std::sync::OnceLock;

static TRIAL: OnceLock<fn(&[u8])> = OnceLock::new();

fuzz_target!(|bytes: &[u8]| {
    let trial = TRIAL.get_or_init(|| {
        let name = std::env::var("DEVICE").expect("DEVICE=NAME");
        // Those that have a guest that knows them.
        if let Some((_, trial)) = oxhive_engine_drives::TRIALS.iter().chain(oxhive_engine_esp::TRIALS).find(|(n, _)| *n == name) {
            return *trial;
        }
        // A line for each crate of devices.
        if name == "swtpm" {
            return oxhive_engine_tpm::answers;
        }
        let all = [oxhive_engine_chips::KINDS, oxhive_engine_drives::KINDS, oxhive_engine_esp::KINDS, oxhive_engine_tpm::KINDS];
        all.iter().copied().flatten().find(|k| k.name == name).expect("there is no such device").trial
    });
    trial(bytes);
});
