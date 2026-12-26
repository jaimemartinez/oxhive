//! Oxhive supervisor: one process per module and an independent watcher for each.

#[cfg(not(test))]
#[macro_use]
#[path = "shared/say.rs"]
mod say;

pub mod backoff;
pub mod config;
#[cfg(target_os = "linux")]
mod first;
pub mod http;
pub mod logs;
pub mod progress;
pub mod supervisor;

/// Writes a notice to stderr. Unlike `eprintln!`, it does not panic if stderr is closed.
pub(crate) fn note(msg: impl std::fmt::Display) {
    use std::io::Write;
    let _ = writeln!(std::io::stderr(), "oxhive: {msg}");
}
