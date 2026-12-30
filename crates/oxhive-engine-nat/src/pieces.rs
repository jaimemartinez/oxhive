// Public: RFC 791, RFC 815, RFC 5722, RFC 8200
//! Packets that come in pieces. The guest says where each one goes, so nothing of that is believed: a packet with a piece that is over another, or that goes beyond the greatest, is lost whole.
use crate::wire::Piece;
use std::net::IpAddr;
use std::time::{Duration, Instant};

/// So many packets wait for the rest, and so many bytes of all of them.
const MANY: usize = 32;
const BYTES: usize = 512 << 10;
const MOST: usize = 65535;
const WAIT: Duration = Duration::from_secs(30);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Whose {
    pub from: IpAddr,
    pub to: IpAddr,
    pub proto: u8,
    pub ident: u32,
}

struct Waiting {
    whose: Whose,
    until: Instant,
    /// Where each one begins, in order.
    parts: Vec<(usize, Box<[u8]>)>,
    bytes: usize,
    end: Option<usize>,
    /// Something of it was wrong: what comes later of the same is lost too.
    bad: bool,
}

#[derive(Default)]
pub struct Pieces(Vec<Waiting>);

impl Pieces {
    /// What the packet carries, when its last piece comes.
    pub fn add(&mut self, whose: Whose, piece: Piece, data: &[u8], now: Instant) -> Option<Vec<u8>> {
        self.0.retain(|w| w.until > now);
        let at = match self.0.iter().position(|w| w.whose == whose) {
            Some(at) => at,
            None => {
                if self.0.len() >= MANY {
                    self.0.remove(0);
                }
                self.0.push(Waiting { whose, until: now + WAIT, parts: Vec::new(), bytes: 0, end: None, bad: false });
                self.0.len() - 1
            }
        };
        let w = &mut self.0[at];
        w.add(piece, data);
        if w.bad {
            (w.parts, w.bytes) = (Vec::new(), 0);
            return None;
        }
        if w.end == Some(w.bytes) {
            let mut w = self.0.remove(at);
            return Some(w.parts.drain(..).flat_map(|p| p.1).collect());
        }
        while self.0.iter().map(|w| w.bytes).sum::<usize>() > BYTES {
            self.0.remove(0);
        }
        None
    }
}
impl Waiting {
    fn add(&mut self, piece: Piece, data: &[u8]) {
        let (from, to) = (piece.at, piece.at + data.len());
        let n = self.parts.partition_point(|p| p.0 < from);
        // The same one again is no fault.
        if self.parts.get(n).is_some_and(|p| p.0 == from && *p.1 == *data) {
            return;
        }
        let ends = |p: &(usize, Box<[u8]>)| p.0 + p.1.len();
        let over = n.checked_sub(1).is_some_and(|n| ends(&self.parts[n]) > from) || self.parts.get(n).is_some_and(|p| p.0 < to);
        let beyond = to > MOST || self.end.is_some_and(|e| to > e || !piece.more) || !piece.more && self.parts.last().is_some_and(|p| ends(p) > to);
        if over || beyond || data.is_empty() || piece.more && !data.len().is_multiple_of(8) {
            self.bad = true;
        }
        if self.bad {
            return;
        }
        if !piece.more {
            self.end = Some(to);
        }
        self.bytes += data.len();
        self.parts.insert(n, (from, data.into()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn whose(ident: u32) -> Whose {
        Whose { from: [10, 0, 2, 15].into(), to: [10, 0, 2, 2].into(), proto: 17, ident }
    }
    fn piece(at: usize, more: bool) -> Piece {
        Piece { ident: 0, at, more }
    }

    #[test]
    fn in_any_order() {
        let now = Instant::now();
        let mut p = Pieces::default();
        assert_eq!(p.add(whose(1), piece(16, false), b"end", now), None);
        assert_eq!(p.add(whose(1), piece(0, true), &[1; 8], now), None);
        assert_eq!(p.add(whose(1), piece(0, true), &[1; 8], now), None);
        assert_eq!(p.add(whose(1), piece(8, true), &[2; 8], now).unwrap(), [&[1; 8][..], &[2; 8], b"end"].concat());
        assert!(p.0.is_empty());
    }

    #[test]
    fn what_is_wrong_is_lost() {
        let now = Instant::now();
        let mut p = Pieces::default();
        // One over another, and then the whole one.
        for (at, more, len) in [(0, true, 16), (8, true, 16), (0, true, 16), (16, false, 4)] {
            assert_eq!(p.add(whose(2), piece(at, more), &vec![0; len], now), None);
        }
        // After the end, before one that is there, too far, and of nothing.
        for all in [[(8, false, 8), (16, true, 8)], [(16, true, 8), (0, false, 8)], [(65528, false, 8), (0, true, 65528)], [(0, true, 0), (0, false, 8)], [(0, true, 7), (7, false, 8)]] {
            let mut p = Pieces::default();
            for (at, more, len) in all {
                assert_eq!(p.add(whose(3), piece(at, more), &vec![0; len], now), None);
            }
        }
    }

    #[test]
    fn little_is_kept() {
        let mut now = Instant::now();
        let mut p = Pieces::default();
        for n in 0..1000 {
            p.add(whose(n), piece(0, true), &[0; 65000], now);
            assert!(p.0.len() <= MANY && p.0.iter().map(|w| w.bytes).sum::<usize>() <= BYTES);
        }
        now += WAIT;
        assert_eq!(p.add(whose(999), piece(65000, false), &[0; 8], now), None);
        assert_eq!(p.0.len(), 1);
    }
}
