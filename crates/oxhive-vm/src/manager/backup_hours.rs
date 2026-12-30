//! At which hours the automatic backups begin.
//!
//! With only `from`, that hour is the first turn of each day and the others are counted from it.
//! With `until` too, none begins outside of that stretch, except the ones that this node missed
//! because it was off when it ended. Turns are never saved up: whoever missed ten makes one.
//!
//! It is written beside the general policy, because an earlier version refuses a policy with a
//! field that it does not know, and would go on with none.

use super::*;
use crate::calendar::{Days, Hour, Plan, Zone};
use crate::tasks::now;
use std::collections::HashMap;

const FILE: &str = "backup-hours.json";
const TURNS: &str = "backup-turns.json";
const HOUR: u64 = 3600;
const DAY: u64 = 24 * HOUR;
/// Whoever looks does it each minute. After more than this without looking, the node was off or asleep.
const AWAY: u64 = 300;

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Missed {
    /// As soon as the node is back, whatever hour it is.
    #[default]
    Now,
    /// In the next turn.
    Wait,
}

/// As somebody asks for them. Without `from`, at any hour.
#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BackupHours {
    /// By the clock of the node, as `22:00`; null for any hour.
    #[serde(default)]
    pub from: Option<Hour>,
    /// None begins from this hour on; null for no end.
    #[serde(default)]
    pub until: Option<Hour>,
    /// What is done with the ones that this node missed because it was off.
    #[serde(default)]
    pub missed: Missed,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
struct Hours {
    from: Hour,
    #[serde(default)]
    until: Option<Hour>,
    #[serde(default)]
    missed: Missed,
    /// When somebody asked for them. The turns before that were nobody's.
    #[serde(default)]
    since: u64,
}

/// What is remembered of the turns. Losing it only makes a first backup wait for the next one.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Turns {
    /// End of the last stretch that this node saw end.
    closed: u64,
    /// The last turn at whose hour this node was on.
    attended: u64,
    /// Since when each one without any good backup is known.
    first: BTreeMap<u32, u64>,
    /// Seconds that the last automatic one of each took.
    took: BTreeMap<u32, u64>,
    short: Option<Short>,
    /// By the clock of which place all this was counted.
    zone: String,
}

/// The last stretch ended before everybody had a turn.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
struct Short {
    ended: u64,
    machines: Vec<u32>,
}

/// What is only true while this server lives.
#[derive(Default)]
pub(super) struct Clock {
    /// Since when it has been looking without a gap, and the last time that it looked.
    up: Mutex<(u64, u64)>,
    /// When the last automatic one of each began.
    began: Mutex<HashMap<u32, u64>>,
    file: Mutex<()>,
}

/// Those whose last good backup is of before this need another one now.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Owed {
    before: u64,
    /// Also those that never had one, although nobody knew them then.
    new_ones: bool,
}

/// A stretch: its first moment and the one when nothing begins any more.
type Stretch = (u64, u64);

fn each_day(h: Hour) -> Plan {
    Plan::Weekly(Days::try_from((1..=7).collect::<std::collections::BTreeSet<i8>>()).expect("the seven days"), h)
}

/// A period of a day or more is of whole days, so that the hour never moves.
fn days(every_hours: u32) -> Option<u32> {
    (every_hours >= 24).then_some(every_hours / 24)
}

impl Hours {
    /// Seconds that the stretch has on a day like any other.
    fn length(&self) -> Option<u64> {
        let u = self.until?;
        Some(u64::from((1440 + u.minutes() - self.from.minutes()) % 1440) * 60)
    }

    fn begins(&self, z: &Zone, t: u64) -> Option<u64> {
        each_day(self.from).last(z, t).map(|m| m.at)
    }

    /// The one that began last.
    fn stretch(&self, z: &Zone, t: u64) -> Option<Stretch> {
        let (from, length) = (self.begins(z, t)?, self.length()?);
        let end = each_day(self.until?).next(z, from)?.at;
        // On the night when the clock jumps over both hours they are the same moment, and the next one
        // would be of tomorrow.
        Some((from, if end > from + length + 3 * HOUR { from + length } else { end }))
    }

    /// The last turn at that moment. With a period under a day there are several from each `from` on.
    fn turn(&self, z: &Zone, t: u64, every_hours: u32) -> Option<u64> {
        let from = self.begins(z, t)?;
        let step = u64::from(every_hours) * HOUR;
        Some(if days(every_hours).is_some() { from } else { from + (t - from) / step * step })
    }

    /// Of a period of several days, the turn from which a backup is still of this period.
    fn period(&self, z: &Zone, turn: u64, every_hours: u32) -> Option<u64> {
        (1..days(every_hours).unwrap_or(1)).try_fold(turn, |t, _| self.begins(z, t - 1))
    }

    /// Who needs a backup now. `up`: since when this node has been on.
    fn owed(&self, z: &Zone, t: u64, every_hours: u32, up: u64, turns: &Turns) -> Option<Owed> {
        if self.until.is_some() {
            let (from, end) = self.stretch(z, t)?;
            if t < end {
                return Some(Owed { before: self.period(z, self.turn(z, t, every_hours)?, every_hours)?, new_ones: true });
            }
            // Nobody was here when it ended, and nobody has made up for it yet.
            let missed = end > self.since && turns.closed < end && up >= end;
            return (missed && self.missed == Missed::Now).then_some(Owed { before: self.period(z, from, every_hours)?, new_ones: false });
        }
        let turn = self.turn(z, t, every_hours)?;
        // One of before somebody asked for this hour is not of anybody.
        let ours = turn >= self.since && (self.missed == Missed::Now || turns.attended >= turn || up <= turn + AWAY);
        ours.then_some(Owed { before: self.period(z, turn, every_hours)?, new_ones: false })
    }

    /// The longest that a machine can go without a backup, if each one has its turn: what may be lost.
    fn longest(&self, every_hours: u32) -> u64 {
        let step = u64::from(every_hours) * HOUR;
        match (days(every_hours), self.length()) {
            // One night at the beginning and the next one at the end.
            (Some(d), length) => u64::from(d) * DAY + length.unwrap_or(0),
            (None, None) => step,
            // From the last turn of a stretch until the next one begins.
            (None, Some(length)) => (DAY - (length - 1) / step * step).max(step),
        }
    }

    fn next(&self, z: &Zone, t: u64) -> Option<u64> {
        each_day(self.from).next(z, t).map(|m| m.at)
    }
}

/// The name of the zone of this node, from the link that every system with it has.
#[cfg(unix)]
pub fn zone_name() -> std::result::Result<String, String> {
    let link = Path::new("/etc/localtime");
    // Without it the clock of the system is UTC.
    if link.symlink_metadata().is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound) {
        return Ok("UTC".into());
    }
    // As it is written first: the folder may be a link to another one.
    let written = std::fs::read_link(link).ok().into_iter().chain(std::fs::canonicalize(link).ok());
    let of = |p: PathBuf| p.to_str().and_then(|s| s.split_once("zoneinfo/")).map(|(_, n)| n.trim_start_matches("posix/").to_owned());
    let known = |n: &String| Zone::named(n).is_ok();
    let file = || std::fs::read_to_string("/etc/timezone").ok().map(|s| s.trim().to_owned());
    let found = written.filter_map(of).chain(file()).map(|n| if n == "Etc/UTC" { "UTC".into() } else { n }).find(known);
    found.ok_or_else(|| "This node does not say what its time zone is, or does not have the list of zones (package tzdata)".into())
}

#[cfg(not(unix))]
pub fn zone_name() -> std::result::Result<String, String> {
    Ok("UTC".into())
}

fn zone() -> std::result::Result<(String, Zone), String> {
    let name = zone_name()?;
    let z = Zone::named(&name)?;
    Ok((name, z))
}

/// The one with the oldest backup first.
fn oldest(mut ids: Vec<u32>, last: &HashMap<u32, u64>, first: &BTreeMap<u32, u64>) -> Vec<u32> {
    ids.sort_by_key(|id| (last.get(id).or_else(|| first.get(id)).copied().unwrap_or(0), *id));
    ids
}

impl Manager {
    fn backup_hours(&self) -> Option<Hours> {
        serde_json::from_slice(&std::fs::read(self.data.join(FILE)).ok()?).ok()
    }

    /// Without when they were asked for, which nobody chooses.
    pub(super) fn asked_hours(&self) -> Option<(Hour, Option<Hour>, Missed)> {
        self.backup_hours().map(|h| (h.from, h.until, h.missed))
    }

    pub fn set_backup_hours(&self, h: BackupHours) -> Result<()> {
        self.set_backup_hours_at(h, now())
    }

    fn set_backup_hours_at(&self, h: BackupHours, t: u64) -> Result<()> {
        self.check_hours(h)?;
        let Some(mut h) = self.checked_hours(h)? else {
            return match std::fs::remove_file(self.data.join(FILE)) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
                _ => Ok(self.change_turns(|t| t.short = None)?),
            };
        };
        h.since = t;
        // Saving the same again does not take away the turn of today.
        if let Some(was) = self.backup_hours().filter(|w| (w.from, w.until) == (h.from, h.until)) {
            if was.missed == h.missed {
                return Ok(());
            }
            h.since = was.since;
        }
        write_atomic(&self.data.join(FILE), &serde_json::to_vec_pretty(&h)?)?;
        Ok(self.change_turns(|t| t.short = None)?)
    }

    /// Hours that could not be followed are not accepted.
    pub(super) fn check_hours(&self, h: BackupHours) -> Result<()> {
        if self.checked_hours(h)?.is_some() {
            zone().map_err(Error::conflict)?;
        }
        Ok(())
    }

    fn checked_hours(&self, h: BackupHours) -> Result<Option<Hours>> {
        match (h.from, h.until) {
            (None, None) => Ok(None),
            (None, Some(_)) => Err(Error::bad("Say from which hour the backups begin")),
            (Some(f), Some(u)) if f == u => Err(Error::bad("A stretch has to begin and end at different hours")),
            (Some(from), until) => Ok(Some(Hours { from, until, missed: h.missed, since: now() })),
        }
    }

    fn turns(&self) -> Turns {
        std::fs::read(self.data.join(TURNS)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }

    fn change_turns(&self, change: impl FnOnce(&mut Turns)) -> anyhow::Result<()> {
        let _one = self.clock.file.lock().unwrap();
        let before = self.turns();
        let mut t = before.clone();
        change(&mut t);
        if t == before { Ok(()) } else { write_atomic(&self.data.join(TURNS), &serde_json::to_vec(&t)?) }
    }

    /// Whoever makes the backups is here. `busy`: it was making one since the last time.
    pub(super) fn on_watch(&self, t: u64, busy: bool) {
        let mut up = self.clock.up.lock().unwrap();
        if up.1 == 0 || (!busy && t.saturating_sub(up.1) > AWAY) {
            up.0 = t;
        }
        up.1 = t;
    }

    pub(super) fn turn_begins(&self, id: u32) {
        self.clock.began.lock().unwrap().insert(id, now());
    }

    pub(super) fn turn_took(&self, id: u32, seconds: u64) {
        if let Err(e) = self.change_turns(|t| _ = t.took.insert(id, seconds.max(1))) {
            eprintln!("How long the backup of machine {id} took could not be written: {e:#}");
        }
    }

    /// Of all of these, the ones that need a backup now, the one with the oldest first. `last` has the
    /// moment of the last good one of each.
    pub(super) fn whose_turn(&self, all: &[u32], last: &HashMap<u32, u64>, every_hours: u32, t: u64) -> Vec<u32> {
        let by_age = || {
            let old = |id: &u32| last.get(id).is_none_or(|l| t.saturating_sub(*l) >= u64::from(every_hours) * HOUR);
            oldest(all.iter().copied().filter(old).collect(), last, &BTreeMap::new())
        };
        let Some(h) = self.backup_hours() else { return by_age() };
        // At a bad hour is better than never. The page and the alerts say it.
        let Ok((name, z)) = zone() else { return by_age() };
        self.whose_turn_by(&h, &name, &z, all, last, every_hours, t)
    }

    /// By the clock of that place.
    #[allow(clippy::too_many_arguments)]
    fn whose_turn_by(&self, h: &Hours, name: &str, z: &Zone, all: &[u32], last: &HashMap<u32, u64>, every_hours: u32, t: u64) -> Vec<u32> {
        let oldest_first = |ids, first: &BTreeMap<u32, u64>| oldest(ids, last, first);
        let up = self.clock.up.lock().unwrap().0;
        let mut turns = self.turns();
        let was = turns.clone();
        turns.first.retain(|id, _| all.contains(id) && !last.contains_key(id));
        for id in all.iter().filter(|id| !last.contains_key(id)) {
            turns.first.entry(*id).or_insert(t);
        }
        turns.took.retain(|id, _| all.contains(id));
        if turns.zone != name {
            // Somebody changed the time zone. A stretch that by the new clock ended before was nobody's: those that it left are not told, and none is made for it.
            if !turns.zone.is_empty()
                && let Some((_, end)) = h.stretch(z, t)
                && t >= end && up < end
            {
                turns.closed = turns.closed.max(end);
            }
            turns.zone = name.into();
        }
        let of = |id: &u32, first: &BTreeMap<u32, u64>| last.get(id).or_else(|| first.get(id)).copied().unwrap_or(t);
        if let Some((from, end)) = h.stretch(z, t)
            && t >= end && up < end && turns.closed < end && end > h.since
        {
            // It has just ended, with this node on: those that had no turn are first in the next one.
            let began = self.clock.began.lock().unwrap();
            let before = h.period(z, from, every_hours).unwrap_or(from);
            let left: Vec<u32> = all.iter().copied().filter(|id| of(id, &turns.first) < before && began.get(id).is_none_or(|b| *b < from)).collect();
            (turns.closed, turns.short) = (end, (!left.is_empty()).then_some(Short { ended: end, machines: left }));
        }
        if h.until.is_none()
            && let Some(turn) = h.turn(z, t, every_hours)
            && up <= turn + AWAY
        {
            turns.attended = turns.attended.max(turn);
        }
        let owed = h.owed(z, t, every_hours, up, &turns);
        let ids = owed.map_or(vec![], |o| all.iter().copied().filter(|id| of(id, &turns.first) < o.before || (o.new_ones && !last.contains_key(id))).collect());
        let ids = oldest_first(ids, &turns.first);
        if turns != was
            && let Err(e) = self.change_turns(|now| {
                let mut took = std::mem::take(&mut now.took);
                took.retain(|id, _| all.contains(id));
                *now = Turns { took, ..turns };
            })
        {
            eprintln!("What happened in the hours of the backups could not be written: {e:#}");
        }
        ids
    }

    /// When nothing begins any more, if this is a moment of a stretch.
    pub(super) fn stretch_ends(&self, t: u64) -> Option<u64> {
        let (h, (_, z)) = (self.backup_hours()?, zone().ok()?);
        h.stretch(&z, t).map(|s| s.1).filter(|end| t < *end)
    }

    /// Seconds for one backup of each, by how long the last ones took. Those that nobody has seen count
    /// as the others do. None if none has been seen.
    fn all_take(&self, turns: &Turns) -> Option<u64> {
        let known: Vec<u64> = turns.took.values().copied().collect();
        let (n, sum) = (known.len() as u64, known.iter().sum::<u64>());
        let here = self.entries().iter().filter(|e| !e.vm().disks.is_empty()).count() + self.box_identities().len();
        (n > 0).then(|| sum + (here as u64).saturating_sub(n) * (sum / n))
    }

    /// Hours at most between two backups of a machine, for whoever has to say that one is late.
    pub fn longest_wait(&self) -> Option<u32> {
        let every = self.backup_policy().every_hours?;
        let hours = self.backup_hours().filter(|_| zone().is_ok()).map_or(u64::from(every), |h| h.longest(every).div_ceil(HOUR));
        Some(hours as u32)
    }

    fn hours_text(&self, h: Hours, every_hours: u32) -> Value {
        let (z, turns) = (zone(), self.turns());
        let t = now();
        let next = z.as_ref().ok().and_then(|(_, z)| h.next(z, t).map(|at| (at, z.words(at))));
        json!({
            "from": h.from, "until": h.until, "missed": h.missed, "stretch": h.length(), "longest_wait_hours": h.longest(every_hours).div_ceil(HOUR), "needs": self.all_take(&turns),
            "zone": z.as_ref().ok().map(|z| &z.0), "error": z.as_ref().err(), "next": next.as_ref().map(|n| &n.1), "next_at": next.as_ref().map(|n| n.0),
        })
    }

    /// For the page. Null while they begin at any hour.
    pub fn hours_view(&self) -> Value {
        let Some(h) = self.backup_hours() else { return Value::Null };
        let mut v = self.hours_text(h, self.backup_policy().every_hours.unwrap_or(24));
        v["short"] = json!(self.turns().short.map(|s| json!({ "ended": s.ended, "machines": s.machines })));
        v
    }

    /// What those hours mean, before anybody saves them.
    pub fn preview_hours(&self, h: BackupHours, every_hours: u32) -> Result<Value> {
        if !(1..=8760).contains(&every_hours) {
            return Err(Error::bad("Backups run every 1 to 8760 hours"));
        }
        Ok(self.checked_hours(h)?.map_or(Value::Null, |h| self.hours_text(h, every_hours)))
    }

    pub(super) fn hours_notices(&self) -> Vec<Value> {
        let (Some(h), true) = (self.backup_hours(), self.backup_policy().every_hours.is_some()) else { return vec![] };
        let mut out = vec![];
        if let Err(e) = zone() {
            out.push(json!({ "subject": "hours", "title": "The automatic backups begin at any hour", "detail": format!("{e}, so their hours cannot be followed.") }));
        }
        let turns = self.turns();
        if let (Some(s), Some(until), Some(length)) = (&turns.short, h.until, h.length()) {
            let n = s.machines.len();
            let needs = self.all_take(&turns).map_or(String::new(), |t| format!(" By how long the last ones took, one of each takes about {}.", lasting(t)));
            let title = format!("{} had no turn in the last stretch: it is too short", if n == 1 { "1 machine".into() } else { format!("{n} machines") });
            out.push(json!({ "subject": "short", "title": title, "detail": format!("Backups begin from {} to {until}, which is {}.{needs} Those that had no turn go first in the next one.", h.from, lasting(length)) }));
        }
        out
    }
}

/// "8 hours", "2 hours and 30 minutes".
fn lasting(seconds: u64) -> String {
    let minutes = seconds.div_ceil(60);
    let say = |n: u64, what: &str| format!("{n} {what}{}", if n == 1 { "" } else { "s" });
    match (minutes / 60, minutes % 60) {
        (0, m) => say(m, "minute"),
        (h, 0) => say(h, "hour"),
        (h, m) => format!("{} and {}", say(h, "hour"), say(m, "minute")),
    }
}

#[cfg(test)]
mod tests {
    use super::super::backup::tests::Lab;
    use super::*;

    fn at(s: &str) -> u64 {
        s.parse::<jiff::Timestamp>().unwrap().as_second() as u64
    }

    fn hour(s: &str) -> Hour {
        s.to_string().try_into().unwrap()
    }

    fn hours(from: &str, until: Option<&str>, missed: Missed) -> Hours {
        Hours { from: hour(from), until: until.map(hour), missed, since: 0 }
    }

    fn named(z: &str) -> Zone {
        Zone::named(z).unwrap_or_else(|e| panic!("these tests need tzdata: {e}"))
    }

    /// A node that is always on, with one machine whose backup takes no time: when each one begins.
    fn made(h: &Hours, z: &Zone, every: u32, from: &str, to: &str) -> Vec<String> {
        let (mut last, mut out) = (at(from), vec![]);
        for t in (at(from)..at(to)).step_by(60) {
            if h.owed(z, t, every, 0, &Turns { closed: u64::MAX, attended: u64::MAX, ..Default::default() }).is_some_and(|o| last < o.before) {
                last = t;
                out.push(jiff::Timestamp::from_second(t as i64).unwrap().to_string());
            }
        }
        out
    }

    /// The clock changes, and the hour on the wall stays: in both changes of Madrid, in the other half
    /// of the world, and where the change is of half an hour.
    #[test]
    fn the_hour_survives_the_change_of_the_clock() {
        let night = hours("22:00", Some("06:00"), Missed::Now);
        for (zone, from, to, want) in [
            // Spring and autumn: 22:00 is 21:00Z in winter and 20:00Z in summer.
            ("Europe/Madrid", "2027-03-27T12:00:00Z", "2027-03-29T12:00:00Z", ["2027-03-27T21:00:00Z", "2027-03-28T20:00:00Z"]),
            ("Europe/Madrid", "2027-10-30T12:00:00Z", "2027-11-01T12:00:00Z", ["2027-10-30T20:00:00Z", "2027-10-31T21:00:00Z"]),
            // In Santiago it is the other way round.
            ("America/Santiago", "2027-04-03T12:00:00Z", "2027-04-05T12:00:00Z", ["2027-04-04T01:00:00Z", "2027-04-05T02:00:00Z"]),
            ("America/Santiago", "2027-09-04T12:00:00Z", "2027-09-06T12:00:00Z", ["2027-09-05T02:00:00Z", "2027-09-06T01:00:00Z"]),
            // Half an hour: from +11:00 to +10:30 and back.
            ("Australia/Lord_Howe", "2027-04-03T03:00:00Z", "2027-04-05T03:00:00Z", ["2027-04-03T11:00:00Z", "2027-04-04T11:30:00Z"]),
            ("Australia/Lord_Howe", "2027-10-02T03:00:00Z", "2027-10-04T03:00:00Z", ["2027-10-02T11:30:00Z", "2027-10-03T11:00:00Z"]),
            // And one that is half an hour away from the others all year.
            ("Asia/Kolkata", "2027-06-01T00:00:00Z", "2027-06-03T00:00:00Z", ["2027-06-01T16:30:00Z", "2027-06-02T16:30:00Z"]),
        ] {
            let z = named(zone);
            assert_eq!(made(&night, &z, 24, from, to), want, "{zone}");
            assert_eq!(made(&hours("22:00", None, Missed::Now), &z, 24, from, to), want, "{zone}, without an end");
        }
        // An hour that does not exist that night, and one that happens twice: once each.
        let z = named("Europe/Madrid");
        let early = hours("02:30", Some("05:00"), Missed::Now);
        assert_eq!(made(&early, &z, 24, "2027-03-27T12:00:00Z", "2027-03-28T12:00:00Z"), ["2027-03-28T01:00:00Z"]);
        assert_eq!(made(&early, &z, 24, "2027-10-30T12:00:00Z", "2027-10-31T12:00:00Z"), ["2027-10-31T00:30:00Z"]);
        // Both hours are jumped over: its night is not lost, and does not last until the next one.
        let both = hours("02:10", Some("02:50"), Missed::Now);
        assert_eq!(both.stretch(&z, at("2027-03-28T10:00:00Z")).unwrap(), (at("2027-03-28T01:00:00Z"), at("2027-03-28T01:40:00Z")));
        // Each length of the night, by the clock on the wall.
        for (t, length) in [("2027-03-28T05:00:00Z", 7), ("2027-10-31T06:00:00Z", 9), ("2027-06-01T05:00:00Z", 8)] {
            let (from, end) = night.stretch(&z, at(t)).unwrap();
            assert_eq!((end - from) / HOUR, length, "{t}");
        }
    }

    #[test]
    fn turns_are_counted_from_the_hour() {
        let z = named("UTC");
        let (a, b) = ("2027-06-01T12:00:00Z", "2027-06-02T12:00:00Z");
        assert_eq!(made(&hours("22:00", None, Missed::Now), &z, 6, a, b), ["2027-06-01T16:00:00Z", "2027-06-01T22:00:00Z", "2027-06-02T04:00:00Z", "2027-06-02T10:00:00Z"]);
        // Only those inside of the stretch.
        assert_eq!(made(&hours("22:00", Some("06:00"), Missed::Now), &z, 6, a, b), ["2027-06-01T22:00:00Z", "2027-06-02T04:00:00Z"]);
        assert_eq!(made(&hours("22:00", Some("06:00"), Missed::Now), &z, 1, a, b).len(), 8);
        // Each week, at the same hour. It counts from the turn that the last one was of.
        let weekly = made(&hours("22:00", None, Missed::Now), &z, 168, a, "2027-06-20T12:00:00Z");
        assert_eq!(weekly, ["2027-06-07T22:00:00Z", "2027-06-14T22:00:00Z"]);
    }

    /// The figure of the form is not a guess: it is what happens to whoever has all their turns.
    #[test]
    fn says_how_much_could_be_lost() {
        let z = named("UTC");
        for (until, every, longest) in [(Some("06:00"), 1, 17), (Some("06:00"), 6, 18), (Some("06:00"), 12, 24), (Some("06:00"), 24, 32), (Some("06:00"), 168, 176), (None, 1, 1), (None, 6, 6), (None, 24, 24), (Some("22:30"), 1, 24)] {
            let h = hours("22:00", until, Missed::Now);
            assert_eq!(h.longest(every) / HOUR, longest, "{until:?} {every}");
            let all: Vec<u64> = made(&h, &z, every, "2027-06-01T21:00:00Z", "2027-07-01T21:00:00Z").iter().map(|s| at(s)).collect();
            let worst = all.windows(2).map(|w| w[1] - w[0]).max().unwrap();
            // With whole days, the one of today may begin at the start and the one of tomorrow at the end.
            assert!(worst <= h.longest(every) && worst + h.length().unwrap_or(0) >= h.longest(every), "{until:?} {every}: {worst}");
        }
        assert_eq!([lasting(8 * HOUR), lasting(9000), lasting(60), lasting(3601)], ["8 hours", "2 hours and 30 minutes", "1 minute", "1 hour and 1 minute"]);
    }

    /// A node that is always on, whose time zone somebody changes at `when`. Its machines, one after the other: which one begins, and when.
    fn moved(h: &Hours, (before, when, after): (&str, &str, &str), machines: usize, minutes: u64, from: &str, to: &str) -> Vec<String> {
        let (z, new, when, mut free) = (named(before), named(after), at(when), 0);
        let (mut last, mut out) = (vec![at(from); machines], vec![]);
        for t in (at(from)..at(to)).step_by(60) {
            let turns = Turns { closed: u64::MAX, attended: u64::MAX, ..Default::default() };
            let Some(o) = (t >= free).then(|| h.owed(if t < when { &z } else { &new }, t, 24, 0, &turns)).flatten() else { continue };
            if let Some(i) = (0..machines).filter(|i| last[*i] < o.before).min_by_key(|i| (last[*i], *i)) {
                (last[i], free) = (t, t + minutes * 60);
                out.push(format!("{i} {}", jiff::Timestamp::from_second(t as i64).unwrap().strftime("%d %H:%M")));
            }
        }
        out
    }

    /// What has begun goes on, whoever had no turn has it in the first one of the new hour, and no night is left without one.
    #[test]
    fn a_night_in_which_somebody_changes_the_time_zone() {
        let (from, to) = ("2027-06-10T12:00:00Z", "2027-06-12T12:00:00Z");
        let night = hours("22:00", Some("06:00"), Missed::Wait);
        let run = |h: &Hours, change| moved(h, change, 4, 60, from, to);
        // To the west it is 20:00 again. The last one waits for 22:00 there, and goes first. The others have another one then, sooner than a day: never later.
        assert_eq!(run(&night, ("UTC", "2027-06-11T00:30:00Z", "America/Bogota")), ["0 10 22:00", "1 10 23:00", "2 11 00:00", "3 11 03:00", "0 11 04:00", "1 11 05:00", "2 11 06:00", "3 12 03:00", "0 12 04:00", "1 12 05:00", "2 12 06:00"]);
        // To the east it is still the same night there, and it goes on without repeating any.
        assert_eq!(run(&night, ("UTC", "2027-06-10T22:30:00Z", "Asia/Kolkata")), ["0 10 22:00", "1 10 23:00", "2 11 00:00", "3 11 16:30", "0 11 17:30", "1 11 18:30", "2 11 19:30"]);

        // With only an hour. The one that already began at 22:00 has it again when it is 22:00 there: nobody goes more than a day without one.
        let one = |h: &str, change| moved(&hours(h, None, Missed::Wait), change, 1, 10, from, to);
        assert_eq!(one("22:00", ("UTC", "2027-06-10T22:30:00Z", "America/Bogota")), ["0 10 22:00", "0 11 03:00", "0 12 03:00"]);
        // It was going to be 22:00 in ten minutes, and there it is the day after: that hour does not come any more. It is made at once, and only once.
        assert_eq!(one("22:00", ("UTC", "2027-06-10T21:50:00Z", "Asia/Kolkata")), ["0 10 21:50", "0 11 16:30"]);
        // Changed before anything began, and changed for another name of the same clock.
        assert_eq!(one("22:00", ("UTC", "2027-06-10T21:50:00Z", "America/Bogota")), ["0 11 03:00", "0 12 03:00"]);
        assert_eq!(one("22:00", ("UTC", "2027-06-10T22:05:00Z", "Africa/Abidjan")), ["0 10 22:00", "0 11 22:00"]);

        // The zone is changed for one in whose night the hour happens twice, and for one where it does not exist: one each day.
        let one = |z: &str, h: &str, when, from, to| moved(&hours(h, None, Missed::Wait), ("UTC", when, z), 1, 10, from, to);
        assert_eq!(one("Europe/Madrid", "02:30", "2027-10-30T22:00:00Z", "2027-10-30T12:00:00Z", "2027-11-01T12:00:00Z"), ["0 31 00:30", "0 01 01:30"]);
        assert_eq!(one("Europe/Madrid", "02:30", "2027-03-27T22:00:00Z", "2027-03-27T12:00:00Z", "2027-03-29T12:00:00Z").len(), 2);
        // And between both 02:30 of that night.
        assert_eq!(one("Europe/Madrid", "02:30", "2027-10-31T01:00:00Z", "2027-10-30T12:00:00Z", "2027-11-01T12:00:00Z"), ["0 31 01:00", "0 01 01:30"]);
    }

    /// The stretch of before, by the clock of now, was nobody's: nobody is told that machines had no turn in it.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_new_time_zone_invents_no_night() {
        let lab = Lab::new().await;
        let m = &lab.0;
        let h = Hours { since: 1, ..hours("22:00", Some("06:00"), Missed::Now) };
        let (utc, there) = (named("UTC"), named("America/Bogota"));
        let look = |name: &str, z: &Zone, last: &HashMap<u32, u64>, t: &str| { m.on_watch(at(t), true); m.whose_turn_by(&h, name, z, &[100, 101], last, 24, at(t)) };
        let mut last: HashMap<u32, u64> = [(100, at("2027-06-09T22:05:00Z")), (101, at("2027-06-09T22:20:00Z"))].into();
        m.on_watch(at("2027-06-10T05:00:00Z"), false);
        assert!(look("UTC", &utc, &last, "2027-06-10T06:00:00Z").is_empty() && m.turns().short.is_none());
        assert_eq!(look("UTC", &utc, &last, "2027-06-10T22:00:00Z"), [100, 101]);
        last.insert(100, at("2027-06-10T22:00:00Z"));
        assert!(look("America/Bogota", &there, &last, "2027-06-11T00:30:00Z").is_empty());
        assert!(m.turns().short.is_none(), "it had none by the new clock only");
        // The server starts again: that night was not missed either.
        m.on_watch(at("2027-06-11T00:50:00Z"), false);
        assert!(look("America/Bogota", &there, &last, "2027-06-11T00:51:00Z").is_empty());
        assert_eq!(look("America/Bogota", &there, &last, "2027-06-11T03:00:00Z"), [101, 100]);
        // And a night that really was too short is told as always.
        last.insert(101, at("2027-06-11T03:00:00Z"));
        look("America/Bogota", &there, &last, "2027-06-11T11:00:00Z");
        assert_eq!(m.turns().short.map(|s| s.machines), Some(vec![100]));
    }

    /// Off for a whole stretch, or for ten: one when it comes back, or none until the next one.
    #[test]
    fn a_node_that_was_off() {
        let z = named("UTC");
        let turns = |closed: &str| Turns { closed: at(closed), ..Default::default() };
        let (came, last_seen) = (at("2027-06-11T09:00:00Z"), turns("2027-06-01T06:00:00Z"));
        let h = |missed| hours("22:00", Some("06:00"), missed);
        let owed = h(Missed::Now).owed(&z, came, 24, came, &last_seen).unwrap();
        assert_eq!(owed, Owed { before: at("2027-06-10T22:00:00Z"), new_ones: false });
        // The one that it makes is already of after that, so there is no second one.
        assert!(came >= owed.before);
        assert_eq!(h(Missed::Wait).owed(&z, came, 24, came, &last_seen), None);
        assert!(h(Missed::Wait).owed(&z, at("2027-06-11T22:00:00Z"), 24, came, &last_seen).is_some());
        // It came back when there was still some of it left.
        let late = at("2027-06-11T03:00:00Z");
        assert!(h(Missed::Wait).owed(&z, late, 24, late, &last_seen).is_some());
        // It was on when it ended: whoever has none waits, also if the server starts again later.
        assert_eq!(h(Missed::Now).owed(&z, came, 24, at("2027-06-10T00:00:00Z"), &last_seen), None);
        assert_eq!(h(Missed::Now).owed(&z, came, 24, came, &turns("2027-06-11T06:00:00Z")), None);
        // A stretch that ended before anybody asked for it was not missed.
        assert_eq!(Hours { since: at("2027-06-11T08:00:00Z"), ..h(Missed::Now) }.owed(&z, came, 24, came, &last_seen), None);

        // The same with only an hour.
        let h = |missed| hours("22:00", None, missed);
        assert!(h(Missed::Now).owed(&z, came, 24, came, &last_seen).is_some());
        assert_eq!(h(Missed::Wait).owed(&z, came, 24, came, &last_seen), None);
        assert!(h(Missed::Wait).owed(&z, at("2027-06-11T22:01:00Z"), 24, came, &last_seen).is_some());
        // It was on at that hour, and the server started again while there were some left to make.
        let attended = Turns { attended: at("2027-06-10T22:00:00Z"), ..Default::default() };
        assert!(h(Missed::Wait).owed(&z, came, 24, came, &attended).is_some());
        assert_eq!(Hours { since: came - 60, ..h(Missed::Now) }.owed(&z, came, 24, 0, &attended), None);
    }

    /// A moment of June by the clock on the wall of this node, whatever hour it is when the tests run.
    fn on_the_wall(z: &Zone, h: &str) -> u64 {
        each_day(hour(h)).next(z, at("2027-06-10T00:00:00Z")).unwrap().at
    }

    /// When somebody asks for the hours: far from the stretch, and inside of it at both ends.
    const ASKED: [&str; 3] = ["12:00", "23:00", "05:59"];

    /// Somebody asks for them at 23:00, with the stretch begun: it counts from then on.
    #[tokio::test(flavor = "multi_thread")]
    async fn asked_for_inside_of_the_stretch() {
        let (_, z) = zone().unwrap();
        let asked = on_the_wall(&z, "23:00");
        let (all, last): ([u32; 2], HashMap<u32, u64>) = ([100, 101], [(100, asked - 17 * HOUR), (101, asked - 30 * HOUR)].into());
        let night = BackupHours { from: Some(hour("22:00")), until: Some(hour("06:00")), missed: Missed::Now };
        for (off, made_up) in [(false, vec![]), (true, vec![101, 100])] {
            let lab = Lab::new().await;
            let m = &lab.0;
            m.set_backup_policy(Policy { every_hours: Some(24), ..Default::default() }).unwrap();
            m.set_backup_hours_at(night, asked).unwrap();
            m.on_watch(asked, false);
            assert_eq!(m.whose_turn(&all, &last, 24, asked), [101, 100], "that night has not ended");
            let (_, end) = m.backup_hours().unwrap().stretch(&z, asked).unwrap();
            assert_eq!(end, asked + 7 * HOUR);
            if !off {
                // On until the morning, but none could be made: they wait for the next one.
                m.on_watch(end, true);
                assert!(m.whose_turn(&all, &last, 24, end).is_empty());
            }
            // The server starts again at 21:00. Only if it was off when the stretch ended is there something to make up for.
            let back = asked + 22 * HOUR;
            m.on_watch(back, false);
            assert_eq!(m.whose_turn(&all, &last, 24, back), made_up, "off: {off}");
            // Whoever had its turn that night has nothing to make up for.
            let had = [(100, asked + 60), (101, asked + 120)].into();
            assert!(m.whose_turn(&all, &had, 24, back).is_empty(), "off: {off}");
        }
    }

    /// Three machines and a stretch in which only one had a turn.
    #[tokio::test(flavor = "multi_thread")]
    async fn those_without_a_turn_go_first_and_it_is_told() {
        for asked in ASKED {
            a_short_stretch(asked).await;
        }
    }

    async fn a_short_stretch(asked: &str) {
        let lab = Lab::new().await;
        let m = lab.0.clone();
        for _ in 0..2 {
            let settings = serde_json::from_value(json!({ "name": "other", "cores": 1, "memory_mib": 64, "networks": [] })).unwrap();
            m.create(None, settings, vec![NewDisk { size_gib: 1, ..Default::default() }]).await.unwrap();
        }
        m.set_backup_policy(Policy { every_hours: Some(24), ..Default::default() }).unwrap();
        // The days that follow, by the clock of this node.
        let (_, z) = zone().unwrap();
        let asked = on_the_wall(&z, asked);
        let ask = |from: Option<&str>, until: Option<&str>| m.set_backup_hours_at(BackupHours { from: from.map(hour), until: until.map(hour), missed: Missed::Now }, asked);
        assert!(ask(Some("22:00"), Some("22:00")).is_err() && ask(None, Some("06:00")).is_err());
        ask(Some("22:00"), Some("06:00")).unwrap();
        let h = m.backup_hours().unwrap();
        assert_eq!(h.since, asked);
        let tonight = h.next(&z, asked).unwrap();
        let (from, end) = h.stretch(&z, tonight).unwrap();
        let ago = |hours: u64| from - hours * HOUR;
        let all = [100, 101, 102];
        let mut last: HashMap<u32, u64> = [(100, ago(20)), (101, ago(40)), (102, ago(30))].into();
        // On since then, also when the stretch in which they were asked for ended, if they were in one.
        m.on_watch(asked, false);
        let (_, ended) = h.stretch(&z, from - 60).unwrap();
        m.on_watch(ended.max(asked), true);
        assert!(m.whose_turn(&all, &last, 24, ended.max(asked)).is_empty(), "it had ended");
        m.on_watch(from - 60, false);
        assert!(m.whose_turn(&all, &last, 24, from - 60).is_empty(), "not yet");
        m.on_watch(from, false);
        assert_eq!(m.whose_turn(&all, &last, 24, from), [101, 102, 100], "the oldest first");
        assert_eq!((m.stretch_ends(from), m.stretch_ends(end)), (Some(end), None));
        // The same hours again, with the policy: the turn of today is still of today.
        let since = m.backup_hours().unwrap().since;
        let policy = || Policy { every_hours: Some(24), ..Default::default() };
        m.set_backup_policy_and_hours(policy(), Some(BackupHours { from: Some(hour("22:00")), until: Some(hour("06:00")), missed: Missed::Wait })).unwrap();
        m.set_backup_policy_and_hours(policy(), None).unwrap();
        assert_eq!(m.backup_hours().map(|h| (h.since, h.missed)), Some((since, Missed::Wait)));
        // Nothing is saved if a part is wrong.
        assert!(m.set_backup_policy_and_hours(Policy::default(), Some(BackupHours { from: None, until: Some(hour("06:00")), missed: Missed::Now })).is_err());
        assert_eq!(m.backup_policy().every_hours, Some(24));
        ask(Some("22:00"), Some("06:00")).unwrap();
        // Only one, and it took the whole night.
        m.clock.began.lock().unwrap().insert(101, from);
        last.insert(101, from);
        m.turn_took(101, end + 600 - from);
        m.on_watch(end + 600, true);
        assert!(m.whose_turn(&all, &last, 24, end + 600).is_empty(), "none begins after the end");
        assert_eq!(m.hours_view()["short"]["machines"], json!([100, 102]));
        let told = m.backup_notices().await;
        let n = told.iter().find(|n| n["subject"] == "short").unwrap();
        assert!(n["title"].as_str().unwrap().starts_with("2 machines had no turn") && n["detail"].as_str().unwrap().contains("which is 8 hours. By how long the last ones took, one of each takes about 2"), "{n}");
        // The next night those two are before the one that had it.
        let next = h.next(&z, end).unwrap();
        m.on_watch(next, true);
        assert_eq!(m.whose_turn(&all, &last, 24, next), [102, 100, 101]);
        for id in all {
            last.insert(id, next + 60);
        }
        let (_, end) = h.stretch(&z, next).unwrap();
        m.on_watch(end, true);
        assert!(m.whose_turn(&all, &last, 24, end).is_empty() && m.hours_view()["short"].is_null(), "and it is not told any more");
        // This node was off for some nights: one for each when it is back, whatever hour it is.
        let back = h.stretch(&z, end + 5 * DAY).unwrap().1 + HOUR;
        m.on_watch(back, false);
        assert_eq!(m.whose_turn(&all, &last, 24, back).len(), 3);
        last.insert(100, back);
        assert_eq!(m.whose_turn(&all, &last, 24, back + 60), [101, 102]);
        // Without hours, as always. And what an earlier version reads never changed.
        ask(None, None).unwrap();
        assert!(m.hours_view().is_null() && m.longest_wait() == Some(24));
        let general = std::fs::read_to_string(lab.1.join("backup.json")).unwrap();
        assert!(!general.contains("22:00") && !general.contains("hours\": {"), "{general}");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn one_without_any_backup_waits_for_its_turn() {
        for asked in ASKED {
            one_without_any(asked).await;
        }
    }

    async fn one_without_any(asked: &str) {
        let lab = Lab::new().await;
        let m = lab.0.clone();
        m.set_backup_policy(Policy { every_hours: Some(24), ..Default::default() }).unwrap();
        let (_, z) = zone().unwrap();
        let asked = on_the_wall(&z, asked);
        m.set_backup_hours_at(BackupHours { from: Some(hour("22:00")), until: Some(hour("06:00")), missed: Missed::Now }, asked).unwrap();
        let h = m.backup_hours().unwrap();
        let from = h.next(&z, asked).unwrap();
        let (none, noon) = (HashMap::new(), from + 14 * HOUR);
        m.on_watch(from, false);
        m.on_watch(noon, true);
        assert!(m.whose_turn(&[100], &none, 24, noon).is_empty(), "made at noon");
        let next = h.next(&z, noon).unwrap();
        m.on_watch(next, true);
        assert_eq!(m.whose_turn(&[100], &none, 24, next), [100]);
        assert_eq!(m.longest_wait(), Some(32));
        let p = m.preview_hours(BackupHours { from: Some(hour("22:00")), until: Some(hour("06:00")), missed: Missed::Wait }, 1).unwrap();
        assert!(p["longest_wait_hours"] == 17 && p["stretch"] == 8 * HOUR && p["needs"].is_null() && p["next"].as_str().unwrap().contains("at 22:00"), "{p}");
    }
}
