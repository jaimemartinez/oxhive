// Own
//! Encryption of disks. LUKS, version 1, as a format of its own and inside of qcow2; the old encryption of qcow2, to read what there is; and the secrets.
//!
//! Every primitive comes from a library: AES of the disks from AWS-LC, which uses what the processor has, and the rest from RustCrypto. Here is only which
//! one is called, with what, and what is written in the header. What is written here is there because the libraries do it slowly, and is compared with them in
//! the tests: XTS around their ciphers, the tables of Twofish, Serpent with four blocks at once, and the rounds of PBKDF2 around the hash of the library,
//! or two at once of SHA-256.
//!
//! What is of [`Hidden`] is wiped when it is let go, does not go to swap (if the system lets it) nor to a dump, and shows as `***`. A header comes from
//! outside: no number of it is used before it is checked.

mod aes;
mod buffers;
mod change;
mod cipher;
mod coder;
mod course;
mod disk;
mod hash;
mod hidden;
mod inside;
mod luks;
mod options;
mod rounds;
pub mod secret;
mod serpent;
mod slots;
mod two;
mod twofish;
#[cfg(test)]
pub(crate) mod tests;

pub use change::{Change, OPTIONS};
pub use self::cipher::{Key, SECTOR, Spec};
pub use course::{ECANCELED, Stop};
pub(crate) use disk::widened;
pub use disk::{Luks, create, create_apart, whole_size};
pub use hash::Hash;
pub use hidden::Hidden;
pub use inside::{Crypt, New};
pub use luks::{HEADER, Header, Slot};
pub use options::Wanted;
pub use slots::Made;
