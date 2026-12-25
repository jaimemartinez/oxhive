//! Oxhive cluster membership, consensus-backed shared state and HA leases.

#[cfg(not(test))]
#[macro_use]
#[path = "../../oxhive-supervisor/src/shared/say.rs"]
mod say;

pub mod storage;
pub mod api;
#[path = "../../oxhive-supervisor/src/shared/later.rs"]
pub mod later;
#[cfg(target_os = "linux")]
#[path = "../../oxhive-vm/src/kept.rs"]
pub mod kept;
pub mod identity;
pub mod model;
pub mod node;
pub mod noise;
pub mod pace;
pub mod transport;
pub mod clock;
mod truth;
