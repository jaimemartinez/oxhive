// Spec: docs/engine-specs/sgx.md
// Public: Intel SDM volume 2, leaf 0x12 of CPUID, and volume 3D, chapter 37
//! Memory for enclaves of SGX: what this computer has of it. The machines take none yet: that `-machine sgx-epc` refuses. Nothing here was tried on hardware that has it.
use crate::engine::Engine;
use crate::processors::own;
use oxhive_engine_talk::json::{Json, object};
use oxhive_engine_talk::qmp::{Fault, Order, orders};

const DEVICE: &str = "/dev/sgx_vepc";

/// What a processor says of its enclaves.
#[derive(Default, PartialEq, Debug)]
struct Has {
    one: bool,
    two: bool,
    /// Who starts an enclave can be chosen.
    control: bool,
    /// The length of each piece of its memory.
    pieces: Vec<u64>,
}

fn of(leaves: &[[u32; 6]]) -> Option<Has> {
    let ask = |leaf, sub| leaves.iter().find(|l| l[..2] == [leaf, sub]).map_or([0; 4], |l| [l[2], l[3], l[4], l[5]]);
    let [_, b, c, _] = ask(7, 0);
    if b & 1 << 2 == 0 {
        return None;
    }
    let kinds = ask(0x12, 0)[0];
    let pieces = (2..10).map(|n| ask(0x12, n)).take_while(|r| r[0] & 15 == 1).map(|[_, _, c, d]| u64::from(d & 0xf_ffff) << 32 | u64::from(c & !0xfff));
    Some(Has { one: kinds & 1 != 0, two: kinds & 2 != 0, control: c & 1 << 30 != 0, pieces: pieces.collect() })
}

fn capabilities() -> Result<Json, Fault> {
    if let Err(e) = std::fs::File::options().read(true).write(true).open(DEVICE) {
        return Err(format!("Could not open '{DEVICE}': {}", crate::chars::plain(&e)).into());
    }
    let has = of(&own()).unwrap_or_default();
    let pieces = (0i64..).zip(has.pieces).map(|(n, size)| object([("node", n.into()), ("size", size.into())])).collect();
    Ok(object([("sgx", true.into()), ("sgx1", has.one.into()), ("sgx2", has.two.into()), ("flc", has.control.into()), ("sections", Json::List(pieces))]))
}

/// Why a machine has none.
pub fn none(e: &Engine) -> &'static str {
    if e.board.is_bare() { "SGX is only supported on PC machines" } else { "No EPC regions defined, SGX not available" }
}

pub const ORDERS: &[Order<Engine>] = &[
    Order::lacking(orders::QUERY_SGX, "no machine has memory for enclaves yet", |e, _| Err(none(e).into())),
    Order::new(orders::QUERY_SGX_CAPABILITIES, |_, _| capabilities()),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_a_processor_says() {
        assert_eq!(of(&[[7, 0, 0, 0, 0, 0]]), None);
        // The example of a computer with two pieces, one of them over 4 GiB.
        let all = [[7, 0, 0, 1 << 2, 1 << 30, 0], [0x12, 0, 3, 0, 0, 0], [0x12, 2, 0x7020_0001, 0, 0x05d8_0001, 0], [0x12, 3, 0x8000_0001, 0x20, 1, 2]];
        assert_eq!(of(&all), Some(Has { one: true, two: true, control: true, pieces: vec![0x05d8_0000, 2 << 32] }));
    }
}
