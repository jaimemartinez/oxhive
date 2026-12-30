// Own
//! Any line given to the exerciser is understood or refused, and what is understood is within its limits.
//!
//!     cargo +nightly fuzz run exerciser -- -max_total_time=300

#![no_main]

use libfuzzer_sys::fuzz_target;
use oxhive_blocks::io::command::{Command, LARGEST, What, understand};
use oxhive_blocks::io::number::size;

fuzz_target!(|text: &str| {
    for line in text.lines() {
        match understand(line) {
            Ok(Some(Command::Read(r) | Command::SendRead(r))) => {
                assert!(r.len <= LARGEST);
                if let Some(e) = r.expect {
                    assert!(e.from.checked_add(e.len).is_some_and(|end| end <= r.len));
                }
            }
            Ok(Some(Command::Write(w) | Command::SendWrite(w))) => assert!(w.len <= LARGEST || matches!(w.what, What::Zeros { .. })),
            Ok(Some(Command::Signal(n))) => assert!((0..=64).contains(&n)),
            _ => {}
        }
        // The same number written with all its digits is the same.
        if let Ok(n) = size(line) {
            assert_eq!(size(&n.to_string()).ok(), Some(n));
        }
    }
});
