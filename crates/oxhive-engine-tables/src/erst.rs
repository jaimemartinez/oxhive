// Spec: docs/engine-specs/acpi-erst.md
// Public: ACPI 6.3, 18.5
//! The table that tells how to keep the errors that a guest dies of, in the device `acpi-erst`.

const READ: u8 = 0;
const COMPARE: u8 = 1;
const WRITE: u8 = 2;
const ORDER: u8 = 3;
/// What the guest writes to say that it wants what it asked for to be done.
const DO_IT: u64 = 0x9c;

/// `at` is where the registers of the device are.
pub(crate) fn body(at: u64) -> Vec<u8> {
    // The value is read or written after the first register, that of the actions.
    let one = |action: u8, what: u8, long: bool, number: u64| {
        let (bits, width, mask) = if long { (64, 4, u64::MAX) } else { (32, 3, u64::from(u32::MAX)) };
        let place = if what == ORDER && number != DO_IT { at } else { at.wrapping_add(8) };
        [&[action, what, 0, 0, 0, bits, 0, width][..], &place.to_le_bytes(), &number.to_le_bytes(), &mask.to_le_bytes()].concat()
    };
    let order = |action: u8| one(action, ORDER, false, action.into());
    let entries: Vec<Vec<u8>> = (0..=0x10u8)
        .flat_map(|a| match a {
            0..=3 | 0xb => vec![order(a)],
            4 => vec![one(a, WRITE, false, 0), order(a)],
            5 => vec![one(a, ORDER, false, DO_IT), order(a)],
            6 => vec![order(a), one(a, COMPARE, false, 1)],
            7 | 0xa | 0xf => vec![order(a), one(a, READ, false, 0)],
            8 | 0xd | 0xe | 0x10 => vec![order(a), one(a, READ, true, 0)],
            9 => vec![one(a, WRITE, true, 0), order(a)],
            // There is no action 0xc.
            _ => Vec::new(),
        })
        .collect();
    [&48u32.to_le_bytes()[..], &[0; 4], &(entries.len() as u32).to_le_bytes(), &entries.concat()].concat()
}
