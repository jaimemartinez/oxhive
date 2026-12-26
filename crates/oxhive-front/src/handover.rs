//! A new version takes over without cutting anything: it gets the same sockets, with who is waiting
//! in them, and the old one ends what it has open. It is another process of the same user and with
//! the same limits, and it does not need to be able to do anything else.

use oxhive_front::{Before, Front, Handover, now};
use rustix::net::{RecvAncillaryBuffer, RecvAncillaryMessage, RecvFlags, SendAncillaryBuffer, SendAncillaryMessage, SendFlags, recvmsg, sendmsg};
use std::io::{Error, IoSlice, IoSliceMut, Read, Result, Write};
use std::mem::MaybeUninit;
use std::net::TcpListener;
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::net::{UnixDatagram, UnixStream};
use std::process::{Child, Command};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, BufReader};

/// The new one is told so, and finds in its standard input whoever was before.
pub const AFTER: &str = "--after";
/// The kernel does not let more through at once.
const MOST: usize = 250;
/// Programs of before that may be ending at once. With one more, those are cut.
pub const OLD: u32 = 3;
const PATIENCE: Duration = Duration::from_secs(20);

fn send(to: &UnixStream, b: &Front) -> Result<()> {
    let (what, sockets) = b.hand();
    let text = serde_json::to_vec(&what)?;
    let fds: Vec<_> = sockets.iter().map(|s| s.as_fd()).collect();
    if fds.len() > MOST {
        return Err(Error::other("there are too many services"));
    }
    let mut space = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(MOST))];
    let mut with = SendAncillaryBuffer::new(&mut space);
    if !fds.is_empty() && !with.push(SendAncillaryMessage::ScmRights(&fds)) {
        return Err(Error::other("the sockets do not fit"));
    }
    let size = (text.len() as u64).to_le_bytes();
    if sendmsg(to, &[IoSlice::new(&size)], &mut with, SendFlags::NOSIGNAL)? != size.len() {
        return Err(Error::other("it was sent by halves"));
    }
    (&mut &*to).write_all(&text)
}

fn receive(from: &UnixStream) -> Result<(Handover, Vec<TcpListener>)> {
    let (mut size, mut fds) = ([0; 8], Vec::<OwnedFd>::new());
    let mut space = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(MOST))];
    let mut with = RecvAncillaryBuffer::new(&mut space);
    let got = recvmsg(from, &mut [IoSliceMut::new(&mut size)], &mut with, RecvFlags::CMSG_CLOEXEC)?.bytes;
    for m in with.drain() {
        if let RecvAncillaryMessage::ScmRights(all) = m {
            fds.extend(all);
        }
    }
    if got != size.len() {
        return Err(Error::other("nobody was before"));
    }
    let mut text = Vec::new();
    from.take(u64::from_le_bytes(size).min(64 << 20)).read_to_end(&mut text)?;
    let what: Handover = serde_json::from_slice(&text)?;
    if what.doors.len() != fds.len() {
        return Err(Error::other("some socket is missing"));
    }
    Ok((what, fds.into_iter().map(TcpListener::from).collect()))
}

/// Goes on from where the one before was. It is told with `took`, once everything else is ready.
pub fn take(b: &Front) -> Result<UnixStream> {
    let from = UnixStream::from(std::io::stdin().as_fd().try_clone_to_owned()?);
    from.set_read_timeout(Some(PATIENCE))?;
    let (what, doors) = receive(&from)?;
    b.resume(&what, doors)?;
    Ok(from)
}

/// From now on the other one takes nothing, and says what it still has.
pub async fn took(b: Arc<Front>, mut from: UnixStream) -> Result<()> {
    from.write_all(b"k")?;
    from.set_nonblocking(true)?;
    let mut lines = BufReader::new(tokio::net::UnixStream::from_std(from)?).lines();
    while let Ok(Some(l)) = lines.next_line().await {
        b.before(serde_json::from_str(&l).ok().filter(|b: &Before| b.open > 0));
    }
    b.before(None);
    Ok(())
}

/// Starts the program that is installed now, which may be this same one, and gives it everything.
pub fn give(b: &Front) -> Result<(Child, UnixStream)> {
    let mut args = std::env::args_os();
    let program = args.next().ok_or_else(|| Error::other("it is not known what to start"))?;
    let (mine, theirs) = UnixStream::pair()?;
    mine.set_read_timeout(Some(PATIENCE))?;
    mine.set_write_timeout(Some(PATIENCE))?;
    let mut child = Command::new(program).args(args.filter(|a| a != AFTER)).arg(AFTER).stdin(OwnedFd::from(theirs)).spawn()?;
    match send(&mine, b).and_then(|()| (&mine).read_exact(&mut [0])) {
        Ok(()) => Ok((child, mine)),
        Err(e) => {
            let _ = child.kill();
            let _ = child.wait();
            Err(e)
        }
    }
}

/// systemd has to know which one is the service now.
pub fn tell_systemd(pid: u32) -> Result<()> {
    use std::os::linux::net::SocketAddrExt;
    use std::os::unix::{ffi::OsStrExt, net::SocketAddr};
    let Some(to) = std::env::var_os("NOTIFY_SOCKET") else { return Ok(()) };
    let to = match to.as_bytes().strip_prefix(b"@") {
        Some(name) => SocketAddr::from_abstract_name(name)?,
        None => SocketAddr::from_pathname(&to)?,
    };
    UnixDatagram::unbound()?.send_to_addr(format!("MAINPID={pid}").as_bytes(), &to).map(drop)
}

/// Ends what is open, for as long as `most`. If the other one ends, so does this one: systemd only
/// sees that the service is not there when nobody is left.
pub async fn end(b: Arc<Front>, mut other: Child, mut to: UnixStream, most: Duration) {
    let until = now() + most.as_secs();
    loop {
        // Also what the one before this one has, which ends if this one does.
        let open = b.open();
        let line = serde_json::to_string(&Before { open, until, programs: b.programs() + 1 }).unwrap_or_default();
        if open == 0 || now() >= until || writeln!(to, "{line}").is_err() || !matches!(other.try_wait(), Ok(None)) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}
