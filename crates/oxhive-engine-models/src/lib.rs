// Own
//! What a guest sees when it asks its processor what it is: README.md says how to ask for it.
#![forbid(unsafe_code)]

mod asked;
mod caches;
mod data;
mod leaves;
mod moved;
mod node;
pub mod others;
mod processor;
mod told;
mod words;

pub use leaves::{Entry, Now};
pub use moved::{Differs, Shown};
pub use node::{Kernel, Leaf, Node, brand};
pub use processor::{Chip, Machine, Name, Places, Processor, is_model, names, processor, Early, early};
pub use told::{Value, fixed, full, unavailable};
pub use words::{At, Reg, Words, is_feature};

#[cfg(test)]
mod tests;
