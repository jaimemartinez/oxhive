// Own
//! The numbers of a set of limits, and which sets are valid.

use crate::options::{Fields, Object, Value};
use crate::{Error, Result};

/// One of the six. Everything is per second.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limit {
    /// What is sustained. 0: there is no limit.
    pub rate: u64,
    /// What is allowed for a while. 0: no burst.
    pub max: u64,
    /// For how many seconds the burst can last.
    pub length: u64,
}

impl Default for Limit {
    fn default() -> Self {
        Self { rate: 0, max: 0, length: 1 }
    }
}

/// In the order in which they are looked at.
pub(super) const NAMES: [&str; 6] = ["bps-total", "bps-read", "bps-write", "iops-total", "iops-read", "iops-write"];
const LARGEST: u64 = 1_000_000_000_000_000;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Config {
    /// Bytes and then operations; of each, the total, reads and writes.
    pub limits: [Limit; 6],
    /// A request that is larger counts as several operations. 0: always as one.
    pub size: u64,
}

/// What a name sets, with its new name.
#[derive(Clone, Copy)]
enum Place {
    Rate(usize),
    Max(usize),
    Length(usize),
    Size,
}

fn place(name: &str) -> Option<Place> {
    if name == "iops-size" {
        return Some(Place::Size);
    }
    let i = NAMES.iter().position(|n| name.starts_with(n))?;
    match &name[NAMES[i].len()..] {
        "" => Some(Place::Rate(i)),
        "-max" => Some(Place::Max(i)),
        "-max-length" => Some(Place::Length(i)),
        _ => None,
    }
}

impl Config {
    /// The nineteen, by their new names (`bps-total-max`...), in the order in which they are read.
    pub fn names() -> impl Iterator<Item = String> {
        NAMES[3..].iter().chain(&NAMES[..3]).flat_map(|n| [n.to_string(), format!("{n}-max"), format!("{n}-max-length")]).chain(["iops-size".to_string()])
    }

    pub fn get(&self, name: &str) -> Option<u64> {
        Some(match place(name)? {
            Place::Rate(i) => self.limits[i].rate,
            Place::Max(i) => self.limits[i].max,
            Place::Length(i) => self.limits[i].length,
            Place::Size => self.size,
        })
    }

    /// By its new name. Only what does not fit is refused here: the rest, by [`Config::check`], when all of them are set.
    pub fn set(&mut self, name: &str, value: i64) -> Result<()> {
        let place = place(name).ok_or_else(|| Error::invalid(format!("Parameter '{name}' is unexpected")))?;
        if let Place::Length(i) = place {
            let length = u32::try_from(value).map_err(|_| Error::invalid(format!("{name} value must be in the range [0, 4294967295]")))?;
            self.limits[i].length = length.into();
            return Ok(());
        }
        let value = u64::try_from(value).map_err(|_| outside())?;
        match place {
            Place::Rate(i) => self.limits[i].rate = value,
            Place::Max(i) => self.limits[i].max = value,
            _ => self.size = value,
        }
        Ok(())
    }

    /// Those of the nineteen that are there, each with `before` in front of its name. They are not looked at yet.
    pub fn values(fields: &mut Fields, before: &str) -> Result<Vec<(String, i64)>> {
        let mut all = Vec::new();
        for name in Self::names() {
            if let Some(n) = fields.may_int(&format!("{before}{name}"))? {
                all.push((name, n));
            }
        }
        Ok(all)
    }

    /// What is not named stays as it was.
    pub fn apply(&mut self, values: &[(String, i64)]) -> Result<()> {
        values.iter().try_for_each(|(name, n)| self.set(name, *n))
    }

    /// All of them, also those that were not set.
    pub fn object(&self) -> Object {
        let mut o = Object::new();
        for name in Self::names() {
            o.set(&name, Value::from(self.get(&name).unwrap_or(0)));
        }
        o
    }

    pub fn is_limited(&self) -> bool {
        self.limits.iter().any(|l| l.rate > 0)
    }

    /// The first thing that is wrong, in the order that others look at them.
    pub fn check(&self) -> Result<()> {
        let bad = |text: &str| Err(Error::invalid(text));
        let both = |of: fn(&Limit) -> u64| [0, 3].iter().any(|&i| of(&self.limits[i]) > 0 && (of(&self.limits[i + 1]) > 0 || of(&self.limits[i + 2]) > 0));
        if both(|l| l.rate) || both(|l| l.max) {
            return bad("bps/iops/max total values and read/write values cannot be used at the same time");
        }
        if self.size > 0 && self.limits[3..].iter().all(|l| l.rate == 0) {
            return bad("iops size requires an iops value to be set");
        }
        for l in &self.limits {
            if l.rate > LARGEST || l.max > LARGEST {
                return Err(outside());
            }
            if l.length == 0 {
                return bad("the burst length cannot be 0");
            }
            if l.length > 1 && l.max == 0 {
                return bad("burst length set without burst rate");
            }
            if l.max > 0 && l.length > LARGEST / l.max {
                return bad("burst length too high for this burst rate");
            }
            if l.max > 0 && l.rate == 0 {
                return bad("bps_max/iops_max require corresponding bps/iops values");
            }
            if l.max > 0 && l.max < l.rate {
                return bad("bps_max/iops_max cannot be lower than bps/iops");
            }
        }
        Ok(())
    }
}

fn outside() -> Error {
    Error::invalid(format!("bps/iops/max values must be within [0, {LARGEST}]"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn valid_sets() {
        for (set, said) in [
            ("", ""),
            ("bps-total=1", ""),
            ("bps-total=5 bps-total-max=5", ""),
            ("bps-total=1 bps-read=1", "bps/iops/max total values and read/write values cannot be used at the same time"),
            ("iops-total=1 iops-write=1", "bps/iops/max total values and read/write values cannot be used at the same time"),
            ("iops-total-max=1 iops-write-max=1", "bps/iops/max total values and read/write values cannot be used at the same time"),
            ("bps-total=1 iops-read=1 iops-write=1", ""),
            ("iops-size=1 bps-read=1", "iops size requires an iops value to be set"),
            ("iops-size=1 iops-read=1", ""),
            ("bps-read=1000000000000001", "bps/iops/max values must be within [0, 1000000000000000]"),
            ("bps-read=-1", "bps/iops/max values must be within [0, 1000000000000000]"),
            ("bps-read=1000000000000000", ""),
            ("bps-read-max-length=0", "the burst length cannot be 0"),
            ("bps-read=1 bps-read-max-length=2", "burst length set without burst rate"),
            ("bps-read=1 bps-read-max=1000000000000 bps-read-max-length=1001", "burst length too high for this burst rate"),
            ("bps-read=1 bps-read-max=1000000000000 bps-read-max-length=1000", ""),
            ("bps-read-max=1", "bps_max/iops_max require corresponding bps/iops values"),
            ("bps-read=2 bps-read-max=1", "bps_max/iops_max cannot be lower than bps/iops"),
            ("iops-read-max=1 bps-write-max-length=0", "the burst length cannot be 0"),
            ("iops-read-max-length=4294967296", "iops-read-max-length value must be in the range [0, 4294967295]"),
        ] {
            let mut c = Config::default();
            let set = set.split_whitespace().try_for_each(|s| s.split_once('=').map_or(Ok(()), |(k, v)| c.set(k, v.parse().unwrap())));
            assert_eq!(set.and_then(|()| c.check()).map_or_else(|e| e.to_string(), |()| String::new()), said);
        }
        assert_eq!(Config::default().object().len(), 19);
    }
}
