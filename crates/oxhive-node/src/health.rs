//! From what a drive says of itself to what a person has to know. Pure, so that it can be tested
//! with what real drives answer.
//!
//! A drive is `Good` only if its own check and its counters were both read. Few numbers count: the
//! rest of what SMART tells changes with each maker and frightens for nothing.

use crate::proto::Health;
use serde_json::Value;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Report {
    /// What the drive answers when it is asked whether it is failing.
    pub passed: Option<bool>,
    /// Its counters were read.
    pub counted: bool,
    pub bad: Vec<String>,
    pub warn: Vec<String>,
    pub notes: Vec<String>,
    /// Why it was not read, or not all.
    pub silent: Option<String>,
    pub celsius: Option<i64>,
    pub hours: Option<u64>,
    pub used: Option<u64>,
    pub written: Option<u64>,
    pub replaced: Option<u64>,
    pub waiting: Option<u64>,
    pub errors: Option<u64>,
}

/// Replaced sectors from which it is no longer an accident.
const MANY_REPLACED: u64 = 50;
const NEARLY_USED: u64 = 90;

fn count(n: u64, one: &str) -> String {
    if n == 1 { format!("1 {one}") } else { format!("{n} {one}s") }
}

impl Report {
    pub fn silent(why: impl Into<String>) -> Self {
        Self { silent: Some(why.into()), ..Self::default() }
    }

    /// What is worked out from the counters, the same for every kind of drive.
    fn weigh(mut self) -> Self {
        if self.passed == Some(false) {
            self.bad.insert(0, "The drive itself says that it is failing".into());
        }
        if let Some(n) = self.waiting.filter(|n| *n > 0) {
            self.warn.push(format!("{} cannot be read", count(n, "sector")));
        }
        if let Some(n) = self.errors.filter(|n| *n > 0) {
            self.warn.push(format!("{} that it could not correct", count(n, "error")));
        }
        match self.replaced {
            Some(n) if n >= MANY_REPLACED => self.warn.push(format!("It had to replace {}", count(n, "sector"))),
            Some(n) if n > 0 => self.notes.push(format!("It replaced {}. It matters if they go on growing", count(n, "sector"))),
            _ => {}
        }
        if let Some(n) = self.used.filter(|n| *n >= NEARLY_USED) {
            self.warn.push(format!("It has used {n}% of the writes that its maker gives it"));
        }
        self
    }

    pub fn health(&self) -> Health {
        if !self.bad.is_empty() {
            Health::Failing
        } else if !self.warn.is_empty() {
            Health::Worn
        } else if self.passed == Some(true) && self.counted {
            Health::Good
        } else {
            Health::Unknown
        }
    }

    pub fn why(&self) -> Vec<String> {
        let found: Vec<String> = self.bad.iter().chain(&self.warn).cloned().collect();
        if !found.is_empty() || self.health() == Health::Good {
            return found;
        }
        vec![self.silent.clone().unwrap_or_else(|| match (self.passed, self.counted) {
            (Some(true), false) => "It only says that it passes its own check, without its counters. That is not enough to call it good".into(),
            (None, true) => "It does not say whether it passes its own check".into(),
            _ => "It does not tell its state".into(),
        })]
    }
}

// ---- NVMe ----

/// The page "SMART / Health Information" (02h) of the specification, 512 bytes.
pub fn nvme(page: &[u8]) -> Report {
    if page.len() < 512 {
        return Report::silent("Its answer is incomplete");
    }
    // Those of 16 bytes do not fit in a number of ours, but no drive gets that far.
    let long = |at: usize| u64::try_from(u128::from_le_bytes(page[at..at + 16].try_into().expect("16 bytes"))).unwrap_or(u64::MAX);
    let kelvin = i64::from(u16::from_le_bytes([page[1], page[2]]));
    // A controller that does not implement it answers with zeros, which would look like perfect health.
    if kelvin == 0 && page[3] == 0 && long(112) == 0 && long(128) == 0 {
        return Report::silent("It answers without any data");
    }
    let warning = page[0];
    let mut r = Report {
        passed: Some(warning & 0b1_1101 == 0),
        counted: true,
        celsius: (kelvin > 0).then_some(kelvin - 273),
        used: Some(page[5].into()),
        written: Some(long(48).saturating_mul(512_000)),
        hours: Some(long(128)),
        errors: Some(long(160)),
        ..Report::default()
    };
    for (bit, text) in [(0, "It has almost no spare space left to replace what breaks"), (2, "It is no longer reliable, because of the errors that it had"), (3, "It only lets itself be read"), (4, "Its memory is no longer protected from power cuts")] {
        if warning & (1 << bit) != 0 {
            r.bad.push(text.into());
        }
    }
    if warning & 0b10 != 0 {
        r.warn.push(format!("Its temperature is out of its limits ({} °C)", kelvin - 273));
    }
    let cuts = long(144);
    if cuts > 0 {
        r.notes.push(format!("It lost its power without notice {}", if cuts == 1 { "once".into() } else { format!("{cuts} times") }));
    }
    r.weigh()
}

// ---- smartctl ----

/// The first number of what smartctl shows, which already knows how each maker packs it.
fn shown(a: &Value) -> Option<u64> {
    let text = a["raw"]["string"].as_str()?;
    let digits: String = text.trim().chars().take_while(char::is_ascii_digit).collect();
    digits.parse().ok()
}

/// The answer of `smartctl --json --all --log=devstat --nocheck=standby`.
pub fn smartctl(v: &Value) -> Report {
    let messages: Vec<&str> = v["smartctl"]["messages"].as_array().into_iter().flatten().filter_map(|m| m["string"].as_str()).collect();
    if messages.iter().any(|m| m.contains("STANDBY") || m.contains("SLEEP")) {
        return Report::silent(ASLEEP);
    }
    // The first two bits: it did not understand us, or could not open the drive.
    let code = v["smartctl"]["exit_status"].as_u64();
    if code.is_none_or(|c| c & 0b11 != 0) {
        let said = messages.first().map(|m| m.chars().take(200).collect::<String>());
        return Report::silent(said.map_or("smartctl could not read it".into(), |m| format!("smartctl could not read it: {m}")));
    }
    if v["smart_support"]["available"] == false {
        return Report::silent("It does not offer SMART, or something in between hides it, such as a RAID controller or a USB case");
    }
    if v["smart_support"]["enabled"] == false {
        return Report::silent("Its SMART is turned off. Turn it on with smartctl --smart=on, or in the firmware of the node");
    }
    let table = v["ata_smart_attributes"]["table"].as_array().filter(|t| !t.is_empty());
    let sas = v["scsi_error_counter_log"].is_object();
    let mut r = Report {
        passed: v["smart_status"]["passed"].as_bool(),
        counted: table.is_some() || sas,
        celsius: v["temperature"]["current"].as_i64().filter(|t| *t != 0),
        hours: v["power_on_time"]["hours"].as_u64(),
        ..Report::default()
    };
    let attribute = |id: u64| table.and_then(|t| t.iter().find(|a| a["id"] == id)).and_then(shown);
    if let Some(t) = table {
        (r.replaced, r.waiting) = (attribute(5), attribute(197));
        // What it could not correct while somebody was reading.
        r.errors = attribute(187).or_else(|| attribute(198));
        for a in t.iter().filter(|a| a["when_failed"] == "now") {
            r.bad.push(format!("{} is under its limit", a["name"].as_str().unwrap_or("One of its counters").replace(['_', '-'], " ")));
        }
        if table.is_some() && [r.replaced, r.waiting, r.errors].iter().all(Option::is_none) {
            r.counted = false;
            r.silent = Some("None of its counters is one that we know how to read".into());
        }
    }
    if sas {
        let wrong = |k: &str| v["scsi_error_counter_log"][k]["total_uncorrected_errors"].as_u64();
        r.errors = [wrong("read"), wrong("write")].into_iter().flatten().reduce(|a, b| a.saturating_add(b));
        r.counted = r.errors.is_some();
        r.replaced = v["scsi_grown_defect_list"].as_u64();
    }
    let life = v["ata_device_statistics"]["pages"].as_array().into_iter().flatten().flat_map(|p| p["table"].as_array().into_iter().flatten()).find(|s| s["name"] == "Percentage Used Endurance Indicator").and_then(|s| s["value"].as_u64());
    r.used = life.or(v["endurance_used"]["current_percent"].as_u64()).or(v["scsi_percentage_used_endurance_indicator"].as_u64());
    r.weigh()
}

pub const ASLEEP: &str = "It is asleep, and it is not woken up only to look at it";

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn page(warning: u8, set: &[(usize, u64)]) -> Vec<u8> {
        let mut p = vec![0; 512];
        p[0] = warning;
        p[1..3].copy_from_slice(&313u16.to_le_bytes());
        (p[3], p[4], p[5]) = (100, 10, 3);
        for (at, n) in [(48, 2000), (112, 5), (128, 8760)].iter().chain(set) {
            p[*at..*at + 8].copy_from_slice(&n.to_le_bytes());
        }
        p
    }

    #[test]
    fn an_nvme_drive_tells_how_it_is() {
        let r = nvme(&page(0, &[]));
        assert_eq!((r.health(), r.celsius, r.hours, r.used, r.written), (Health::Good, Some(40), Some(8760), Some(3), Some(1_024_000_000)));
        assert!(r.why().is_empty() && r.notes.is_empty());
        for (bits, health) in [(1, Health::Failing), (0b10, Health::Worn), (0b100, Health::Failing), (0b1000, Health::Failing), (0b10000, Health::Failing)] {
            let r = nvme(&page(bits, &[]));
            assert!(r.health() == health && !r.why().is_empty(), "{bits:b}");
        }
        assert_eq!(nvme(&page(0, &[(160, 2)])).why(), ["2 errors that it could not correct"]);
        let mut old = page(0, &[(144, 7)]);
        old[5] = 104;
        let r = nvme(&old);
        assert_eq!((r.health(), r.why(), r.notes.as_slice()), (Health::Worn, vec!["It has used 104% of the writes that its maker gives it".into()], &["It lost its power without notice 7 times".into()][..]));
    }

    #[test]
    fn what_was_not_read_is_never_good() {
        for r in [Report::default(), nvme(&[0; 512]), nvme(&page(0, &[])[..100]), smartctl(&json!({})), smartctl(&Value::Null), smartctl(&json!({ "smartctl": { "exit_status": 0 } })),
            smartctl(&json!({ "smartctl": { "exit_status": 0 }, "smart_status": { "passed": true } })),
            smartctl(&json!({ "smartctl": { "exit_status": 0 }, "smart_status": { "passed": true }, "ata_smart_attributes": { "table": [] } })),
            smartctl(&json!({ "smartctl": { "exit_status": 0 }, "smart_status": { "passed": true }, "ata_smart_attributes": { "table": [{ "id": 9, "raw": { "string": "12" } }] } })),
            smartctl(&json!({ "smartctl": { "exit_status": 4 }, "ata_smart_attributes": { "table": [{ "id": 5, "raw": { "string": "0" } }] } })),
            smartctl(&json!({ "smartctl": { "exit_status": 0 }, "smart_status": { "passed": true }, "scsi_error_counter_log": {} }))] {
            assert_eq!(r.health(), Health::Unknown, "{r:?}");
            assert_eq!(r.why().len(), 1, "it says why: {r:?}");
        }
    }

    fn ata(passed: bool, raws: &[(u64, &str)]) -> Value {
        let table: Vec<Value> = raws.iter().map(|(id, raw)| json!({ "id": id, "name": "Some_Counter", "value": 100, "thresh": 10, "when_failed": "", "raw": { "value": 0, "string": raw } })).collect();
        json!({ "smartctl": { "exit_status": 0 }, "smart_support": { "available": true, "enabled": true }, "smart_status": { "passed": passed },
            "ata_smart_attributes": { "table": table }, "temperature": { "current": 34 }, "power_on_time": { "hours": 41000 } })
    }

    #[test]
    fn a_sata_drive_tells_how_it_is() {
        let good = [(5, "0"), (187, "0"), (197, "0"), (198, "0")];
        let r = smartctl(&ata(true, &good));
        assert_eq!((r.health(), r.celsius, r.hours, r.replaced), (Health::Good, Some(34), Some(41000), Some(0)));
        // Its own check passes until very late: a sector that cannot be read counts before.
        let r = smartctl(&ata(true, &[(5, "8"), (197, "1 (Min/Max 0/3)"), (198, "0")]));
        assert_eq!((r.health(), r.why(), r.notes.len()), (Health::Worn, vec!["1 sector cannot be read".into()], 1));
        assert_eq!(smartctl(&ata(true, &[(5, "8"), (197, "0")])).health(), Health::Good);
        assert_eq!(smartctl(&ata(true, &[(5, "900"), (197, "0")])).health(), Health::Worn);
        let r = smartctl(&ata(false, &good));
        assert_eq!((r.health(), r.why()), (Health::Failing, vec!["The drive itself says that it is failing".into()]));
        let mut v = ata(true, &good);
        v["ata_smart_attributes"]["table"][0]["when_failed"] = json!("now");
        assert_eq!((smartctl(&v).health(), smartctl(&v).why()), (Health::Failing, vec!["Some Counter is under its limit".into()]));
        let mut v = ata(true, &good);
        v["ata_device_statistics"] = json!({ "pages": [{ "table": [{ "name": "Percentage Used Endurance Indicator", "value": 95 }] }] });
        assert_eq!((smartctl(&v).health(), smartctl(&v).used), (Health::Worn, Some(95)));
    }

    #[test]
    fn a_sas_drive_tells_how_it_is() {
        let sas = |wrong: u64| smartctl(&json!({ "smartctl": { "exit_status": 0 }, "smart_status": { "passed": true }, "scsi_grown_defect_list": 0,
            "scsi_error_counter_log": { "read": { "total_uncorrected_errors": wrong }, "write": { "total_uncorrected_errors": 0 } } }));
        assert_eq!((sas(0).health(), sas(3).health(), sas(3).errors), (Health::Good, Health::Worn, Some(3)));
    }

    #[test]
    fn it_says_why_it_is_not_known() {
        let v = |more: Value| { let mut v = json!({ "smartctl": { "exit_status": 0 } }); v.as_object_mut().unwrap().extend(more.as_object().unwrap().clone()); smartctl(&v).why()[0].clone() };
        assert!(v(json!({ "smartctl": { "exit_status": 2, "messages": [{ "string": "Device is in STANDBY mode, exit(2)" }] } })).contains("asleep"));
        assert!(v(json!({ "smartctl": { "exit_status": 2, "messages": [{ "string": "open device failed" }] } })).ends_with("open device failed"));
        assert!(v(json!({ "smart_support": { "available": false } })).contains("RAID"));
        assert!(v(json!({ "smart_support": { "available": true, "enabled": false } })).contains("turned off"));
    }
}
