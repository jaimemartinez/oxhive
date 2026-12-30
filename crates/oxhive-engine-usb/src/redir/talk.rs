// Spec: docs/engine-specs/usb-redir.md
// Public: USB redirection protocol, version 0.7
//! What goes by the connection: its numbers, and the text of a filter.

/// What both ends have to know for a part of it to be used, a bit for each.
pub mod knows {
    pub const STREAMS: u32 = 1;
    pub const VERSION: u32 = 1 << 1;
    pub const FILTER: u32 = 1 << 2;
    pub const GONE: u32 = 1 << 3;
    pub const PACKETS: u32 = 1 << 4;
    pub const LONG_IDS: u32 = 1 << 5;
    pub const LONG_BULK: u32 = 1 << 6;
    pub const AHEAD: u32 = 1 << 7;
}
pub mod kind {
    pub const HELLO: u32 = 0;
    pub const COMES: u32 = 1;
    pub const GOES: u32 = 2;
    pub const RESET: u32 = 3;
    pub const FACES: u32 = 4;
    pub const ENDS: u32 = 5;
    pub const SET_CONFIG: u32 = 6;
    pub const GET_CONFIG: u32 = 7;
    pub const CONFIG: u32 = 8;
    pub const SET_ALTERNATE: u32 = 9;
    pub const GET_ALTERNATE: u32 = 10;
    pub const ALTERNATE: u32 = 11;
    pub const START_ISO: u32 = 12;
    pub const STOP_ISO: u32 = 13;
    pub const ISO_STATUS: u32 = 14;
    pub const START_INTERRUPT: u32 = 15;
    pub const STOP_INTERRUPT: u32 = 16;
    pub const INTERRUPT_STATUS: u32 = 17;
    pub const MAKE_STREAMS: u32 = 18;
    pub const STREAMS: u32 = 20;
    pub const CANCEL: u32 = 21;
    pub const REFUSED: u32 = 22;
    pub const FILTER: u32 = 23;
    pub const GONE: u32 = 24;
    pub const START_BULK: u32 = 25;
    pub const STOP_BULK: u32 = 26;
    pub const BULK_STATUS: u32 = 27;
    pub const CONTROL: u32 = 100;
    pub const BULK: u32 = 101;
    pub const ISO: u32 = 102;
    pub const INTERRUPT: u32 = 103;
    pub const AHEAD: u32 = 104;
}
pub mod status {
    pub const GOOD: u8 = 0;
    pub const STALL: u8 = 4;
    pub const BABBLE: u8 = 6;
}
/// What an end is, and that there is none.
pub mod sort {
    pub const ISO: u8 = 1;
    pub const BULK: u8 = 2;
    pub const INTERRUPT: u8 = 3;
    pub const NONE: u8 = 255;
}

/// How many bytes of its own has a packet for us, before its data. `None` if it is not for us, or not one that both know.
pub fn size(what: u32, knows: u32) -> Option<usize> {
    let has = |bit: u32| knows & bit != 0;
    Some(match what {
        kind::HELLO => 64,
        kind::COMES => 8 + 2 * usize::from(has(knows::VERSION)),
        kind::GOES => 0,
        kind::FACES => 132,
        kind::ENDS => 96 + 64 * usize::from(has(knows::PACKETS)) + 128 * usize::from(has(knows::STREAMS)),
        kind::CONFIG | kind::ISO_STATUS | kind::INTERRUPT_STATUS => 2,
        kind::ALTERNATE => 3,
        kind::STREAMS if has(knows::STREAMS) => 9,
        kind::FILTER if has(knows::FILTER) => 1,
        kind::BULK_STATUS if has(knows::AHEAD) => 6,
        kind::CONTROL => 10,
        kind::BULK => 8 + 2 * usize::from(has(knows::LONG_BULK)),
        kind::ISO | kind::INTERRUPT => 4,
        kind::AHEAD if has(knows::AHEAD) => 10,
        _ => return None,
    })
}
/// Whether something may come after those bytes.
pub fn has_more(what: u32) -> bool {
    matches!(what, kind::HELLO | kind::FILTER | kind::CONTROL..=kind::AHEAD)
}

pub fn half(b: &[u8], at: usize) -> u16 {
    b.get(at..at + 2).and_then(|b| b.try_into().ok()).map_or(0, u16::from_le_bytes)
}
pub fn word(b: &[u8], at: usize) -> u32 {
    b.get(at..at + 4).and_then(|b| b.try_into().ok()).map_or(0, u32::from_le_bytes)
}

/// One of the rules of a filter. -1 is any.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Rule {
    class: i32,
    vendor: i32,
    product: i32,
    version: i32,
    allows: bool,
}
fn a_number(text: &str) -> Option<i32> {
    let (minus, digits) = text.strip_prefix('-').map_or((false, text), |t| (true, t));
    let (base, digits) = match digits.strip_prefix("0x").or_else(|| digits.strip_prefix("0X")) {
        Some(d) => (16, d),
        None if digits.len() > 1 && digits.starts_with('0') => (8, &digits[1..]),
        None => (10, digits),
    };
    if !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    i32::from_str_radix(digits, base).ok().map(|n| if minus { -n } else { n })
}
/// The rules of a text like `CLASS:VENDOR:PRODUCT:VERSION:ALLOW|...`.
pub fn rules(text: &str) -> Option<Vec<Rule>> {
    let rule = |text: &str| {
        let all = text.split(':').filter(|t| !t.is_empty()).map(a_number).collect::<Option<Vec<i32>>>()?;
        let [class, vendor, product, version, allows] = all[..] else { return None };
        let fits = (-1..=0xff).contains(&class) && [vendor, product, version].iter().all(|n| (-1..=0xffff).contains(n));
        fits.then_some(Rule { class, vendor, product, version, allows: allows != 0 })
    };
    text.split('|').filter(|t| !t.is_empty()).map(rule).collect()
}
/// As it goes by the connection, with its end.
pub fn as_text(rules: &[Rule]) -> Vec<u8> {
    let some = |n: i32, wide: usize| if n < 0 { "-1".into() } else { format!("0x{n:0wide$x}") };
    let one = |r: &Rule| [some(r.class, 2), some(r.vendor, 4), some(r.product, 4), some(r.version, 4), u8::from(r.allows).to_string()].join(",");
    let mut b = rules.iter().map(one).collect::<Vec<String>>().join("|").into_bytes();
    b.push(0);
    b
}
/// Whether a device is allowed: by its class, its numbers (vendor, product, version) and the classes of its interfaces. What no rule names is not.
pub fn allows(rules: &[Rule], class: u8, own: [u16; 3], faces: &[[u8; 3]]) -> bool {
    let one = |class: u8| {
        let is = |rule: i32, own: i32| rule == -1 || rule == own;
        let found = rules.iter().find(|r| is(r.class, class.into()) && is(r.vendor, own[0].into()) && is(r.product, own[1].into()) && is(r.version, own[2].into()));
        found.is_some_and(|r| r.allows)
    };
    // The buttons of a headset do not count, if there is something else.
    let buttons = |f: &[u8; 3]| faces.len() > 1 && *f == [3, 0, 0];
    let all_are = faces.iter().all(buttons);
    (matches!(class, 0 | 0xef) || one(class)) && faces.iter().filter(|f| all_are || !buttons(f)).all(|f| one(f[0]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_filter() {
        let r = rules("|0x08:-1:-1:-1:0||-1:0x46f4:1:010:7|").unwrap();
        assert_eq!(as_text(&r), b"0x08,-1,-1,-1,0|-1,0x46f4,0x0001,0x0008,1\0");
        for bad in ["1:2:3:4", "1:2:3:4:5:6", "256:1:1:1:1", "1:65536:1:1:1", "-2:1:1:1:1", "x:1:1:1:1", "1:1:1:1:0x", "1:1:1:1:08", "1:+1:1:1:1"] {
            assert_eq!(rules(bad), None, "{bad}");
        }
        assert_eq!(rules(""), Some(vec![]));
        let r = rules("0x08:-1:-1:-1:0|-1:-1:-1:-1:1").unwrap();
        let is = |class, faces: &[[u8; 3]]| allows(&r, class, [1, 2, 3], faces);
        assert!(is(0, &[[3, 1, 1]]) && !is(0, &[[8, 6, 80]]) && !is(8, &[]) && !is(0, &[[3, 1, 1], [8, 6, 80]]));
        let sound = rules("1:-1:-1:-1:1").unwrap();
        let is = |faces: &[[u8; 3]]| allows(&sound, 0, [1, 2, 3], faces);
        assert!(is(&[[1, 1, 0], [3, 0, 0]]) && !is(&[[3, 0, 0]]) && !is(&[[1, 1, 0], [3, 1, 1]]));
        // Nobody named it.
        assert!(!allows(&sound, 9, [1, 2, 3], &[[1, 0, 0]]));
    }
}
