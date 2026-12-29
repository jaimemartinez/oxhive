//! While the node starts, before its system is there: finds the halves, chooses, and puts the mirror together. It asks nobody: with one
//! drive the node starts with one drive.

use crate::array;
use crate::both::{self, RUN};
use crate::disk::{Places, Result};
use crate::half::{Choice, Half, choose, uuid};
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::time::{Duration, Instant};

/// What is waited for the other half when the good one counts on it. The controllers of servers take a while. If it does not come, the
/// good one knows from then on that it is alone, and it is not waited for again.
const WAIT: Duration = Duration::from_secs(60);
/// And if the one that is missing is the very one that the loader read: then it is there, only slow.
const LONG: Duration = Duration::from_secs(180);

/// What was decided, for the service.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Began {
    pub with: Vec<String>,
    pub old: Vec<String>,
    pub apart: Vec<String>,
    pub waited: u64,
}

/// Whether it is time to begin with what there is.
fn enough(c: &Choice, from_is_here: bool, waited: Duration) -> bool {
    match (c.with.is_empty(), c.misses, from_is_here) {
        (true, ..) => false,
        (false, false, true) => true,
        (false, _, true) => waited >= WAIT,
        (false, _, false) => waited >= LONG,
    }
}

pub fn begin(p: &Places) -> Result<()> {
    let set = both::config()?;
    if array::Array::now(p).is_some() {
        return Ok(());
    }
    let (from, since, mut told) = (both::started_from(), Instant::now(), 0);
    let (halves, choice) = loop {
        let halves = p.halves(&set);
        let choice = choose(&halves.iter().map(|h| h.1.clone()).collect::<Vec<Half>>());
        let here = from.as_ref().is_none_or(|f| halves.iter().any(|h| uuid(&h.1.own) == *f));
        let waited = since.elapsed();
        if enough(&choice, here, waited) {
            break (halves, choice);
        }
        if waited >= LONG {
            return Err(if halves.is_empty() {
                "no drive of the system was found".into()
            } else {
                "the only drive of the system that was found was still being filled, and it is not whole. Connect the other one".to_string()
            });
        }
        if waited.as_secs() / 10 > told {
            told = waited.as_secs() / 10;
            println!("oxhive: waiting for {} of the system, {} s", if halves.is_empty() { "the drives" } else { "the other drive" }, waited.as_secs());
        }
        std::thread::sleep(Duration::from_millis(250));
    };
    let names = |all: &[usize]| all.iter().map(|n| halves[*n].0.clone()).collect::<Vec<_>>();
    let owns = |all: &[usize]| all.iter().map(|n| uuid(&halves[*n].1.own)).collect::<Vec<_>>();
    for n in &choice.old {
        println!("oxhive: /dev/{} is an old half of the mirror, and it is left out", halves[*n].0);
    }
    for n in &choice.apart {
        println!("oxhive: /dev/{} was used without the other drive, and the other without it. It is left out, as it is", halves[*n].0);
    }
    array::assemble(&names(&choice.with)).or_else(|e| {
        eprintln!("oxhive: {e}. Trying with only the best half");
        let _ = array::mdadm(&["--stop", array::DEV]);
        array::assemble(&names(&choice.with[..1]))
    })?;
    let began = Began { with: owns(&choice.with), old: owns(&choice.old), apart: owns(&choice.apart), waited: since.elapsed().as_secs() };
    both::put_file(&Path::new(RUN).join("begin.json"), &serde_json::to_vec(&began).unwrap_or_default()).map_err(|e| e.to_string())
}

pub fn began() -> Began {
    std::fs::read(Path::new(RUN).join("begin.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_waits_only_for_who_may_still_come() {
        let s = Duration::from_secs;
        let whole = Choice { with: vec![0, 1], ..Choice::default() };
        let one = Choice { with: vec![0], misses: true, ..Choice::default() };
        let alone = Choice { with: vec![0], ..Choice::default() };
        assert!(enough(&whole, true, s(0)) && enough(&alone, true, s(0)));
        assert!(!enough(&one, true, s(59)) && enough(&one, true, s(60)));
        // The loader read a drive that the system does not see yet.
        assert!(!enough(&alone, false, s(100)) && enough(&alone, false, s(180)));
        assert!(!enough(&Choice { misses: true, ..Choice::default() }, true, s(1000)));
    }
}
