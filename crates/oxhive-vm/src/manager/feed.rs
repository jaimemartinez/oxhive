//! The process that hands over a backup, or the disks that a machine has in another platform, to the machine that runs from it.
//!
//! It is apart from the server so that the machine goes on when the server restarts, and it ends
//! by itself when the note that asked for it is gone.

use super::origin::{Far, Side, There};
use super::write_atomic;
use anyhow::{Context, Result, bail};
use oxhive_backup::serve::{Export, Server};
use oxhive_backup::{Reader, Repo, Secret};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

#[derive(Serialize, Deserialize)]
pub(super) struct Source {
    pub dir: PathBuf,
    pub key: Option<PathBuf>,
    pub backup: String,
}

#[derive(Serialize, Deserialize)]
pub struct Feed {
    pub(super) state: PathBuf,
    /// While it exists, somebody needs this.
    pub(super) note: PathBuf,
    pub(super) socket: Option<PathBuf>,
    pub(super) port: Option<u16>,
    /// Where the keys must not be.
    pub(super) repos: Vec<PathBuf>,
    /// The best first. The others may fail.
    pub(super) from: Vec<Source>,
    /// Name to share it with, and disk of the backup.
    pub(super) exports: Vec<(String, String)>,
    /// They are in another platform. Which one, and its session, are told by the standard input: anybody in the node can see how a
    /// process was called.
    #[serde(default)]
    pub(super) far: Option<Vec<FarExport>>,
}

/// Its place in the machine there, and the size that it has here.
#[derive(Serialize, Deserialize)]
pub(super) struct FarExport {
    pub name: String,
    pub disk: usize,
    pub size: u64,
}

#[derive(Serialize, Deserialize)]
pub(super) struct Told {
    pub there: There,
    /// Empty if nobody has signed in yet.
    pub session: String,
}

/// What it tells the server, through a file.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
pub(super) struct State {
    pub port: Option<u16>,
    pub trouble: Option<String>,
    /// Requests that ended with an error.
    pub failures: u64,
    /// Those for which all that was asked with them is answered (`oxhive_backup::serve`). A version before this one does not say it.
    #[serde(default)]
    pub settled: Option<u64>,
    /// The last question of the server when `failures` was counted, or 0. A version before this one does not say it.
    #[serde(default)]
    pub asked: Option<u64>,
    /// Of another platform: why what had come is no use, for ever.
    #[serde(default)]
    pub broken: Option<String>,
    /// Somebody has to sign in there again.
    #[serde(default)]
    pub needs_session: bool,
    /// The last question in `CHECK` after which all was seen to be there as it was.
    #[serde(default)]
    pub checked: u64,
}

/// Where the server writes the number of its question, beside the state.
pub(super) const ASKED: &str = "arrive-asked";
/// Where it asks whether what the disks come from is still as it was.
pub(super) const CHECK: &str = "arrive-check";

fn open(s: &Source, repos: &[PathBuf], exports: &[(String, String)]) -> Result<Vec<Reader>> {
    let repos: Vec<_> = repos.iter().map(PathBuf::as_path).collect();
    let secret = s.key.as_ref().map(|k| Secret::from_file(k, &repos)).transpose()?;
    let repo = Arc::new(Repo::open_existing(&s.dir, secret.as_ref())?);
    let b = repo.get(&s.backup)?;
    exports.iter().map(|(_, disk)| Reader::open(&repo, &b, disk)).collect()
}

pub fn main(request: &str) -> Result<()> {
    let f: Feed = serde_json::from_str(request)?;
    if let Some(disks) = &f.far {
        return far(&f, disks);
    }
    let mut found: Vec<Vec<Reader>> = f.exports.iter().map(|_| vec![]).collect();
    let mut why = None;
    for s in &f.from {
        match open(s, &f.repos, &f.exports) {
            Ok(readers) => readers.into_iter().zip(&mut found).for_each(|(r, l)| l.push(r)),
            Err(e) => why = why.or(Some(e)),
        }
    }
    if let Some(e) = why.filter(|_| found.iter().any(Vec::is_empty)) {
        bail!("{e:#}");
    }
    let exports = f.exports.iter().zip(found).map(|((name, _), r)| Ok((name.clone(), Export::new(r)?))).collect::<Result<HashMap<_, _>>>()?;
    let server = Server::new(exports);
    serve(&f, &server, |_, _| {})
}

fn far(f: &Feed, disks: &[FarExport]) -> Result<()> {
    let mut line = String::new();
    std::io::BufRead::read_line(&mut std::io::stdin().lock(), &mut line)?;
    let Told { there, session } = serde_json::from_str(&line)?;
    let host = there.host.clone();
    let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().thread_stack_size(8 << 20).build()?;
    let from = runtime.block_on(Far::new(there, session))?;
    let export = |d: &FarExport| -> Result<(String, Export)> { Ok((d.name.clone(), Export::of(vec![Box::new(Side { far: from.clone(), disk: d.disk, size: d.size })])?)) };
    let server = Server::of(disks.iter().map(export).collect::<Result<_>>()?, &host);
    runtime.spawn(from.clone().follow());
    // What is asked, and what was found.
    let (mut looking, mut checked) = (None::<(u64, tokio::task::JoinHandle<bool>)>, 0);
    serve(f, &server, |state, dir| {
        let wanted: u64 = std::fs::read_to_string(dir.join(CHECK)).ok().and_then(|t| t.trim().parse().ok()).unwrap_or(0);
        if let Some((n, _)) = looking.take_if(|(_, l)| l.is_finished()).map(|(n, l)| (n, runtime.block_on(l).unwrap_or(false))).filter(|(_, good)| *good) {
            checked = n;
        }
        if looking.is_none() && wanted > checked {
            let from = from.clone();
            looking = Some((wanted, runtime.spawn(async move {
                let good = from.look(true).await.is_ok();
                if !good {
                    tokio::time::sleep(Duration::from_secs(2)).await;
                }
                good
            })));
        }
        let health = from.health();
        (state.checked, state.needs_session) = (checked, health.needs_session);
        let session = health.needs_session.then(|| format!("the session with {host} has ended"));
        state.trouble = health.broken.clone().or(session).or(state.trouble.take());
        state.broken = health.broken;
    })?;
    // Nobody needs it any more.
    runtime.block_on(from.leave());
    Ok(())
}

/// Until the note is gone. `more` says what is particular of what it reads.
fn serve(f: &Feed, server: &Arc<Server>, mut more: impl FnMut(&mut State, &Path)) -> Result<()> {
    let port = listen(f, server)?;
    let mut last = None;
    loop {
        if !f.note.exists() {
            return Ok(());
        }
        // Read before counting: every error that was answered before the question is in what it is told.
        let asked = std::fs::read_to_string(f.state.with_file_name(ASKED)).ok().and_then(|t| t.trim().parse().ok()).unwrap_or(0);
        let mut now = State { asked: Some(asked), port, trouble: server.trouble(), settled: Some(server.settled()), failures: server.failures(), ..Default::default() };
        more(&mut now, f.state.parent().unwrap_or(Path::new("")));
        if last.as_ref() != Some(&now) {
            // With the drive full there is nowhere to say it, and handing over data matters more.
            if write_atomic(&f.state, &serde_json::to_vec(&now)?).is_ok() {
                last = Some(now);
            }
        }
        std::thread::sleep(Duration::from_millis(300));
    }
}

#[cfg(unix)]
fn listen(f: &Feed, server: &Arc<Server>) -> Result<Option<u16>> {
    use std::os::unix::fs::PermissionsExt;
    let path = f.socket.as_ref().context("no socket")?;
    let _ = std::fs::remove_file(path);
    let l = std::os::unix::net::UnixListener::bind(path)?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    let server = server.clone();
    std::thread::spawn(move || {
        for c in l.incoming().flatten() {
            let server = server.clone();
            std::thread::spawn(move || server.attend(Box::new(c)));
        }
    });
    Ok(None)
}

#[cfg(not(unix))]
fn listen(f: &Feed, server: &Arc<Server>) -> Result<Option<u16>> {
    // The same as before, if there was one: a machine that is running looks for it there.
    let l = std::net::TcpListener::bind(("127.0.0.1", f.port.unwrap_or(0))).context("its port is in use")?;
    let port = l.local_addr()?.port();
    let server = server.clone();
    std::thread::spawn(move || {
        for c in l.incoming().flatten() {
            let _ = c.set_nodelay(true);
            let server = server.clone();
            std::thread::spawn(move || server.attend(Box::new(c)));
        }
    });
    Ok(Some(port))
}
