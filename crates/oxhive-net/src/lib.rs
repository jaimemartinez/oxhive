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
pub mod crossing;
pub mod door;
pub mod engine;
pub mod error;
pub mod explain;
pub mod front;
pub mod giver;
pub mod giver6;
pub mod names;
pub mod host;
mod kept;
pub mod outside;
#[cfg(target_os = "linux")]
pub mod links;
#[cfg(target_os = "linux")]
mod netlink;
pub mod manage;
pub mod model;
pub mod plan;
pub mod rules;
pub mod service;
pub mod talks;
#[cfg(target_os = "linux")]
pub mod wg;

pub use compile::compile;
pub use error::{Error, Result};
pub use explain::explain;
pub use model::Desired;
pub use plan::plan;
