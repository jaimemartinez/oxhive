//! The process that hands over a backup to the machine that runs from it.
//!
//! It is apart from the server so that the machine goes on when the server restarts, and it ends
//! by itself when the note that asked for it is gone.

use super::write_atomic;
use anyhow::{Context, Result, bail};
use oxhive_backup::serve::{Export, Server};
use oxhive_backup::{Reader, Repo, Secret};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;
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
}

/// What it tells the server, through a file.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
pub(super) struct State {
    pub port: Option<u16>,
    pub trouble: Option<String>,
    /// Requests that ended with an error.
    pub failures: u64,
    /// The last question of the server when `failures` was counted, or 0. A version before this one does not say it.
    #[serde(default)]
    pub asked: Option<u64>,
}

/// Where the server writes the number of its question, beside the state.
pub(super) const ASKED: &str = "arrive-asked";

fn open(s: &Source, repos: &[PathBuf], exports: &[(String, String)]) -> Result<Vec<Reader>> {
    let repos: Vec<_> = repos.iter().map(PathBuf::as_path).collect();
    let secret = s.key.as_ref().map(|k| Secret::from_file(k, &repos)).transpose()?;
    let repo = Arc::new(Repo::open_existing(&s.dir, secret.as_ref())?);
    let b = repo.get(&s.backup)?;
    exports.iter().map(|(_, disk)| Reader::open(&repo, &b, disk)).collect()
}

pub fn main(request: &str) -> Result<()> {
    let f: Feed = serde_json::from_str(request)?;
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
    let port = listen(&f, &server)?;
    let mut last = None;
    loop {
        if !f.note.exists() {
            return Ok(());
        }
        // Read before counting: every error that was answered before the question is in what it is told.
        let asked = std::fs::read_to_string(f.state.with_file_name(ASKED)).ok().and_then(|t| t.trim().parse().ok()).unwrap_or(0);
        let now = State { asked: Some(asked), port, trouble: server.trouble(), failures: server.failures() };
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
