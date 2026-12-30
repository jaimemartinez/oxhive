// Public: Intel, "82576EB Gigabit Ethernet Controller Datasheet" (320961), its PHY; IEEE 802.3, clauses 22 and 40
// Spec: docs/engine-specs/igb.md
//! The PHY that is inside of the 82576.

pub const CONTROL: usize = 0;
pub const STATUS: usize = 1;
const PARTNER: usize = 5;
const GIGABIT: usize = 10;
const PORT: usize = 17;

pub const RESET: u16 = 0x8000;
pub const LOOP: u16 = 0x4000;
pub const AGREE: u16 = 0x1000;
pub const AGAIN: u16 = 0x0200;
pub const LINK: u16 = 0x0004;
const AGREED: u16 = 0x0020;

/// The link is up and both ends have agreed.
pub fn begin() -> [u16; 32] {
    let mut p = [0; 32];
    for (n, v) in [(0, 0x1140), (1, 0x7949 | LINK | AGREED), (2, 0x02a8), (3, 0x0391), (4, 0x0de1), (5, 0x05e0), (6, 0x0005), (7, 0x2001), (9, 0x0e00), (10, 0x3c00), (15, 0x3000), (17, 0xac04)] {
        p[n] = v;
    }
    p
}
pub fn writes(n: usize) -> bool {
    matches!(n, 0 | 4 | 7 | 9 | 16 | 18..=31)
}
pub fn set_link(p: &mut [u16; 32], up: bool) {
    if up {
        p[STATUS] |= LINK;
        p[PORT] |= 0x0400;
    } else {
        p[STATUS] &= !(LINK | AGREED);
        p[PORT] &= !0x0400;
        p[PARTNER] = 0;
    }
}
pub fn agreed(p: &mut [u16; 32]) {
    p[STATUS] |= AGREED;
    p[PARTNER] = 0x05e0 | 1 << 14;
    p[GIGABIT] = 0x3c00;
}
