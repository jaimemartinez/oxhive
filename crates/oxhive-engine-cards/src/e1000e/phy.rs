// Public: Intel, "82574 GbE Controller Family Datasheet" (317694), its PHY; IEEE 802.3, clauses 22 and 40
// Spec: docs/engine-specs/e1000e.md
//! The PHY of the 82574L. Its registers are in pages of 32, but the first ones, those of any PHY, are in all of them.

pub const CONTROL: usize = 0;
pub const STATUS: usize = 1;
pub const OFFERS: usize = 4;
const PARTNER: usize = 5;
const PSSR: usize = 17;
pub const PAGE: usize = 22;
/// Of the first page.
pub const OEM: usize = 25;

pub const RESET: u16 = 0x8000;
pub const LOOP: u16 = 0x4000;
pub const AGREE: u16 = 0x1000;
pub const AGAIN: u16 = 0x0200;
pub const OEM_AGAIN: u16 = 0x0400;
/// In its status.
pub const LINK: u16 = 0x0004;
const AGREED: u16 = 0x0020;

/// Pages 0 to 6, one after the other. The link is up and both ends have agreed.
pub fn begin() -> [u16; 224] {
    let mut p = [0; 224];
    for (page, n, v) in [
        (0, 0, 0x1140),
        (0, 1, 0x794d | AGREED),
        (0, 2, 0x0141),
        (0, 3, 0x0cb1),
        (0, 4, 0x0de1),
        (0, 5, 0x07e0),
        (0, 6, 0x0005),
        (0, 7, 0x2001),
        (0, 9, 0x0f00),
        (0, 10, 0x3c00),
        (0, 15, 0x3000),
        (0, 16, 0x3360),
        (0, 17, 0xac08),
        (2, 16, 0x0088),
        (2, 21, 0x1046),
        (3, 18, 0x4005),
    ] {
        p[page * 32 + n] = v;
    }
    p
}

/// Where a register is in the page of now, and whether it can be written.
pub fn place(p: &[u16; 224], n: usize) -> Option<(usize, bool)> {
    if let 0..=10 | 15 | PAGE = n {
        return Some((n, matches!(n, 0 | 4 | 7 | 9 | PAGE)));
    }
    let page = usize::from(p[PAGE]);
    let writes = match (page, n) {
        (0, 16 | 18 | 20 | 25 | 26 | 29 | 30) | (2, 16 | 18 | 21) | (3, 16..=19) => true,
        (0, 17 | 19 | 21) | (2, 19) | (5, 20 | 21) | (6, 17) => false,
        _ => return None,
    };
    Some((page * 32 + n, writes))
}

pub fn set_link(p: &mut [u16; 224], up: bool) {
    if up {
        p[STATUS] |= LINK;
        p[PSSR] |= 0x0400;
    } else {
        p[STATUS] &= !(LINK | AGREED);
        p[PARTNER] = 0;
        p[PSSR] &= !0x0400;
    }
}
pub fn agreed(p: &mut [u16; 224]) {
    p[STATUS] |= AGREED;
    p[PARTNER] = 0x07e0 | 1 << 14;
}
