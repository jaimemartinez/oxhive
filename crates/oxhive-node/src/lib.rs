//! What the VM manager, which has no privileges, cannot read by itself: how the drives of the node
//! are, and what its services with root said. It only reads. The questions are fixed and carry
//! no names of files or devices. The design is in docs/DRIVES.md. Apart from that, as another service,
//! it wraps the key of the encrypted disks with the TPM (docs/ENCRYPTION.md).

#[cfg(not(test))]
#[macro_use]
#[path = "../../oxhive-supervisor/src/shared/say.rs"]
mod say;

pub mod client;
pub mod proto;

#[cfg(any(unix, test))]
pub mod health;
#[cfg(unix)]
pub mod drives;
#[cfg(unix)]
mod journal;
#[cfg(target_os = "linux")]
mod nvme;
#[cfg(unix)]
mod run;
#[cfg(unix)]
pub mod seal;
#[cfg(unix)]
pub mod serve;
