//! Folders of the node inside a machine, through `oxhive-folders`. See docs/FOLDERS.md.
//!
//! The settings of a machine say which ones it wants, and travel with it: to its copies, its backups
//! and other nodes, where the same name may be another folder. So they only count once somebody who may
//! share folders accepted them for that machine in this node, and that is written apart, by its identity.

use super::*;
use crate::model::SharedFolder;
use oxhive_folders::client;
use oxhive_folders::proto::{Ask, List, Opened, State};
use std::collections::BTreeMap;

const PATIENCE: Duration = Duration::from_secs(20);
const EVERY: Duration = Duration::from_secs(5);

/// By the identity of each machine, the folders that were accepted and whether to write.
type Accepted = BTreeMap<String, BTreeMap<String, bool>>;

#[derive(Default)]
pub(super) struct Folders {
    socket: RwLock<PathBuf>,
    changing: Mutex<()>,
}

/// One that a running machine has.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(super) struct Given {
    pub name: String,
    pub id: String,
}

/// What was last known of those of a running machine.
#[derive(Default)]
pub(super) struct Seen {
    at: Option<Instant>,
    states: Vec<State>,
}

/// Opened for a machine that has not started yet.
pub(super) struct Open<'a>(pub(super) &'a Manager, pub(super) Vec<Given>);

impl Drop for Open<'_> {
    fn drop(&mut self) {
        self.0.close_folders(std::mem::take(&mut self.1));
    }
}

async fn ask<T: serde::de::DeserializeOwned + Send + 'static>(socket: PathBuf, question: Ask) -> Result<T> {
    let answer = storage::aside(PATIENCE + Duration::from_secs(1), move || client::ask(&socket, &question, PATIENCE)).await;
    let answer = answer.unwrap_or_else(|| Err(oxhive_folders::proto::Fault::new(oxhive_folders::proto::Why::Absent, "the folders module (oxhive-folders) does not answer")));
    answer.map_err(|e| Error::conflict(storage::capital(&e.message)))
}

/// What QEMU needs for them, after everything else. The memory of the machine is shared with whoever
/// serves the folders, so it cannot be the usual one.
pub(super) fn options(memory_mib: u64, open: &[(String, PathBuf)]) -> Vec<String> {
    let mut a = vec!["-object".into(), format!("memory-backend-memfd,id=ram,size={memory_mib}M,share=on"), "-machine".into(), "memory-backend=ram".into()];
    for (i, (name, socket)) in open.iter().enumerate() {
        // All in one place, which only machines that grow while they run would use, and these do not.
        let first = if i == 0 { ",multifunction=on" } else { "" };
        a.extend(["-chardev".into(), format!("socket,id=folder{i},path={}", qemu::esc(socket)), "-device".into(), format!("vhost-user-fs-pci,chardev=folder{i},tag={name},addr=0xb.{i}{first}")]);
    }
    a
}

impl Vm {
    /// What serves them has its own part of what they do, and QEMU cannot write it down with the rest.
    pub(super) fn require_memory_without_folders(&self, given: &[Given]) -> Result<()> {
        let wanted = self.settings.folders.iter().flatten().map(|f| f.name.as_str());
        match given.iter().map(|g| g.name.as_str()).chain(wanted).next() {
            None => Ok(()),
            Some(name) => Err(Error::conflict(format!("It sees the folder {name} of this node, and what serves it keeps a part of its own, which would not come back with the memory. Take its folders away first, shut it down and start it again"))),
        }
    }
}

impl Entry {
    /// In words, for its page and the list.
    pub(super) fn folder_trouble(&self) -> Vec<String> {
        let (Some(rt), seen) = (self.runtime(), self.folders.lock().unwrap()) else { return vec![] };
        let say = |(g, s): (&Given, &State)| match s {
            State::Working => None,
            State::Slow => Some(format!("What the machine asked of the folder {} has not finished a step for 15 seconds. Its drive may be only slow. The rest goes on", g.name)),
            State::Lost => Some(format!("What the machine asked of the folder {} has not finished a step for 2 minutes. Its drive may be very slow, or may have lost it. The rest goes on. Look at the drive that it is on", g.name)),
            State::Stuck => Some(format!("The folder {} does not answer, and what the machine asks of it waits. The rest goes on. Look at the drive that it is on", g.name)),
            State::Ended => Some(format!("What serves the folder {} has ended, and the machine does not have it any more. The rest goes on. It comes back when the machine is shut down and started again", g.name)),
        };
        rt.folders.iter().zip(&seen.states).filter_map(say).collect()
    }
}

impl Manager {
    /// Before anything starts.
    pub fn use_folders(&self, socket: PathBuf) {
        *self.folders.socket.write().unwrap() = socket;
    }

    fn folders_socket(&self) -> PathBuf {
        self.folders.socket.read().unwrap().clone()
    }

    fn accepted(&self) -> Result<Accepted> {
        match std::fs::read(self.data.join("folders.json")) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Default::default()),
            r => Ok(serde_json::from_slice(&r?).context("folders.json cannot be read")?),
        }
    }

    fn accept_folders(&self, identity: &str, list: &[SharedFolder]) -> Result<()> {
        let _turn = self.folders.changing.lock().unwrap();
        let mut all = self.accepted()?;
        let mine: BTreeMap<_, _> = list.iter().map(|f| (f.name.clone(), f.write)).collect();
        if mine.is_empty() { all.remove(identity) } else { all.insert(identity.into(), mine) };
        Ok(write_atomic(&self.data.join("folders.json"), &serde_json::to_vec_pretty(&all)?)?)
    }

    /// Those that nobody has accepted for this machine here.
    fn not_accepted(&self, vm: &Vm, list: &[SharedFolder]) -> Result<Vec<String>> {
        if list.is_empty() {
            return Ok(vec![]);
        }
        let mine = vm.identity.as_ref().and_then(|i| self.accepted().map(|mut a| a.remove(i)).transpose()).transpose()?.unwrap_or_default();
        Ok(list.iter().filter(|f| mine.get(&f.name).is_none_or(|w| f.write && !w)).map(|f| f.name.clone()).collect())
    }

    /// For whoever chooses them.
    pub async fn folders_view(&self, id: u32) -> Result<Value> {
        let e = self.entry(id)?;
        let vm = e.vm();
        let list: Result<List> = ask(self.folders_socket(), Ask::List {}).await;
        let wanted = vm.next.as_ref().unwrap_or(&vm.settings).folders.clone().unwrap_or_default();
        let (folders, user, missing) = match list {
            Ok(l) => (l.folders, l.user, l.missing.map(|m| storage::capital(&m))),
            Err(e) => (vec![], String::new(), Some(e.message)),
        };
        Ok(json!({ "folders": folders, "user": user, "missing": missing, "not_accepted": self.not_accepted(&vm, &wanted)?, "wanted": wanted, "why_not": self.why_no_folders(&e) }))
    }

    fn why_no_folders(&self, e: &Entry) -> Option<String> {
        let vm = e.vm();
        if !cfg!(target_os = "linux") {
            Some("Folders of the node are only for nodes with Linux".into())
        } else if vm.settings.arch() != Arch::X86_64 {
            Some("Folders of the node are not available yet in machines for ARM (aarch64)".into())
        } else if e.ha.is_marked() {
            Some("This machine is protected by high availability, and in another node it would not have its folders: remove its protection first".into())
        } else if e.is_apart() {
            Some("This copy is not connected to its networks yet, because it may be taken for the original: connect it first".into())
        } else if vm.isolated.is_some() {
            Some("This machine is isolated until somebody decides that it can be connected: do that first".into())
        } else {
            None
        }
    }

    /// Whoever asks may share folders: with this they are also accepted. In a running machine they wait
    /// for its next start.
    pub async fn set_folders(&self, id: u32, list: Vec<SharedFolder>) -> Result<()> {
        self.join_folders(id, None, list).await
    }

    /// The same. With those that whoever asks was shown, what others changed since is kept.
    pub async fn join_folders(&self, id: u32, seen: Option<Vec<SharedFolder>>, mut list: Vec<SharedFolder>) -> Result<()> {
        let e = self.entry(id)?;
        let _op = self.turn_of(&e).await?;
        if let Some(seen) = seen {
            let vm = e.vm();
            let (joined, j) = crate::join::folders(&seen, vm.next.as_ref().unwrap_or(&vm.settings).folders.as_deref().unwrap_or_default(), &list);
            if let Some(why) = j.why_not() {
                return Err(Error::conflict(why));
            }
            crate::model::check_folders(&joined)?;
            list = joined;
        }
        e.require_not_handed()?;
        if !list.is_empty() {
            if let Some(why) = self.why_no_folders(&e) {
                return Err(Error::conflict(why));
            }
            let there: List = ask(self.folders_socket(), Ask::List {}).await?;
            for f in &list {
                match there.folders.iter().find(|t| t.name == f.name) {
                    None => return Err(Error::not_found(format!("This node does not share a folder called {}", f.name))),
                    Some(t) if f.write && !t.write => return Err(Error::bad(format!("The folder {} is only to be read in this node", f.name))),
                    Some(_) => {}
                }
            }
        }
        self.give_identity(&e)?;
        let vm = e.vm();
        let mut settings = vm.next.clone().unwrap_or_else(|| vm.settings.clone());
        settings.folders = Some(list.clone()).filter(|l| !l.is_empty());
        self.update_with(&e, settings, true).await?;
        // The last thing: without it the machine does not start, and with it but without the rest nothing changes.
        self.accept_folders(vm.identity.as_deref().unwrap_or_default(), &list)
    }

    /// Those that it has, or will have from its next start.
    pub fn folders_in_front(&self, id: u32) -> Result<Vec<SharedFolder>> {
        let vm = self.entry(id)?.vm();
        Ok(vm.next.as_ref().unwrap_or(&vm.settings).folders.clone().unwrap_or_default())
    }

    /// Before starting it.
    pub(super) fn check_folders(&self, vm: &Vm) -> Result<()> {
        let missing = self.not_accepted(vm, vm.settings.folders.as_deref().unwrap_or_default())?;
        match missing.as_slice() {
            [] => Ok(()),
            l => Err(Error::conflict(format!(
                "It wants the folder {} of the node, and nobody has accepted it for this machine here. That happens with a copy, a restored machine or one that came from another node: somebody who may share folders has to accept it, or take it away, in “Folders of the node”",
                l.join(" and ")
            ))),
        }
    }

    /// Those of a machine that is about to start, and what its QEMU needs for them.
    pub(super) async fn open_folders(&self, vm: &Vm) -> Result<(Vec<Given>, Vec<String>)> {
        let Some(list) = vm.settings.folders.as_ref().filter(|l| !l.is_empty()) else { return Ok(Default::default()) };
        self.check_folders(vm)?;
        let (mut open, mut sockets) = (Open(self, vec![]), vec![]);
        for f in list {
            let o: Opened = ask(self.folders_socket(), Ask::Open { name: f.name.clone(), write: f.write }).await
                .map_err(|e| Error { message: format!("It cannot start with the folder {}. {}", f.name, e.message), ..e })?;
            open.1.push(Given { name: f.name.clone(), id: o.id });
            sockets.push((f.name.clone(), o.socket));
        }
        Ok((std::mem::take(&mut open.1), options(vm.settings.memory_mib, &sockets)))
    }

    /// It does not wait for it: each one ends by itself when its machine does.
    pub(super) fn close_folders(&self, given: Vec<Given>) {
        if given.is_empty() {
            return;
        }
        let socket = self.folders_socket();
        std::thread::spawn(move || given.into_iter().for_each(|g| drop(client::ask::<()>(&socket, &Ask::End { id: g.id }, PATIENCE))));
    }

    /// How they go. `answers`: whether QEMU does. One that waits for a folder that does not move is
    /// let go of it: the machine matters more. Not of one that may be only slow.
    pub(super) async fn look_at_folders(&self, e: &Entry, given: &[Given], answers: bool) {
        if given.is_empty() || e.folders.lock().unwrap().at.is_some_and(|t| t.elapsed() < EVERY) {
            return;
        }
        let states: Result<Vec<State>> = ask(self.folders_socket(), Ask::Look { ids: given.iter().map(|g| g.id.clone()).collect() }).await;
        let mut seen = e.folders.lock().unwrap();
        seen.at = Some(Instant::now());
        // Without the module they go on: it only starts them.
        let Ok(states) = states else { return };
        for (g, s) in given.iter().zip(&states) {
            if *s == State::Ended && !seen.states.iter().zip(given).any(|(s, x)| *s == State::Ended && x == g) {
                eprintln!("Warning: what serves the folder {} to machine {} has ended", g.name, e.vm().id);
            }
        }
        let stuck: Vec<_> = given.iter().zip(&states).filter(|(_, s)| !answers && matches!(s, State::Stuck | State::Lost)).map(|(g, _)| g.clone()).collect();
        seen.states = states;
        drop(seen);
        for g in &stuck {
            eprintln!("Warning: machine {} does not answer and its folder {} does not move: it is taken away from it", e.vm().id, g.name);
        }
        self.close_folders(stuck);
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::super::backup::tests::Lab;
    use super::*;
    use oxhive_folders::proto::{Fault, Folder, Why};
    use std::io::{BufRead, BufReader, Write};

    fn folder(name: &str, write: bool) -> SharedFolder {
        SharedFolder { name: name.into(), write }
    }

    /// As the module would answer, except that nothing is served.
    fn pretend(dir: &Path) -> PathBuf {
        let path = dir.join("folders.sock");
        let l = std::os::unix::net::UnixListener::bind(&path).unwrap();
        std::thread::spawn(move || {
            for s in l.incoming().flatten() {
                let mut line = String::new();
                BufReader::new(&s).read_line(&mut line).unwrap();
                let one = |name: &str, write| Folder { name: name.into(), path: format!("/srv/{name}").into(), write };
                let answer: std::result::Result<Value, Fault> = match serde_json::from_str(&line).unwrap() {
                    Ask::List {} => Ok(json!(List { folders: vec![one("media", false), one("in", true)], user: "oxhive-folders".into(), missing: None })),
                    Ask::Look { ids } => Ok(json!(vec![State::Ended; ids.len()])),
                    Ask::Open { .. } => Err(Fault::new(Why::Failed, "virtiofsd is not installed on this node")),
                    Ask::End { .. } => Ok(Value::Null),
                };
                (&s).write_all(&serde_json::to_vec(&answer).unwrap()).unwrap();
            }
        });
        path
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn they_only_count_where_somebody_accepted_them() {
        let lab = Lab::new().await;
        let m = &lab.0;
        let e = m.entry(100).unwrap();
        m.use_folders(lab.1.join("nobody.sock"));
        assert!(m.set_folders(100, vec![folder("media", false)]).await.unwrap_err().message.contains("not running"));
        m.use_folders(pretend(&lab.1));
        assert_eq!(m.set_folders(100, vec![folder("other", false)]).await.unwrap_err().status, axum::http::StatusCode::NOT_FOUND);
        assert!(m.set_folders(100, vec![folder("media", true)]).await.unwrap_err().message.contains("only to be read"));
        assert!(m.set_folders(100, vec![folder("in", true), folder("in", false)]).await.is_err());
        m.set_folders(100, vec![folder("media", false)]).await.unwrap();
        // With the rest of the settings they may come back as they are, and nothing else.
        let with = |folders| Settings { folders, ..e.vm().settings };
        for same in [None, Some(vec![folder("media", false)])] {
            m.update(100, with(same), false).await.unwrap();
        }
        for other in [vec![], vec![folder("in", true)], vec![folder("media", false), folder("in", false)]] {
            assert!(m.check_same_folders(100, &with(Some(other.clone()))).is_err() && m.update(100, with(Some(other)), false).await.is_err());
        }
        assert_eq!(e.vm().settings.folders, Some(vec![folder("media", false)]));
        // Accepted, so it gets as far as the module.
        assert!(m.start(100).await.unwrap_err().message.contains("not installed"));
        // Whoever changes the rest neither needs them nor takes them away.
        let mut s = e.vm().settings;
        (s.folders, s.memory_mib) = (None, 80);
        m.update(100, s.clone(), false).await.unwrap();
        assert_eq!((e.vm().settings.folders.clone(), e.vm().settings.memory_mib), (Some(vec![folder("media", false)]), 80));
        s.folders = Some(vec![folder("in", true)]);
        assert!(m.update(100, s, false).await.is_err());
        // A copy says that it wants it, and it is not enough.
        let mut copy = e.vm();
        copy.identity = Some("another".into());
        assert!(m.check_folders(&copy).unwrap_err().message.contains("nobody has accepted"));
        copy = e.vm();
        copy.settings.folders = Some(vec![folder("media", true)]);
        assert!(m.check_folders(&copy).is_err(), "accepted only to be read");
        m.set_folders(100, vec![]).await.unwrap();
        assert!(e.vm().settings.folders.is_none() && m.accepted().unwrap().is_empty());
        m.start(100).await.unwrap();
        lab.end().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn one_that_runs_gets_them_at_its_next_start_and_says_what_it_lost() {
        let lab = Lab::new().await;
        let m = &lab.0;
        m.use_folders(pretend(&lab.1));
        m.start(100).await.unwrap();
        let e = m.entry(100).unwrap();
        m.set_folders(100, vec![folder("in", true)]).await.unwrap();
        assert!(e.vm().settings.folders.is_none() && e.vm().next.unwrap().folders.is_some());
        // The change of a label does not lose it.
        let mut s = e.vm().settings;
        s.note = "x".into();
        m.update(100, s, false).await.unwrap();
        assert!(e.vm().next.unwrap().folders.is_some());
        m.set_folders(100, vec![]).await.unwrap();
        assert!(e.vm().next.is_none(), "as it was");
        // As if it had started with one.
        e.runtime.write().unwrap().as_mut().unwrap().folders = vec![Given { name: "in".into(), id: "0123456789abcdef".into() }];
        assert!(e.why_not_leave().iter().any(|w| w.contains("folder")), "{:?}", e.why_not_leave());
        m.refresh(&e).await;
        let v = serde_json::to_value(m.view(100).unwrap()).unwrap();
        assert!(v["folder_trouble"][0].as_str().unwrap().contains("has ended") && v["status"] == "running", "{v}");
        lab.end().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn its_memory_is_not_kept_while_it_has_one() {
        let lab = Lab::new().await;
        let m = &lab.0;
        m.use_folders(pretend(&lab.1));
        m.start(100).await.unwrap();
        m.snapshot_with_memory(100, "before").await.unwrap();
        let e = m.entry(100).unwrap();
        let had = e.vm().settings;
        // As if it had started with one.
        let given = || {
            e.runtime.write().unwrap().as_mut().unwrap().folders = vec![Given { name: "media".into(), id: "0123456789abcdef".into() }];
            e.vm.write().unwrap().settings.folders = Some(vec![folder("media", false)]);
        };
        given();
        for r in [m.suspend(100).await, m.snapshot_with_memory(100, "now").await] {
            let why = r.unwrap_err().message;
            assert!(why.contains("the folder media of this node") && why.contains("Take its folders away first"), "{why}");
        }
        assert!(m.memory_check(100).await.unwrap()["reasons"][0].as_str().unwrap().contains("folder media"));
        // They are taken away from its next start, and until then it still has them.
        m.set_folders(100, vec![]).await.unwrap();
        assert!(e.vm().next.is_some() && m.suspend(100).await.is_err());
        assert!(e.runtime().is_some() && !e.is_suspended() && !m.vm_dir(100).join("memory").exists() && !m.vm_dir(100).join("moments/now").exists());
        // Only the disks, yes.
        m.snapshot_create(100, "disks").await.unwrap();
        // One of when it had none goes back to a machine without them, which gets them when it starts from zero.
        m.set_folders(100, vec![folder("media", false)]).await.unwrap();
        assert!(e.vm().next.is_none());
        m.snapshot_return(100, "before").await.unwrap();
        assert_eq!((e.vm().settings, e.runtime().unwrap().folders), (had.clone(), vec![]));
        assert_eq!(e.vm().next.unwrap().folders, Some(vec![folder("media", false)]));
        // Given to one that is suspended, they wait too, and it goes on.
        m.set_folders(100, vec![]).await.unwrap();
        m.suspend(100).await.unwrap();
        m.set_folders(100, vec![folder("in", true)]).await.unwrap();
        assert!(e.vm().settings == had && e.vm().next.unwrap().folders.is_some());
        m.start(100).await.unwrap();
        assert!(e.went_on().is_some() && e.vm().settings == had && e.vm().next.is_some());
        lab.end().await;
    }

    #[test]
    fn what_qemu_is_told() {
        let a = options(512, &[("media".into(), "/run/a,b.sock".into()), ("in".into(), "/run/c.sock".into())]).join(" ");
        assert!(a.starts_with("-object memory-backend-memfd,id=ram,size=512M,share=on -machine memory-backend=ram "), "{a}");
        assert!(a.contains("-chardev socket,id=folder0,path=/run/a,,b.sock -device vhost-user-fs-pci,chardev=folder0,tag=media,addr=0xb.0,multifunction=on"), "{a}");
        assert!(a.ends_with("-chardev socket,id=folder1,path=/run/c.sock -device vhost-user-fs-pci,chardev=folder1,tag=in,addr=0xb.1"), "{a}");
    }
}
