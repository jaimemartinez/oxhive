//! Supervisor de Oxhive: un proceso por módulo y un supervisor independiente para cada uno.

pub mod backoff;
pub mod config;
pub mod http;
pub mod logs;
pub mod supervisor;

/// Escribe un aviso en stderr. A diferencia de `eprintln!`, no entra en pánico si está cerrado.
pub(crate) fn note(msg: impl std::fmt::Display) {
    use std::io::Write;
    let _ = writeln!(std::io::stderr(), "oxhive: {msg}");
}
