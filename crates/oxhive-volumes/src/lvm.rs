//! Volumes in an LVM thin pool.

use crate::proto::{Fault, MIB, Pool, Result, State, Volume, Why, server_of};
use crate::run::{CHANGE, LOOK, Turn, absent, failed, insist};
use serde::Deserialize;
use std::collections::HashMap;
use std::path::PathBuf;

/// On every volume created here: the name alone could be a coincidence.
const TAG: &str = "oxhive";
const FIELDS: &str = "lv_name,lv_uuid,vg_uuid,lv_attr,lv_size,data_percent,metadata_percent,lv_metadata_size,chunk_size,zero,lv_when_full,pool_lv,lv_tags,lv_active,lv_health_status,vg_lock_type,lv_time";
/// The copy of the metadata after each change is enough: whoever creates and deletes volumes in a
/// loop must not fill /etc with old ones.
const QUIET: &str = "backup { archive = 0 }";
/// At most what a chunk takes up in the metadata, counting tree nodes that are half empty.
const PER_CHUNK: u64 = 36;

type Row = HashMap<String, String>;

pub struct Look {
    pub state: State,
    /// Of each volume, to recognise its device.
    pub uuids: HashMap<String, String>,
}

fn split(pool: &Pool) -> (&str, &str) {
    pool.of.split_once('/').unwrap_or((&pool.of, ""))
}

pub fn look(pool: &Pool, turn: &mut Turn) -> Result<Look> {
    let (group, thin) = split(pool);
    let rows = |turn: &mut Turn| {
        let text = turn.run("lvs", &["--reportformat", "json", "--units", "b", "--nosuffix", "-o", FIELDS, group], LOOK).map_err(absent)?;
        parse(&text)
    };
    let mut all = rows(turn)?;
    let asleep = |all: &[Row]| all.iter().any(|r| r["lv_name"] == thin && r["lv_active"].is_empty() && r["lv_attr"].starts_with('t'));
    if asleep(&all) {
        turn.run("lvchange", &["-ay", "--config", QUIET, &pool.of], CHANGE).map_err(absent)?;
        all = rows(turn)?;
    }
    describe(&all, &pool.of)
}

fn parse(text: &str) -> Result<Vec<Row>> {
    #[derive(Deserialize)]
    struct Whole {
        report: Vec<Report>,
    }
    #[derive(Deserialize)]
    struct Report {
        #[serde(default)]
        lv: Vec<Row>,
    }
    let whole: Whole = serde_json::from_str(text).map_err(|e| failed(format!("lvs: {e}")))?;
    let rows: Vec<Row> = whole.report.into_iter().flat_map(|r| r.lv).collect();
    match rows.iter().any(|r| FIELDS.split(',').any(|f| !r.contains_key(f))) {
        true => Err(failed("lvs does not say everything that was asked")),
        false => Ok(rows),
    }
}

fn describe(all: &[Row], of: &str) -> Result<Look> {
    let thin = of.split_once('/').map_or(of, |(_, t)| t);
    let no = |m: &str| Err(Fault::new(Why::Absent, m));
    let Some(p) = all.iter().find(|r| r["lv_name"] == thin) else { return no("is not there: there is no such thin pool") };
    if !p["lv_attr"].starts_with('t') {
        return no("is not a thin pool. Only thin pools are supported");
    }
    if !["", "none"].contains(&p["vg_lock_type"].as_str()) {
        return no("is shared with other computers, which is not supported");
    }
    if p["lv_active"].is_empty() {
        return no("is not active");
    }
    match (p["lv_attr"].as_bytes().get(4), p["lv_health_status"].as_str()) {
        (Some(b's' | b'S'), _) => return no("is suspended. If no LVM command is running now, one was cut short: use lvchange --refresh on the pool and then on its volumes"),
        (_, "metadata_read_only") => return no("has become read-only because its metadata is full or damaged. With its machines stopped, deactivate it and extend the metadata with lvextend --poolmetadatasize, or repair it with lvconvert --repair"),
        (_, "failed") => return no("has failed"),
        (_, "partial") => return no("is missing one of its drives"),
        _ => {}
    }
    // Or a new machine could read what a deleted one had written.
    if p["zero"] != "zero" {
        return no("does not zero new blocks, so a machine could read the data of another. Turn it on with lvchange --zero y");
    }
    let number = |r: &Row, k: &str| r[k].parse::<f64>().unwrap_or(0.0);
    let (total, data, meta) = (number(p, "lv_size"), number(p, "data_percent"), number(p, "metadata_percent"));
    let size = number(p, "lv_metadata_size");
    let left = size * (100.0 - meta) / 100.0 - (size / 10.0).min((16 * MIB) as f64);
    let reach = left.max(0.0) / PER_CHUNK as f64 * number(p, "chunk_size");
    let mut state = State { id: p["lv_uuid"].clone(), total: total as u64, free: (total * (100.0 - data) / 100.0).min(reach) as u64, ..Default::default() };
    if meta >= 75.0 {
        state.warnings.push(format!("The metadata of the pool is {meta:.0}% full. Without room for it nothing can be written, even if there is space: extend it with lvextend --poolmetadatasize +1G {of}"));
    }
    if p["lv_when_full"] != "error" {
        state.warnings.push(format!("When the pool is full it holds writes for a minute before the machines are paused. To pause them at once: lvchange --errorwhenfull y {of}"));
    }
    let mut uuids = HashMap::new();
    for v in all.iter().filter(|r| is_ours(r, thin)) {
        let (name, size) = (&v["lv_name"], number(v, "lv_size"));
        uuids.insert(name.clone(), format!("LVM-{}", format!("{}{}", v["vg_uuid"], v["lv_uuid"]).replace('-', "")));
        let used = (size * number(v, "data_percent") / 100.0) as u64;
        state.volumes.push(Volume { name: name.clone(), size: size as u64, used, data: used, created: 0 });
    }
    Ok(Look { state, uuids })
}

fn is_ours(r: &Row, thin: &str) -> bool {
    r["pool_lv"] == thin && r["lv_attr"].starts_with('V') && server_of(&r["lv_name"]).is_some() && r["lv_tags"].split(',').any(|t| t == TAG)
}

fn full(pool: &Pool, volume: &str) -> String {
    format!("{}/{volume}", split(pool).0)
}

pub fn create(pool: &Pool, turn: &mut Turn, volume: &str, size: u64) -> Result<()> {
    let (group, thin) = split(pool);
    turn.run("lvcreate", &["-y", "--config", QUIET, "--type", "thin", "-V", &format!("{size}b"), "--thinpool", thin, "-n", volume, "--addtag", TAG, group], CHANGE).map(drop)
}

pub fn activate(pool: &Pool, turn: &mut Turn, volume: &str) -> Result<()> {
    turn.run("lvchange", &["-ay", "-K", "--config", QUIET, &full(pool, volume)], CHANGE).map(drop)
}

pub fn grow(pool: &Pool, turn: &mut Turn, volume: &str, size: u64) -> Result<()> {
    turn.run("lvextend", &["-y", "--config", QUIET, "-L", &format!("{size}b"), &full(pool, volume)], CHANGE).map(drop)
}

pub fn delete(pool: &Pool, turn: &mut Turn, volume: &str) -> Result<()> {
    let (_, thin) = split(pool);
    // LVM checks once more that it is ours, in the same step that deletes it.
    let ours = format!("lv_tags={TAG} && pool_lv={thin}");
    insist(|| {
        turn.run("lvremove", &["-y", "--config", QUIET, "-S", &ours, &full(pool, volume)], CHANGE).map(drop).map_err(|e| {
            let busy = ["in use", "is used by"].iter().any(|t| e.message.contains(t));
            Fault { why: if busy { Why::Busy } else { e.why }, ..e }
        })
    })
}

pub fn device(pool: &Pool, volume: &str) -> PathBuf {
    PathBuf::from("/dev").join(split(pool).0).join(volume)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(change: &[(&str, &str)]) -> Row {
        let mut r: Row = FIELDS.split(',').map(|f| (f.into(), String::new())).collect();
        r.extend(change.iter().map(|(k, v)| (k.to_string(), v.to_string())));
        r
    }

    fn pool(change: &[(&str, &str)]) -> Row {
        let mut r = row(&[("lv_name", "thin"), ("lv_uuid", "H2-x"), ("vg_uuid", "D5-u"), ("lv_attr", "twi-aotz--"), ("lv_size", "1073741824"), ("data_percent", "25.00"), ("metadata_percent", "11.04"),
            ("lv_metadata_size", "4194304"), ("chunk_size", "65536"), ("zero", "zero"), ("lv_when_full", "error"), ("lv_active", "active")]);
        r.extend(change.iter().map(|(k, v)| (k.to_string(), v.to_string())));
        r
    }

    #[test]
    fn sees_only_what_it_created() {
        let ours = [("lv_name", "oxhive-0123456789ab-web-0-1f"), ("lv_uuid", "oz-G"), ("vg_uuid", "D5-u"), ("lv_attr", "Vwi-a-tz--"), ("lv_size", "4194304"), ("data_percent", "50.00"), ("pool_lv", "thin"), ("lv_tags", "a,oxhive")];
        let but = |k: &str, v: &str| { let mut r = row(&ours); r.insert(k.into(), v.into()); r };
        let all = [pool(&[]), row(&ours), but("lv_tags", "oxhive2"), but("lv_tags", ""), but("pool_lv", "other"), but("lv_name", "root"), but("lv_attr", "-wi-a-----")];
        let l = describe(&all, "thin").unwrap();
        assert_eq!(l.state.volumes, [Volume { name: "oxhive-0123456789ab-web-0-1f".into(), size: 4 << 20, used: 2 << 20, data: 2 << 20, created: 0 }]);
        assert_eq!(l.uuids["oxhive-0123456789ab-web-0-1f"], "LVM-D5uozG");
        assert_eq!((l.state.id.as_str(), l.state.total, l.state.free, l.state.warnings.len()), ("H2-x", 1 << 30, 3 << 28, 0));
    }

    #[test]
    fn a_pool_that_is_not_right_is_not_used() {
        for (change, why) in [(("lv_attr", "-wi-a-----"), "not a thin pool"), (("lv_active", ""), "not active"), (("lv_attr", "twi-sotz--"), "suspended"), (("lv_health_status", "partial"), "missing one"),
            (("lv_health_status", "metadata_read_only"), "read-only"), (("zero", ""), "zero new blocks"), (("vg_lock_type", "sanlock"), "shared")] {
            let e = describe(&[pool(&[change])], "thin").err().unwrap();
            assert!(e.why == Why::Absent && e.message.contains(why), "{e}");
        }
        assert!(describe(&[pool(&[])], "other").is_err());
        assert!(parse("{\"report\":[{\"lv\":[{\"lv_name\":\"a\"}]}]}").is_err());
    }

    #[test]
    fn metadata_counts_as_space() {
        let free = |data: &str, meta: &str| describe(&[pool(&[("data_percent", data), ("metadata_percent", meta)])], "thin").unwrap().state;
        assert_eq!(free("99.00", "10.00").free >> 20, 10);
        assert!(free("10.00", "89.00").free < 100 << 20, "there is space, but nothing to write it down with");
        assert_eq!(free("10.00", "100.00").free, 0);
        assert!(free("10.00", "80.00").warnings[0].contains("80% full"));
    }
}
