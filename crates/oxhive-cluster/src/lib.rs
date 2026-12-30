//! Oxhive cluster membership, consensus-backed shared state and HA leases.

#[cfg(not(test))]
#[macro_use]
#[path = "../../oxhive-supervisor/src/shared/say.rs"]
mod say;

pub mod storage;
pub mod api;
#[path = "../../oxhive-supervisor/src/shared/later.rs"]
pub mod later;
pub mod identity;
pub mod memory;
pub mod model;
pub mod node;
pub mod noise;
pub mod pace;
pub mod third;
pub mod transport;
pub mod clock;
mod truth;
