// Spec: docs/engine-specs/acpi-tables.md
//! How the tables get to the memory of the guest: with the list of orders that its firmware follows, or, without firmware, put here in their place.

/// How long a name of a file is in an order.
const NAME: usize = 56;
/// How long an order is.
const ORDER: usize = 128;

pub(crate) const TABLES: &str = "etc/acpi/tables";
pub(crate) const ROOT: &str = "etc/acpi/rsdp";

/// Where the firmware reserves memory for a file.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Zone {
    /// Anywhere under 4 GiB.
    High = 1,
    /// Between 0xf0000 and 0xfffff, where a guest looks for the root.
    Low = 2,
}

#[derive(Clone, PartialEq, Eq, Debug)]
enum Order {
    Load { file: &'static str, align: u32, zone: Zone },
    /// What there is in `at` of `file`, an offset of `size` bytes, gets the address of `of`.
    Point { file: &'static str, at: u32, size: u8, of: &'static str },
    Sum { file: &'static str, at: u32, from: u32, len: u32 },
    /// The address of `of`, more `more`, is written in a file of fw_cfg.
    Back { file: &'static str, of: &'static str, more: u32 },
}
impl Order {
    fn bytes(&self) -> [u8; ORDER] {
        let mut out = [0; ORDER];
        let mut put = |at: usize, what: &[u8]| out[at..at + what.len()].copy_from_slice(what);
        match self {
            Order::Load { file, align, zone } => {
                put(0, &[1]);
                put(4, file.as_bytes());
                put(4 + NAME, &align.to_le_bytes());
                put(8 + NAME, &[*zone as u8]);
            }
            Order::Point { file, at, size, of } => {
                put(0, &[2]);
                put(4, file.as_bytes());
                put(4 + NAME, of.as_bytes());
                put(4 + 2 * NAME, &at.to_le_bytes());
                put(8 + 2 * NAME, &[*size]);
            }
            Order::Sum { file, at, from, len } => {
                put(0, &[3]);
                put(4, file.as_bytes());
                put(4 + NAME, &at.to_le_bytes());
                put(8 + NAME, &from.to_le_bytes());
                put(12 + NAME, &len.to_le_bytes());
            }
            Order::Back { file, of, more } => {
                put(0, &[4]);
                put(4, file.as_bytes());
                put(4 + NAME, of.as_bytes());
                put(8 + 2 * NAME, &more.to_le_bytes());
                put(12 + 2 * NAME, &[8]);
            }
        }
        out
    }
}

/// A file that the firmware loads besides the tables.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Extra {
    pub name: &'static str,
    pub bytes: Vec<u8>,
}

/// The tables of a machine, before knowing in which address they will be.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Files {
    tables: Vec<u8>,
    root: Vec<u8>,
    extras: Vec<(Extra, u32)>,
    orders: Vec<Order>,
    /// The tables, and the orders, are filled up to a round size.
    pub(crate) round: (bool, bool),
}

/// The tables in their place, without a firmware.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Placed {
    /// From the address asked for. The root pointer (RSDP) is the first.
    pub bytes: Vec<u8>,
    /// Where each of the other files is.
    pub extras: Vec<(&'static str, u32)>,
}

impl Files {
    pub(crate) fn new() -> Files {
        Files { tables: Vec::new(), root: Vec::new(), extras: Vec::new(), orders: Vec::new(), round: (true, true) }
    }
    pub(crate) fn here(&self) -> u32 {
        // 2 MiB is much more than what the largest machine has.
        self.tables.len() as u32
    }
    pub(crate) fn put(&mut self, bytes: &[u8]) {
        self.tables.extend_from_slice(bytes);
    }
    /// Another file, that goes before the ones there were.
    pub(crate) fn extra(&mut self, name: &'static str, bytes: Vec<u8>, align: u32) {
        self.extras.insert(0, (Extra { name, bytes }, align));
    }
    /// The number of `size` bytes in `at` will be an address of `of`.
    pub(crate) fn point(&mut self, at: u32, size: u8, of: &'static str) {
        self.orders.push(Order::Point { file: TABLES, at, size, of });
    }
    /// The same, of another file.
    pub(crate) fn point_in(&mut self, file: &'static str, at: u32, size: u8, of: &'static str) {
        self.orders.push(Order::Point { file, at, size, of });
    }
    pub(crate) fn sum(&mut self, at: u32, from: u32) {
        let len = self.here() - from;
        self.orders.push(Order::Sum { file: TABLES, at, from, len });
    }
    pub(crate) fn back(&mut self, file: &'static str, of: &'static str, more: u32) {
        self.orders.push(Order::Back { file, of, more });
    }
    /// The root pointer, of the first version: it only knows of a RSDT in `at`.
    pub(crate) fn root(&mut self, maker: &[u8; 6], at: u32) {
        self.root = [&b"RSD PTR \0"[..], maker, &[0], &at.to_le_bytes()].concat();
        self.orders.push(Order::Point { file: ROOT, at: 16, size: 4, of: TABLES });
        self.orders.push(Order::Sum { file: ROOT, at: 8, from: 0, len: 20 });
    }

    /// The root pointer of the second version: it knows of a XSDT in `at`, whose addresses are of 64 bits.
    pub(crate) fn root_long(&mut self, maker: &[u8; 6], at: u32) {
        self.root = [&b"RSD PTR \0"[..], maker, &[2], &[0; 4], &36u32.to_le_bytes(), &u64::from(at).to_le_bytes(), &[0; 4]].concat();
        self.orders.push(Order::Sum { file: ROOT, at: 8, from: 0, len: 20 });
        self.orders.push(Order::Point { file: ROOT, at: 24, size: 8, of: TABLES });
        self.orders.push(Order::Sum { file: ROOT, at: 32, from: 0, len: 36 });
    }

    fn all_orders(&self) -> Vec<Order> {
        let mut out = vec![Order::Load { file: ROOT, align: 16, zone: Zone::Low }];
        out.extend(self.extras.iter().map(|(e, align)| Order::Load { file: e.name, align: *align, zone: Zone::High }));
        out.push(Order::Load { file: TABLES, align: 64, zone: Zone::High });
        out.extend(self.orders.iter().cloned());
        out
    }

    /// `etc/acpi/tables`, `etc/acpi/rsdp`, `etc/table-loader` and those that go with them, for fw_cfg. In a PC the first and the third are filled up to a round size, so that a change of version does not change it.
    pub fn for_firmware(&self) -> Vec<Extra> {
        let round = |mut bytes: Vec<u8>, yes: bool, to: usize| {
            if !yes {
                return bytes;
            }
            bytes.resize(bytes.len().next_multiple_of(to), 0);
            bytes
        };
        let orders = self.all_orders().iter().flat_map(Order::bytes).collect();
        let mut out = vec![
            Extra { name: TABLES, bytes: round(self.tables.clone(), self.round.0, 0x2_0000) },
            Extra { name: ROOT, bytes: self.root.clone() },
            Extra { name: "etc/table-loader", bytes: round(orders, self.round.1, 0x1000) },
        ];
        out.extend(self.extras.iter().map(|(e, _)| e.clone()));
        out
    }

    /// The same tables as a firmware would leave them, if they are put at `base`, that has to be a multiple of 16. A guest without firmware finds them if it is between 0xe0000 and 0xfffff, or if the RSDP is given to it. `None` if they do not fit under 4 GiB.
    pub fn placed(&self, base: u32) -> Option<Placed> {
        let mut bytes = Vec::new();
        let mut places: Vec<(&'static str, usize)> = Vec::new();
        // The root first, then the tables, and the rest at the end, that a guest that has little room does not have them in the middle.
        let extras = self.extras.iter().map(|(e, align)| (e.name, &e.bytes, *align));
        for (name, content, align) in [(ROOT, &self.root, 16), (TABLES, &self.tables, 64)].into_iter().chain(extras) {
            let start = u64::from(base) + bytes.len() as u64;
            let start = start.next_multiple_of(align.into()) - u64::from(base);
            bytes.resize(start as usize, 0);
            places.push((name, start as usize));
            bytes.extend_from_slice(content);
        }
        u32::try_from(u64::from(base) + bytes.len() as u64).ok()?;
        let place = |name: &str| places.iter().find(|p| p.0 == name).map(|p| p.1);
        for order in &self.orders {
            match order {
                Order::Point { file, at, size, of } => {
                    let at = place(file)? + *at as usize;
                    let target = u64::from(base) + place(of)? as u64;
                    let field = bytes.get_mut(at..at + usize::from(*size))?;
                    let mut number = [0; 8];
                    number[..field.len()].copy_from_slice(field);
                    let number = (u64::from_le_bytes(number) + target).to_le_bytes();
                    field.copy_from_slice(&number[..field.len()]);
                }
                Order::Sum { file, at, from, len } => {
                    let start = place(file)?;
                    let from = start + *from as usize;
                    let sum = bytes.get(from..from + *len as usize)?.iter().fold(0u8, |s, b| s.wrapping_sub(*b));
                    *bytes.get_mut(start + *at as usize)? = sum;
                }
                Order::Load { .. } | Order::Back { .. } => {}
            }
        }
        let extras = places.into_iter().skip(2).map(|(name, at)| (name, base + at as u32)).collect();
        Some(Placed { bytes, extras })
    }
}
