//! The messages of our own services in the journal of systemd.

use crate::proto::{Fault, Killed, MAX_LINES, Message, Result, UNITS};
use crate::run::{find, run};
use serde_json::Value;
use std::path::Path;
use std::time::Duration;

const LIMIT: Duration = Duration::from_secs(10);
/// Of each line: a program that writes without end does not fill the page.
const LONGEST: usize = 4000;

pub fn read(tools: Option<&Path>, unit: &str, lines: u32) -> Result<Vec<Message>> {
    let Some(unit) = UNITS.iter().find(|u| **u == unit) else {
        return Err(Fault::Refused("that is not one of the services of Oxhive".into()));
    };
    let tool = find(tools, "journalctl").ok_or_else(|| Fault::Failed("this node has no journal of systemd".into()))?;
    let (unit, lines) = (format!("--unit={unit}.service"), format!("--lines={}", lines.clamp(1, MAX_LINES)));
    let out = run(&tool, &["--no-pager", "--quiet", "--output=json", "--output-fields=MESSAGE,PRIORITY", &unit, &lines], LIMIT, 6 << 20).map_err(Fault::Failed)?;
    Ok(parse(&out))
}

/// The kernel says it in one line. Without a journal it is not known, which is not the same as no.
pub fn killed(tools: Option<&Path>, pid: u32, since: u64) -> Result<Option<Killed>> {
    let tool = find(tools, "journalctl").ok_or_else(|| Fault::Failed("this node has no journal of systemd".into()))?;
    let (from, only) = (format!("--since=@{since}"), format!("--grep=Killed process {pid} "));
    let out = run(&tool, &["--no-pager", "--quiet", "--dmesg", "--output=json", "--output-fields=MESSAGE,PRIORITY", "--lines=20", &from, &only], LIMIT, 1 << 20).map_err(Fault::Failed)?;
    Ok(parse(&out).iter().filter(|m| m.at / 1000 >= since).filter_map(|m| death(m, pid)).max_by_key(|k| k.at))
}

fn death(m: &Message, pid: u32) -> Option<Killed> {
    let (why, who) = m.text.split_once("Killed process ")?;
    if who.split_once(' ')?.0 != pid.to_string() {
        return None;
    }
    let limit = why.starts_with("Memory cgroup out of memory");
    (limit || why.starts_with("Out of memory")).then_some(Killed { at: m.at / 1000, limit })
}

fn parse(out: &[u8]) -> Vec<Message> {
    let number = |v: &Value| v.as_str().and_then(|t| t.parse::<u64>().ok());
    out.split(|b| *b == b'\n').filter_map(|l| {
        let v: Value = serde_json::from_slice(l).ok()?;
        let text = match &v["MESSAGE"] {
            Value::String(t) => t.clone(),
            // When it is not text, it comes as a list of bytes.
            Value::Array(b) => String::from_utf8_lossy(&b.iter().filter_map(|n| n.as_u64()?.try_into().ok()).collect::<Vec<u8>>()).into_owned(),
            _ => return None,
        };
        Some(Message { at: number(&v["__REALTIME_TIMESTAMP"])? / 1000, level: number(&v["PRIORITY"]).unwrap_or(6).min(7) as u8, text: text.chars().take(LONGEST).collect() })
    }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_messages_of_our_services() {
        for bad in ["ssh", "", "oxhive.service", "oxhive-net --all", "oxhive*"] {
            assert!(matches!(read(None, bad, 10), Err(Fault::Refused(_))), "{bad}");
        }
        assert!(matches!(read(Some(Path::new("/none")), "oxhive", 10), Err(Fault::Failed(_))));
    }

    #[test]
    fn only_a_death_for_lack_of_memory_and_only_of_that_one() {
        let said = |t: &str| death(&Message { at: 5000, level: 3, text: t.into() }, 1234);
        let rest = "(qemu-system-x86) total-vm:9437184kB, anon-rss:4194304kB, file-rss:0kB, shmem-rss:0kB, UID:990 pgtables:9000kB oom_score_adj:0";
        assert_eq!(said(&format!("Out of memory: Killed process 1234 {rest}")), Some(Killed { at: 5, limit: false }));
        assert_eq!(said(&format!("Out of memory (oom_kill_allocating_task): Killed process 1234 {rest}")), Some(Killed { at: 5, limit: false }));
        assert_eq!(said(&format!("Memory cgroup out of memory: Killed process 1234 {rest}")), Some(Killed { at: 5, limit: true }));
        for other in [format!("Out of memory: Killed process 12345 {rest}"), format!("Out of memory: Killed process 234 {rest}"), format!("a program wrote Out of memory: Killed process 1234 {rest}"),
            "oom_reaper: reaped process 1234 (qemu-system-x86), now anon-rss:0kB".into(), String::new()] {
            assert_eq!(said(&other), None, "{other}");
        }
        assert!(matches!(killed(Some(Path::new("/none")), 1, 0), Err(Fault::Failed(_))), "not known is not no");
    }

    #[test]
    fn reads_what_the_journal_writes() {
        let out = br#"{"__REALTIME_TIMESTAMP":"1700000000123456","PRIORITY":"3","MESSAGE":"it failed"}
{"__REALTIME_TIMESTAMP":"1700000001000000","MESSAGE":[104,105,255]}
{"__REALTIME_TIMESTAMP":"1700000001000000","MESSAGE":null}
not json
"#;
        assert_eq!(parse(out), [Message { at: 1_700_000_000_123, level: 3, text: "it failed".into() }, Message { at: 1_700_000_001_000, level: 6, text: "hi\u{fffd}".into() }]);
    }
}
