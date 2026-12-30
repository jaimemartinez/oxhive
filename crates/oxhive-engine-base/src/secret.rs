// Own
//! Bytes that nobody but their owner may see: passwords, keys, what a TPM is told.
use crate::state::{Buffer, Bytes, Value};
use crate::words::Refused;
use std::fmt;
use zeroize::Zeroize;

/// As a [`Buffer`], but its `Debug` only says how much it has, and it is wiped when it is let go: also the copy that is kept to go back after a failure.
///
/// - **In a state it goes as the last field**, or before others that are secret too. It is written as it is: the bytes of a state, and the file of a move, have it, as they have the memory of the guest. Whoever takes the
///   bytes of a state calls [`wipe`] when it has ended with them.
/// - It is compared for the laws and for tests, and how long that takes says where it differs. Never compare with it something that a guest gives.
#[derive(Clone, PartialEq)]
pub struct Secret(Buffer);

impl Secret {
    pub fn new(len: usize) -> Secret {
        Secret(Buffer::new(len))
    }
    pub fn of(bytes: &[u8]) -> Secret {
        let mut s = Secret::new(bytes.len());
        if let Some(all) = s.piece(0, bytes.len()) {
            all.copy_from_slice(bytes);
        }
        s
    }
    pub fn as_slice(&self) -> &[u8] {
        self.0.as_slice()
    }
    pub fn len(&self) -> usize {
        self.as_slice().len()
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
    /// A piece to write in. `None` if it goes out of it.
    pub fn piece(&mut self, at: usize, len: usize) -> Option<&mut [u8]> {
        self.0.piece(at, len)
    }
    /// Zeros in all of it.
    pub fn wipe(&mut self) {
        let len = self.len();
        if let Some(all) = self.piece(0, len) {
            all.zeroize();
        }
    }
}
impl Drop for Secret {
    fn drop(&mut self) {
        self.wipe();
    }
}
impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Secret({} bytes)", self.len())
    }
}
/// Its device says in `check` how many it may have.
impl Value for Secret {
    fn kind(out: &mut String) {
        out.push_str("secret");
    }
    fn put(&self, out: &mut Vec<u8>) {
        // To grow, a list goes to another place and leaves what it had where it was.
        let need = out.len() + 4 + self.len();
        if out.capacity() < need {
            let mut wider = Vec::with_capacity(need);
            wider.extend_from_slice(out);
            wipe(&mut std::mem::replace(out, wider));
        }
        self.0.put(out);
    }
    fn get(from: &mut Bytes<'_>) -> Result<Self, Refused> {
        Ok(Secret(Buffer::get(from)?))
    }
    fn keep(&mut self, kept: &mut Self) {
        if self.len() != kept.len() {
            // What it had is wiped, and not only given back.
            *kept = self.clone();
        }
        self.0.keep(&mut kept.0);
    }
}

/// Zeros in all the room that a list has, and nothing in it: for the bytes of a state, once they are written or read.
pub fn wipe(bytes: &mut Vec<u8>) {
    bytes.zeroize();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::State;

    crate::state! {
        struct SafeState: "safe", version 1 {
            tries: u8,
            key: Secret,
        }
    }

    #[test]
    fn it_does_not_say_what_it_has() {
        let s = SafeState { tries: 3, key: Secret::of(b"password") };
        let said = format!("{s:?} {:#?}", s.key);
        assert!(said.contains("8 bytes") && !said.contains("pass") && !said.contains("112"), "{said}");
    }

    #[test]
    fn it_is_kept_by_pieces_and_whole() {
        let mut live = Secret::of(&[7; 100]);
        let mut kept = Secret::new(3);
        live.keep(&mut kept);
        assert_eq!(live, kept);
        live.piece(40, 2).unwrap().copy_from_slice(&[1, 2]);
        live.keep(&mut kept);
        assert_eq!((live.as_slice(), kept.as_slice()[41]), (kept.as_slice(), 2));
        live.wipe();
        live.keep(&mut kept);
        assert!(kept.as_slice().iter().all(|b| *b == 0) && live.piece(99, 2).is_none());
    }

    #[test]
    fn it_goes_in_a_state_and_comes_back() {
        let s = SafeState { tries: 3, key: Secret::of(b"password") };
        let mut bytes = s.to_bytes();
        assert_eq!(SafeState::from_bytes(&bytes).unwrap(), s);
        assert!(SafeState::from_bytes(&bytes[..bytes.len() - 1]).is_err());
        wipe(&mut bytes);
        assert!(bytes.is_empty());
    }
}
