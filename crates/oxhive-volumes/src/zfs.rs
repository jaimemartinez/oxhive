//! Volumes in a ZFS dataset.

use crate::proto::{Fault, Pool, Result, State, Volume, Why, server_of};
use crate::run::{CHANGE, LOOK, Turn, absent, failed, insist};
use std::collections::HashMap;
use std::path::PathBuf;

/// On every volume created here, with its server. It only counts if it is its own, not inherited.
const OWNER: &str = "org.oxhive:server";
const FIELDS: &str = "guid,available,used,logicalused,volsize,creation,sync,org.oxhive:server";

pub fn look(pool: &Pool, turn: &mut Turn) -> Result<State> {
    let root = pool.of.split('/').next().unwrap_or_default();
    // First, because what comes next would wait for ever in a pool that is suspended.
    let health = turn.run("zpool", &["list", "-Hp", "-o", "health", root], LOOK).map_err(absent)?;
    let warning = match health.trim() {
        "ONLINE" => None,
        "DEGRADED" => Some("The ZFS pool is degraded: one of its drives has failed. See zpool status".to_string()),
        other => return Err(Fault::new(Why::Absent, format!("is not available: ZFS says that its pool is {other}. See zpool status"))),
    };
    let text = turn.run("zfs", &["get", "-Hp", "-d", "1", "-t", "filesystem,volume", "-o", "name,property,value,source", FIELDS, &pool.of], LOOK).map_err(absent)?;
    let mut state = describe(&text, &pool.of)?;
    state.warnings.extend(warning);
    Ok(state)
}

fn describe(text: &str, dataset: &str) -> Result<State> {
    let mut all: HashMap<&str, HashMap<&str, (&str, &str)>> = HashMap::new();
    for line in text.lines() {
        let f: Vec<&str> = line.split('\t').collect();
        let [name, property, value, source] = f[..] else { return Err(failed("zfs gave an unexpected answer")) };
        all.entry(name).or_default().insert(property, (value, source));
    }
    let own = all.get(dataset).ok_or_else(|| failed("zfs does not say anything about the dataset"))?;
    let number = |p: &HashMap<&str, (&str, &str)>, k: &str| p.get(k).and_then(|v| v.0.parse::<u64>().ok());
    let (Some(free), Some(used), Some((id, _))) = (number(own, "available"), number(own, "used"), own.get("guid")) else { return Err(failed("zfs does not say everything that was asked")) };
    let mut state = State { id: id.to_string(), total: free + used, free, ..Default::default() };
    if own.get("sync").is_some_and(|s| s.0 == "disabled") {
        state.warnings.push("Its dataset has sync=disabled. Volumes created here ignore that, or a power cut would lose what the machines had saved".into());
    }
    for (name, p) in &all {
        let Some(short) = name.strip_prefix(dataset).and_then(|n| n.strip_prefix('/')) else { continue };
        let (Some(server), Some(size)) = (server_of(short), number(p, "volsize")) else { continue };
        if p.get(OWNER) == Some(&(server, "local")) {
            state.volumes.push(Volume { name: short.into(), size, used: number(p, "used").unwrap_or(0), data: number(p, "logicalused").unwrap_or(0), created: number(p, "creation").unwrap_or(0) });
        }
    }
    state.volumes.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(state)
}

fn full(pool: &Pool, volume: &str) -> String {
    format!("{}/{volume}", pool.of)
}

pub fn create(pool: &Pool, turn: &mut Turn, volume: &str, size: u64) -> Result<()> {
    let owner = format!("{OWNER}={}", server_of(volume).unwrap_or_default());
    let mut args = vec!["create", "-s", "-V"];
    let size = size.to_string();
    // The node must not look for partitions in what a machine wrote.
    args.extend([size.as_str(), "-o", "volmode=dev", "-o", &owner]);
    let sync = turn.run("zfs", &["get", "-Hp", "-o", "value", "sync", &pool.of], LOOK)?;
    if sync.trim() == "disabled" {
        args.extend(["-o", "sync=standard"]);
    }
    let name = full(pool, volume);
    args.push(&name);
    turn.run("zfs", &args, CHANGE).map(drop)
}

/// With a smaller `size` ZFS would cut the end off: whoever calls has checked that it is larger.
pub fn grow(pool: &Pool, turn: &mut Turn, volume: &str, size: u64) -> Result<()> {
    turn.run("zfs", &["set", &format!("volsize={size}"), &full(pool, volume)], CHANGE).map(drop)
}

/// Without `-r`: snapshots and copies that somebody made of it are not ours to delete.
pub fn delete(pool: &Pool, turn: &mut Turn, volume: &str) -> Result<()> {
    insist(|| {
        turn.run("zfs", &["destroy", &full(pool, volume)], CHANGE).map(drop).map_err(|e| {
            let busy = e.message.contains("busy");
            Fault { why: if busy { Why::Busy } else { e.why }, ..e }
        })
    })
}

pub fn device(pool: &Pool, volume: &str) -> PathBuf {
    PathBuf::from("/dev/zvol").join(&pool.of).join(volume)
}

/// The volume that a device says it is.
pub fn name_of(device: &str, turn: &mut Turn) -> Result<String> {
    Ok(turn.run("zvol_id", &[device], LOOK)?.trim().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    const V: &str = "oxhive-0123456789ab-web-0-1f";

    fn listing(owner: &str, source: &str) -> String {
        let own = "t/d\tguid\t7\t-\nt/d\tavailable\t300\t-\nt/d\tused\t100\t-\nt/d\tvolsize\t-\t-\nt/d\tcreation\t1\t-\nt/d\tsync\tstandard\tdefault\nt/d\torg.oxhive:server\t-\t-\n";
        let volume = |n: &str| format!("t/d/{n}\tguid\t8\t-\nt/d/{n}\tused\t50\t-\nt/d/{n}\tlogicalused\t80\t-\nt/d/{n}\tvolsize\t1000\tlocal\nt/d/{n}\tcreation\t9\t-\nt/d/{n}\torg.oxhive:server\t{owner}\t{source}\n");
        format!("{own}{}{}", volume(V), volume("other"))
    }

    #[test]
    fn sees_only_what_it_created() {
        let s = describe(&listing("0123456789ab", "local"), "t/d").unwrap();
        assert_eq!((s.id.as_str(), s.total, s.free), ("7", 400, 300));
        assert_eq!(s.volumes, [Volume { name: V.into(), size: 1000, used: 50, data: 80, created: 9 }]);
        for (owner, source) in [("-", "-"), ("ffffffffffff", "local"), ("0123456789ab", "inherited from t/d")] {
            assert!(describe(&listing(owner, source), "t/d").unwrap().volumes.is_empty(), "{owner} {source}");
        }
        assert!(describe("t/d\tguid", "t/d").is_err() && describe("", "t/d").is_err());
    }
}
