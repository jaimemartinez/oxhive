//! Answers the VM manager, and nobody else.

use crate::boxes::Boxes;
use crate::proto::*;
use rustix::net::{SendAncillaryBuffer, SendAncillaryMessage, SendFlags, sendmsg};
use serde::Serialize;
use std::fs::{File, Permissions};
use std::io::{BufRead, BufReader, IoSlice, Read, Write};
use std::os::fd::AsFd;
use std::os::unix::fs::{FileTypeExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

/// Many of them wait for something to appear in a terminal.
const MAX_TALKS: usize = 256;

fn value(v: impl Serialize) -> Result<serde_json::Value> {
    Ok(serde_json::to_value(v)?)
}

fn known(id: u32) -> Result<()> {
    if is_box(id) { Ok(()) } else { Err(missing(format!("Container {id} does not exist"))) }
}

/// What is said in the log of the system. Never what was asked: it may have secrets.
fn told(ask: &Ask) -> Option<String> {
    Some(match ask {
        Ask::Create { .. } => "create a container".into(),
        Ask::Update { id, .. } => format!("change container {id}"),
        Ask::Delete { id } => format!("delete container {id}"),
        Ask::Start { id, .. } => format!("start container {id}"),
        Ask::Stop { id, .. } => format!("stop container {id}"),
        Ask::Pull { .. } => "download an image".into(),
        Ask::ImageDelete { .. } => "delete an image".into(),
        Ask::VolumeCreate { .. } => "create a volume".into(),
        Ask::VolumeGrow { .. } => "grow a volume".into(),
        Ask::VolumeDelete { .. } => "delete a volume".into(),
        Ask::Snapshot { id, .. } => format!("take a snapshot of container {id}"),
        Ask::SnapshotDelete { id, .. } => format!("delete a snapshot of container {id}"),
        Ask::Rollback { id, .. } => format!("go back to a snapshot of container {id}"),
        Ask::Copy { id, .. } => format!("copy container {id}"),
        Ask::RestoreEnd { id, .. } => format!("restore container {id}"),
        _ => return None,
    })
}

fn answer(b: &Boxes, ask: Ask) -> Result<(serde_json::Value, Option<File>)> {
    let only = |v: Result<serde_json::Value>| v.map(|v| (v, None));
    only(match ask {
        Ask::Status {} => value(b.status()),
        Ask::List {} => value(b.list()),
        Ask::Look { id } => known(id).and_then(|()| value(b.look(id)?)),
        Ask::Given { last } => value(b.given(last)?),
        Ask::Create { settings, image } => value(b.create(settings, &image)?),
        Ask::Update { id, settings } => value(b.update(id, settings)?),
        Ask::Delete { id } => value(b.delete(id)?),
        Ask::Start { id, wires, apart } => value(b.start(id, (!apart).then_some(&wires[..]))?),
        Ask::Stop { id, seconds } => value(b.stop(id, seconds)?),
        Ask::Logs { id, after } => value(b.logs(id, after)?),
        Ask::Use {} => value(b.usage()),
        Ask::TermOpen { id, rows, cols } => value(b.terminal(id, rows, cols)?),
        Ask::TermRead { id, term, at } => value(b.terms.read(id, &term, at)?),
        Ask::TermWrite { id, term, data } => value(b.terms.write(id, &term, &data)?),
        Ask::TermSize { id, term, rows, cols } => value(b.terms.size(id, &term, rows, cols)?),
        Ask::TermClose { id, term } => value(b.terms.close(id, &term)?),
        Ask::Images {} => value(b.images()),
        Ask::Systems {} => value(b.images.systems()?),
        Ask::Pull { reference, user, password, platform } => value(b.images.pull(&reference, platform.as_deref(), user, password)?),
        Ask::PullCancel {} => value(b.images.cancel()?),
        Ask::ImageDelete { image } => value(b.images.delete(&image)?),
        Ask::Volumes {} => value(b.volumes()?),
        Ask::VolumeCreate { name, size_gib } => value(b.volume_create(&name, size_gib)?),
        Ask::VolumeGrow { name, size_gib } => value(b.volume_grow(&name, size_gib)?),
        Ask::VolumeDelete { name } => value(b.volume_delete(&name)?),
        Ask::Snapshot { id, name } => value(b.snapshot(id, &name)?),
        Ask::SnapshotDelete { id, name } => value(b.snapshot_delete(id, &name)?),
        Ask::Rollback { id, name } => value(b.rollback(id, &name)?),
        Ask::Copy { id, name } => value(b.copy(id, &name)?),
        Ask::BackupBegin { id } => value(b.backup_begin(id)?),
        Ask::BackupDisk { id, index } => return Ok((value(())?, Some(b.backup_disk(id, index)?))),
        Ask::BackupEnd { id } => value(b.backup_end(id)?),
        Ask::RestoreBegin { saved, sizes } => value(b.restore_begin(saved, &sizes)?),
        Ask::RestoreDisk { id, index } => return Ok((value(())?, Some(b.restore_disk(id, index)?))),
        Ask::RestoreEnd { id, good } => value(b.restore_end(id, good)?),
    })
}

fn attend(b: &Boxes, s: &UnixStream) -> std::io::Result<()> {
    let peer = rustix::net::sockopt::socket_peercred(s)?.uid.as_raw();
    if peer != b.c.uid && peer != 0 {
        eprintln!("Refused: user {peer} is not the one of the VM manager");
        return Ok(());
    }
    s.set_read_timeout(Some(Duration::from_secs(5)))?;
    s.set_write_timeout(Some(Duration::from_secs(10)))?;
    let mut line = vec![];
    BufReader::new(s.take(MAX_QUESTION)).read_until(b'\n', &mut line)?;
    let ask = if line.ends_with(b"\n") { serde_json::from_slice::<Ask>(&line).ok() } else { None };
    let what = ask.as_ref().and_then(told);
    let done = ask.ok_or_else(|| refused("The question is not understood")).and_then(|a| answer(b, a));
    match (&done, what) {
        (Ok(_), Some(w)) => println!("Done: {w}"),
        (Err(e), Some(w)) => eprintln!("Could not {w}: {e}"),
        (Err(e), None) if e.why == Why::Failed => eprintln!("Failed: {e}"),
        _ => {}
    }
    let (v, file) = match done {
        Ok((v, f)) => (Ok(v), f),
        Err(e) => (Err(e), None),
    };
    let text = serde_json::to_vec(&v)?;
    // The file goes with the first byte.
    let mut space = [std::mem::MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(1))];
    let mut extra = SendAncillaryBuffer::new(&mut space);
    let fds = file.as_ref().map(|f| [f.as_fd()]);
    if let Some(f) = &fds {
        extra.push(SendAncillaryMessage::ScmRights(f));
    }
    sendmsg(s, &[IoSlice::new(&text[..1])], &mut extra, SendFlags::NOSIGNAL)?;
    (&*s).write_all(&text[1..])
}

struct Place(Arc<AtomicUsize>);
impl Drop for Place {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

pub fn serve(b: Arc<Boxes>) -> anyhow::Result<()> {
    let path = b.c.run.join("vm.sock");
    // Left by a previous run. Anything else is not ours to delete.
    if std::fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_socket()) {
        std::fs::remove_file(&path)?;
    }
    let listener = UnixListener::bind(&path)?;
    // Who may ask is decided for each connection: this is only to be found.
    std::fs::set_permissions(&path, Permissions::from_mode(0o666))?;
    println!("Serving containers at {}", path.display());
    let watcher = b.clone();
    std::thread::spawn(move || watcher.watch());
    let guard = b.clone();
    std::thread::spawn(move || guard.guard_filter());
    let talks = Arc::new(AtomicUsize::new(0));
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
        let b = b.clone();
        std::thread::spawn(move || {
            let _place = place;
            let _ = attend(&b, &s);
        });
    }
    Ok(())
}
