// Spec: docs/engine-specs/usb-devices.md
// Public: Universal Serial Bus Specification 2.0, USB-IF, April 2000, chapter 9
// Public: Universal Serial Bus 3.0 Specification, USB-IF, November 2008, chapter 9
// Public: Microsoft OS 1.0 Descriptors Specification, Microsoft
//! What a device says of itself, and its bytes.
use crate::wire::Speed;

/// All that a device is.
#[derive(Clone, Debug, Default)]
pub struct Description {
    pub vendor: u16,
    pub product: u16,
    pub release: u16,
    /// Which of its strings are its maker, its name and its number. 0 if it has none.
    pub names: [u8; 3],
    /// What it is at low, full, high and super speed. `None` where it does not go.
    pub speeds: [Option<Shown>; 4],
    /// Their numbers begin with 1.
    pub strings: Vec<(u8, String)>,
    pub microsoft: Option<Microsoft>,
}

/// What it is at one speed.
#[derive(Clone, Debug, Default)]
pub struct Shown {
    pub usb: u16,
    /// Class, subclass and protocol.
    pub class: [u8; 3],
    /// The packet of its end 0. At super speed it is a power of 2: 9.
    pub packet: u8,
    pub configs: Vec<Config>,
}

#[derive(Clone, Debug, Default)]
pub struct Config {
    /// What Set Configuration says for it. Not 0.
    pub value: u8,
    pub name: u8,
    /// Bit 5: it can awaken its port. Bit 6: it has its own power. Bit 7 is always there.
    pub attributes: u8,
    /// Of 2 mA, or of 8 at super speed.
    pub power: u8,
    pub faces: Vec<Face>,
}

/// One of the interfaces, in one of its alternatives.
#[derive(Clone, Debug, Default)]
pub struct Face {
    pub number: u8,
    pub alternate: u8,
    pub class: [u8; 3],
    pub name: u8,
    /// This interface and so many after it are one function, of that class and that name.
    pub group: Option<(u8, [u8; 3], u8)>,
    /// Descriptors of its class, whole, before its ends.
    pub more: Vec<u8>,
    pub ends: Vec<End>,
}

#[derive(Clone, Debug, Default)]
pub struct End {
    /// Bit 7: from the device.
    pub address: u8,
    pub attributes: u8,
    pub packet: u16,
    pub interval: u8,
    /// Those of audio have two bytes more.
    pub audio: Option<[u8; 2]>,
    /// Only at super speed: how many packets together less one, its attributes (streams), and how many bytes in each interval.
    pub burst: (u8, u8, u16),
    /// Descriptors of its class, whole, after it.
    pub more: Vec<u8>,
}

/// What Windows asks besides.
#[derive(Clone, Debug, Default)]
pub struct Microsoft {
    /// Up to 8 letters.
    pub compatible: &'static str,
    pub label: Option<&'static str>,
    /// It may put it to sleep.
    pub sleeps: bool,
}

mod kind {
    pub const DEVICE: u8 = 1;
    pub const CONFIG: u8 = 2;
    pub const STRING: u8 = 3;
    pub const INTERFACE: u8 = 4;
    pub const END: u8 = 5;
    pub const QUALIFIER: u8 = 6;
    pub const OTHER_SPEED: u8 = 7;
    pub const GROUP: u8 = 11;
    pub const BOS: u8 = 15;
    pub const CAPABILITY: u8 = 16;
    pub const COMPANION: u8 = 48;
}
/// The request that Windows makes after it has read the string 0xee.
pub(crate) const MICROSOFT: u8 = b'Q';

impl Description {
    pub fn at(&self, speed: Speed) -> Option<&Shown> {
        self.speeds[speed as usize].as_ref()
    }
    /// At which speeds it goes, a bit for each.
    pub fn mask(&self) -> u8 {
        Speed::ALL.into_iter().filter(|s| self.at(*s).is_some()).fold(0, |m, s| m | s.bit())
    }
    pub fn config(&self, speed: Speed, value: u8) -> Option<&Config> {
        self.at(speed)?.configs.iter().find(|c| c.value == value)
    }

    /// One of its descriptors, whole. `None` if there is no such one.
    pub(crate) fn descriptor(&self, speed: Speed, kind: u8, n: u8, microsoft: bool) -> Option<Vec<u8>> {
        let shown = self.at(speed)?;
        // That of the other speed of USB 2.
        let other = || match speed {
            Speed::Full => self.at(Speed::High),
            Speed::High => self.at(Speed::Full),
            _ => None,
        };
        let usb = |s: &Shown| if microsoft && self.microsoft.is_some() { s.usb.max(0x200) } else { s.usb }.to_le_bytes();
        match kind {
            kind::DEVICE => {
                let mut b = vec![18, kind::DEVICE];
                b.extend(usb(shown));
                b.extend(shown.class);
                b.push(shown.packet);
                for w in [self.vendor, self.product, self.release] {
                    b.extend(w.to_le_bytes());
                }
                b.extend(self.names);
                b.push(shown.configs.len() as u8);
                Some(b)
            }
            kind::CONFIG => Some(shown.configs.get(usize::from(n))?.bytes(kind, speed)),
            kind::OTHER_SPEED => {
                let to = if speed == Speed::High { Speed::Full } else { Speed::High };
                Some(other()?.configs.get(usize::from(n))?.bytes(kind, to))
            }
            kind::QUALIFIER => {
                let o = other()?;
                let mut b = vec![10, kind::QUALIFIER];
                b.extend(usb(o));
                b.extend(o.class);
                b.extend([o.packet, o.configs.len() as u8, 0]);
                Some(b)
            }
            kind::STRING => Some(self.string(n, microsoft)),
            kind::BOS => self.bos(),
            _ => None,
        }
    }

    fn string(&self, n: u8, microsoft: bool) -> Vec<u8> {
        if n == 0 {
            return vec![4, kind::STRING, 9, 4];
        }
        let text = match self.strings.iter().find(|s| s.0 == n) {
            _ if n == 0xee && microsoft && self.microsoft.is_some() => "MSFT100Q",
            Some(s) => s.1.as_str(),
            // As the original: an answer without bytes.
            None => return vec![],
        };
        // Its length is in one byte.
        let wide: Vec<u8> = text.encode_utf16().take(126).flat_map(u16::to_le_bytes).collect();
        let mut b = vec![wide.len() as u8 + 2, kind::STRING];
        b.extend(wide);
        if n == 0xee && microsoft {
            // Its last letter is a byte that says the request, and one of nothing: that is what `Q` is already.
            debug_assert_eq!(b[16], MICROSOFT);
        }
        b
    }

    fn bos(&self) -> Option<Vec<u8>> {
        let mut caps: Vec<Vec<u8>> = vec![];
        if self.at(Speed::High).is_some() {
            // It knows the sleep of USB 2.
            caps.push(vec![7, kind::CAPABILITY, 2, 2, 0, 0, 0]);
        }
        if self.at(Speed::Super).is_some() {
            let mask = self.mask();
            caps.push(vec![10, kind::CAPABILITY, 3, 0, mask, 0, mask.trailing_zeros() as u8, 10, 32, 0]);
        }
        if caps.is_empty() {
            return None;
        }
        let len = 5 + caps.iter().map(Vec::len).sum::<usize>();
        let mut b = vec![5, kind::BOS, len as u8, 0, caps.len() as u8];
        b.extend(caps.concat());
        Some(b)
    }

    /// What it says to Windows of its function: 4, what it is; 5, what it keeps in its registry.
    pub(crate) fn microsoft(&self, index: u16) -> Option<Vec<u8>> {
        let m = self.microsoft.as_ref()?;
        let mut b = vec![0; 4];
        b.extend(0x100u16.to_le_bytes());
        b.extend(index.to_le_bytes());
        match index {
            4 => {
                b.extend([1, 0, 0, 0, 0, 0, 0, 0, 0, 1]);
                b.extend(m.compatible.bytes().chain([0; 8]).take(8));
                b.extend([0; 14]);
            }
            5 => {
                let mut values = vec![];
                if let Some(label) = m.label {
                    values.push((1u32, "Label", wide(label)));
                }
                if m.sleeps {
                    values.push((4, "SelectiveSuspendEnabled", 1u32.to_le_bytes().into()));
                }
                b.extend((values.len() as u16).to_le_bytes());
                for (kind, name, value) in values {
                    let name = wide(name);
                    b.extend((14 + name.len() as u32 + value.len() as u32).to_le_bytes());
                    b.extend(kind.to_le_bytes());
                    b.extend((name.len() as u16).to_le_bytes());
                    b.extend(name);
                    b.extend((value.len() as u32).to_le_bytes());
                    b.extend(value);
                }
            }
            _ => return None,
        }
        let len = b.len() as u32;
        b[..4].copy_from_slice(&len.to_le_bytes());
        Some(b)
    }
}

/// With its end.
fn wide(text: &str) -> Vec<u8> {
    text.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect()
}

impl Config {
    /// How many interfaces it has, whatever their alternatives are.
    pub fn count(&self) -> u8 {
        self.faces.iter().map(|f| f.number.saturating_add(1)).max().unwrap_or(0)
    }
    pub fn face(&self, number: u8, alternate: u8) -> Option<&Face> {
        self.faces.iter().find(|f| (f.number, f.alternate) == (number, alternate))
    }
    fn bytes(&self, kind: u8, speed: Speed) -> Vec<u8> {
        let mut b = vec![9, kind, 0, 0, self.count(), self.value, self.name, self.attributes | 0x80, self.power];
        for f in &self.faces {
            if let Some((count, class, name)) = f.group {
                b.extend([8, kind::GROUP, f.number, count]);
                b.extend(class);
                b.push(name);
            }
            b.extend([9, kind::INTERFACE, f.number, f.alternate, f.ends.len() as u8]);
            b.extend(f.class);
            b.push(f.name);
            b.extend(&f.more);
            for e in &f.ends {
                b.extend([if e.audio.is_some() { 9 } else { 7 }, kind::END, e.address, e.attributes]);
                b.extend(e.packet.to_le_bytes());
                b.push(e.interval);
                b.extend(e.audio.into_iter().flatten());
                if speed == Speed::Super {
                    b.extend([6, kind::COMPANION, e.burst.0, e.burst.1]);
                    b.extend(e.burst.2.to_le_bytes());
                }
                b.extend(&e.more);
            }
        }
        let len = b.len() as u16;
        b[2..4].copy_from_slice(&len.to_le_bytes());
        b
    }
}

/// The serial number of a device: the one that it was given, or one made of the number of its kind and of where it is, so that no two are alike.
pub(crate) fn serial(prefix: &str, given: &Option<String>, place: &Option<String>) -> String {
    match (given, place) {
        (Some(s), _) => s.clone(),
        (None, Some(p)) => format!("{prefix}-{p}"),
        (None, None) => prefix.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn some() -> Description {
        let shown = |usb, packet| Shown {
            usb,
            packet,
            configs: vec![Config {
                value: 1,
                attributes: 0xa0,
                power: 50,
                faces: vec![Face { class: [3, 0, 0], more: vec![2, 0x21], ends: vec![End { address: 0x81, attributes: 3, packet: 8, interval: 4, burst: (1, 2, 3), ..End::default() }], ..Face::default() }],
                ..Config::default()
            }],
            ..Shown::default()
        };
        Description {
            vendor: 0x627,
            product: 1,
            release: 0x100,
            names: [1, 2, 3],
            speeds: [None, Some(shown(0x100, 8)), Some(shown(0x200, 64)), Some(shown(0x300, 9))],
            strings: vec![(1, "AB".into())],
            microsoft: Some(Microsoft { sleeps: true, ..Microsoft::default() }),
        }
    }

    #[test]
    fn its_bytes() {
        let d = some();
        assert_eq!(d.descriptor(Speed::Full, 1, 0, false).unwrap(), [18, 1, 0, 1, 0, 0, 0, 8, 0x27, 6, 1, 0, 0, 1, 1, 2, 3, 1]);
        assert_eq!(d.descriptor(Speed::Full, 1, 0, true).unwrap()[2..4], [0, 2]);
        let config = [9, 2, 27, 0, 1, 1, 0, 0xa0, 50, 9, 4, 0, 0, 1, 3, 0, 0, 0, 2, 0x21, 7, 5, 0x81, 3, 8, 0, 4];
        assert_eq!(d.descriptor(Speed::High, 2, 0, false).unwrap(), config);
        assert_eq!(d.descriptor(Speed::Super, 2, 0, false).unwrap()[27..], [6, 48, 1, 2, 3, 0]);
        assert_eq!(d.descriptor(Speed::High, 7, 0, false).unwrap()[..2], [9, 7]);
        assert_eq!(d.descriptor(Speed::High, 6, 0, false).unwrap(), [10, 6, 0, 1, 0, 0, 0, 8, 1, 0]);
        assert_eq!(d.descriptor(Speed::Super, 15, 0, false).unwrap(), [5, 15, 22, 0, 2, 7, 16, 2, 2, 0, 0, 0, 10, 16, 3, 0, 14, 0, 1, 10, 32, 0]);
        assert!(d.descriptor(Speed::Super, 6, 0, false).is_none() && d.descriptor(Speed::High, 2, 1, false).is_none() && d.descriptor(Speed::High, 9, 0, false).is_none());
        assert_eq!(d.mask(), 0b1110);
    }

    #[test]
    fn its_strings_and_what_windows_asks() {
        let d = some();
        let string = |n, m| d.descriptor(Speed::High, 3, n, m).unwrap();
        assert_eq!((string(0, true), string(1, true), string(9, true)), (vec![4, 3, 9, 4], vec![6, 3, 65, 0, 66, 0], vec![]));
        assert_eq!((string(0xee, true).len(), string(0xee, false).len()), (18, 0));
        assert_eq!(d.microsoft(4).unwrap().len(), 40);
        let five = d.microsoft(5).unwrap();
        assert_eq!((five.len(), &five[..14]), (10 + 14 + 48 + 4, &[76, 0, 0, 0, 0, 1, 5, 0, 1, 0, 66, 0, 0, 0][..]));
        assert!(d.microsoft(6).is_none());
    }
}
