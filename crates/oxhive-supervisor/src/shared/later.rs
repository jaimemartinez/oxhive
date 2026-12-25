//! What a module writes when it starts. With the drive of the data full it goes on without it, and tries again
//! until it can. Included with `#[path]`, after `say.rs`.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

const AGAIN: Duration = Duration::from_secs(10);
/// One at a time: `api.addr` and `api.token` go through the same `api.tmp`, and mixed one would have the other inside.
static TURN: Mutex<()> = Mutex::new(());

pub fn write(file: PathBuf, bytes: Vec<u8>, how: fn(&Path, &[u8]) -> anyhow::Result<()>) {
    if std::fs::read(&file).is_ok_and(|b| b == bytes) {
        return;
    }
    let once = move |file: &Path, bytes: &[u8]| {
        let _turn = TURN.lock().unwrap_or_else(PoisonError::into_inner);
        how(file, bytes)
    };
    let Err(e) = once(&file, &bytes) else { return };
    eprintln!("Warning: {} cannot be written, and until then the others do not find this module: {e:#}. Trying again every {} seconds", file.display(), AGAIN.as_secs());
    let again = move || {
        while once(&file, &bytes).is_err() {
            std::thread::sleep(AGAIN);
        }
        println!("{} is written", file.display());
    };
    drop(std::thread::Builder::new().spawn(again));
}
