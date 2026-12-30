// Own
//! The limits of speed of the disks, also shared by several.
//!
//! | Module | What |
//! |---|---|
//! | `config` | The nineteen numbers, and which sets are valid |
//! | `account` | How much can pass, and when. Whole numbers, so nothing is lost in a year |
//! | `clock` | The time, or one that a test moves by hand |
//! | [`group`] | Disks that share the limits, and whose turn it is |
//! | `node` | A disk with limits above another |
//!
//! Who has to wait sleeps in its own call. Of a whole group only two sleep with a time, one for reads and one for writes, and with nothing to do there is
//! no thread and no timer.
//!
//! What is not as in others, on purpose:
//!
//! - Zeros and discards that cost the drive nothing count as one operation and no bytes: with a limit of bytes, an `mkfs` does not take hours. Zeros that have to
//!   be written one by one count whole.
//! - Changing the limits does not forgive what has already passed, so it gives no new burst. Who is waiting waits what the new limits say.

mod account;
mod clock;
mod config;
pub mod group;
mod node;

pub use clock::Clock;
pub use config::{Config, Limit};
pub use group::{Disk, Group, Groups};
pub use node::{Limited, group_of};

/// Those of this program, with the true clock: whoever opens a disk only knows the name of its group.
pub fn of_program() -> &'static Groups {
    static ALL: std::sync::LazyLock<Groups> = std::sync::LazyLock::new(|| Groups::new(Clock::real()));
    &ALL
}
