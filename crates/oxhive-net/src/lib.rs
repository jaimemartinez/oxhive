//! Virtual networks declared by intent: the user says which networks exist and who talks
//! to whom; each node's configuration and its explanations follow from that.

#[cfg(not(test))]
#[macro_use]
#[path = "../../oxhive-supervisor/src/shared/say.rs"]
mod say;

pub mod api;
pub mod cards;
pub mod clash;
pub mod compile;
pub mod connections;
pub mod crossing;
pub mod door;
pub mod draft;
pub mod engine;
pub mod error;
pub mod explain;
pub mod follow;
pub mod front;
pub mod giver;
pub mod giver6;
pub mod guard;
pub mod names;
pub mod host;
mod kept;
pub mod outside;
#[cfg(target_os = "linux")]
pub mod links;
#[cfg(target_os = "linux")]
mod netlink;
#[cfg(target_os = "linux")]
mod open;
pub mod manage;
pub mod model;
pub mod plan;
pub mod rules;
pub mod seen;
pub mod service;
pub mod talks;
#[cfg(target_os = "linux")]
#[path = "../../oxhive-supervisor/src/shared/tables.rs"]
mod tables;
#[cfg(target_os = "linux")]
pub mod wg;

pub use compile::compile;
pub use error::{Error, Result};
pub use explain::explain;
pub use model::Desired;
pub use plan::plan;
