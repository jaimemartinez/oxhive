//! Answers the VM manager, and nobody else.

use crate::give::Giver;
use crate::proto::{Ask, Fault, MAX_QUESTION, Result};
use rustix::net::{SendAncillaryBuffer, SendAncillaryMessage, SendFlags, sendmsg};
use serde::Serialize;
use std::fs::{File, Permissions};
use std::io::{BufRead, BufReader, IoSlice, Read, Write};
use std::os::fd::AsFd;
use std::os::unix::fs::{FileTypeExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

const MAX_TALKS: usize = 16;
/// How often it looks for devices that no machine has any more.
const SWEEP: Duration = Duration::from_secs(3);
/// How long it waits for another question when no machine has anything.
pub const IDLE: Duration = Duration::from_secs(60);

/// The numbers of a user and of its group, from the text of `/etc/passwd`.
pub fn ids_of(user: &str, users: &str) -> Option<(u32, u32)> {
    let f = users.lines().map(|l| l.split(':').collect::<Vec<_>>()).find(|f| f[0] == user)?;
    Some((f.get(2)?.parse().ok()?, f.get(3)?.parse().ok()?))
}

fn value(v: impl Serialize) -> Result<serde_json::Value> {
    serde_json::to_value(v).map_err(|e| Fault::Failed(e.to_string()))
}

fn answer(giver: &Giver, ask: Ask) -> Result<(serde_json::Value, Option<File>)> {
    Ok(match ask {
        Ask::List {} => (value(giver.list()?)?, None),
        Ask::Find { ids } => (value(giver.find(&ids)?)?, None),
        Ask::Give { id } => {
            let (given, open) = giver.give(&id)?;
            println!("{} ({id}) was given to a machine", given.name);
            (value(given)?, Some(open))
        }
    })
}

fn attend(giver: &Giver, uid: u32, s: UnixStream) -> std::io::Result<()> {
    let peer = rustix::net::sockopt::socket_peercred(&s)?.uid.as_raw();
    if peer != uid {
        eprintln!("Refused: user {peer} is not the one of the VM manager");
        return Ok(());
    }
    s.set_read_timeout(Some(Duration::from_secs(5)))?;
    s.set_write_timeout(Some(Duration::from_secs(5)))?;
    let mut line = vec![];
    BufReader::new((&s).take(MAX_QUESTION)).read_until(b'\n', &mut line)?;
    let ask = if line.ends_with(b"\n") { serde_json::from_slice(&line).ok() } else { None };
    let answer = ask.ok_or_else(|| Fault::Refused("the question is not understood".into())).and_then(|a| answer(giver, a));
    if let Err(Fault::Failed(e)) = &answer {
        eprintln!("Failed: {e}");
    }
    let (answer, device) = match answer { Ok((v, d)) => (Ok(v), d), Err(e) => (Err(e), None) };
    let text = serde_json::to_vec(&answer)?;
    let sent = if let Some(d) = &device {
        let fds = [d.as_fd()];
        let mut space = [std::mem::MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(1))];
        let mut control = SendAncillaryBuffer::new(&mut space);
        control.push(SendAncillaryMessage::ScmRights(&fds));
        sendmsg(&s, &[IoSlice::new(&text)], &mut control, SendFlags::NOSIGNAL)?
    } else { 0 };
    (&s).write_all(&text[sent..])
}

pub fn serve(giver: Giver, uid: u32, dir: &Path) -> anyhow::Result<()> {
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
    attend_all(giver, uid, listener, None)
}

/// With `idle`, it ends when nobody has asked for that long and nothing is given. Whoever asks at that moment is not
/// lost: it goes on waiting in the socket, which is of systemd, and starts it again.
pub fn attend_all(giver: Giver, uid: u32, listener: UnixListener, idle: Option<Duration>) -> anyhow::Result<()> {
    rustix::net::sockopt::set_socket_timeout(&listener, rustix::net::sockopt::Timeout::Recv, idle)?;
    let (giver, talks) = (Arc::new(giver), Arc::new(AtomicUsize::new(0)));
    let sweeper = giver.clone();
    std::thread::spawn(move || loop {
        sweeper.sweep();
        std::thread::sleep(SWEEP);
    });
    for s in listener.incoming() {
        if idle.is_some() && s.as_ref().is_err_and(|e| e.kind() == std::io::ErrorKind::WouldBlock) {
            if talks.load(Ordering::SeqCst) == 0 && giver.nothing_given() {
                return Ok(());
            }
            continue;
        }
        let Ok(s) = s else {
            std::thread::sleep(Duration::from_millis(100));
            continue;
        };
        let place = Place(talks.clone());
        // It is told by closing: only a broken manager asks so much at once.
        if talks.fetch_add(1, Ordering::SeqCst) >= MAX_TALKS {
            continue;
        }
        let giver = giver.clone();
        std::thread::spawn(move || {
            let _place = place;
            let _ = attend(&giver, uid, s);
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
