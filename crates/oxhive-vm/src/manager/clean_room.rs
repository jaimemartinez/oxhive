//! Clean room: finds out since when the backups of a machine look encrypted by an attack, and
//! starts one of them without network.
//!
//! Three things are looked at, and none proves anything alone: how much changed since the backup
//! before and what it looks like now, whether files begin as their names say, and names that
//! attackers leave. What is said is what was looked at, what was found and what was not looked
//! at. It is never said that a backup is good.

use super::backup::is_good;
use super::*;
use crate::tasks::now;
use oxhive_backup::{Changes, Repo};
use oxhive_files::survey::Survey;
use oxhive_files::wire::What;

const FOLDER: &str = "looks";
const DECIDED: &str = "released.json";
const HELD: &str = "held.json";
/// Pieces of 1 MiB read of each of two backups.
const PIECES: usize = 400;
const SURVEY_TIME: Duration = Duration::from_secs(600);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Signs {
    /// None among what was looked at.
    None,
    /// Something that also happens without an attack.
    Some,
    Strong,
}

/// The files of one file system.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Files {
    place: String,
    kind: String,
    #[serde(default)]
    found: Option<Survey>,
    #[serde(default)]
    problem: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct Look {
    created: u64,
    /// When it was looked at.
    at: u64,
    /// The one it was compared with, and when that one was made.
    before: Option<(String, u64)>,
    changes: Option<Changes>,
    files: Vec<Files>,
    signs: Signs,
    /// Whether what changed is a sign by itself, apart from what its files are like.
    sudden: bool,
    reasons: Vec<String>,
    /// What was not looked at, or tells nothing here.
    unseen: Vec<String>,
}

/// Its automatic backups are not deleted until somebody says so. It is kept in the repository, for
/// all the servers that use it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(super) struct Held {
    /// The one that looks like an attack. Empty if it is for another reason.
    pub(super) backup: String,
    pub(super) created: u64,
    pub(super) at: u64,
    pub(super) reasons: Vec<String>,
}

fn share(part: u64, of: u64) -> u64 {
    (part as u128 * 100).checked_div(of as u128).unwrap_or(0) as u64
}

fn count(n: u64, one: &str) -> String {
    if n == 1 { format!("1 {one}") } else { format!("{n} {one}s") }
}

fn size(b: u64) -> String {
    if b >= 10 << 30 { format!("{} GiB", b >> 30) } else { format!("{} MiB", b >> 20) }
}

/// `usual` is the largest share of the data that changed between earlier backups.
fn judge(changes: Option<&Changes>, usual: Option<u64>, files: &[Files]) -> (Signs, bool, Vec<String>, Vec<String>) {
    let (mut signs, mut sudden, mut why, mut unseen) = (Signs::None, false, vec![], vec![]);
    let mut sign = |s: Signs, text: String| {
        signs = signs.max(s);
        why.push(text);
    };
    match changes {
        None => unseen.push("There is no earlier good backup to compare it with, so what changed is not known".into()),
        Some(c) => {
            // A small disk may change whole for any reason.
            let much = share(c.changed, c.data) >= 10 && c.changed >= 256 << 20;
            let unusual = usual.is_some_and(|u| share(c.changed, c.data) > (u * 4).max(20));
            let opaque = c.random_before * 2 > c.changed;
            if opaque && c.changed > 0 {
                unseen.push("What was in the places that changed looked random already, as with an encrypted disk or compressed data: what it looks like now tells nothing".into());
            }
            if much && !opaque && share(c.turned, c.changed) >= 40 {
                sudden = true;
                sign(Signs::Strong, format!("{} changed, and {} % of it was readable before and looks random now", size(c.changed), share(c.turned, c.changed)));
            } else if much && !opaque && share(c.random, c.changed) >= 80 {
                sudden = unusual;
                sign(Signs::Some, format!("{} changed, and {} % of it looks random. New films, photos or compressed files do that too", size(c.changed), share(c.random, c.changed)));
            } else if much && unusual {
                sign(Signs::Some, format!("{} % of the data changed, much more than between its earlier backups. An update of the system does that too", share(c.changed, c.data)));
            }
            if c.read < c.pieces {
                unseen.push(format!("{} of the {} pieces that changed were read; the rest is estimated from them", c.read, c.pieces));
            }
        }
    }
    let mut read = 0;
    for f in files {
        let Some(s) = &f.found else {
            unseen.push(format!("The files of {} ({}) were not looked at: {}", f.place, f.kind, f.problem.as_deref().unwrap_or("unknown reason")));
            continue;
        };
        read += s.read;
        for (name, n) in &s.notes {
            let text = format!("{} in {} {} the name of a known ransom note, \"{name}\"", count(*n, "file"), f.place, if *n == 1 { "has" } else { "have" });
            sign(if *n >= 3 { Signs::Strong } else { Signs::Some }, text);
        }
        for (end, n) in &s.added {
            let strong = *n >= 30 && share(*n, *n + s.known) >= 20;
            sign(if strong { Signs::Strong } else { Signs::Some }, format!("{n} documents and other files of {} have \".{end}\" added to their names", f.place));
        }
        let wrong = share(s.wrong, s.read);
        if s.wrong >= 5 && wrong >= 5 {
            let strong = s.wrong >= 20 && wrong >= 25;
            sign(if strong { Signs::Strong } else { Signs::Some }, format!("{} of the {} files of {} that were opened are not what their names say, such as {}", s.wrong, s.read, f.place, s.examples.first().map_or("", String::as_str)));
        }
        if s.cut {
            unseen.push(format!("{} has more files than are looked at", f.place));
        }
        if s.unread > 0 {
            unseen.push(format!("{} of {} could not be read", count(s.unread, "file or folder"), f.place));
        }
    }
    if files.is_empty() {
        unseen.push("No file system was recognised, so no file was looked at".into());
    } else if read < 20 {
        unseen.push(format!("Only {} of kinds with a known beginning could be opened, too few to tell", count(read, "file")));
    }
    unseen.push("What is inside programs and documents was not looked at: this does not find an attacker who has not encrypted anything yet".into());
    (signs, sudden, why, unseen)
}

impl Manager {
    fn look_file(&self, backup: &str) -> PathBuf {
        self.data.join(FOLDER).join(format!("{backup}.json"))
    }

    fn looked(&self, backup: &str) -> Option<Look> {
        serde_json::from_slice(&std::fs::read(self.look_file(backup)).ok()?).ok()
    }

    /// The good backups of the machine that has the number now, from old to new.
    async fn good_ones(self: &Arc<Self>, id: u32) -> anyhow::Result<Vec<(String, u64)>> {
        let this = self.clone();
        let all = self.repo(move |r| { this.see_holds(r)?; Ok(r.list()?.0) }).await?;
        let owners = self.owners();
        let mine = all.into_iter().filter(|l| is_good(&l.verified) && !replicas::is_point(&l.backup) && owners.is_own(&l.backup, id));
        let mut mine: Vec<_> = mine.map(|l| (l.backup.id, l.backup.created)).collect();
        mine.sort_by(|a, b| (a.1, &a.0).cmp(&(b.1, &b.0)));
        Ok(mine)
    }

    /// Compares it with the one before and looks at its files.
    async fn look_into(self: &Arc<Self>, all: &[(String, u64)], n: usize) -> anyhow::Result<Look> {
        let ((backup, created), before) = (all[n].clone(), n.checked_sub(1).map(|p| all[p].clone()));
        let changes = match &before {
            Some((old, _)) => {
                let (old, new) = (old.clone(), backup.clone());
                Some(self.repo(move |r| r.compare(&r.get(&old)?, &r.get(&new)?, PIECES)).await?)
            }
            None => None,
        };
        let surveyed = tokio::time::timeout(SURVEY_TIME, self.answer(backup.clone(), What::Survey)).await;
        let files: Vec<Files> = match surveyed {
            Ok(Ok(v)) => serde_json::from_value(v)?,
            Ok(Err(e)) => vec![Files { place: "the disks".into(), kind: "all".into(), found: None, problem: Some(e.message) }],
            Err(_) => vec![Files { place: "the disks".into(), kind: "all".into(), found: None, problem: Some("it took too long".into()) }],
        };
        let earlier: Vec<u64> = all[..n].iter().filter_map(|b| self.looked(&b.0)?.changes).map(|c| share(c.changed, c.data)).collect();
        // With fewer, there is nothing to call usual.
        let usual = earlier.iter().max().copied().filter(|_| earlier.len() >= 2);
        let (signs, sudden, reasons, unseen) = judge(changes.as_ref(), usual, &files);
        Ok(Look { created, at: now(), before, changes, files, signs, sudden, reasons, unseen })
    }

    fn note_look(&self, backup: &str, look: &Look) -> anyhow::Result<()> {
        std::fs::create_dir_all(self.data.join(FOLDER))?;
        write_atomic(&self.look_file(backup), &serde_json::to_vec(look)?)
    }

    /// Of the machines that are here, by their number.
    pub(super) fn held(&self) -> anyhow::Result<BTreeMap<u32, Held>> {
        Ok(self.numbered(&self.all_held()?))
    }

    /// What the repository said the last time that it was there. By the identity of each machine: a
    /// number may be of another tomorrow.
    fn all_held(&self) -> anyhow::Result<BTreeMap<String, Held>> {
        match std::fs::read(self.data.join(HELD)) {
            Ok(b) => serde_json::from_slice(&b).context("held.json is damaged"),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Default::default()),
            Err(e) => Err(e).context("cannot read held.json"),
        }
    }

    /// Only for the pages and the alerts: whoever deletes asks the repository.
    pub(super) fn see_holds(&self, r: &Repo) -> anyhow::Result<()> {
        let read = |v: Option<Value>| v.and_then(|v| serde_json::from_value(v).ok());
        let unread = || Held { backup: String::new(), created: 0, at: 0, reasons: vec!["There is a mark that stops its rule, and what it says cannot be read".into()] };
        let all: BTreeMap<String, Held> = r.holds()?.into_iter().map(|(uid, v)| (uid, read(v).unwrap_or_else(unread))).collect();
        let _one = self.rules_turn.lock().unwrap();
        if self.all_held().is_ok_and(|h| h == all) {
            return Ok(());
        }
        write_atomic(&self.data.join(HELD), &serde_json::to_vec_pretty(&all)?)
    }

    /// Together with what was already said of it, if it was for another reason.
    pub(super) async fn stop_rule(self: &Arc<Self>, id: u32, mut new: Held) -> anyhow::Result<()> {
        let uid = self.uid_of(id)?;
        self.repo(move |r| {
            r.change_hold(&uid, |old| {
                let old: Option<Held> = old.and_then(|o| serde_json::from_value(o).ok());
                Ok(json!(match old {
                    None => new,
                    // The first attack says since when.
                    Some(o) if !o.backup.is_empty() && !new.backup.is_empty() => o,
                    Some(mut o) if new.backup.is_empty() => {
                        o.at = new.at;
                        o.reasons.append(&mut new.reasons);
                        o
                    }
                    Some(mut o) => {
                        new.reasons.append(&mut o.reasons);
                        new
                    }
                }))
            })
        })
        .await
    }

    /// The machines that a person released here, and when.
    fn decided(&self) -> BTreeMap<String, u64> {
        std::fs::read(self.data.join(DECIDED)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }

    /// With the second place at hand. A machine that is held there and not here was held by the
    /// node that had it before, so its rule stops here too, unless a person decided later.
    pub(super) fn match_holds(&self, from: &Repo, to: &Repo) -> anyhow::Result<()> {
        let decided = self.decided();
        for uid in self.entries().iter().filter_map(|e| e.vm().identity) {
            if !to.is_held(&uid)? || from.is_held(&uid)? {
                continue;
            }
            let why = to.holds()?.remove(&uid).flatten();
            let at = why.as_ref().and_then(|w| w["at"].as_u64()).unwrap_or(0);
            if decided.get(&uid).is_none_or(|d| *d < at) {
                from.hold(&uid, &why)?;
            } else if let Err(e) = to.release_hold(&uid) {
                // A key that only adds cannot. Nothing is deleted there anyway.
                eprintln!("The mark of a machine could not be taken away from the second copy: {e:#}");
            }
        }
        Ok(())
    }

    /// What the alerts and the page of the backups say of each machine.
    pub(super) fn held_view(&self) -> Value {
        match self.held() {
            Ok(h) => json!(h),
            Err(e) => json!({ "0": { "reasons": [format!("{e:#}, so no backup is deleted by its rule")] } }),
        }
    }

    /// Of those that look like an attack, a line for each machine.
    pub fn held_reasons(&self) -> Value {
        let line = |v: &Value| v["reasons"].as_array().into_iter().flatten().filter_map(Value::as_str).collect::<Vec<_>>().join(". ");
        self.held_view().as_object().map(|h| h.iter().filter(|(_, v)| v["backup"] != "").map(|(id, v)| (id.clone(), json!(line(v)))).collect::<serde_json::Map<_, _>>()).into()
    }

    /// After an automatic backup: whether its rule may delete older ones. An error means no too.
    pub(super) async fn may_prune(self: &Arc<Self>, id: u32) -> anyhow::Result<bool> {
        let all = self.good_ones(id).await?;
        if let Some(n) = all.len().checked_sub(1)
            && self.looked(&all[n].0).is_none()
        {
            let look = self.look_into(&all, n).await?;
            let before = n.checked_sub(1).and_then(|p| self.looked(&all[p].0));
            // What was there already in the one before was told then.
            if look.sudden || look.signs == Signs::Strong && before.is_none_or(|b| b.signs != Signs::Strong) {
                eprintln!("The last backup of machine {id} looks like an attack: {}. No backup of it is deleted by its rule until somebody says so", look.reasons.join(". "));
                let held = Held { backup: all[n].0.clone(), created: look.created, at: look.at, reasons: look.reasons.clone() };
                // The first one says since when.
                self.stop_rule(id, held).await?;
            }
            // Afterwards, so that it is never taken for looked at without having stopped the rule.
            self.note_look(&all[n].0, &look)?;
        }
        let uid = self.uid_of(id)?;
        Ok(!self.repo(move |r| r.is_held(&uid)).await?)
    }

    /// Looks at the backups of a machine that nobody has looked at, from old to new.
    pub async fn look_at_backups(self: &Arc<Self>, id: u32) -> Result<()> {
        self.entry(id)?;
        let all = self.good_ones(id).await?;
        for n in 0..all.len() {
            if self.looked(&all[n].0).is_none() {
                let look = self.look_into(&all, n).await?;
                self.note_look(&all[n].0, &look)?;
            }
        }
        Ok(())
    }

    /// What is known of each one, from new to old, and the last one without signs before they began.
    pub async fn looks(self: &Arc<Self>, id: u32) -> Result<Value> {
        self.entry(id)?;
        let all = self.good_ones(id).await?;
        let looks: Vec<_> = all.iter().map(|b| self.looked(&b.0)).collect();
        // Since the first of the last ones in a row with them.
        let strong = |l: &Option<Look>| l.as_ref().is_some_and(|l| l.signs == Signs::Strong);
        let last = looks.iter().rposition(strong);
        let since = last.map(|l| looks[..l].iter().rposition(|x| !strong(x)).map_or(0, |n| n + 1));
        let before = since.and_then(|s| looks[..s].iter().rposition(|l| l.as_ref().is_some_and(|l| l.signs == Signs::None)));
        let items: Vec<_> = all.iter().zip(&looks).rev().map(|((b, created), l)| json!({ "id": b, "created": created, "look": l })).collect();
        let point = |n: Option<usize>| n.map(|n| json!({ "id": all[n].0, "created": all[n].1 }));
        Ok(json!({ "items": items, "since": point(since), "before": point(before), "held": self.held()?.get(&id) }))
    }

    /// Somebody looked at it and the rule may delete backups again.
    pub async fn accept_looks(self: &Arc<Self>, id: u32) -> Result<()> {
        self.entry(id)?;
        let (this, uid) = (self.clone(), self.uid_of(id).ok());
        let was = self.repo(move |r| {
            let Some(uid) = uid else { return Ok(false) };
            let was = r.is_held(&uid)?;
            if was {
                // First, or the second copy would bring it back.
                let _one = this.rules_turn.lock().unwrap();
                let mut all = this.decided();
                all.insert(uid.clone(), now());
                write_atomic(&this.data.join(DECIDED), &serde_json::to_vec(&all)?)?;
            }
            r.release_hold(&uid)?;
            this.see_holds(r)?;
            Ok(was)
        });
        if was.await? { Ok(()) } else { Err(Error::conflict("Nothing about the backups of this machine is waiting for anybody")) }
    }

    /// What was said of backups that are gone.
    pub(super) fn forget_looks(&self, gone: impl Fn(&str) -> bool) {
        for f in std::fs::read_dir(self.data.join(FOLDER)).into_iter().flatten().flatten() {
            if f.path().file_stem().is_some_and(|s| gone(&s.to_string_lossy())) {
                let _ = std::fs::remove_file(f.path());
            }
        }
    }

    // ---- A machine without network ----

    /// Takes its cards away and keeps them for later.
    pub(super) fn isolate(vm: &mut Vm) {
        vm.isolated = Some(std::mem::take(&mut vm.settings.networks));
        vm.settings.autostart = None;
        // They are a way out of it too, and whatever it brings could reach others through them.
        vm.settings.folders = None;
        vm.next = None;
    }

    /// Somebody says that it may be on its networks again.
    pub async fn connect_isolated(&self, id: u32) -> Result<()> {
        let e = self.entry(id)?;
        let _op = self.turn_of(&e).await?;
        e.require_not_handed()?;
        if self.is_rehearsal(id) {
            return Err(Error::conflict("This machine is of a rehearsal: the real one may be running in the other site, and this one is deleted at the end"));
        }
        if self.join(&e)? {
            return Ok(());
        }
        let mut vm = e.vm();
        let Some(cards) = vm.isolated.take() else { return Err(Error::conflict("This machine is not isolated")) };
        if e.runtime().is_some() {
            return Err(Error::conflict("Shut the machine down first: its network cards are given back while it is off"));
        }
        let mut settings = Settings { networks: cards, ..vm.settings.clone() };
        door::settings(Some(&vm.settings), &mut settings)?;
        vm.settings.networks = settings.networks;
        vm.settings.validate()?;
        self.save(&e, vm)
    }
}

#[cfg(test)]
mod tests {
    use super::super::backup::tests::Lab;
    use super::*;

    const GIB: u64 = 1 << 30;

    fn files(s: Survey) -> Vec<Files> {
        vec![Files { place: "disk 0".into(), kind: "NTFS".into(), found: Some(s), problem: None }]
    }

    #[test]
    fn signs_are_not_seen_where_there_are_none() {
        let normal = Survey { files: 9000, known: 3000, read: 2100, wrong: 3, ..Default::default() };
        let daily = Changes { data: 100 * GIB, changed: 3 * GIB, random: GIB, turned: GIB / 9, random_before: GIB / 2, pieces: 3000, read: 400 };
        let (s, sudden, why, unseen) = judge(Some(&daily), Some(4), &files(normal.clone()));
        assert_eq!((s, sudden, why.len()), (Signs::None, false, 0));
        assert!(unseen.iter().any(|u| u.contains("400 of the 3000")) && unseen.iter().any(|u| u.contains("not looked at")));
        // Many photos copied to an empty disk are not an attack.
        let photos = Changes { changed: 30 * GIB, random: 30 * GIB, turned: 0, random_before: 0, ..daily.clone() };
        assert_eq!(judge(Some(&photos), None, &files(normal.clone())).0, Signs::Some);
        assert_eq!(judge(None, None, &[]).0, Signs::None);

        let attack = Changes { changed: 60 * GIB, random: 58 * GIB, turned: 50 * GIB, random_before: 5 * GIB, ..daily.clone() };
        let (s, sudden, why, _) = judge(Some(&attack), Some(4), &files(normal.clone()));
        assert!(s == Signs::Strong && sudden && why[0].contains("83 %"), "{why:?}");
        // A disk that the guest encrypts looks like that every day.
        let luks = Changes { random_before: 59 * GIB, turned: GIB, ..attack };
        let (s, _, _, unseen) = judge(Some(&luks), Some(60), &files(normal.clone()));
        assert!(s == Signs::None && unseen.iter().any(|u| u.contains("encrypted disk")));

        let spoiled = Survey { wrong: 900, examples: vec!["/a.pdf".into()], ..normal.clone() };
        assert_eq!(judge(Some(&daily), Some(4), &files(spoiled)).0, Signs::Strong);
        let renamed = Survey { added: [("lockd".to_string(), 2000)].into(), ..normal.clone() };
        assert_eq!(judge(Some(&daily), Some(4), &files(renamed)).0, Signs::Strong);
        let one_note = Survey { notes: [("how_to_decrypt.txt".to_string(), 1)].into(), ..normal };
        assert_eq!(judge(Some(&daily), Some(4), &files(one_note)).0, Signs::Some);
    }

    /// Fills 300 MiB of the disk with text or with noise, as the seed says. Not with `write -s` of
    /// QEMU: on Windows it reads its file as text, which ends at the first byte 26, and what was
    /// written was the same 415 bytes again and again.
    async fn write(lab: &Lab, seed: Option<u64>) {
        use std::io::Write;
        let part: Vec<u8> = match seed {
            None => b"Some text that anybody can read. ".iter().copied().cycle().take(1 << 20).collect(),
            Some(mut x) => (0..1 << 20).map(|_| { x = x.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407); (x >> 33) as u8 }).collect(),
        };
        let (m, raw) = (&lab.0, lab.1.join("raw"));
        let mut f = std::fs::File::create(&raw).unwrap();
        (0..300).for_each(|_| f.write_all(&part).unwrap());
        drop(f);
        let disk = m.disk_file(&m.entry(100).unwrap().vm(), 0).unwrap();
        qemu::img(&m.tools, ["convert".as_ref(), "-f".as_ref(), "raw".as_ref(), "-O".as_ref(), "qcow2".as_ref(), raw.as_os_str(), disk.as_os_str()]).await.unwrap();
        qemu::img(&m.tools, ["resize".as_ref(), "-f".as_ref(), "qcow2".as_ref(), disk.as_os_str(), "1G".as_ref()]).await.unwrap();
        std::fs::remove_file(&raw).unwrap();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn an_attack_stops_the_rule_until_somebody_decides() {
        let lab = Lab::new().await;
        let m = lab.0.clone();
        m.set_backup_policy(retain::Policy { every_hours: Some(24), keep: oxhive_backup::retention::Keep::last(2), protect_days: None }).unwrap();
        let count = async || m.backups().await.unwrap()["items"].as_array().unwrap().len();
        write(&lab, None).await;
        for _ in 0..3 {
            m.backup(100, true).await.unwrap();
        }
        assert_eq!(count().await, 2, "the rule works");
        write(&lab, Some(5)).await;
        for _ in 0..3 {
            m.backup(100, true).await.unwrap();
        }
        assert_eq!(count().await, 5, "the good ones stay");
        let v = m.looks(100).await.unwrap();
        assert_eq!((v["since"]["id"].clone(), v["held"]["backup"].clone()), (v["items"][2]["id"].clone(), v["items"][2]["id"].clone()), "{v:#}");
        assert_eq!(v["items"][3]["look"]["signs"], "none");
        assert!(v["held"]["reasons"][0].as_str().unwrap().contains("readable before"));
        assert_eq!(m.backups_page().await.unwrap()["held"]["100"]["backup"], v["held"]["backup"]);

        m.accept_looks(100).await.unwrap();
        m.backup(100, true).await.unwrap();
        assert_eq!(count().await, 2);
        assert!(m.accept_looks(100).await.is_err());
        assert_eq!(std::fs::read_dir(lab.1.join(FOLDER)).unwrap().count(), 2, "nothing is said of those that are gone");
    }

    async fn hold(m: &Arc<Manager>, uid: String) {
        let h = Held { backup: "b".into(), created: 1, at: 1, reasons: vec!["x".into()] };
        m.repo(move |r| r.hold(&uid, &h)).await.unwrap();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn no_server_that_shares_the_backups_deletes_those_of_a_machine_that_is_held() {
        let (a, b) = (Lab::new().await, Lab::new().await);
        let policy = || retain::Policy { every_hours: Some(24), keep: oxhive_backup::retention::Keep::last(1), protect_days: None };
        a.0.set_backup_policy(policy()).unwrap();
        a.0.backup(100, true).await.unwrap();
        let uid = a.0.uid_of(100).unwrap();
        hold(&a.0, uid.clone()).await;
        // It moved to another server, which has the same repository and knows nothing.
        let file = b.1.join("vms/100/config.json");
        let mut config: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        config["identity"] = json!(uid);
        std::fs::write(&file, config.to_string()).unwrap();
        let other = Manager::new(b.1.clone(), a.1.join("backups"), Tools::find(None).unwrap(), vec!["tcg".into()]).unwrap();
        other.set_backup_policy(policy()).unwrap();
        let count = async || other.backups().await.unwrap()["items"].as_array().unwrap().len();
        for _ in 0..2 {
            other.backup(100, true).await.unwrap();
        }
        // Not even if it was not asked before.
        other.prune(100).await.unwrap();
        assert_eq!(count().await, 3);
        assert_eq!(other.backups_page().await.unwrap()["held"]["100"]["reasons"][0], "x", "and it says so");
        // Deciding it in one is enough for both.
        other.accept_looks(100).await.unwrap();
        assert!(a.0.backups_page().await.unwrap()["held"].as_object().unwrap().is_empty());
        other.backup(100, true).await.unwrap();
        assert_eq!(count().await, 1);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_mark_comes_back_from_the_second_copy_until_somebody_decides() {
        let lab = Lab::new().await;
        let m = lab.0.clone();
        m.backup(100, true).await.unwrap();
        let uid = m.uid_of(100).unwrap();
        let place = lab.1.join("another");
        let said = |at| Held { backup: "b".into(), created: 1, at, reasons: vec!["x".into()] };
        // The node that had it before left it there.
        Repo::open(&place).unwrap().hold(&uid, &said(5)).unwrap();
        let matched = || {
            let (m, place) = (m.clone(), place.clone());
            async move { let this = m.clone(); m.repo(move |r| this.match_holds(r, &Repo::open(&place)?)).await.unwrap() }
        };
        matched().await;
        assert!(!m.may_prune(100).await.unwrap(), "its rule stops here too");
        m.accept_looks(100).await.unwrap();
        matched().await;
        assert!(m.may_prune(100).await.unwrap() && !Repo::open(&place).unwrap().is_held(&uid).unwrap(), "what was decided goes there");
        // The other node still says the same, and then something that happened later.
        Repo::open(&place).unwrap().hold(&uid, &said(5)).unwrap();
        matched().await;
        assert!(m.may_prune(100).await.unwrap());
        Repo::open(&place).unwrap().hold(&uid, &said(now() + 60)).unwrap();
        matched().await;
        assert!(!m.may_prune(100).await.unwrap());
        // For two reasons, it keeps both.
        m.stop_rule(100, Held { backup: String::new(), created: 1, at: 9, reasons: vec!["y".into()] }).await.unwrap();
        m.backups().await.unwrap();
        assert_eq!(m.held().unwrap()[&100].reasons, ["x", "y"]);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn what_was_decided_of_a_machine_goes_with_it_and_not_with_its_number() {
        let lab = Lab::new().await;
        let m = lab.0.clone();
        use oxhive_backup::retention::Keep;
        let rule = retain::OwnRule { keep: Keep::last(30), protect_days: None };
        m.set_own_rule(100, Some(rule)).unwrap();
        let e = m.entry(100).unwrap();
        let uid = e.vm().identity.expect("a rule gives it one");
        hold(&m, uid).await;
        m.backups().await.unwrap();
        assert!(m.own_rules().contains_key(&100) && m.held().unwrap().contains_key(&100));
        // It leaves for another node, and its number is given to another machine.
        m.vms.write().unwrap().remove(&100);
        std::fs::remove_dir_all(m.vm_dir(100)).unwrap();
        let settings = serde_json::from_value(json!({ "name": "other", "cores": 1, "memory_mib": 64, "networks": [] })).unwrap();
        assert_eq!(m.create(None, settings, vec![NewDisk { size_gib: 1, ..Default::default() }]).await.unwrap(), 100);
        m.backups().await.unwrap();
        assert!(m.own_rules().is_empty() && m.held().unwrap().is_empty());
        m.delete(100).await.unwrap();
        // The first one comes back, with another number.
        let back = Entry::new(Vm { id: 101, ..e.vm() }, None);
        m.vms.write().unwrap().insert(101, back);
        assert_eq!(m.own_rules()[&101].keep, Keep::last(30));
        assert!(m.held().unwrap().contains_key(&101));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn an_isolated_machine_has_no_network_until_somebody_says_so() {
        let lab = Lab::new().await;
        let m = lab.0.clone();
        m.backup(100, false).await.unwrap();
        let b = lab.newest().await["id"].as_str().unwrap().to_string();
        let id = m.run_backup(b, None, false, vec![], true, true).await.unwrap();
        let cards = m.entry(id).unwrap().qmp("query-pci", None).await.unwrap().to_string();
        assert!(!cards.contains("Ethernet"), "{cards}");
        let mut s = m.view(id).unwrap().settings().clone();
        assert!(m.connect_isolated(id).await.unwrap_err().message.contains("off"));
        m.stop(id).await.unwrap();
        s.networks = m.view(100).unwrap().settings().networks.clone();
        assert!(m.update(id, s, false).await.unwrap_err().message.contains("isolated"), "not by the way");
        let second = Lab::open(&lab.1);
        assert!(second.entry(id).unwrap().vm().isolated.is_some());
        drop(second);
        m.connect_isolated(id).await.unwrap();
        assert_eq!(m.view(id).unwrap().settings().networks.len(), 2);
        lab.end().await;
    }
}
