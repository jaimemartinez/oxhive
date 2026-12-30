// Public: ACPI specification 6.5, chapters 20 (AML) and 6.4 (resources)
//! The language of ACPI, written as bytes. Each function gives one piece, and those that hold others take them already written:
//!
//! ```
//! use oxhive_engine_tables::aml::*;
//! let port = device("COM1", [name("_HID", eisa("PNP0501")), name("_UID", int(1)), method("_STA", 0, false, [ret(int(0xf))])]);
//! ```
//!
//! What is wrong in a name is an error of who writes it and not of a guest, and ends the program: names are never made from what comes from outside.

/// A piece already written.
pub type Aml = Vec<u8>;

/// Several pieces, one after another.
pub fn all(pieces: impl IntoIterator<Item = Aml>) -> Aml {
    pieces.into_iter().flatten().collect()
}
/// `piece` if it is true, and nothing if not.
pub fn when(yes: bool, piece: impl FnOnce() -> Aml) -> Aml {
    if yes { piece() } else { Aml::new() }
}
fn op(code: &[u8], parts: &[&[u8]]) -> Aml {
    let mut out = code.to_vec();
    parts.iter().for_each(|p| out.extend_from_slice(p));
    out
}

/// How long a piece is, counting these bytes too (20.2.4). `bare` leaves them out, as the fields want it.
fn length(body: usize, bare: bool) -> Aml {
    let bytes = (1..4).find(|n| body + if bare { 0 } else { *n } < if *n == 1 { 0x40 } else { 1 << (8 * n - 4) }).unwrap_or(4);
    let n = body + if bare { 0 } else { bytes };
    assert!(n < 1 << 28, "a piece of AML of {n} bytes");
    if bytes == 1 {
        return vec![n as u8];
    }
    let mut out = vec![((bytes - 1) << 6 | n & 0xf) as u8];
    out.extend((0..bytes - 1).map(|k| (n >> (4 + 8 * k)) as u8));
    out
}
fn holding(code: &[u8], parts: &[&[u8]]) -> Aml {
    let body: usize = parts.iter().map(|p| p.len()).sum();
    let mut out = op(code, &[&length(body, false)]);
    parts.iter().for_each(|p| out.extend_from_slice(p));
    out
}

/// A name or a path: `_SB.PCI0`, `\_SB`, `^CTMP`. Short parts are filled with `_`.
pub fn path(text: &str) -> Aml {
    let rest = text.trim_start_matches(['\\', '^']);
    let mut out = text.as_bytes()[..text.len() - rest.len()].to_vec();
    let parts: Vec<&str> = if rest.is_empty() { Vec::new() } else { rest.split('.').collect() };
    match parts.len() {
        0 => out.push(0),
        1 => {}
        2 => out.push(0x2e),
        n => out.extend([0x2f, u8::try_from(n).expect("a path of ACPI this long")]),
    }
    for p in parts {
        let good = (1..=4).contains(&p.len()) && p.bytes().enumerate().all(|(n, c)| c == b'_' || c.is_ascii_uppercase() || n > 0 && c.is_ascii_digit());
        assert!(good, "{text} is not a name of ACPI");
        out.extend(p.bytes().chain(std::iter::repeat(b'_')).take(4));
    }
    out
}

/// A number, in as few bytes as it fits.
pub fn int(n: u64) -> Aml {
    match n {
        0 | 1 => vec![n as u8],
        2..=0xff => vec![0x0a, n as u8],
        0x100..=0xffff => op(&[0x0b], &[&(n as u16).to_le_bytes()]),
        0x1_0000..=0xffff_ffff => op(&[0x0c], &[&(n as u32).to_le_bytes()]),
        _ => op(&[0x0e], &[&n.to_le_bytes()]),
    }
}
/// The number with all its bits.
pub fn ones() -> Aml {
    vec![0xff]
}
/// A number of 4 bytes, also if it would fit in fewer: for what is changed later in its place.
pub fn dword(n: u32) -> Aml {
    op(&[0x0c], &[&n.to_le_bytes()])
}
/// The same, of 8 bytes.
pub fn qword(n: u64) -> Aml {
    op(&[0x0e], &[&n.to_le_bytes()])
}
pub fn text(s: &str) -> Aml {
    assert!(s.bytes().all(|c| (1..0x80).contains(&c)), "a text of ACPI has only ASCII");
    op(&[0x0d], &[s.as_bytes(), &[0]])
}
/// The identifier of a device as a number: `PNP0A03`.
pub fn eisa(id: &str) -> Aml {
    let b = id.as_bytes();
    assert!(b.len() == 7 && b[..3].iter().all(u8::is_ascii_uppercase), "{id} is not an identifier of a device");
    let maker = b[..3].iter().fold(0u32, |n, c| n << 5 | u32::from(c - 0x40));
    let product = u32::from_str_radix(&id[3..], 16).expect("an identifier ends in four digits");
    dword((maker << 16 | product).swap_bytes())
}
/// Bytes. The length is said as a number of AML before them.
pub fn buffer(bytes: &[u8]) -> Aml {
    holding(&[0x11], &[&int(bytes.len() as u64), bytes])
}
/// A buffer of zeros, as long as `size` says when it runs.
pub fn empty_buffer(size: Aml) -> Aml {
    holding(&[0x11], &[&size])
}
/// An identifier of 16 bytes, as `ToUUID` writes it: the first three groups go turned around.
pub fn uuid(id: &str) -> Aml {
    buffer(&uuid_bytes(id))
}
pub fn uuid_bytes(id: &str) -> [u8; 16] {
    let digits: Vec<u8> = id.bytes().filter(|c| *c != b'-').collect();
    assert!(digits.len() == 32, "{id} is not a UUID");
    let mut out = [0; 16];
    for (k, at) in [3, 2, 1, 0, 5, 4, 7, 6, 8, 9, 10, 11, 12, 13, 14, 15].into_iter().enumerate() {
        out[k] = u8::from_str_radix(std::str::from_utf8(&digits[at * 2..at * 2 + 2]).expect("ASCII"), 16).expect("a UUID has only digits");
    }
    out
}
pub fn package(items: impl IntoIterator<Item = Aml>) -> Aml {
    let items: Vec<Aml> = items.into_iter().collect();
    package_of(items.len(), items)
}
/// A package with room for `count`, of which only the first ones are said.
pub fn package_of(count: usize, items: impl IntoIterator<Item = Aml>) -> Aml {
    holding(&[0x12], &[&[u8::try_from(count).expect("a package of more than 255 is a var_package")], &all(items)])
}
/// The one whose size is a number of AML, for more than 255.
pub fn var_package(count: Aml, items: impl IntoIterator<Item = Aml>) -> Aml {
    holding(&[0x13], &[&count, &all(items)])
}

// What there is in the tree.

pub fn name(at: &str, value: Aml) -> Aml {
    op(&[0x08], &[&path(at), &value])
}
pub fn alias(of: &str, new: &str) -> Aml {
    op(&[0x06], &[&path(of), &path(new)])
}
pub fn scope(at: &str, inside: impl IntoIterator<Item = Aml>) -> Aml {
    holding(&[0x10], &[&path(at), &all(inside)])
}
pub fn device(at: &str, inside: impl IntoIterator<Item = Aml>) -> Aml {
    holding(&[0x5b, 0x82], &[&path(at), &all(inside)])
}
/// The old way of naming a processor.
pub fn processor(at: &str, id: u8, block: u32, len: u8, inside: impl IntoIterator<Item = Aml>) -> Aml {
    holding(&[0x5b, 0x83], &[&path(at), &[id], &block.to_le_bytes(), &[len], &all(inside)])
}
/// `one` says that a second call waits for the first.
pub fn method(at: &str, arguments: u8, one: bool, inside: impl IntoIterator<Item = Aml>) -> Aml {
    assert!(arguments < 8);
    holding(&[0x14], &[&path(at), &[arguments | u8::from(one) << 3], &all(inside)])
}
pub fn mutex(at: &str, level: u8) -> Aml {
    op(&[0x5b, 0x01], &[&path(at), &[level]])
}
pub fn external(at: &str, kind: u8, arguments: u8) -> Aml {
    op(&[0x15], &[&path(at), &[kind, arguments]])
}

/// Where a region is.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum In {
    Memory = 0,
    Ports = 1,
    PciConfig = 2,
}
pub fn region(at: &str, place: In, from: Aml, len: Aml) -> Aml {
    op(&[0x5b, 0x80], &[&path(at), &[place as u8], &from, &len])
}

/// How a field is read and written.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Wide {
    Any = 0,
    Byte = 1,
    Word = 2,
    Dword = 3,
}
/// What happens to the bits of the same access that are of nobody.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Others {
    Kept = 0,
    Ones = 1,
    Zeros = 2,
}
/// The bits of a region: (name, how many), and an empty name for those of nobody.
pub fn field(region: &str, wide: Wide, locked: bool, others: Others, bits: &[(&str, usize)]) -> Aml {
    let mut inside = Aml::new();
    for (n, many) in bits {
        inside.extend(if n.is_empty() { vec![0] } else { path(n) });
        inside.extend(length(*many, true));
    }
    holding(&[0x5b, 0x81], &[&path(region), &[wide as u8 | u8::from(locked) << 4 | (others as u8) << 5], &inside])
}
/// A register that chooses, another one with the data, and the names that are read through them.
pub fn index_field(index: &str, data: &str, wide: Wide, others: Others, bits: &[(&str, usize)]) -> Aml {
    let mut inside = Aml::new();
    for (n, many) in bits {
        inside.extend(if n.is_empty() { vec![0] } else { path(n) });
        inside.extend(length(*many, true));
    }
    holding(&[0x5b, 0x86], &[&path(index), &path(data), &[wide as u8 | (others as u8) << 5], &inside])
}
/// Gives a name to a piece of a buffer.
pub fn create_field(buffer: Aml, bit: Aml, bits: Aml, at: &str) -> Aml {
    op(&[0x5b, 0x13], &[&buffer, &bit, &bits, &path(at)])
}
pub fn create_dword_field(buffer: Aml, byte: Aml, at: &str) -> Aml {
    op(&[0x8a], &[&buffer, &byte, &path(at)])
}
pub fn create_qword_field(buffer: Aml, byte: Aml, at: &str) -> Aml {
    op(&[0x8f], &[&buffer, &byte, &path(at)])
}

// What is done.

pub fn arg(n: u8) -> Aml {
    assert!(n < 7);
    vec![0x68 + n]
}
pub fn local(n: u8) -> Aml {
    assert!(n < 8);
    vec![0x60 + n]
}
/// Where a result goes that is not kept.
pub fn nowhere() -> Aml {
    vec![0]
}
/// To call a method, or what is read or written by its name.
pub fn call(at: &str, with: impl IntoIterator<Item = Aml>) -> Aml {
    op(&path(at), &[&all(with)])
}
pub fn store(value: Aml, to: Aml) -> Aml {
    op(&[0x70], &[&value, &to])
}
pub fn ret(value: Aml) -> Aml {
    op(&[0xa4], &[&value])
}
pub fn if_(yes: Aml, inside: impl IntoIterator<Item = Aml>) -> Aml {
    holding(&[0xa0], &[&yes, &all(inside)])
}
pub fn else_(inside: impl IntoIterator<Item = Aml>) -> Aml {
    holding(&[0xa1], &[&all(inside)])
}
pub fn while_(yes: Aml, inside: impl IntoIterator<Item = Aml>) -> Aml {
    holding(&[0xa2], &[&yes, &all(inside)])
}
pub fn break_() -> Aml {
    vec![0xa5]
}
pub fn notify(who: Aml, what: Aml) -> Aml {
    op(&[0x86], &[&who, &what])
}
/// `limit` in milliseconds; 0xffff waits for ever.
pub fn acquire(what: &str, limit: u16) -> Aml {
    op(&[0x5b, 0x23], &[&path(what), &limit.to_le_bytes()])
}
pub fn release(what: &str) -> Aml {
    op(&[0x5b, 0x27], &[&path(what)])
}
pub fn sleep(ms: Aml) -> Aml {
    op(&[0x5b, 0x22], &[&ms])
}

macro_rules! two {
    ($($(#[$doc:meta])* $name:ident $code:literal)*) => {$(
        $(#[$doc])*
        pub fn $name(a: Aml, b: Aml) -> Aml {
            op(&[$code], &[&a, &b])
        }
    )*};
}
two! { equal 0x93 greater 0x94 less 0x95 and_also 0x90 or_else 0x91 }
pub fn not_(a: Aml) -> Aml {
    op(&[0x92], &[&a])
}
macro_rules! three {
    ($($name:ident $code:literal)*) => {$(
        /// The result also goes to the last one, if it is not `nowhere()`.
        pub fn $name(a: Aml, b: Aml, to: Aml) -> Aml {
            op(&[$code], &[&a, &b, &to])
        }
    )*};
}
three! { add 0x72 concat 0x73 subtract 0x74 multiply 0x77 shift_left 0x79 shift_right 0x7a and 0x7b or 0x7d xor 0x7f index 0x88 to_string 0x9c }
pub fn divide(a: Aml, b: Aml, rest: Aml, to: Aml) -> Aml {
    op(&[0x78], &[&a, &b, &rest, &to])
}
/// What is written here goes to whoever debugs, and for the others it is nothing.
pub fn debug() -> Aml {
    vec![0x5b, 0x31]
}
pub fn increment(a: Aml) -> Aml {
    op(&[0x75], &[&a])
}
pub fn decrement(a: Aml) -> Aml {
    op(&[0x76], &[&a])
}
pub fn size_of(a: Aml) -> Aml {
    op(&[0x87], &[&a])
}
pub fn deref(a: Aml) -> Aml {
    op(&[0x83], &[&a])
}
pub fn to_hex(a: Aml, to: Aml) -> Aml {
    op(&[0x98], &[&a, &to])
}
pub fn to_buffer(a: Aml, to: Aml) -> Aml {
    op(&[0x96], &[&a, &to])
}
pub fn to_integer(a: Aml, to: Aml) -> Aml {
    op(&[0x99], &[&a, &to])
}
pub fn object_type(a: Aml) -> Aml {
    op(&[0x8e], &[&a])
}

// Resources: what a device uses. They go inside of `resources`.

/// The buffer with its end. Its sum is 0, which says that nobody has to look at it.
pub fn resources(pieces: impl IntoIterator<Item = Aml>) -> Aml {
    let mut bytes = all(pieces);
    bytes.extend([0x79, 0]);
    buffer(&bytes)
}
/// Lines of the 8259, with one bit for each. By edge and high, as those of ISA.
pub fn irq(lines: &[u8]) -> Aml {
    let mask = lines.iter().fold(0u16, |m, n| m | 1 << n);
    op(&[0x22], &[&mask.to_le_bytes()])
}
pub fn dma(channels: &[u8], flags: u8) -> Aml {
    vec![0x2a, channels.iter().fold(0, |m, n| m | 1 << n), flags]
}
/// Ports that go from one of `low` to `high`, all 16 bits looked at.
pub fn io(low: u16, high: u16, align: u8, len: u8) -> Aml {
    op(&[0x47, 1], &[&low.to_le_bytes(), &high.to_le_bytes(), &[align, len]])
}
pub fn memory32(at: u32, len: u32, written: bool) -> Aml {
    op(&[0x86, 9, 0, u8::from(written)], &[&at.to_le_bytes(), &len.to_le_bytes()])
}

/// How a line of the I/O APIC works.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Line {
    /// The device uses it, or it gives it to others.
    pub uses: bool,
    pub edge: bool,
    pub low: bool,
    pub shared: bool,
}
pub fn interrupt(how: Line, lines: &[u32]) -> Aml {
    let flags = u8::from(how.uses) | u8::from(how.edge) << 1 | u8::from(how.low) << 2 | u8::from(how.shared) << 3;
    let mut out = op(&[0x89], &[&(2 + 4 * lines.len() as u16).to_le_bytes(), &[flags, lines.len() as u8]]);
    lines.iter().for_each(|l| out.extend(l.to_le_bytes()));
    out
}

/// What a bridge lets through: numbers of bus, ports or memory.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Range {
    Bus,
    Ports,
    /// Memory that a processor may keep, or not.
    Memory { kept: bool, written: bool },
}
impl Range {
    fn head(self) -> [u8; 3] {
        // Its lowest and its highest address are fixed (4.8.2 of each kind): they are said, and nobody moves them.
        let own = match self {
            Range::Bus => (2, 0),
            Range::Ports => (1, 3),
            Range::Memory { kept, written } => (0, u8::from(written) | u8::from(kept) << 1),
        };
        [own.0, 0x0c, own.1]
    }
}
macro_rules! space {
    ($($(#[$doc:meta])* $name:ident $code:literal $kind:ty)*) => {$(
        $(#[$doc])*
        pub fn $name(what: Range, low: $kind, high: $kind) -> Aml {
            let len = high.wrapping_sub(low).wrapping_add(1);
            let numbers: Aml = [0, low, high, 0, len].iter().flat_map(|n: &$kind| n.to_le_bytes()).collect();
            op(&[$code], &[&(3 + numbers.len() as u16).to_le_bytes(), &what.head(), &numbers])
        }
    )*};
}
space! {
    /// From `low` to `high`, both in it, in numbers of 16 bits.
    range16 0x88 u16
    /// The same in 32 bits.
    range32 0x87 u32
    /// The same in 64 bits.
    range64 0x8a u64
}

/// Ports that the processor finds in its memory, `more` bytes after their number.
pub fn ports_in_memory(low: u32, high: u32, more: u32) -> Aml {
    let mut out = range32(Range::Ports, low, high);
    out[18..22].copy_from_slice(&more.to_le_bytes());
    out
}
/// A pin that makes an event: by edge and high, with its resistance to high.
pub fn pin_event(chip: &str, pin: u16) -> Aml {
    // Where the pins, the name of their chip and what the maker adds begin, from the first byte.
    let [pins, name] = [0x17u16, 0x19];
    let end = name + chip.len() as u16 + 1;
    let mut b = [&[1, 0, 1, 0, 1, 0, 1, 0, 0, 0, 0][..], &pins.to_le_bytes(), &[0], &name.to_le_bytes(), &end.to_le_bytes(), &[0; 2], &pin.to_le_bytes()].concat();
    b.extend(chip.bytes());
    b.push(0);
    op(&[0x8c], &[&(b.len() as u16).to_le_bytes(), &b])
}

/// A device in an I2C bus, with its address of 7 bits and the speed of the bus.
pub fn i2c(bus: &str, at: u16, hz: u32) -> Aml {
    let mut b = [&[1, 0, 1, 0, 0, 0, 1, 6, 0][..], &hz.to_le_bytes(), &at.to_le_bytes(), bus.as_bytes(), &[0]].concat();
    b.splice(0..0, (b.len() as u16).to_le_bytes());
    op(&[0x8e], &[&b])
}

/// A range that is where it is: its granularity has all the bits.
pub fn range64_fixed(what: Range, low: u64, high: u64) -> Aml {
    let mut out = range64(what, low, high);
    out[6..14].fill(0xff);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lengths_grow_with_what_they_hold() {
        // The examples of 20.2.4: one byte up to 63, counting itself.
        assert_eq!(length(0, false), [1]);
        assert_eq!(length(62, false), [63]);
        assert_eq!(length(63, false), [0x41, 4]);
        assert_eq!(length(0xffd, false), [0x4f, 0xff]);
        assert_eq!(length(0xffe, false), [0x81, 0, 1]);
        assert_eq!(length(0xffffc, false), [0x8f, 0xff, 0xff]);
        assert_eq!(length(0xffffd, false), [0xc1, 0, 0, 1]);
        assert_eq!(length(63, true), [63]);
        assert_eq!(length(64, true), [0x40, 4]);
    }

    #[test]
    fn names_are_filled_and_joined() {
        assert_eq!(path("_SB"), b"_SB_");
        assert_eq!(path("\\"), b"\\\0");
        assert_eq!(path("\\_SB.PCI0"), b"\\\x2e_SB_PCI0");
        assert_eq!(path("^A.B.C1"), b"^\x2f\x03A___B___C1__");
    }

    #[test]
    #[should_panic]
    fn a_name_that_is_not_one() {
        path("1ABC");
    }

    #[test]
    fn numbers_and_identifiers() {
        assert_eq!(int(1), [1]);
        assert_eq!(int(0xff), [0x0a, 0xff]);
        assert_eq!(int(0x100), [0x0b, 0, 1]);
        assert_eq!(int(1 << 32), [0x0e, 0, 0, 0, 0, 1, 0, 0, 0]);
        // The one that the specification gives, PNP0303.
        assert_eq!(eisa("PNP0303"), [0x0c, 0x41, 0xd0, 0x03, 0x03]);
        assert_eq!(uuid_bytes("33221100-5544-7766-8899-aabbccddeeff"), [0, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x99, 0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0xff]);
    }

    #[test]
    fn resources_end() {
        assert_eq!(resources([io(0x60, 0x60, 1, 1), irq(&[1])]), [0x11, 0x10, 0x0a, 0x0d, 0x47, 1, 0x60, 0, 0x60, 0, 1, 1, 0x22, 2, 0, 0x79, 0]);
        assert_eq!(range16(Range::Bus, 0, 0xff), [0x88, 0x0d, 0, 2, 0x0c, 0, 0, 0, 0, 0, 0xff, 0, 0, 0, 0, 1]);
        assert_eq!(&range64(Range::Memory { kept: true, written: true }, 0, u64::MAX)[..6], [0x8a, 0x2b, 0, 0, 0x0c, 3]);
    }
}
