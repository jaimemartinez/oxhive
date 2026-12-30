// Own
use super::*;

/// What QEMU 10.0.13 made of these: the end of each partition (head and sector) and how many sectors it has.
#[test]
fn the_shape_of_a_disk() {
    let own = |sectors: u64| ((sectors / 1008).clamp(2, 16383) as u16, 16, 63);
    /// What it is, its sectors, its partitions, and its shape.
    type Case = (&'static str, u64, &'static [(u8, u8, u32)], (u16, u8, u8));
    let cases: &[Case] = &[
        ("h15s63", 40960, &[(15, 63, 20000)], (40, 16, 63)),
        ("h7s32", 40960, &[(7, 32, 20000)], (160, 8, 32)),
        ("h254", 40960, &[(254, 63, 20000)], (40, 16, 63)),
        ("h7shighbits", 40960, &[(7, 224, 20000)], (160, 8, 32)),
        ("h0", 40960, &[(0, 63, 20000)], (40, 16, 63)),
        ("firstcount0", 40960, &[(7, 32, 0), (3, 17, 2000)], (602, 4, 17)),
        ("firsthead0", 40960, &[(0, 32, 10), (3, 17, 2000)], (602, 4, 17)),
        ("firstbig", 40960, &[(254, 63, 10), (3, 17, 2000)], (40, 16, 63)),
        ("firsttoolong", 40960, &[(1, 1, 9), (3, 17, 2000)], (602, 4, 17)),
        ("s0", 40960, &[(7, 0, 2000)], (40, 16, 63)),
        ("s0then", 40960, &[(7, 0, 2000), (3, 17, 2000)], (602, 4, 17)),
        ("kind0", 40960, &[(7, 32, 2000)], (160, 8, 32)),
        ("toomany", 40000000, &[(7, 32, 2000)], (16383, 16, 63)),
        ("few", 64, &[(7, 32, 2000)], (2, 16, 63)),
        ("one", 300, &[(7, 32, 2000)], (1, 8, 32)),
        ("h16", 40960, &[(16, 32, 2000)], (40, 16, 63)),
        ("gpt", 40960, &[(255, 255, 40959)], (40, 16, 63)),
        ("fourth", 40960, &[(0, 0, 0), (0, 0, 0), (0, 0, 0), (3, 17, 2000)], (602, 4, 17)),
    ];
    let first = |parts: &[(u8, u8, u32)]| {
        let mut b = [0; 512];
        b[510..].copy_from_slice(&[0x55, 0xaa]);
        for (p, (head, sector, count)) in b[446..510].as_chunks_mut::<16>().0.iter_mut().zip(parts) {
            (p[5], p[6]) = (*head, *sector);
            p[12..].copy_from_slice(&count.to_le_bytes());
        }
        b
    };
    for (name, sectors, parts, wanted) in cases {
        assert_eq!(shape_of(&first(parts), *sectors).unwrap_or(own(*sectors)), *wanted, "{name}");
    }
    let mut unsigned = first(&[(7, 32, 9)]);
    unsigned[511] = 0;
    assert_eq!(shape_of(&unsigned, 40960), None);
}
