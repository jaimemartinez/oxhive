// Spec: docs/engine-specs/pcie.md
//! What a bridge asks the firmware to leave free behind it, for what will be plugged later: a capability of its maker.
use crate::Cap;
use oxhive_engine_base::{Opt, Options, Refused};

#[derive(Clone, Default, PartialEq, Eq, Debug)]
pub struct Reserve {
    pub buses: Option<u32>,
    pub ports: Option<u64>,
    pub memory: Option<u32>,
    /// Of the memory that can be read ahead there is one or the other.
    pub ahead32: Option<u32>,
    pub ahead64: Option<u64>,
}

impl Reserve {
    pub const OPTIONS: [Opt; 5] = [
        Opt { name: "bus-reserve", kind: "number", about: "how many buses are left free behind" },
        Opt { name: "io-reserve", kind: "text", about: "how many ports. With 0, those behind have none" },
        Opt { name: "mem-reserve", kind: "text", about: "how much memory, less than 4 GiB" },
        Opt { name: "pref32-reserve", kind: "text", about: "how much memory that can be read ahead, under 4 GiB" },
        Opt { name: "pref64-reserve", kind: "text", about: "the same, anywhere: one or the other" },
    ];
    pub fn read(options: &Options) -> Result<Option<Reserve>, Refused> {
        let small = |name: &str| -> Result<Option<u32>, Refused> {
            size(options, name)?.map(|n| n.try_into().map_err(|_| Refused::new(format!("PCI resource reserve cap: {name} must be less than 4G")))).transpose()
        };
        let all = Reserve { buses: options.fitting("bus-reserve")?, ports: size(options, "io-reserve")?, memory: small("mem-reserve")?, ahead32: small("pref32-reserve")?, ahead64: size(options, "pref64-reserve")? };
        if all.ahead32.is_some() && all.ahead64.is_some() {
            return Err(Refused::new("PCI resource reserve cap: PREF32 and PREF64 conflict"));
        }
        Ok((all != Reserve::default()).then_some(all))
    }
    /// What was not asked for is all ones.
    pub fn cap(&self) -> Cap {
        let mut bytes = vec![32, 1];
        bytes.extend(self.buses.unwrap_or(u32::MAX).to_le_bytes());
        bytes.extend(self.ports.unwrap_or(u64::MAX).to_le_bytes());
        bytes.extend(self.memory.unwrap_or(u32::MAX).to_le_bytes());
        bytes.extend(self.ahead32.unwrap_or(u32::MAX).to_le_bytes());
        bytes.extend(self.ahead64.unwrap_or(u64::MAX).to_le_bytes());
        Cap::Plain { id: 9, at: None, bytes, mask: vec![], clears: vec![] }
    }
}

/// A number, perhaps with its unit.
fn size(options: &Options, name: &str) -> Result<Option<u64>, Refused> {
    let Some(text) = options.text(name) else { return Ok(None) };
    let (digits, shift) = match text.as_bytes().last().map(u8::to_ascii_uppercase) {
        Some(b'K') => (&text[..text.len() - 1], 10),
        Some(b'M') => (&text[..text.len() - 1], 20),
        Some(b'G') => (&text[..text.len() - 1], 30),
        Some(b'B') => (&text[..text.len() - 1], 0),
        _ => (text, 0),
    };
    let n = digits.parse::<u64>().ok().filter(|n| n.leading_zeros() >= shift && digits.bytes().all(|b| b.is_ascii_digit()));
    n.map(|n| Some(n << shift)).ok_or_else(|| Refused::new(format!("{name}={text}: it is a size, as 2M")))
}
