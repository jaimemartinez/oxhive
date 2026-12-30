//! Network drives connected from the page: shared folders (NFS, SMB) and drives of blocks (iSCSI, NVMe over TCP). `oxhive-shares`, which has root, mounts them; here they become
//! storage locations like any other, with their identity and without being waited for.

use super::*;
use crate::api::{Accepted, App};
use axum::Json;
use axum::extract::{Path as At, Query, State as Has};
use axum::routing::{delete, get, post};
use oxhive_shares::client;
use oxhive_shares::proto::{Ask, Fault, Found, SOCKET, Secret, Shares, State, What, Why, check_password};
use std::process::Stdio;

/// The service gives up before: after 40 s for a server that does not answer, and 150 s to prepare a drive.
/// But the kernel may need 12 minutes to be sure that no other node has it.
const CHANGE: Duration = Duration::from_secs(100);
const BLOCKS: Duration = Duration::from_secs(1000);

/// What somebody answered about what is in a drive of blocks.
#[derive(Default)]
struct Yes {
    erase: Option<String>,
    take: bool,
}
const LOOK: Duration = Duration::from_secs(5);
/// An NFS server gives no new locks for a while after it starts, so that whoever had them can ask for them again: 90 s
/// in Linux if nobody changed it. This is longer, so that one that has just started is not refused.
const FOR_LOCKS: Duration = Duration::from_secs(if cfg!(test) { 22 } else { 120 });

/// Where it is asked, and the drives that wait for the locks of their server, with how to stop waiting.
pub(super) struct Socket(RwLock<PathBuf>, Mutex<BTreeMap<String, Arc<tokio::sync::Notify>>>);

impl Default for Socket {
    fn default() -> Self {
        Self(RwLock::new(SOCKET.into()), Default::default())
    }
}

const NO_LOCKS: &str = "its server answers, and gives no locks yet. A server that has just started does so for a while. It is waited for up to 2 minutes";

fn told(e: Fault) -> Error {
    let m = storage::capital(&e.message);
    match e.why {
        Why::Refused => Error::bad(m),
        Why::Missing => Error::not_found(m),
        _ => Error::conflict(m),
    }
}

impl Manager {
    pub fn use_shares(&self, socket: PathBuf) {
        *self.drives.0.write().unwrap() = socket;
    }

    async fn ask_shares<T: serde::de::DeserializeOwned + Send + 'static>(&self, ask: Ask, limit: Duration) -> std::result::Result<T, Fault> {
        let socket = self.drives.0.read().unwrap().clone();
        let answer = storage::aside(limit + Duration::from_secs(5), move || client::ask(&socket, &ask, limit)).await;
        answer.unwrap_or_else(|| Err(Fault::new(Why::Absent, "the network drives module (oxhive-shares) does not answer")))
    }

    /// Whether the server gives locks, which may take a while. In a program apart: the question cannot be taken back, and
    /// while it is open the drive cannot be disconnected.
    async fn locks_given(&self, name: &str, folder: &Path) -> Result<()> {
        let file = folder.join(format!(".oxhive-lock-{}", self.storage.server_id()));
        let mut flock = tokio::process::Command::new("flock");
        flock.arg("--nonblock").arg(&file).arg("true");
        #[cfg(test)]
        if folder.join("no-locks").exists() {
            flock = tokio::process::Command::new("sh");
            flock.arg("-c").arg("while [ -e \"$0\" ]; do sleep 0.1; done").arg(folder.join("no-locks"));
        }
        // What goes wrong here is told by what comes after, which takes the real one.
        let Ok(mut asked) = flock.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).kill_on_drop(true).spawn() else { return Ok(()) };
        let mut r = Ok(());
        if tokio::time::timeout(Duration::from_secs(1), asked.wait()).await.is_err() {
            let quit = Arc::new(tokio::sync::Notify::new());
            self.drives.1.lock().unwrap().insert(name.into(), quit.clone());
            r = tokio::select! {
                _ = asked.wait() => Ok(()),
                _ = quit.notified() => Err(Error::conflict("It was not connected: somebody cancelled it")),
                _ = tokio::time::sleep(FOR_LOCKS) => Err(Error::conflict(format!("It was not connected: its server answers, but in {} seconds it has given no locks, and without them two nodes could write to the same disk. Look at the locks of the server", FOR_LOCKS.as_secs()))),
            };
            self.drives.1.lock().unwrap().remove(name);
            if r.is_err() {
                let _ = tokio::time::timeout(LOOK, asked.kill()).await;
            }
        }
        storage::aside(LOOK, move || drop(std::fs::remove_file(file))).await;
        r
    }

    /// Connects it and makes it a location. With the name of one that is there, it changes its password.
    async fn connect_share(&self, name: &str, what: What, password: Option<Secret>, safe: Option<SafeWrites>, yes: Yes) -> Result<()> {
        storage::check_name(name)?;
        let now: Shares = self.ask_shares(Ask::Look {}, LOOK).await.map_err(told)?;
        let old = now.shares.iter().find(|s| s.name == name);
        let location = self.storage.site(Some(name)).ok();
        if location.as_ref().is_some_and(|l| old.is_none_or(|o| o.folder != l.root())) {
            return Err(Error::conflict(format!("There is already a location called {name}")));
        }
        if let Some(l) = &location {
            self.unhand(l.clone()).await;
        }
        let ask = Ask::Connect { name: name.into(), what: what.clone(), password, erase: yes.erase, take: yes.take };
        let folder: PathBuf = self.ask_shares(ask, if what.is_blocks() { BLOCKS } else { CHANGE }).await.map_err(told)?;
        if location.is_some() {
            self.ready(Some(name)).await?;
            return safe.map_or(Ok(()), |s| self.set_safe_writes(name, s));
        }
        let given = if matches!(what, What::Nfs { .. }) { self.locks_given(name, &folder).await } else { Ok(()) };
        let added = match given {
            Ok(()) => self.add_location(name, &folder.to_string_lossy()).await,
            e => e,
        };
        let Err(mut e) = added else { return safe.map_or(Ok(()), |s| self.set_safe_writes(name, s)) };
        // Nothing half done: it was only connected for this.
        if old.is_none() {
            let _ = self.ask_shares::<Option<String>>(Ask::Disconnect { name: name.into(), force: false, keeps: true }, CHANGE).await;
        }
        if e.message.starts_with("Nothing can be written") {
            e.message = match what {
                What::Nfs { .. } => format!("It was connected, but this node may not write there. On the server, make the folder of user number {}, or let it write there", now.uid),
                What::Smb { user, .. } => format!("It was connected, but {user} may not write there. Change it on the server"),
                _ => "It was connected, but nothing can be written in it: the server may only let it be read".into(),
            };
        }
        Err(e)
    }

    /// Forgets the location, if no machine has disks there, and disconnects the drive. What is in it stays.
    async fn disconnect_share(self: &Arc<Self>, name: &str, force: bool) -> Result<()> {
        // It undoes by itself what it had done.
        if let Some(quit) = self.drives.1.lock().unwrap().get(name) {
            quit.notify_one();
            return Ok(());
        }
        let now: Shares = self.ask_shares(Ask::Look {}, LOOK).await.map_err(told)?;
        let share = now.shares.iter().find(|s| s.name == name).ok_or_else(|| Error::not_found(format!("There is no network drive called {}", name.escape_debug())))?;
        let location = self.storage.site(Some(name)).ok().filter(|l| l.root() == share.folder);
        // With the location goes its answer.
        let keeps = self.safe_writes(name) == SafeWrites::Yes;
        let open = self.open_copies_in(name);
        if location.is_some() {
            self.remove_location(name).await?;
        }
        let ask = || Ask::Disconnect { name: name.into(), force, keeps };
        let mut done = self.ask_shares::<Option<String>>(ask(), CHANGE).await;
        // The file that was just closed may need a moment.
        for _ in 0..10 {
            if !done.as_ref().is_err_and(|e| e.why == Why::Busy) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(300)).await;
            done = self.ask_shares(ask(), CHANGE).await;
        }
        if let (Err(_), Some(l)) = (&done, location) {
            // Otherwise it would go on connected and be nowhere.
            self.return_location(l)?;
            self.return_open_copies(open)?;
        }
        if done.as_ref().is_err_and(|e| e.why == Why::Busy) {
            // What has it open may be this program, that cannot close a file of a server that does not answer.
            let folder = share.folder.clone();
            if storage::aside(Duration::from_secs(3), move || storage::space(&folder).is_ok()).await != Some(true) {
                return Err(Error::conflict(format!("The server of {name} does not answer, so what was not written yet cannot be finished. It can be left behind if it is gone for good")));
            }
        }
        match done.map_err(told)? {
            // It is no longer here, but this is not to be taken for a good end.
            Some(what) => Err(Error::conflict(format!("{name} was disconnected, but {what}"))),
            None => Ok(()),
        }
    }

    /// When the server of a location went away and came back the last time. Nothing if it is not a drive connected from here.
    pub(super) async fn when_it_broke(&self, site: &storage::Site) -> Result<Option<u64>> {
        let now: Shares = match self.ask_shares(Ask::Look {}, LOOK).await {
            Ok(n) => n,
            // The folder of a test, without the service.
            #[cfg(test)]
            Err(_) => return Ok(None),
            #[cfg(not(test))]
            Err(e) => return Err(told(e)),
        };
        Ok(now.shares.iter().find(|s| Some(s.name.as_str()) == site.name()).and_then(|s| s.broke))
    }

    /// Only where it was tried: with SMB there is no way to ask it for each write of a disk.
    pub async fn write_safely(self: &Arc<Self>, name: &str, on: bool) -> Result<()> {
        let site = self.storage.site(Some(name)).map_err(|e| Error::not_found(e.message))?;
        if on {
            let now: Shares = self.ask_shares(Ask::Look {}, LOOK).await.map_err(told)?;
            if !now.shares.iter().any(|s| s.name == name && s.folder == site.root() && s.what.is_blocks()) {
                return Err(Error::conflict(format!("{name} is not a drive of iSCSI or NVMe connected from here, and with others it cannot be done")));
            }
        }
        self.keep_each_write(&site, on).await?;
        if on { self.write_disks_safely(Some(name), None).await } else { Ok(()) }
    }

    /// Which locations are network drives connected from here, and why one is not connected.
    pub(super) async fn name_shares(&self, all: &mut [Value]) {
        let Ok(now) = self.ask_shares::<Shares>(Ask::Look {}, LOOK).await else { return };
        for (l, s) in all.iter_mut().filter_map(|l| now.shares.iter().find(|s| l["name"] == s.name && l["path"] == json!(s.folder)).map(|s| (l, s))) {
            l["share"] = json!(s.what);
            if let Some(why) = s.problem.as_ref().filter(|_| s.state == State::Waiting) {
                l["problem"] = json!(format!("{} is not connected: {why}. It is tried again by itself", s.name));
            }
            // The one of NFS was already said, and one that says that it has no cache has nothing to ask.
            if matches!(s.what, What::Nfs { .. }) || s.cache == Some(false) {
                continue;
            }
            let answer = self.safe_writes(&s.name);
            l["safe_writes"] = json!(answer);
            if s.what.is_blocks() && l["safely"].is_null() {
                l["safely"] = json!({ "since": null, "left": [] });
            }
            if let Some(since) = l["safely"]["since"].as_u64() {
                let left: Vec<String> = l["safely"]["left"].as_array().into_iter().flatten()
                    .map(|d| format!("disk {} of {} ({})", d["disk"], d["name"].as_str().unwrap_or_default(), d["why"].as_str().unwrap_or_default())).collect();
                // All of them keep each write, and did when it went away.
                if left.is_empty() && s.broke.is_none_or(|b| b > since) {
                    continue;
                }
                if !left.is_empty() && let Some(all) = l["warnings"].as_array_mut() {
                    all.push(json!(format!("It writes safely, but not in all its disks. These can still lose what was saved just before a power cut of its server: {}", left.join(", "))));
                }
            }
            if let (Some(always), Some(all)) = (answer.warning_of_a_cache(), l["warnings"].as_array_mut()) {
                all.extend(s.broke.map(|at| json!(format!("Its server went away and came back, the last time at {}. If it lost its power, what machines had saved just before can be missing. Look at what they were doing then", utc(at)))));
                all.push(always.into());
            }
        }
    }
}

/// The server of a drive may be in any place of the world, and this is not only for the page.
fn utc(at: u64) -> String {
    let t = time::OffsetDateTime::from_unix_timestamp(at as i64).unwrap_or(time::OffsetDateTime::UNIX_EPOCH);
    format!("{:04}-{:02}-{:02} {:02}:{:02} UTC", t.year(), t.month() as u8, t.day(), t.hour(), t.minute())
}

/// To be merged with the routes that need a session.
pub(crate) fn bridge() -> axum::Router<App> {
    axum::Router::new()
        .route("/shares", get(list).post(connect))
        .route("/shares/examine", post(examine))
        .route("/shares/{name}", delete(disconnect))
}

async fn list(Has(app): Has<App>) -> Json<Value> {
    Json(match app.manager.ask_shares::<Shares>(Ask::Look {}, LOOK).await {
        Ok(mut s) => {
            let waiting = app.manager.drives.1.lock().unwrap();
            for s in s.shares.iter_mut().filter(|s| waiting.contains_key(&s.name)) {
                (s.state, s.problem) = (State::Changing, Some(NO_LOCKS.into()));
            }
            json!({ "state": "ok", "user": s.uid, "shares": s.shares })
        }
        Err(e) => json!({ "state": "absent", "message": e.message, "shares": [] }),
    })
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum ShareKind {
    Nfs,
    Smb,
    Iscsi,
    Nvme,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NewShare {
    /// The one of the storage location that it will be. To examine a drive it is not needed.
    #[serde(default)]
    name: String,
    kind: ShareKind,
    server: String,
    /// In NFS, the complete path of the folder in the server. In SMB, the name of the shared folder. In iSCSI and NVMe, the
    /// name of the target.
    folder: String,
    /// Of iSCSI and NVMe, if it is not the usual one.
    #[serde(default)]
    port: Option<u16>,
    /// Which of the drives of the target: 0 is the first one in iSCSI, and 1 in NVMe.
    #[serde(default)]
    number: Option<u16>,
    #[serde(default)]
    user: Option<String>,
    #[serde(default)]
    domain: Option<String>,
    #[serde(default)]
    password: Option<String>,
    /// Whether its server keeps in a power cut what it confirms: it does not say it until it is on its drive, or a battery protects its memory.
    #[serde(default)]
    safe_writes: Option<SafeWrites>,
    /// Everything in this drive of blocks is lost: the `seal` of what was seen when it was examined.
    #[serde(default)]
    erase: Option<String>,
    /// Another node had this drive and did not leave it well, and somebody made sure that it is off.
    #[serde(default)]
    take: bool,
}

impl NewShare {
    fn understood(&mut self) -> Result<(What, Option<Secret>)> {
        let (server, folder, user, domain) = (self.server.clone(), self.folder.clone(), self.user.clone().unwrap_or_default(), self.domain.clone().unwrap_or_default());
        let what = match self.kind {
            ShareKind::Nfs => What::Nfs { server, path: folder },
            ShareKind::Smb => What::Smb { server, share: folder, user, domain },
            ShareKind::Iscsi => What::Iscsi { server, port: self.port.unwrap_or(3260), target: folder, lun: self.number.unwrap_or(0), user },
            ShareKind::Nvme => What::Nvme { server, port: self.port.unwrap_or(4420), nqn: folder, space: self.number.unwrap_or(1).into() },
        };
        what.check().map_err(told)?;
        let password = self.password.take().filter(|p| !p.is_empty()).map(Secret);
        if let Some(p) = &password {
            check_password(p).map_err(told)?;
        }
        Ok((what, password))
    }
}

/// What is in a drive of blocks. It is connected for a moment and nothing is written.
async fn examine(Has(app): Has<App>, Json(mut b): Json<NewShare>) -> Result<Json<Found>> {
    let (what, password) = b.understood()?;
    app.manager.ask_shares(Ask::Examine { what, password }, CHANGE).await.map(Json).map_err(told)
}

async fn connect(Has(app): Has<App>, Json(mut b): Json<NewShare>) -> Result<Accepted> {
    let (what, password) = b.understood()?;
    storage::check_name(&b.name)?;
    let action = format!("connect network drive {}", b.name);
    Ok(app.run(&action, None, |m| async move { m.connect_share(&b.name, what, password, b.safe_writes, Yes { erase: b.erase, take: b.take }).await }))
}

#[derive(Deserialize)]
struct Leaving {
    /// Although its server does not answer: what had not reached it is lost.
    #[serde(default)]
    force: bool,
}

async fn disconnect(Has(app): Has<App>, At(name): At<String>, Query(q): Query<Leaving>) -> Accepted {
    let action = format!("disconnect network drive {}", name.escape_debug());
    app.run(&action, None, |m| async move { m.disconnect_share(&name, q.force).await })
}

#[cfg(all(test, unix))]
mod tests {
    //! With a service that pretends to mount, to see what is done with its answers. The real one is in
    //! packaging/trial/remote-drives.py.

    use super::super::storage::tests::{Drives, message};
    use super::*;
    use oxhive_shares::proto::Share;
    use std::io::{BufRead, BufReader, Write};

    #[derive(Default)]
    struct Fake {
        shares: Vec<Share>,
        passwords: Vec<Option<Secret>>,
        /// What it answers to the next change.
        fails: Option<Fault>,
        /// What it says of a drive that left without all being confirmed.
        unsure: Option<String>,
    }

    fn begin(root: PathBuf) -> (PathBuf, Arc<Mutex<Fake>>) {
        let socket = root.join("shares.sock");
        let listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
        let fake = Arc::new(Mutex::new(Fake::default()));
        let mine = fake.clone();
        std::thread::spawn(move || {
            for s in listener.incoming() {
                let mut s = s.unwrap();
                let mut line = String::new();
                BufReader::new(&s).read_line(&mut line).unwrap();
                let mut f = mine.lock().unwrap();
                let answer: std::result::Result<Value, Fault> = match serde_json::from_str(&line).unwrap() {
                    Ask::Look {} => Ok(json!(Shares { uid: 990, shares: f.shares.clone() })),
                    _ if f.fails.is_some() => Err(f.fails.take().unwrap()),
                    Ask::Connect { name, what, password, .. } => {
                        let folder = root.join("far").join(&name);
                        std::fs::create_dir_all(&folder).unwrap();
                        f.shares.retain(|s| s.name != name);
                        f.shares.push(Share { name, what, folder: folder.clone(), state: State::Connected, problem: None, broke: None, cache: None });
                        f.passwords.push(password);
                        Ok(json!(folder))
                    }
                    Ask::Examine { .. } => unreachable!(),
                    Ask::Disconnect { name, .. } => {
                        f.shares.retain(|s| s.name != name);
                        Ok(json!(f.unsure.take()))
                    }
                };
                s.write_all(&serde_json::to_vec(&answer).unwrap()).unwrap();
            }
        });
        (socket, fake)
    }

    fn smb() -> What {
        What::Smb { server: "nas".into(), share: "machines".into(), user: "ana".into(), domain: String::new() }
    }

    /// As the server of NFS does for a while after it starts, or for ever.
    #[tokio::test]
    async fn a_server_that_gives_no_locks_yet_is_waited_for() {
        let d = Drives::new().await;
        let m = d.lab.0.clone();
        let (socket, fake) = begin(d.root.0.clone());
        m.use_shares(socket);
        let nfs = || What::Nfs { server: "nas".into(), path: "/machines".into() };
        let no = d.root.0.join("far/nas/no-locks");
        std::fs::create_dir_all(no.parent().unwrap()).unwrap();
        std::fs::write(&no, "").unwrap();
        let connect = || tokio::spawn({ let m = m.clone(); async move { m.connect_share("nas", nfs(), None, None, Yes::default()).await } });
        let none = || fake.lock().unwrap().shares.is_empty() && m.storage.site(Some("nas")).is_err();
        let waits = async || while !m.drives.1.lock().unwrap().contains_key("nas") { tokio::time::sleep(Duration::from_millis(20)).await };
        // Never.
        let e = connect().await.unwrap().unwrap_err().message;
        assert!(e.contains("has given no locks") && none(), "{e}");
        // Cancelled.
        let new = connect();
        waits().await;
        m.disconnect_share("nas", false).await.unwrap();
        let e = new.await.unwrap().unwrap_err().message;
        assert!(e.contains("cancelled") && none(), "{e}");
        // Late.
        let new = connect();
        waits().await;
        assert!(m.storage.site(Some("nas")).is_err());
        std::fs::remove_file(&no).unwrap();
        new.await.unwrap().unwrap();
        assert!(m.drives.1.lock().unwrap().is_empty() && m.storage.site(Some("nas")).is_ok());
        assert!(std::fs::read_dir(d.root.0.join("far/nas")).unwrap().all(|f| !f.unwrap().file_name().to_string_lossy().starts_with(".oxhive-lock")));
    }

    /// It takes longer than what a drive that does not answer is waited for.
    #[tokio::test]
    async fn a_drive_whose_server_gives_its_locks_late_is_connected() {
        let d = Drives::new().await;
        let m = d.lab.0.clone();
        let (socket, _fake) = begin(d.root.0.clone());
        m.use_shares(socket);
        let no = d.root.0.join("far/nas/no-locks");
        std::fs::create_dir_all(no.parent().unwrap()).unwrap();
        std::fs::write(&no, "").unwrap();
        let what = What::Nfs { server: "nas".into(), path: "/machines".into() };
        let new = tokio::spawn({ let m = m.clone(); async move { m.connect_share("nas", what, None, None, Yes::default()).await } });
        tokio::time::sleep(storage::PATIENCE + Duration::from_secs(3)).await;
        std::fs::remove_file(&no).unwrap();
        new.await.unwrap().unwrap();
        assert!(m.storage.site(Some("nas")).is_ok());
    }

    #[tokio::test]
    async fn a_network_drive_is_a_location_and_nothing_is_left_halfway() {
        let d = Drives::new().await;
        let m = d.lab.0.clone();
        let (socket, fake) = begin(d.root.0.clone());
        assert!(message(m.connect_share("nas", smb(), None, None, Yes::default())).await.contains("not running"));
        m.use_shares(socket);
        let secret = || Some(Secret("hunter2".into()));
        assert!(message(m.connect_share("a", smb(), secret(), None, Yes::default())).await.contains("already a location"));
        fake.lock().unwrap().fails = Some(Fault::new(Why::Failed, "nas does not accept that user and password"));
        assert!(message(m.connect_share("nas", smb(), secret(), None, Yes::default())).await.contains("Nas does not accept"));
        // A folder of another location, here: it is disconnected again.
        std::fs::create_dir_all(d.root.0.join("far/nas")).unwrap();
        std::fs::copy(d.root.0.join("a/oxhive-location.json"), d.root.0.join("far/nas/oxhive-location.json")).unwrap();
        assert!(message(m.connect_share("nas", smb(), secret(), None, Yes::default())).await.contains("part of location a"));
        assert!(fake.lock().unwrap().shares.is_empty() && m.storage.site(Some("nas")).is_err());
        std::fs::remove_dir_all(d.root.0.join("far")).unwrap();

        m.connect_share("nas", smb(), secret(), Some(SafeWrites::No), Yes::default()).await.unwrap();
        let place = async || m.storage().await.into_iter().find(|l| l["name"] == "nas").unwrap();
        let l = place().await;
        assert_eq!((&l["ready"], &l["share"]["user"], &l["share"]["kind"]), (&json!(true), &json!("ana"), &json!("smb")));
        assert!(!l.to_string().contains("hunter2"));
        assert!(!std::fs::read_to_string(d.lab.1.join("locations.json")).unwrap().contains("hunter2"));
        assert!(std::fs::read_to_string(d.lab.1.join("locations.json")).unwrap().contains(r#""safe_writes": "no""#));

        // What can be lost without anybody noticing is said, and more once it may have happened.
        let warnings = async || place().await["warnings"].as_array().unwrap().iter().map(|w| w.as_str().unwrap().to_string()).collect::<Vec<_>>();
        assert!(warnings().await.iter().any(|w| w.contains("only in its memory")));
        fake.lock().unwrap().shares[0].broke = Some(1_766_694_660);
        assert!(warnings().await.iter().any(|w| w.contains("came back, the last time at 2025-12-25 20:31 UTC")));
        for (answer, cache, many) in [(SafeWrites::Unknown, None, 2), (SafeWrites::No, Some(true), 2), (SafeWrites::Yes, Some(true), 0), (SafeWrites::No, Some(false), 0)] {
            m.set_safe_writes("nas", answer).unwrap();
            fake.lock().unwrap().shares[0].cache = cache;
            assert_eq!(warnings().await.iter().filter(|w| w.contains("saved")).count(), many, "{answer:?} {cache:?}");
        }
        assert_eq!(place().await["safe_writes"], json!(null), "it says that it has no cache");
        fake.lock().unwrap().shares[0].cache = None;

        // Its password changes, with disks in it, and it is the same location.
        let id = d.machine("one", &[Some("nas")]).await;
        let mark = m.storage.site(Some("nas")).unwrap().mark().to_string();
        m.connect_share("nas", smb(), Some(Secret("other".into())), None, Yes::default()).await.unwrap();
        assert_eq!(fake.lock().unwrap().passwords.last().unwrap().as_ref().unwrap().0, "other");
        assert_eq!(m.storage.site(Some("nas")).unwrap().mark(), mark);
        assert!(message(m.disconnect_share("nas", true)).await.contains("1 disks"));

        m.delete(id).await.unwrap();
        m.clean_leftovers().await;
        // It does not go: it stays in the list, with its answer.
        fake.lock().unwrap().fails = Some(Fault::new(Why::Absent, "its server does not answer"));
        assert!(message(m.disconnect_share("nas", false)).await.contains("does not answer"));
        {
            let mut f = fake.lock().unwrap();
            f.shares[0].state = State::Waiting;
            f.shares[0].problem = Some("nobody answers on port 445".into());
        }
        let l = place().await;
        assert!(l["problem"].as_str().unwrap().contains("nobody answers on port 445"), "{l}");
        assert!(std::fs::read_to_string(d.lab.1.join("locations.json")).unwrap().contains(r#""safe_writes": "no""#));
        fake.lock().unwrap().unsure = Some("its server did not confirm everything".into());
        let said = message(m.disconnect_share("nas", false)).await;
        assert!(said.contains("nas was disconnected, but its server did not confirm everything"), "{said}");
        assert!(m.storage.site(Some("nas")).is_err() && fake.lock().unwrap().shares.is_empty());
        assert!(d.root.0.join("far/nas/oxhive-location.json").exists(), "what is in it stays");
    }

    /// What an encrypted machine was before stays in a drive that does not answer, and the drive does not leave.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_drive_that_does_not_leave_goes_on_telling_its_open_copies() {
        for comes_back in [true, false] {
            let d = Drives::new().await;
            let m = d.lab.0.clone();
            let (socket, fake) = begin(d.root.0.clone());
            m.use_shares(socket);
            super::super::keys::tests::begin(&m).await;
            m.connect_share("nas", smb(), Some(Secret("x".into())), Some(SafeWrites::Yes), Yes::default()).await.unwrap();
            let id = d.machine("one", &[Some("nas")]).await;
            let vm = m.entry(id).unwrap().vm();
            let old = m.disk_file(&vm, 0).unwrap();
            let held = m.hold(Manager::spots_of(&vm).collect()).unwrap();
            assert!(message(m.encrypt_disks(id)).await.contains("could not be deleted yet"));
            m.move_disk(id, 0, Some("b".into())).await.unwrap();
            let told = vec![(id, Some("nas".to_string()), old.clone())];
            assert_eq!(m.open_copies(), told);

            // It answers, and what is there cannot be deleted: nothing is even asked.
            let aside = d.root.0.join("aside");
            std::fs::rename(&old, &aside).unwrap();
            std::fs::create_dir(&old).unwrap();
            drop(held);
            assert!(message(m.disconnect_share("nas", false)).await.contains("could not be deleted"));
            assert!(m.storage.site(Some("nas")).is_ok() && fake.lock().unwrap().shares.len() == 1);

            let (nas, away) = (d.root.0.join("far/nas"), d.root.0.join("away"));
            std::fs::rename(&nas, &away).unwrap();
            let there = away.join(old.strip_prefix(&nas).unwrap());
            std::fs::remove_dir(&there).unwrap();
            std::fs::rename(&aside, &there).unwrap();
            fake.lock().unwrap().fails = Some(Fault::new(Why::Absent, "its server does not answer"));
            assert!(message(m.disconnect_share("nas", false)).await.contains("does not answer"));
            assert!(m.storage.site(Some("nas")).is_ok());
            // What nobody has to delete any more is forgotten here.
            m.clean_leftovers().await;
            assert_eq!(m.open_copies(), told);
            let name = old.file_name().unwrap().to_str().unwrap();
            for list in ["leftovers.json", "open-copies.json"] {
                assert!(std::fs::read_to_string(d.lab.1.join(list)).unwrap().contains(name), "{list}, for the next server");
            }

            if comes_back {
                std::fs::rename(&away, &nas).unwrap();
                m.clean_leftovers().await;
                assert!(!old.exists() && m.open_copies().is_empty(), "deleted as soon as it can be");
                m.disconnect_share("nas", false).await.unwrap();
            } else {
                m.disconnect_share("nas", true).await.unwrap();
                m.clean_leftovers().await;
                assert!(there.exists() && m.open_copies().is_empty(), "it was said before removing it");
            }
            assert!(m.storage.site(Some("nas")).is_err() && fake.lock().unwrap().shares.is_empty());
        }
    }
}
