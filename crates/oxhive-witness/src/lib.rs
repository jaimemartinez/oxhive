//! The place where the third vote of a cluster of two nodes is kept: a file in a drive that both see, or in the
//! computer of a witness. Whoever keeps it understands nothing of what it holds, which the nodes encrypt. The
//! rules of the vote are all in `oxhive-cluster` (src/third).

#[cfg(not(test))]
#[macro_use]
#[path = "../../oxhive-supervisor/src/shared/say.rs"]
mod say;

pub mod serve;
pub mod shelf;
pub mod wire;
