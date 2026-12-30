// Own
//! The screens. Each folder of `src` is a card, and `KINDS` has them all: a new one is only its folder. A card only keeps what its guest wrote, and draws nothing. When somebody looks, [`scan::Scan`] is the picture as
//! the registers of the card say it at that moment, and it is drawn from the memory of the card in a [`surface::Surface`]. A machine at which nobody looks does nothing for its screen.
#![forbid(unsafe_code)]

mod card;
pub mod chip;
pub mod edid;
pub mod regs;
pub mod scan;
pub mod surface;
#[cfg(test)]
mod tests;
pub mod view;

include!(concat!(env!("OUT_DIR"), "/list.rs"));
