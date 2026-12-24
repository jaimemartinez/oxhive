//! Names of the machines of a network: `web.lan.internal`. Pure functions over DNS messages.
//!
//! What is not of the network is asked elsewhere, and only if somebody wrote where.

use crate::giver::Table;
use std::net::Ipv4Addr;

/// The ending that ICANN keeps for private networks, so no name of the outside is ever hidden.
pub const ENDING: &str = "internal";
/// Short, because a machine may take another address.
const TTL: u32 = 30;
const A: u16 = 1;
const PTR: u16 = 12;
const OPT: u16 = 41;
const ANY: u16 = 255;
const NO_SUCH_NAME: u8 = 3;
const FAILED: u8 = 2;
const REFUSED: u8 = 5;

#[derive(Clone, Debug, PartialEq)]
pub enum Found {
    Reply(Vec<u8>),
    /// Not of this network.
    Elsewhere,
}

struct Question {
    /// In lowercase and without the last dot.
    name: String,
    kind: u16,
    /// Where it ends in the message.
    end: usize,
    /// The largest answer that fits, if it says so.
    size: Option<usize>,
}

fn number(m: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes([*m.get(at)?, *m.get(at + 1)?]))
}

/// Exactly one question, whole.
fn read(m: &[u8]) -> Option<Question> {
    let asks = m.get(2)? & 0xf8 == 0 && number(m, 4)? == 1 && number(m, 6)? == 0 && number(m, 8)? == 0;
    let (mut at, mut name) = (12, String::new());
    loop {
        let len = usize::from(*m.get(at)?);
        at += 1;
        if len == 0 {
            break;
        }
        // Neither pointers nor names that are too long.
        let label = m.get(at..at + len).filter(|_| len < 64 && name.len() + len < 254)?;
        if !name.is_empty() {
            name.push('.');
        }
        // One with a dot or something strange inside must not look like another name.
        name.extend(label.iter().map(|b| if b.is_ascii_graphic() && *b != b'.' { b.to_ascii_lowercase() as char } else { '\u{fffd}' }));
        at += len;
    }
    let (kind, class, end) = (number(m, at)?, number(m, at + 2)?, at + 4);
    let size = (number(m, 10)? > 0 && m.get(end) == Some(&0) && number(m, end + 1) == Some(OPT)).then(|| number(m, end + 3)).flatten();
    (asks && class == 1).then_some(Question { name, kind, end, size: size.map(usize::from) })
}

fn reply(m: &[u8], q: &Question, code: u8, own: bool, answers: &[(u16, Vec<u8>)]) -> Vec<u8> {
    let count = |n: usize| (n as u16).to_be_bytes();
    // It is an answer, of whoever knows it, and more can be asked here.
    let mut r = [&m[..2], &[0x80 | (m[2] & 1) | if own { 4 } else { 0 }, 0x80 | code], &count(1), &count(answers.len()), &[0, 0], &count(q.size.is_some().into()), &m[12..q.end]].concat();
    for (kind, data) in answers {
        r.extend([0xc0, 12]); // the name of the question
        r.extend([kind.to_be_bytes(), [0, 1]].concat());
        r.extend(TTL.to_be_bytes());
        r.extend(count(data.len()));
        r.extend(data);
    }
    if q.size.is_some() {
        r.extend([&[0], OPT.to_be_bytes().as_slice(), &1232u16.to_be_bytes(), &[0; 6]].concat());
    }
    r
}

fn encoded(name: &str) -> Vec<u8> {
    name.split('.').flat_map(|l| [&[l.len() as u8], l.as_bytes()].concat()).chain([0]).collect()
}

/// `4.3.2.1.in-addr.arpa`
fn reversed(name: &str) -> Option<Ipv4Addr> {
    let parts: Vec<u8> = name.strip_suffix(".in-addr.arpa")?.split('.').map(|p| p.parse().ok()).collect::<Option<_>>()?;
    let [d, c, b, a] = parts[..] else { return None };
    Some(Ipv4Addr::new(a, b, c, d))
}

/// Nothing if it is not a question that can be understood: silence is the usual answer to that.
pub fn resolve(m: &[u8], t: &Table) -> Option<Found> {
    let (q, zone) = (read(m)?, t.zone.as_ref()?);
    let says = |code, answers: &[_]| Some(Found::Reply(reply(m, &q, code, true, answers)));
    let own = q.name.strip_suffix(zone.as_str()).and_then(|n| if n.is_empty() { Some("") } else { n.strip_suffix('.') });
    // A bare name too, for the systems that do not add the ending. With dots it is of the outside,
    // whatever a machine is called.
    if let Some(ip) = own.or(Some(q.name.as_str()).filter(|n| !n.contains('.'))).and_then(|n| t.names.get(n)) {
        return says(0, &if matches!(q.kind, A | ANY) { vec![(A, ip.octets().to_vec())] } else { vec![] });
    }
    if let Some(n) = own {
        return says(if n.is_empty() { 0 } else { NO_SUCH_NAME }, &[]);
    }
    if let Some(ip) = reversed(&q.name).filter(|ip| (u32::from(*ip) ^ u32::from(t.ip)) & u32::from(t.mask) == 0) {
        let name = t.names.iter().find(|(_, i)| **i == ip).map(|(n, _)| encoded(&format!("{n}.{zone}")));
        return match name {
            Some(n) => says(0, &if matches!(q.kind, PTR | ANY) { vec![(PTR, n)] } else { vec![] }),
            None => says(NO_SUCH_NAME, &[]),
        };
    }
    if t.ask.is_empty() {
        return Some(Found::Reply(reply(m, &q, REFUSED, false, &[])));
    }
    Some(Found::Elsewhere)
}

/// That nobody answered.
pub fn failed(m: &[u8]) -> Option<Vec<u8>> {
    Some(reply(m, &read(m)?, FAILED, false, &[]))
}

/// Whether it answers what was asked, and not something that somebody sent blindly.
pub fn answers(asked: &[u8], got: &[u8]) -> bool {
    let Some(q) = read(asked) else { return false };
    let same = got.get(12..q.end).is_some_and(|g| g.eq_ignore_ascii_case(&asked[12..q.end]));
    got.get(..2) == Some(&asked[..2]) && got.get(2).is_some_and(|f| f & 0xf8 == 0x80) && number(got, 4) == Some(1) && same
}

/// Another server may know better.
pub fn gave_up(got: &[u8]) -> bool {
    got.get(3).is_some_and(|c| matches!(c & 15, FAILED | REFUSED))
}

/// One that does not fit is cut, and says so.
pub fn fitted(asked: &[u8], got: Vec<u8>, room: usize) -> Vec<u8> {
    let Some(q) = read(asked) else { return got };
    if got.len() <= room.min(q.size.unwrap_or(0).max(512)) {
        return got;
    }
    [&got[..2], &[got[2] | 2, got[3]], &[0, 1, 0, 0, 0, 0, 0, 0], &asked[12..q.end]].concat()
}
