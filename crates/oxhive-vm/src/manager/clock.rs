//! The clock of the computer that a system sees when it starts. Windows keeps it in the time of its zone and the others
//! in UTC. How far each one keeps it from UTC is remembered with the machine, and it finds it so at its next start.
//!
//! Only that is remembered and not the zone, as in a real computer. When the hour changes with the machine off nobody
//! moves its clock: Windows knows with which difference it left it, and moves it itself when it starts.

use super::*;
use crate::model::System;
use jiff::{SignedDuration, Timestamp, civil::DateTime, tz::TimeZone};

/// How often it is looked at.
pub(super) const EVERY: Duration = Duration::from_secs(60);
/// Zones differ in quarters of an hour, and a clock that is not set by anybody drifts a little.
const QUARTER: i64 = 15 * 60;
const DRIFT: i64 = 120;

/// The zone in which a clock is kept, in seconds from UTC. Nothing if it is only wrong.
fn zone_of(clock: i64, now: i64) -> Option<i64> {
    let ahead = clock.checked_sub(now)?;
    let zone = ahead.checked_add(QUARTER / 2)?.div_euclid(QUARTER) * QUARTER;
    ((-12 * 3600..=14 * 3600).contains(&zone) && (ahead - zone).abs() <= DRIFT).then_some(zone)
}

/// What `rtc-time` answers, as if it were UTC.
fn read(v: &Value) -> Option<i64> {
    let n = |k: &str| v[k].as_i64();
    let small = |k: &str, more: i64| i8::try_from(n(k)?.checked_add(more)?).ok();
    let year = i16::try_from(n("tm_year")?.checked_add(1900)?).ok()?;
    let at = DateTime::new(year, small("tm_mon", 1)?, small("tm_mday", 0)?, small("tm_hour", 0)?, small("tm_min", 0)?, small("tm_sec", 0)?, 0).ok()?;
    Some(TimeZone::UTC.to_timestamp(at).ok()?.as_second())
}

/// Whether it has the hour of its place and not UTC, before it says it: Windows, and older ones of the same kind.
fn keeps_local(vm: &Vm) -> bool {
    vm.settings.system == System::Windows || vm.settings.os.as_deref().and_then(crate::systems::find).is_some_and(crate::systems::Recommended::local_clock)
}

/// The value of `-rtc`, if it is not UTC.
pub(super) fn option(vm: &Vm) -> Option<String> {
    // It comes from files and from other nodes.
    match vm.clock.map(i64::from).filter(|z| zone_of(*z, 0) == Some(*z)) {
        Some(0) => None,
        Some(zone) => {
            let at = Timestamp::now().checked_add(SignedDuration::from_secs(zone)).ok()?;
            Some(format!("base={}", at.strftime("%Y-%m-%dT%H:%M:%S")))
        }
        // It has not said it yet: the zone of the node is the most likely one.
        None => keeps_local(vm).then(|| "base=localtime".into()),
    }
}

impl Manager {
    /// Remembers in which zone a machine that runs keeps it.
    pub(super) async fn follow_zone(&self, e: &Entry, c: &mut crate::qmp::Connection, at: &Endpoint) {
        // Machines for ARM do not tell it.
        let Ok(v) = c.execute(at, "qom-get", Some(json!({ "path": "/machine", "property": "rtc-time" }))).await else { return };
        if let Some(zone) = read(&v).and_then(|t| zone_of(t, Timestamp::now().as_second())) {
            self.note_clock(e, zone as i32);
        }
    }

    fn note_clock(&self, e: &Entry, zone: i32) {
        // Somebody is changing it: in the next look.
        let Ok(_op) = e.op.try_lock() else { return };
        let vm = e.vm();
        // Most of them are in UTC, and nothing has to be remembered of those.
        let before = vm.clock.or((!keeps_local(&vm)).then_some(0));
        if before == Some(zone) || !self.is_current(e) || e.require_here().is_err() {
            return;
        }
        if let Err(err) = self.save(e, Vm { clock: Some(zone), ..vm }) {
            eprintln!("The zone of the clock of machine {} cannot be kept: {}", e.vm().id, err.message);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::backup::tests::Lab;
    use super::*;
    use crate::model::Settings;

    #[test]
    fn the_zone_of_a_clock_is_told_from_a_wrong_clock() {
        let now = 1_800_000_000;
        for (ahead, zone) in [(0, Some(0)), (-8 * 3600 + 2, Some(-8 * 3600)), (20_700 - 90, Some(20_700)), (14 * 3600, Some(14 * 3600)), (400, None), (-3 * 86_400, None), (15 * 3600, None)] {
            assert_eq!(zone_of(now + ahead, now), zone, "{ahead}");
        }
        assert_eq!(zone_of(i64::MAX, -1), None);
        let v = |mon: i64| json!({ "tm_year": 127, "tm_mon": mon, "tm_mday": 15, "tm_hour": 8, "tm_min": 0, "tm_sec": 5 });
        assert_eq!(read(&v(0)), Some(now + 5));
        assert!(read(&v(12)).is_none() && read(&v(i64::MAX)).is_none() && read(&Value::Null).is_none());
    }

    #[tokio::test]
    async fn a_system_finds_its_clock_as_it_left_it() {
        let lab = Lab::new().await;
        let e = lab.0.entry(100).unwrap();
        assert_eq!(option(&e.vm()), None);
        lab.0.note_clock(&e, 0);
        assert_eq!(e.vm().clock, None);
        lab.0.save(&e, Vm { settings: Settings { system: System::Windows, ..e.vm().settings }, ..e.vm() }).unwrap();
        assert_eq!(option(&e.vm()).as_deref(), Some("base=localtime"));
        let turn = e.op.lock().await;
        lab.0.note_clock(&e, -28_800);
        assert_eq!(e.vm().clock, None);
        drop(turn);
        lab.0.note_clock(&e, -28_800);
        let ahead = |vm: &Vm| {
            let at: DateTime = option(vm).unwrap().strip_prefix("base=").unwrap().parse().unwrap();
            TimeZone::UTC.to_timestamp(at).unwrap().as_second() - Timestamp::now().as_second()
        };
        assert!((-28_802..=-28_800).contains(&ahead(&e.vm())));
        // It goes with a backup, and with what is made from it.
        lab.0.backup(100, false).await.unwrap();
        let backup = lab.newest().await["id"].as_str().unwrap().to_string();
        let other = lab.0.restore_backup(backup, None, false, vec![]).await.unwrap();
        assert_eq!(lab.0.entry(other).unwrap().vm().clock, Some(-28_800));
        // QEMU takes it, and says it back.
        lab.0.start(100).await.unwrap();
        lab.0.save(&e, Vm { clock: None, ..e.vm() }).unwrap();
        let at = e.runtime().unwrap().qmp;
        lab.0.follow_zone(&e, &mut *e.qmp.lock().await, &at).await;
        assert_eq!(e.vm().clock, Some(-28_800));
        lab.0.stop(100).await.unwrap();
        // One that keeps it in UTC is not taken for the others of its kind, and nothing strange is believed.
        assert_eq!(option(&Vm { clock: Some(0), ..e.vm() }), None);
        assert_eq!(option(&Vm { clock: Some(17), ..e.vm() }).as_deref(), Some("base=localtime"));
    }

    /// The look at all the others waits for it.
    #[tokio::test]
    async fn a_qemu_that_does_not_answer_is_not_asked_its_clock() {
        let lab = Lab::new().await;
        let (m, e) = (&lab.0, lab.0.entry(100).unwrap());
        m.start(100).await.unwrap();
        let pid = e.runtime().unwrap().pid.to_string();
        let tell = |what: &str| assert!(std::process::Command::new("kill").args([what, &pid]).status().unwrap().success());
        *e.clock.lock().unwrap() = None;
        tell("-STOP");
        let began = Instant::now();
        m.refresh(&e).await;
        let (took, status) = (began.elapsed(), e.runtime().unwrap().status);
        tell("-CONT");
        assert_eq!(status, "unknown");
        assert!(took < Duration::from_secs(30), "{took:?}");
        assert!(e.clock.lock().unwrap().is_none(), "it is asked when it answers");
        m.refresh(&e).await;
        assert!(e.runtime().unwrap().status == "running" && e.clock.lock().unwrap().is_some());
        lab.end().await;
    }
}
