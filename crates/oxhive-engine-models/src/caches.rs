// Spec: docs/engine-specs/cpu-models.md
// Public: Intel SDM volume 2, CPUID leaves 2 and 4; AMD APM volume 3, appendix E, 8000_0005, 8000_0006 and 8000_001D
//! The caches that a processor says that it has. Most models say the same ones, that are not the same in each leaf: it has always been so, and a guest may not see it change.

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Kind {
    Data = 1,
    Code = 2,
    Both = 3,
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct Cache {
    pub level: u32,
    pub kind: Kind,
    pub ways: u32,
    pub sets: u32,
    /// EAX bit 8: nobody has to begin it.
    pub begun: bool,
    /// EDX: 0, that WBINVD does not reach the others that share it; 1, that it has all that is in those below; 2, that its place is not simple.
    pub says: u32,
}
const LINE: u32 = 64;

const fn cache(level: u32, kind: Kind, ways: u32, sets: u32, begun: bool, says: u32) -> Cache {
    Cache { level, kind, ways, sets, begun, says }
}
impl Cache {
    fn kib(&self) -> u32 {
        (self.ways * self.sets * LINE) >> 10
    }
    /// The four registers of leaf 4 and of 8000_001D, shared by `threads`.
    pub fn leaf(&self, threads: u32) -> [u32; 4] {
        let shared = (threads.max(1).next_power_of_two() - 1).min(0xfff);
        [self.kind as u32 | self.level << 5 | u32::from(self.begun) << 8 | shared << 14, (self.ways - 1) << 22 | (LINE - 1), self.sets - 1, self.says]
    }
    /// ECX or EDX of 8000_0005.
    fn first(&self) -> u32 {
        self.kib() << 24 | self.ways << 16 | 1 << 8 | LINE
    }
    /// How many ways it has, in the numbers of 8000_0006.
    fn ways_code(&self) -> u32 {
        match self.ways {
            n @ (1 | 2 | 4) => n,
            8 => 6,
            16 => 8,
            32 => 0xa,
            48 => 0xb,
            64 => 0xc,
            96 => 0xd,
            128 => 0xe,
            _ => 0xf,
        }
    }
    /// Its byte in leaf 2, or 0xff, which sends to leaf 4.
    fn byte(&self) -> u32 {
        match (self.level, self.kind, self.kib(), self.ways) {
            (1, Kind::Data, 32, 8) => 0x2c,
            (1, Kind::Code, 32, 8) => 0x30,
            (2, _, 512, 8) => 0x80,
            (2, _, 1024, 8) => 0x87,
            (2, _, 2048, 8) => 0x7d,
            (3, _, 8192, 16) => 0x4b,
            (3, _, 16384, 16) => 0x4d,
            _ => 0xff,
        }
    }
}

/// First level of data and of code, second and third.
pub(crate) type Caches = [Cache; 4];
const THIRD: Cache = cache(3, Kind::Both, 16, 16384, true, 6);
/// In leaf 2 the second one is of 2 MiB, in leaf 4 of 4 MiB, and in those of AMD of 512 KiB.
pub(crate) const SAME_2: Caches = [cache(1, Kind::Data, 8, 64, true, 1), cache(1, Kind::Code, 8, 64, true, 1), cache(2, Kind::Both, 8, 4096, true, 1), THIRD];
pub(crate) const SAME_4: Caches = [SAME_2[0], SAME_2[1], cache(2, Kind::Both, 16, 4096, true, 1), THIRD];
pub(crate) const SAME_AMD: Caches = [cache(1, Kind::Data, 2, 512, true, 1), cache(1, Kind::Code, 2, 512, true, 1), cache(2, Kind::Both, 16, 512, false, 0), THIRD];

/// The ones of its own of a model.
pub(crate) fn of_model(name: &str, version: u8) -> Option<Caches> {
    // From these on, the place in the third one is said to be simple.
    let simple = matches!((name, version), ("EPYC", 4..) | ("EPYC-Rome", 3..) | ("EPYC-Milan", 2..) | ("EPYC-Genoa", _));
    let of = |code_ways, second_sets, third_sets| {
        let code = cache(1, Kind::Code, code_ways, if code_ways == 4 { 256 } else { 64 }, true, 1);
        Some([SAME_2[0], code, cache(2, Kind::Both, 8, second_sets, false, 0), Cache { sets: third_sets, says: if simple { 2 } else { 6 }, ..THIRD }])
    };
    match name {
        "EPYC" | "Dhyana" => of(4, 1024, 8192),
        "EPYC-Rome" => of(8, 1024, 16384),
        "EPYC-Milan" => of(8, 1024, 32768),
        "EPYC-Genoa" => of(8, 2048, 32768),
        _ => None,
    }
}

/// Leaf 2.
pub(crate) fn bytes(c: &Caches, third: bool) -> [u32; 4] {
    [1, 0, if third { c[3].byte() } else { 0 }, c[0].byte() << 16 | c[1].byte() << 8 | c[2].byte()]
}
/// 8000_0005: what is before the caches are the translations that it keeps, 255 of each.
pub(crate) fn first_level(c: &Caches) -> [u32; 4] {
    [0x01ff_01ff, 0x01ff_01ff, c[0].first(), c[1].first()]
}
/// 8000_0006.
pub(crate) fn others(c: &Caches, third: bool) -> [u32; 4] {
    let last = if third { (c[3].kib() / 512) << 18 | c[3].ways_code() << 12 | 1 << 8 | LINE } else { 0 };
    [0, 0x4200_4200, c[2].kib() << 16 | c[2].ways_code() << 12 | 1 << 8 | LINE, last]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn they_say_what_the_program_says() {
        assert_eq!(bytes(&SAME_2, true), [1, 0, 0x4d, 0x2c_307d]);
        assert_eq!(SAME_4[2].leaf(1), [0x143, 0x3c0_003f, 0xfff, 1]);
        assert_eq!(first_level(&SAME_AMD)[2..], [0x4002_0140, 0x4002_0140]);
        assert_eq!(others(&SAME_AMD, true), [0, 0x4200_4200, 0x200_8140, 0x80_8140]);
        let genoa = of_model("EPYC-Genoa", 1).unwrap();
        assert_eq!(others(&genoa, true)[2..], [0x400_6140, 0x100_8140]);
        assert_eq!(genoa[3].leaf(8), [0x1c163, 0x3c0_003f, 0x7fff, 2]);
        assert_eq!(bytes(&of_model("Dhyana", 1).unwrap(), true)[2..], [0x4b, 0x2c_ff80]);
    }
}
