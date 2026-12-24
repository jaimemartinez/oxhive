//! Virtual networks declared by intent: the user says which networks exist and who talks
//! to whom; each node's configuration and its explanations follow from that.

pub mod api;
pub mod compile;
pub mod engine;
pub mod error;
pub mod explain;
pub mod host;
pub mod manage;
pub mod model;
pub mod plan;
pub mod rules;

pub use compile::compile;
pub use error::{Error, Result};
pub use explain::explain;
pub use model::Desired;
pub use plan::plan;
