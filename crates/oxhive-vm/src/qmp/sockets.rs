//! A confined QEMU cannot open sockets, nor files that were not there when it started. The commands
//! that name one are given it already open: it goes through the control socket before the command,
//! which then says its name.

use super::Client;
use crate::confine::Wanted;
use anyhow::{Context, Result, anyhow};
use rustix::net::{SendAncillaryBuffer, SendAncillaryMessage, SendFlags, sendmsg};
use serde_json::{Value, json};
use std::io::{ErrorKind, IoSlice};
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Each one is used by the next command, so one name is enough.
const NAME: &str = "oxhive";

/// The sockets of a control connection.
pub(super) struct Sockets {
    control: OwnedFd,
    /// Where it shares disks. A confined QEMU cannot delete it afterwards.
    shared: Option<PathBuf>,
}

impl Sockets {
    pub(super) fn new(control: &tokio::net::UnixStream) -> Result<Self> {
        Ok(Self { control: control.as_fd().try_clone_to_owned()?, shared: None })
    }
}

fn listen(path: &Path) -> Result<UnixListener> {
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != ErrorKind::NotFound => Err(e.into()),
        _ => UnixListener::bind(path).with_context(|| format!("cannot listen at {}", path.display())),
    }
}

fn connect(path: &str) -> Result<OwnedFd> {
    Ok(UnixStream::connect(path).with_context(|| format!("cannot connect to {path}"))?.into())
}

/// QEMU takes this one already connected, so somebody has to wait for the other end.
fn connected_later(path: &Path) -> Result<OwnedFd> {
    let l = listen(path)?;
    l.set_nonblocking(true)?;
    let l = tokio::net::UnixListener::from_std(l)?;
    let (ours, theirs) = UnixStream::pair()?;
    ours.set_nonblocking(true)?;
    let mut ours = tokio::net::UnixStream::from_std(ours)?;
    // Another attempt may be waiting at the same place by then.
    let number = |p: &Path| std::fs::symlink_metadata(p).map(|m| m.ino()).ok();
    let (path, mine) = (path.to_path_buf(), number(path));
    tokio::spawn(async move {
        let other = tokio::select! {
            Ok((s, _)) = l.accept() => Some(s),
            // QEMU ended before anyone came.
            _ = ours.readable() => None,
        };
        drop(l);
        if number(&path) == mine {
            let _ = std::fs::remove_file(path);
        }
        let Some(mut other) = other else { return };
        let _ = tokio::io::copy_bidirectional_with_sizes(&mut ours, &mut other, 1 << 18, 1 << 18).await;
    });
    Ok(theirs.into())
}

impl Client {
    pub(super) async fn hand_over(&mut self, cmd: &str, args: Option<Value>) -> Result<Option<Value>> {
        let (Some(mut a), Some(sockets)) = (args.clone(), &mut self.sockets) else { return Ok(args) };
        let unix = |uri: &Value| uri.as_str().and_then(|u| u.strip_prefix("unix:")).map(String::from);
        let mut name = NAME.to_string();
        let fd: OwnedFd = match cmd {
            "nbd-server-start" if a["addr"]["type"] == "unix" => {
                let path = PathBuf::from(a["addr"]["data"]["path"].as_str().context("no path")?);
                let l = listen(&path)?;
                sockets.shared = Some(path);
                a["addr"] = json!({ "type": "fd", "data": { "str": NAME } });
                l.into()
            }
            "blockdev-add" if a["driver"] == "nbd" && a["server"]["type"] == "unix" => {
                let path = a["server"]["path"].as_str().context("no path")?.to_string();
                let size = crate::confine::relay::size_of(&a);
                let fd = match a.as_object_mut().and_then(|o| o.remove("reconnect-delay")).and_then(|s| s.as_u64()) {
                    Some(wait) => crate::confine::relay::start(Path::new(&path), wait, size)?,
                    None => connect(&path)?,
                };
                a["server"] = json!({ "type": "fd", "str": NAME });
                fd
            }
            "blockdev-add" if a["file"]["driver"] == "nbd" && a["file"]["server"]["type"] == "unix" => {
                let wait = a["file"].as_object_mut().and_then(|o| o.remove("reconnect-delay")).and_then(|s| s.as_u64()).unwrap_or(0);
                // QEMU says it later, and it is the only way of knowing which one it has open.
                name = a["file"]["server"]["path"].as_str().context("no path")?.into();
                let fd = crate::confine::relay::start(Path::new(&name), wait, crate::confine::relay::Size::Exact)?;
                a["file"]["server"] = json!({ "type": "fd", "str": name });
                fd
            }
            "migrate" | "migrate-incoming" => {
                let Some(path) = unix(&a["uri"]) else { return Ok(Some(a)) };
                a["uri"] = json!(format!("fd:{NAME}"));
                if cmd == "migrate" { connect(&path)? } else { connected_later(Path::new(&path))? }
            }
            // The interface of a network, which it has no permission to open.
            "netdev_add" if a["type"] == "tap" => {
                let Some(name) = a["ifname"].as_str() else { return Ok(Some(a)) };
                let wanted = Wanted::Tap(name.into());
                a = json!({ "type": "tap", "id": a["id"], "fd": NAME });
                let opened = crate::manager::apart(Duration::from_secs(15), move || crate::confine::launcher::obtain(&wanted)).await;
                opened.context("the network does not answer")?.context("cannot open the interface of the network")?
            }
            _ => return Ok(Some(a)),
        };
        self.send_with("getfd", json!({ "fdname": name }), &fd).await?;
        self.reply().await?.map_err(|e| anyhow!("QEMU did not take the socket: {e}"))?;
        Ok(Some(a))
    }

    /// Opens the disk `file` for QEMU and answers with the name that it has there. It stays open
    /// until somebody removes the ones that say `opaque`.
    pub(super) async fn hand_file(&mut self, args: Value) -> Result<Result<Value, String>> {
        let path = PathBuf::from(args["file"].as_str().context("no file")?);
        let flags = if args["direct"] == true { rustix::fs::OFlags::DIRECT.bits() } else { 0 };
        // One to read and write and another only to read: QEMU takes the one it needs.
        let read_only = args["read-only"] == true;
        let open = move || [true, false].into_iter().filter(|w| !(*w && read_only)).map(|w| {
            let mut o = std::fs::File::options();
            o.read(true).write(w).custom_flags(flags as i32);
            if crate::manager::is_volume(&path) { crate::confine::sys::open_volume(&path, &o) } else { Ok(o.open(&path)?) }
        }).collect::<Result<Vec<_>>>();
        let files = crate::manager::apart(Duration::from_secs(15), open).await.context("the drive does not answer")??;
        let mut set = None;
        for f in files {
            let mut a = json!({ "opaque": args["opaque"] });
            if let Some(id) = &set {
                a["fdset-id"] = json!(id);
            }
            self.send_with("add-fd", a, &f.into()).await?;
            match self.reply().await? {
                Ok(r) => set = Some(r["fdset-id"].as_u64().context("no number")?),
                Err(e) => return Ok(Err(e)),
            }
        }
        Ok(Ok(json!({ "filename": format!("/dev/fdset/{}", set.context("nothing was open")?) })))
    }

    pub(super) async fn send_with(&mut self, cmd: &str, args: Value, fd: &OwnedFd) -> Result<()> {
        let mut question = self.question(cmd);
        question["arguments"] = args;
        let control_socket = self.sockets.as_ref().context("no control socket")?;
        let line = format!("{question}\n");
        let fds = [fd.as_fd()];
        loop {
            let sent = {
                let mut space = [std::mem::MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(1))];
                let mut control = SendAncillaryBuffer::new(&mut space);
                control.push(SendAncillaryMessage::ScmRights(&fds));
                sendmsg(&control_socket.control, &[IoSlice::new(line.as_bytes())], &mut control, SendFlags::NOSIGNAL)
            };
            match sent {
                Ok(n) if n == line.len() => return Ok(()),
                Ok(_) => anyhow::bail!("QEMU does not read its control socket"),
                Err(rustix::io::Errno::AGAIN) => tokio::time::sleep(Duration::from_millis(1)).await,
                Err(e) => return Err(e.into()),
            }
        }
    }

    /// After a command that worked.
    pub(super) fn tidy(&mut self, cmd: &str) {
        if ["nbd-server-stop", "quit"].contains(&cmd)
            && let Some(path) = self.sockets.as_mut().and_then(|s| s.shared.take())
        {
            let _ = std::fs::remove_file(path);
        }
    }
}
