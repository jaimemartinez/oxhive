//! Placement engine: pure, deterministic functions with no clock, randomness or I/O.
pub mod api;
mod maintenance;
pub mod model;
mod pack;
mod place;
mod rebalance;
pub mod reason;
mod state;

pub use maintenance::{MaintenanceReply, MaintenanceRequest, maintenance};
pub use place::{Decision, PlaceReply, PlaceRequest, place};
pub use rebalance::{RebalanceReply, RebalanceRequest, rebalance};
