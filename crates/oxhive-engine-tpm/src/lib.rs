// Own
//! The TPM. `crb` and `tis` are its two sets of registers, `ppi` the memory by which the guest and its firmware speak of it, and `swtpm` the program that is the TPM, at the other end of a socket. README.md has the whole.
#![forbid(unsafe_code)]

mod host;
mod swtpm;
mod words;
mod work;

use std::os::unix::net::UnixStream;
use std::path::Path;
pub use swtpm::Again;
#[cfg(feature = "trials")]
pub use swtpm::answers;
pub use words::Version;
pub use work::Worker;

/// `swtpm`, at the other end of its channel of control. `again` calls it once more when the machine starts again and it had gone. With `incoming` it does not begin until its state is put.
pub fn emulator(control: UnixStream, again: Option<Again>, incoming: bool) -> Result<(Worker, Version), String> {
    let far = swtpm::Swtpm::open(control, again, incoming)?;
    let version = far.version;
    Worker::new(far).map(|w| (w, version)).map_err(|e| e.to_string())
}
/// The TPM of the node: `/dev/tpm0`, and the file by which what it does is cancelled, if it is not where it usually is.
pub fn passthrough(device: &Path, cancel: Option<&Path>) -> Result<(Worker, Version), String> {
    let far = host::Host::open(device, cancel)?;
    let version = far.version;
    Worker::new(far).map(|w| (w, version)).map_err(|e| e.to_string())
}

include!(concat!(env!("OUT_DIR"), "/list.rs"));
