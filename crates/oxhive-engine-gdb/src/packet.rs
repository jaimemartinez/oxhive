// Public: GDB's manual, appendix "Remote Protocol": "Overview", "Packet Acknowledgment"
//! Packets out of bytes, and bytes out of packets. What comes is a stranger's.

/// The most that one has inside, here and there.
pub const MOST: usize = 4096;

#[derive(Debug, PartialEq, Eq)]
pub enum Came {
    /// Its sum is right.
    Packet(Vec<u8>),
    /// Its sum is right, and what it says makes no sense: a byte that is hidden or repeated is not all there.
    Broken,
    /// The sum is not right, or it is too long.
    Bad,
    /// `+` and `-`.
    Taken,
    Again,
    /// What Ctrl-C sends, outside of a packet.
    Interrupt,
}

#[derive(Default)]
enum At {
    #[default]
    Outside,
    Inside,
    Hidden,
    Repeat,
    Sum(Option<u8>),
}

#[derive(Default)]
pub struct Reader {
    at: At,
    data: Vec<u8>,
    sum: u8,
    broken: bool,
    long: bool,
}

pub fn digit(b: u8) -> Option<u8> {
    char::from(b).to_digit(16).map(|d| d as u8)
}

impl Reader {
    fn put(&mut self, b: u8, times: usize) {
        if self.data.len() + times > MOST {
            self.long = true;
        } else {
            self.data.extend(std::iter::repeat_n(b, times));
        }
    }

    pub fn take(&mut self, b: u8) -> Option<Came> {
        if let At::Sum(first) = self.at {
            let Some(first) = first else {
                self.at = At::Sum(Some(b));
                return None;
            };
            self.at = At::Outside;
            let data = std::mem::take(&mut self.data);
            let right = digit(first).zip(digit(b)).is_some_and(|(a, b)| a << 4 | b == self.sum);
            return Some(if !right || self.long {
                Came::Bad
            } else if self.broken {
                Came::Broken
            } else {
                Came::Packet(data)
            });
        }
        if matches!(self.at, At::Outside) {
            return match b {
                b'$' => {
                    *self = Self { at: At::Inside, ..Self::default() };
                    None
                }
                b'+' => Some(Came::Taken),
                b'-' => Some(Came::Again),
                3 => Some(Came::Interrupt),
                _ => None,
            };
        }
        if b == b'#' {
            self.broken |= !matches!(self.at, At::Inside);
            self.at = At::Sum(None);
            return None;
        }
        self.sum = self.sum.wrapping_add(b);
        match self.at {
            At::Hidden => {
                self.put(b ^ 0x20, 1);
                self.at = At::Inside;
            }
            At::Repeat => {
                match (self.data.last().copied(), b) {
                    (Some(last), 32..=126) => self.put(last, b as usize - 29),
                    _ => self.broken = true,
                }
                self.at = At::Inside;
            }
            _ => match b {
                // Another one begins: the end of the one before was lost.
                b'$' => *self = Self { at: At::Inside, ..Self::default() },
                b'}' => self.at = At::Hidden,
                b'*' => self.at = At::Repeat,
                _ => self.put(b, 1),
            },
        }
        None
    }
}

/// With what cannot go as it is hidden.
pub fn wrap(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() + 4);
    out.push(b'$');
    for &b in data {
        if matches!(b, b'$' | b'#' | b'}' | b'*') {
            out.extend([b'}', b ^ 0x20]);
        } else {
            out.push(b);
        }
    }
    let sum = out[1..].iter().fold(0u8, |a, b| a.wrapping_add(*b));
    out.push(b'#');
    out.extend(hex(&[sum]).bytes());
    out
}

pub fn hex(data: &[u8]) -> String {
    use std::fmt::Write;
    data.iter().fold(String::with_capacity(data.len() * 2), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    })
}

pub fn unhex(text: &[u8]) -> Option<Vec<u8>> {
    let (pairs, []) = text.as_chunks() else { return None };
    pairs.iter().map(|[high, low]| Some(digit(*high)? << 4 | digit(*low)?)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(bytes: &[u8]) -> Vec<Came> {
        let mut r = Reader::default();
        bytes.iter().filter_map(|b| r.take(*b)).collect()
    }

    #[test]
    fn what_comes_whole_and_what_does_not() {
        assert_eq!(all(b"+$g#67-\x03"), [Came::Taken, Came::Packet(b"g".to_vec()), Came::Again, Came::Interrupt]);
        assert_eq!(all(b"$g#68$G#47"), [Came::Bad, Came::Packet(b"G".to_vec())]);
        // One that was cut, and another that begins.
        assert_eq!(all(b"$gab$g#67"), [Came::Packet(b"g".to_vec())]);
        let raw = |b: &[u8]| [b"$", b, b"#", hex(&[b.iter().fold(0u8, |a, b| a.wrapping_add(*b))]).as_bytes()].concat();
        // "0* " is 0000, in the manual.
        assert_eq!(all(&raw(b"0* ")), [Came::Packet(b"0000".to_vec())]);
        assert_eq!(all(&raw(b"a}\x03b}]")), [Came::Packet(b"a#b}".to_vec())]);
        for broken in [&b"a}"[..], b"a*", b"* ", b"a*\x01"] {
            assert_eq!(all(&raw(broken)), [Came::Broken], "{broken:?}");
        }
        assert_eq!(all(&raw(&[b'a'; MOST])), [Came::Packet(vec![b'a'; MOST])]);
        assert_eq!(all(&raw(&[b'a'; MOST + 1])), [Came::Bad]);
        assert_eq!(all(&raw(&b"a*~".repeat(100))), [Came::Bad]);
        assert_eq!(all(b"$#zz$#0"), [Came::Bad]);
    }

    #[test]
    fn what_goes_comes_back_the_same() {
        let data: Vec<u8> = (0..=255).collect();
        assert_eq!(all(&wrap(&data)), [Came::Packet(data)]);
        assert_eq!(wrap(b"OK"), b"$OK#9a");
        assert_eq!((unhex(b"00fF"), unhex(b"0"), unhex(b"0g")), (Some(vec![0, 255]), None, None));
    }
}
