//! Answers the VM manager, and nobody else.

use crate::drives::{Places, Watcher};
use crate::journal;
use crate::proto::{Ask, Fault, MAX_QUESTION, Result};
use serde::Serialize;
use std::fs::Permissions;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::{FileTypeExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

const MAX_TALKS: usize = 16;

pub struct Node {
    /// The only user that is served.
    uid: u32,
    tools: Option<PathBuf>,
    watcher: Watcher,
}

/// The number of a user, from the text of `/etc/passwd`.
pub fn uid_of(user: &str, users: &str) -> Option<u32> {
    users.lines().map(|l| l.split(':').collect::<Vec<_>>()).find(|f| f[0] == user)?.get(2)?.parse().ok()
}

impl Node {
    pub fn new(uid: u32, places: Places) -> Self {
        Self { uid, tools: places.tools.clone(), watcher: Watcher::new(places) }
    }

    fn answer(&self, ask: Ask) -> Result<serde_json::Value> {
        fn value(v: impl Serialize) -> Result<serde_json::Value> {
            serde_json::to_value(v).map_err(|e| Fault::Failed(e.to_string()))
        }
        match ask {
            Ask::Drives {} => value(self.watcher.look().map_err(Fault::Failed)?),
            Ask::Killed { pid, since } => value(journal::killed(self.tools.as_deref(), pid, since)?),
            Ask::Messages { unit, lines } => value(journal::read(self.tools.as_deref(), &unit, lines)?),
        }
    }

    pub fn serve(self, dir: PathBuf) -> anyhow::Result<()> {
        serve(dir, self.uid, MAX_QUESTION, move |line| {
            let ask = serde_json::from_slice(line).map_err(|_| Fault::Refused("the question is not understood".into()))?;
            self.answer(ask)
        })
    }
}

/// One line of up to `most` bytes, and its answer. Only for the user `uid`.
fn attend(s: UnixStream, uid: u32, most: u64, answer: &impl Fn(&[u8]) -> Result<serde_json::Value>) -> std::io::Result<()> {
    let peer = rustix::net::sockopt::socket_peercred(&s)?.uid.as_raw();
    if peer != uid {
        eprintln!("Refused: user {peer} is not the one of the VM manager");
        return Ok(());
    }
    s.set_read_timeout(Some(Duration::from_secs(5)))?;
    s.set_write_timeout(Some(Duration::from_secs(5)))?;
    let mut line = vec![];
    BufReader::new((&s).take(most)).read_until(b'\n', &mut line)?;
    // Without its end it is not whole, and then nobody understands it.
    let answer = answer(if line.ends_with(b"\n") { &line } else { b"" });
    if let Err(Fault::Failed(e)) = &answer {
        eprintln!("Failed: {e}");
    }
    (&s).write_all(&serde_json::to_vec(&answer)?)
}

/// The same for another service like it. `most`: the bytes of a question.
pub fn serve(dir: PathBuf, uid: u32, most: u64, answer: impl Fn(&[u8]) -> Result<serde_json::Value> + Send + Sync + 'static) -> anyhow::Result<()> {
    std::fs::create_dir_all(&dir)?;
    std::fs::set_permissions(&dir, Permissions::from_mode(0o755))?;
    let path = dir.join("vm.sock");
    // Left by a previous run. Anything else is not ours to delete.
    if std::fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_socket()) {
        std::fs::remove_file(&path)?;
    }
    let listener = UnixListener::bind(&path)?;
    // Who may ask is decided for each connection: this is only to be found.
    std::fs::set_permissions(&path, Permissions::from_mode(0o666))?;
    println!("Serving at {}", path.display());
    let (answer, talks) = (Arc::new(answer), Arc::new(AtomicUsize::new(0)));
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
        let answer = answer.clone();
        std::thread::spawn(move || {
            let _place = place;
            let _ = attend(s, uid, most, &*answer);
        });
    }
    Ok(())
}

struct Place(Arc<AtomicUsize>);

impl Drop for Place {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}
