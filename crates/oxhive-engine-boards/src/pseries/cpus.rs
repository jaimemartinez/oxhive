// Spec: docs/engine-specs/pseries-calls.md
// Public: Power ISA 3.1B, "Processor Version Register"; the user's manuals of POWER7, POWER8, POWER9 and POWER10
//! The processors that a `pseries` machine takes.
use oxhive_engine_base::Refused;

/// The version of the architecture that a guest can be told that it has.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Level {
    Older,
    V2_06,
    V2_06Plus,
    V2_07,
    V3_0,
    V3_1,
}

#[derive(Debug)]
pub struct Model {
    /// As in `power9_v2.2-spapr-cpu-core`.
    pub name: &'static str,
    /// The short names of `-cpu`, besides the whole one. None of them looks at capitals.
    pub short: &'static [&'static str],
    pub pvr: u32,
    pub level: Level,
    /// As its node in the tree is called.
    pub family: &'static str,
    /// It has vectors, those of before VSX.
    pub vectors: bool,
}

const fn model(name: &'static str, short: &'static [&'static str], pvr: u32, level: Level, family: &'static str) -> Model {
    // The one of the POWER5 is the only one without them.
    Model { name, short, pvr, level, family, vectors: pvr >> 16 != 0x3b }
}

pub static MODELS: &[Model] = &[
    model("970_v2.2", &["970"], 0x0039_0202, Level::Older, "UNKNOWN"),
    model("970mp_v1.0", &[], 0x0044_0100, Level::Older, "UNKNOWN"),
    model("970mp_v1.1", &["970mp"], 0x0044_0101, Level::Older, "UNKNOWN"),
    model("power5p_v2.1", &["power5+", "power5gs", "power5+_v2.1"], 0x003b_0201, Level::Older, "POWER5"),
    model("power7_v2.3", &["power7"], 0x003f_0203, Level::V2_06, "POWER7"),
    model("power7p_v2.1", &["power7+", "power7+_v2.1"], 0x004a_0201, Level::V2_06Plus, "POWER7"),
    model("power8_v2.0", &["power8"], 0x004d_0200, Level::V2_07, "POWER8"),
    model("power8e_v2.1", &["power8e"], 0x004b_0201, Level::V2_07, "POWER8"),
    model("power8nvl_v1.0", &["power8nvl"], 0x004c_0100, Level::V2_07, "POWER8"),
    model("power9_v2.0", &[], 0x004e_1200, Level::V3_0, "POWER9"),
    model("power9_v2.2", &["power9"], 0x004e_1202, Level::V3_0, "POWER9"),
    model("power10_v2.0", &["power10"], 0x0080_1200, Level::V3_1, "POWER10"),
    model("power11_v2.0", &["power11"], 0x0082_1200, Level::V3_1, "POWER11"),
];

impl Model {
    pub fn of(name: &str) -> Result<&'static Model, Refused> {
        let is = |m: &&Model| std::iter::once(&m.name).chain(m.short).any(|n| n.eq_ignore_ascii_case(name));
        MODELS.iter().find(is).ok_or_else(|| Refused::new(format!("unable to find sPAPR CPU Core definition for CPU type '{name}'")))
    }
    /// The type of a core of it, and that of its threads.
    pub fn core(&self) -> String {
        format!("{}-spapr-cpu-core", self.name)
    }
    pub fn thread(&self) -> String {
        format!("{}-powerpc64-cpu", self.name)
    }
}
