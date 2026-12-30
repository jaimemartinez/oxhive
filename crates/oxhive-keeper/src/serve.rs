//! Answers the VM manager, and nobody else.

use crate::engine::Keeper;
use crate::host::Host;
use crate::proto::{Ask, Fault, MAX_QUESTION, Result};
use crate::things::FOLDERS;
use serde::Serialize;
use std::fs::Permissions;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::{FileTypeExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

const MAX_TALKS: usize = 8;
/// The unit starts it again without counting it as a failure.
const AGAIN: i32 = 75;
const TEND: Duration = Duration::from_secs(10);

pub struct Service {
    /// The only user that is served.
    pub uid: u32,
    pub keeper: Keeper,
    /// What starts the process that undoes a change: this program, but in the tests.
    pub program: PathBuf,
}

/// The number of a user, from the text of `/etc/passwd`.
pub fn uid_of(user: &str, users: &str) -> Option<u32> {
    users.lines().map(|l| l.split(':').collect::<Vec<_>>()).find(|f| f[0] == user)?.get(2)?.parse().ok()
}

/// What the unit of the service says of what it may do. Its helper may do the same.
const CONFINED: [&str; 19] = [
    "ProtectSystem=strict",
    "ReadWritePaths=-/etc/ssh/sshd_config.d -/etc/systemd -/etc/apt/apt.conf.d -/etc/tmpfiles.d",
    "ProtectHome=read-only",
    "PrivateTmp=yes",
    "RestrictAddressFamilies=AF_UNIX AF_NETLINK",
    "CapabilityBoundingSet=CAP_DAC_READ_SEARCH CAP_NET_ADMIN",
    "NoNewPrivileges=yes",
    "DevicePolicy=closed",
    "ProtectControlGroups=yes",
    "ProtectKernelLogs=yes",
    "ProtectKernelModules=yes",
    "ProtectClock=yes",
    "ProtectHostname=yes",
    "LockPersonality=yes",
    "MemoryDenyWriteExecute=yes",
    "RestrictNamespaces=yes",
    "RestrictRealtime=yes",
    "RestrictSUIDSGID=yes",
    "SystemCallArchitectures=native",
];
const CALLS: [&str; 2] = ["SystemCallFilter=@system-service", "SystemCallErrorNumber=EPERM"];

/// In a unit of its own. Inside the one of the service, systemd kills it too when somebody masks the service and stops it, and
/// nobody would undo the change.
pub fn start_watcher(host: &Host, program: &Path, dir: &Path, id: &str) -> std::result::Result<(), String> {
    let unit = format!("oxhive-keeper-undo-{id}.service");
    // It outlived the service.
    if host.runs(&unit) {
        return Ok(());
    }
    let (program, dir) = (program.to_str().ok_or("the name of this program is not text")?, dir.to_str().ok_or("the name of the folder is not text")?);
    let (name, data) = (format!("--unit={unit}"), format!("ReadWritePaths={dir}"));
    let mut a = vec!["--quiet", "--collect", "--no-ask-password", &name, "--description=Oxhive: undoes a change of the node that nobody confirms"];
    for p in CONFINED.iter().copied().chain(CALLS).chain(["Type=exec", "UMask=0022", "TasksMax=128", "MemoryMax=128M", &data]) {
        a.extend(["-p", p]);
    }
    a.extend(["--", program, "watch", id, "--data", dir]);
    host.ask("systemd-run", &a).map(drop)
}

/// Who did it is only kept to be shown.
fn person(by: &str) -> Result<&str> {
    let good = !by.is_empty() && by.len() <= 200 && !by.chars().any(char::is_control);
    good.then_some(by).ok_or_else(|| Fault::Refused("it does not say who asks".into()))
}

impl Service {
    fn answer(&self, ask: Ask) -> Result<serde_json::Value> {
        fn value(v: impl Serialize) -> Result<serde_json::Value> {
            serde_json::to_value(v).map_err(|e| Fault::Failed(e.to_string()))
        }
        let k = &self.keeper;
        match ask {
            Ask::Look { want } => value(k.look(&want)?),
            Ask::Parts {} => value(k.parts()?),
            Ask::Turn { part, on, by } => value(k.turn(part, on, person(&by)?)?),
            Ask::Show { thing, points, want, names, cards } => value(k.show(thing, &points, &want, &names, cards.as_ref())?),
            Ask::Make { thing, points, want, names, sum, seconds, by, cards, within } => {
                value(k.make_it(thing, &points, &want, &names, cards.as_ref(), &sum, seconds, within, person(&by)?, &|id| start_watcher(&k.host, &self.program, &k.dir, id))?)
            }
            Ask::Reached { id } => value(k.reached(&id)?),
            Ask::Confirm { id, by } => value(k.confirm(&id, person(&by)?)?),
            Ask::Drop { id, by } => value(k.drop_it(&id, person(&by)?)?),
            Ask::Power { how, by } => value(k.power(how, person(&by)?)?),
            Ask::Showback { thing } => value(k.show_back(thing)?),
            Ask::Back { thing, sum, seconds, by, within } => value(k.back(thing, &sum, seconds, within, person(&by)?, &|id| start_watcher(&k.host, &self.program, &k.dir, id))?),
        }
    }

    fn attend(&self, s: UnixStream) -> std::io::Result<()> {
        let peer = rustix::net::sockopt::socket_peercred(&s)?.uid.as_raw();
        if peer != self.uid {
            eprintln!("Refused: user {peer} is not the one of the VM manager");
            return Ok(());
        }
        s.set_read_timeout(Some(Duration::from_secs(5)))?;
        s.set_write_timeout(Some(Duration::from_secs(5)))?;
        let mut line = vec![];
        BufReader::new((&s).take(MAX_QUESTION)).read_until(b'\n', &mut line)?;
        let ask = if line.ends_with(b"\n") { serde_json::from_slice(&line).ok() } else { None };
        let answer = ask.ok_or_else(|| Fault::Refused("the question is not understood".into())).and_then(|a| self.answer(a));
        if let Err(Fault::Failed(e)) = &answer {
            eprintln!("Failed: {e}");
        }
        (&s).write_all(&serde_json::to_vec(&answer)?)
    }

    pub fn serve(self, dir: &Path) -> anyhow::Result<()> {
        // Before anybody is served: what nobody confirmed does not stay.
        match self.keeper.recover() {
            Ok(Some(id)) => start_watcher(&self.keeper.host, &self.program, &self.keeper.dir, &id).map_err(anyhow::Error::msg)?,
            Ok(None) => {}
            // It is tried again before the next change, and it is better to be there to say so.
            Err(e) => eprintln!("A change that nobody confirmed is not undone yet: {e}"),
        }
        std::fs::create_dir_all(dir)?;
        std::fs::set_permissions(dir, Permissions::from_mode(0o755))?;
        let path = dir.join("vm.sock");
        // Left by a previous run. Anything else is not ours to delete.
        if std::fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_socket()) {
            std::fs::remove_file(&path)?;
        }
        let listener = UnixListener::bind(&path)?;
        // Who may ask is decided for each connection: this is only to be found.
        std::fs::set_permissions(&path, Permissions::from_mode(0o666))?;
        println!("Serving at {}", path.display());
        let (this, talks) = (Arc::new(self), Arc::new(AtomicUsize::new(0)));
        let (tended, asked) = (this.clone(), talks.clone());
        // One that was already closed at the start would be again.
        let shut = |h: &Host| FOLDERS.map(|f| h.exists(f) && h.closed(f));
        let before = shut(&this.keeper.host);
        std::thread::spawn(move || {
            // The same trouble is told once.
            let mut last = String::new();
            loop {
                match tended.keeper.tend() {
                    Ok(done) => {
                        if done { println!("The firewall was put as it has to be") }
                        last.clear();
                    }
                    Err(e) if last != e.to_string() => { last = e.to_string(); eprintln!("The firewall may not be as it has to be: {last}") }
                    Err(_) => {}
                }
                if shut(&tended.keeper.host).iter().zip(before).any(|(now, before)| *now && !before) {
                    start_again(&path, &asked);
                }
                std::thread::sleep(TEND);
            }
        });
        for s in listener.incoming() {
            let Ok(s) = s else {
                std::thread::sleep(Duration::from_millis(100));
                continue;
            };
            let place = Place(talks.clone());
            // It is told by closing: only a broken manager asks so much at once.
            if talks.fetch_add(1, Ordering::SeqCst) >= MAX_TALKS {
                continue;
            }
            let this = this.clone();
            std::thread::spawn(move || {
                let _place = place;
                let _ = this.attend(s);
            });
        }
        Ok(())
    }
}

/// Ends this process so that systemd starts it with the folders that there are now. First nobody else comes in, and whoever is in
/// gets the answer: the manager waits when there is no socket.
fn start_again(socket: &Path, talks: &AtomicUsize) {
    println!("A folder of the system came after this service started. It starts again to be able to write there");
    let _ = std::fs::remove_file(socket);
    loop {
        // Those that were already in the queue are counted meanwhile.
        std::thread::sleep(Duration::from_millis(300));
        if talks.load(Ordering::SeqCst) == 0 {
            std::process::exit(AGAIN)
        }
    }
}

struct Place(Arc<AtomicUsize>);

impl Drop for Place {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_helper_is_confined_as_the_service() {
        let unit = include_str!("../../../packaging/systemd/oxhive-keeper.service");
        let (_, limits) = unit.split_once("UMask=0022\n").unwrap();
        let limits: Vec<_> = limits.lines().take_while(|l| *l != "[Install]").filter(|l| !l.is_empty() && !l.starts_with('#')).collect();
        let ours: Vec<_> = CONFINED.into_iter().chain(CALLS).chain(["TasksMax=128", "MemoryMax=128M"]).collect();
        assert_eq!(limits, ours);
        assert!(unit.contains(&format!("RestartForceExitStatus={AGAIN}\nSuccessExitStatus={AGAIN}\n")) && unit.contains("RuntimeDirectoryPreserve=restart\n"));
    }
}
