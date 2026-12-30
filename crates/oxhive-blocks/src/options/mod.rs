// Own
//! How a disk and its options are named, and how JSON is read and written. `docs/engine-specs/JSON-AND-OPTIONS.md` says what is promised.
//!
//! | What comes | Who reads it |
//! |---|---|
//! | A name of a file that may be `json:{...}` | [`Flat::of_name`] |
//! | `--image-opts`, `open -o` of the exerciser | [`Opts::parse`] with `file` as implied, and [`Flat::from`] |
//! | `-o` when a disk is created, amended or measured | [`create::joined`], [`create::Set::parse`] |
//! | `--object`, `--blockdev`, `--export` and the like | [`keyval::parse_or_json`], then [`Fields`] |
//! | A command of a machine | [`json::Reader`], then [`Fields`] |
//!
//! No text makes any of them panic or go deeper than [`json::DEPTH`].

pub mod create;
pub mod flat;
pub mod json;
pub mod keyval;
pub mod number;
pub mod objects;
pub mod opts;
mod order;
pub mod typed;
mod value;

pub use flat::{Child, Flat};
pub use opts::Opts;
pub use typed::Fields;
pub use value::{Object, Value};

/// As the name of an object, of a disk or of a group: a letter, and then letters, digits, `-`, `.` or `_`.
pub fn is_identifier(text: &str) -> bool {
    text.starts_with(|c: char| c.is_ascii_alphabetic()) && text.bytes().all(|c| c.is_ascii_alphanumeric() || b"-._".contains(&c))
}

/// What is said of one that is not.
pub fn bad_identifier(key: &str) -> crate::Error {
    crate::Error::invalid(format!("Parameter '{key}' expects an identifier"))
        .hint("Identifiers consist of letters, digits, '-', '.', '_', starting with a letter.\n")
}
