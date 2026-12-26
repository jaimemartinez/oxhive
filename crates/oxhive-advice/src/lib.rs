//! Reads what the platform already knows and gives few answers, with the figures behind them.
//!
//! It only reads, over loopback and with a token that cannot change anything. What it advises is
//! done by a person, from the page and with their own permissions.

#[cfg(not(test))]
#[macro_use]
#[path = "../../oxhive-supervisor/src/shared/say.rs"]
mod say;

pub mod api;
#[path = "../../oxhive-supervisor/src/shared/later.rs"]
pub mod later;
pub mod cost;
pub mod forecast;
pub mod history;
pub mod judge;
pub mod report;
pub mod service;
pub mod source;
pub mod store;
pub mod whatif;

use anyhow::{Context, Result, anyhow, ensure};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

pub const DAY: u64 = 86400;
pub const GIB: f64 = (1u64 << 30) as f64;

pub fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// Civil date from days since 1970 (Howard Hinnant's algorithm).
pub fn civil(day: u32) -> (i64, u32, u32) {
    let z = i64::from(day) + 719_468;
    let (era, doe) = (z / 146_097, z % 146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(month <= 2), month as u32, (doy - (153 * mp + 2) / 5 + 1) as u32)
}

/// `3 Feb 2027`. Days are of UTC, like those of the history.
pub fn date(day: u32) -> String {
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let (y, m, d) = civil(day);
    format!("{d} {} {y}", MONTHS[m as usize - 1])
}

pub fn bytes(n: f64) -> String {
    const UNITS: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    let (mut n, mut i) = (n.max(0.0), 0);
    while n >= 1023.5 && i < UNITS.len() - 1 {
        n /= 1024.0;
        i += 1;
    }
    if i > 2 && n < 100.0 && (n * 10.0).round() % 10.0 != 0.0 { format!("{n:.1} {}", UNITS[i]) } else { format!("{n:.0} {}", UNITS[i]) }
}

pub fn plural(n: usize, one: &str) -> String {
    format!("{n} {one}{}", if n == 1 { "" } else { "s" })
}

/// Only for our own user, and never half-written.
pub fn write_private(path: &Path, bytes: &[u8]) -> Result<()> {
    use std::io::Write;
    let tmp = path.with_extension("tmp");
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    let mut f = o.open(&tmp).with_context(|| format!("cannot write {}", tmp.display()))?;
    f.write_all(bytes)?;
    f.sync_all()?;
    drop(f);
    std::fs::rename(&tmp, path).with_context(|| format!("cannot write {}", path.display()))
}

/// Reads a token, creating it the first time.
pub fn token(path: &Path) -> Result<String> {
    if !path.exists() {
        let mut b = [0u8; 32];
        getrandom::fill(&mut b).map_err(|e| anyhow!("no system randomness: {e}"))?;
        let t: String = b.iter().map(|x| format!("{x:02x}")).collect();
        later::write(path.into(), t.clone().into(), write_private);
        return Ok(t);
    }
    let t = std::fs::read_to_string(path).with_context(|| format!("cannot read {}", path.display()))?;
    let t = t.trim();
    ensure!(t.len() >= 32 && t.bytes().all(|b| b.is_ascii_graphic()), "{} is damaged; delete it to create another", path.display());
    Ok(t.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_and_sizes() {
        for (day, text) in [(0, "1 Jan 1970"), (11_016, "29 Feb 2000"), (20_088, "31 Dec 2024"), (20_811, "24 Dec 2026")] {
            assert_eq!(date(day), text);
        }
        for (n, text) in [(0.0, "0 B"), (1024.0, "1 KiB"), (1.5 * GIB, "1.5 GiB"), (1023.9 * GIB, "1 TiB"), (200.4 * GIB, "200 GiB"), (-5.0, "0 B")] {
            assert_eq!(bytes(n), text);
        }
    }
}
