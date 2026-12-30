// Own
//! qcow2, versions 2 and 3.
//!
//! The tables say where each cluster is, and whoever asked moves the bytes: the lock of the tables is never held while data is read or written.
//! What survives a power cut follows from the order in which [`Tables::commit`] writes, and from nothing else.

pub mod amend;
pub mod bitmaps;
pub mod cache;
pub mod check;
pub mod create;
pub mod format;
pub mod image;
pub mod refs;
pub mod resize;
pub mod settings;
pub mod snapshot;
mod state;
pub mod tables;
#[cfg(test)]
pub(crate) mod tests;

pub use amend::Change;
pub use bitmaps::BitmapInfo;
pub use check::{Fix, Report};
pub use create::{Options, create};
pub use image::Image;
pub use snapshot::Snapshot;
pub use tables::Tables;
