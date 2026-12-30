// Spec: docs/engine-specs/s390x-orders.md
//! CHSC: what a guest asks of the channels as a whole, in a page of its memory. The answer goes after the question, in the same page. Whoever does the instruction reads the page once, gives it here, and writes what
//! comes back: nothing of here touches the memory.
use crate::css::{SETS, SYSTEM};

const PAGE: usize = 4096;
/// Of the question, only this is looked at. The answer to the longest one ends with the page.
const LOOKED: usize = 16;
const HEAD: usize = 8;
const WHOLE: usize = 4080;

mod code {
    pub const RIGHT: u16 = 1;
    pub const WRONG: u16 = 3;
    pub const UNKNOWN: u16 = 4;
    pub const NOTHING: u16 = 5;
    pub const FORM: u16 = 7;
    pub const NO_SYSTEM: u16 = 8;
}

/// A path of the channels that some device uses.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Path {
    pub number: u8,
    pub kind: u8,
}
/// What happened to a card of PCI.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Event {
    pub handle: u32,
    pub function: u32,
    pub code: u16,
    /// If it is an error, its word and the address that failed. If not, it came or it went.
    pub error: Option<(u32, u64)>,
    /// There are more after it.
    pub more: bool,
}

/// What the instruction leaves.
#[derive(Debug, PartialEq)]
pub enum Done {
    /// The question makes no sense as a block: an operand exception.
    Refused,
    /// Condition 0. The answer goes at `at` of the page, and these are the sets that the guest uses from now on, less one, if that has changed.
    Answer { at: usize, answer: Vec<u8>, sets: Option<u8> },
}

/// The answer to what there is in a page that begins at a multiple of its size. An event is only asked for when the guest wants those of PCI, and then it does not wait any more.
pub fn ask(page: &[u8; PAGE], paths: &[Path], event: impl FnOnce() -> Option<Event>) -> Done {
    // What a guest gives is read here and nowhere else.
    let word = |n: usize| u32::from_be_bytes([page[n * 4], page[n * 4 + 1], page[n * 4 + 2], page[n * 4 + 3]]);
    let (len, command) = ((word(0) >> 16) as usize, word(0) as u16);
    if len < LOOKED || len > PAGE - HEAD || !len.is_multiple_of(8) {
        return Done::Refused;
    }
    let p = [word(1), word(2), word(3)];
    let mut sets = None;
    let (code, says, data) = match command {
        0x0010 => what_there_is(len, p),
        0x0002 => those_used(len, p, paths),
        0x0031 => no(turn_on(len, p, &mut sets)),
        0x000e => events(len, p, event),
        _ => no(code::UNKNOWN),
    };
    let mut answer = Vec::with_capacity(HEAD + data.len());
    answer.extend(((HEAD + data.len()) as u16).to_be_bytes());
    answer.extend(code.to_be_bytes());
    answer.extend(says.to_be_bytes());
    answer.extend(data);
    Done::Answer { at: len, answer, sets }
}

type Said = (u16, u32, Vec<u8>);
/// A code with nothing after it.
const fn no(code: u16) -> Said {
    (code, 0, Vec::new())
}
/// Whether a system of channels is there: 0 is the usual one, and any other has to be named with its bit.
fn is_there(system: u32, named: bool) -> bool {
    system == 0 || named && system == u32::from(SYSTEM)
}
const NAMED: u32 = 0x2000_0000;

fn what_there_is(len: usize, p: [u32; 3]) -> Said {
    if len != LOOKED {
        return no(code::WRONG);
    }
    if p[0] & 0x000f_0000 != 0 {
        return no(code::FORM);
    }
    if !is_there(p[0] >> 8 & 0xff, p[0] & NAMED != 0) {
        return no(code::NO_SYSTEM);
    }
    if p[0] & 0xdff0_00ff != 0 || p[1] != 0 || p[2] != 0 {
        return no(code::WRONG);
    }
    const OF_CHSC: usize = 2040;
    let mut data = vec![0; WHOLE - HEAD];
    for (at, bits) in [(0, 0x0300_0000u32), (4, 0x0007_9000), (12, 0x0008_0000), (OF_CHSC, 0x4000_0000), (OF_CHSC + 12, 0x0004_0000)] {
        data[at..at + 4].copy_from_slice(&bits.to_be_bytes());
    }
    (code::RIGHT, 0, data)
}

fn those_used(len: usize, p: [u32; 3], paths: &[Path]) -> Said {
    let form = p[0] >> 8 & 0xf;
    let (first, last) = (p[0] as u8, p[1] as u8);
    let code = if len != LOOKED || p[0] & 0xc000_f000 != 0 || p[1] & 0xffff_ff00 != 0 || p[2] != 0 {
        code::WRONG
    } else if p[0] & 0x0f00_0000 != 0 {
        code::FORM
    } else if !is_there(p[0] >> 16 & 0xff, p[0] & NAMED != 0) {
        code::NO_SYSTEM
    } else if last < first {
        code::WRONG
    } else {
        code::RIGHT
    };
    if code != code::RIGHT || form > 1 {
        return (code, form, Vec::new());
    }
    let (each, most) = if p[0] & 0x1000_0000 != 0 { (32, 127) } else { (8, 256) };
    let mut data = Vec::new();
    for path in paths.iter().filter(|x| (first..=last).contains(&x.number)).take(most) {
        let end = data.len() + each;
        data.extend((0x8000_0000 | u32::from(path.kind) << 8 | u32::from(path.number)).to_be_bytes());
        data.resize(end, 0);
    }
    (code, form, data)
}

fn turn_on(len: usize, p: [u32; 3], sets: &mut Option<u8>) -> u16 {
    if len != 0x400 || p[0] & 0xf0ff_0000 != 0 {
        return code::WRONG;
    }
    if p[0] & 0x0f00_0000 != 0 {
        return code::FORM;
    }
    match p[0] as u16 {
        // The systems of channels: all that is virtual is in one, that any guest reaches. What cannot be turned on (0x101) is neither of the two.
        0 => code::RIGHT,
        2 => {
            *sets = Some(SETS - 1);
            code::RIGHT
        }
        _ => code::WRONG,
    }
}

fn events(len: usize, p: [u32; 3], event: impl FnOnce() -> Option<Event>) -> Said {
    if len != LOOKED {
        return no(code::WRONG);
    }
    if p[0] & 0x0f00_0000 != 0 {
        return no(code::FORM);
    }
    // Of the 64 bits of what is wanted, that of PCI is in the first word.
    let Some(e) = (p[1] & 0x2000_0000 != 0).then(event).flatten() else { return no(code::NOTHING) };
    let mut data = vec![0; WHOLE - HEAD];
    // By their places in the answer.
    let mut put = |at: usize, bytes: &[u8]| data[at - HEAD..][..bytes.len()].copy_from_slice(bytes);
    put(8, &[if e.more { 0x80 } else { 0 }]);
    put(11, &[if e.error.is_some() { 1 } else { 2 }]);
    const BODY: usize = 64;
    put(BODY + 4, &e.handle.to_be_bytes());
    put(BODY + 8, &e.function.to_be_bytes());
    put(BODY + 30, &e.code.to_be_bytes());
    if let Some((word, address)) = e.error {
        put(BODY + 12, &word.to_be_bytes());
        put(BODY + 16, &address.to_be_bytes());
    }
    const PCI: u32 = 2;
    (code::RIGHT, PCI, data)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PATHS: [Path; 2] = [Path { number: 0, kind: 0x32 }, Path { number: 9, kind: 0x1b }];

    fn page(len: u16, command: u16, p: [u32; 3]) -> [u8; PAGE] {
        let mut b = [0xff; PAGE];
        b[..2].copy_from_slice(&len.to_be_bytes());
        b[2..4].copy_from_slice(&command.to_be_bytes());
        for (n, p) in p.iter().enumerate() {
            b[4 + n * 4..8 + n * 4].copy_from_slice(&p.to_be_bytes());
        }
        b
    }
    /// Its code, its word and its data.
    fn said(len: u16, command: u16, p: [u32; 3]) -> (u16, u32, Vec<u8>) {
        match ask(&page(len, command, p), &PATHS, || None) {
            Done::Answer { at, answer, .. } => {
                assert_eq!((at, usize::from(u16::from_be_bytes([answer[0], answer[1]]))), (len.into(), answer.len()));
                assert!(at + answer.len() <= PAGE);
                (u16::from_be_bytes([answer[2], answer[3]]), u32::from_be_bytes(answer[4..8].try_into().unwrap()), answer[8..].to_vec())
            }
            Done::Refused => (0, 0, vec![]),
        }
    }
    fn code(len: u16, command: u16, p: [u32; 3]) -> u16 {
        said(len, command, p).0
    }

    #[test]
    fn a_block_that_cannot_be() {
        for len in [0, 8, 15, 17, 4089, 4096, u16::MAX] {
            assert_eq!(ask(&page(len, 0x10, [0; 3]), &PATHS, || None), Done::Refused);
        }
        for len in [16, 4088] {
            assert_eq!(said(len, 0x7777, [0; 3]), (4, 0, vec![]));
        }
    }

    #[test]
    fn what_there_is_of_channels() {
        let (right, word, data) = said(16, 0x10, [0; 3]);
        let at = |n: usize| u32::from_be_bytes(data[n..n + 4].try_into().unwrap());
        assert_eq!((right, word, data.len()), (1, 0, 4072));
        assert_eq!([0, 4, 8, 12, 2040, 2052].map(at), [0x0300_0000, 0x0007_9000, 0, 0x0008_0000, 0x4000_0000, 0x0004_0000]);
        assert_eq!(code(16, 0x10, [0x2000_fe00, 0, 0]), 1);
        for (p, is) in [([0x1_0000, 0, 0], 7), ([0xfe00, 0, 0], 8), ([0x2000_0100, 0, 0], 8), ([1, 0, 0], 3), ([0, 1, 0], 3), ([0, 0, 1], 3)] {
            assert_eq!(code(16, 0x10, p), is, "{p:x?}");
        }
        assert_eq!(code(24, 0x10, [0; 3]), 3);
    }

    #[test]
    fn the_paths_that_are_used() {
        assert_eq!(said(16, 2, [0, 0xff, 0]), (1, 0, vec![0x80, 0, 0x32, 0, 0, 0, 0, 0, 0x80, 0, 0x1b, 9, 0, 0, 0, 0]));
        assert_eq!(said(16, 2, [0x1000_0101, 9, 0]), (1, 1, [&[0x80, 0, 0x1b, 9][..], &[0; 28]].concat()));
        assert_eq!(said(16, 2, [0x200, 0xff, 0]), (1, 2, vec![]));
        for (p, is) in [([0x4000_0000, 0, 0], 3), ([0, 0x100, 0], 3), ([0, 0, 1], 3), ([0x0100_0000, 0, 0], 7), ([0x00fe_0000, 0, 0], 8), ([1, 0, 0], 3), ([0x20fe_0000, 0, 0], 1)] {
            assert_eq!(code(16, 2, p), is, "{p:x?}");
        }
        // As many as there can be do not go out of the page.
        let all: Vec<_> = (0..=255).map(|number| Path { number, kind: 0x32 }).collect();
        for (p, len) in [(0, 8 + 256 * 8), (0x1000_0000, 8 + 127 * 32)] {
            let Done::Answer { at, answer, .. } = ask(&page(16, 2, [p, 0xff, 0]), &all, || None) else { panic!() };
            assert!(answer.len() == len && at + len <= PAGE);
        }
    }

    #[test]
    fn the_sets_are_turned_on() {
        let sets = |p: u32| match ask(&page(0x400, 0x31, [p, 0, 0]), &PATHS, || None) {
            Done::Answer { sets, answer, .. } => (sets, answer[3]),
            Done::Refused => panic!(),
        };
        assert_eq!([sets(0), sets(2), sets(1)], [(None, 1), (Some(3), 1), (None, 3)]);
        assert_eq!((code(16, 0x31, [2, 0, 0]), code(0x400, 0x31, [0x0100_0002, 0, 0]), code(0x400, 0x31, [0x1_0002, 0, 0])), (3, 7, 3));
    }

    #[test]
    fn the_events_of_pci() {
        assert_eq!((code(16, 14, [0, 0x2000_0000, 0]), code(16, 14, [0, 0, 0]), code(24, 14, [0; 3]), code(16, 14, [0x0100_0000, 0, 0])), (5, 5, 3, 7));
        let one = Event { handle: 0x8001_0002, function: 7, code: 0x0304, error: Some((5, 6)), more: true };
        // Nobody takes it out if it is not wanted.
        let _ = ask(&page(16, 14, [0, 0, 0xffff_ffff]), &PATHS, || panic!());
        let Done::Answer { answer, .. } = ask(&page(16, 14, [0, 0x2000_0000, 0]), &PATHS, || Some(one)) else { panic!() };
        assert_eq!((answer.len(), &answer[..12]), (4080, &[0x0f, 0xf0, 0, 1, 0, 0, 0, 2, 0x80, 0, 0, 1][..]));
        assert_eq!(answer[68..88], [0x80, 1, 0, 2, 0, 0, 0, 7, 0, 0, 0, 5, 0, 0, 0, 0, 0, 0, 0, 6]);
        assert_eq!(answer[94..96], [3, 4]);
    }
}
