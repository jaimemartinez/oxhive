//! Watches the node: metrics for Prometheus and alerts that reach a person.
//!
//! It only reads the other modules over loopback. Whatever does not answer is reported as
//! "no data", never as "all well".

#[cfg(not(test))]
#[macro_use]
#[path = "../../oxhive-supervisor/src/shared/say.rs"]
mod say;

pub mod added;
pub mod api;
pub mod chat;
#[path = "../../oxhive-supervisor/src/shared/later.rs"]
pub mod later;
pub mod config;
pub mod engine;
pub mod guard;
pub mod metrics;
pub mod notify;
pub mod rules;
pub mod source;

use anyhow::{Context, Result, anyhow};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

/// Seconds between observations.
pub const INTERVAL: u64 = 15;

pub fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// `2026-01-31 08:05 UTC`: a reader of an e-mail may be anywhere.
pub fn utc(secs: u64) -> String {
    let (days, rest) = ((secs / 86400) as i64, secs % 86400);
    // Civil date from days since 1970 (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let (era, doe) = (z / 146_097, z % 146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let (day, month) = (doy - (153 * mp + 2) / 5 + 1, if mp < 10 { mp + 3 } else { mp - 9 });
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02} {:02}:{:02} UTC", rest / 3600, rest / 60 % 60)
}

pub fn random_hex(bytes: usize) -> Result<String> {
    let mut b = vec![0u8; bytes];
    getrandom::fill(&mut b).map_err(|e| anyhow!("no system randomness: {e}"))?;
    Ok(b.iter().map(|x| format!("{x:02x}")).collect())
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
        let t = random_hex(32)?;
        later::write(path.into(), t.clone().into(), write_private);
        return Ok(t);
    }
    let t = std::fs::read_to_string(path).with_context(|| format!("cannot read {}", path.display()))?;
    let t = t.trim();
    anyhow::ensure!(t.len() >= 32 && t.bytes().all(|b| b.is_ascii_graphic()), "{} is damaged; delete it to create another", path.display());
    Ok(t.into())
}

#[cfg(test)]
mod tests {
    #[test]
    fn two_that_are_written_at_once_do_not_mix() {
        let dir = std::env::temp_dir().join(format!("oxhive-watch-later-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for i in 0..200 {
            let all = [("api.addr", format!("127.0.0.1:{i}")), ("api.token", format!("{i:064}"))];
            let begin = std::sync::Barrier::new(all.len());
            std::thread::scope(|s| {
                for (name, text) in &all {
                    let (file, begin) = (dir.join(name), &begin);
                    s.spawn(move || {
                        begin.wait();
                        super::later::write(file, text.clone().into(), super::write_private);
                    });
                }
            });
            for (name, text) in all {
                assert_eq!(std::fs::read_to_string(dir.join(name)).unwrap(), text, "{name}");
            }
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn dates() {
        for (secs, text) in [
            (0, "1970-01-01 00:00 UTC"),
            (951_782_399, "2000-02-28 23:59 UTC"),
            (951_782_400, "2000-02-29 00:00 UTC"),
            (1_735_689_599, "2024-12-31 23:59 UTC"),
            (4_107_542_400, "2100-03-01 00:00 UTC"),
        ] {
            assert_eq!(super::utc(secs), text);
        }
    }
}
