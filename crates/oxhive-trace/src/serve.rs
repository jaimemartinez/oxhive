//! Answers the VM manager, and nobody else.

use crate::proto::{Ask, Fault, MAX_QUESTION, Result};
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::net::{RecvAncillaryBuffer, RecvAncillaryMessage, RecvFlags, recvmsg, sockopt};
use serde::Serialize;
use std::fs::File;
use std::io::{ErrorKind, IoSliceMut, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

/// Each one looks at packets: more at once would cost the node.
const MAX_TALKS: usize = 4;
/// How long it waits for another question.
pub const IDLE: Duration = Duration::from_secs(30);

/// The number of a user, from the text of `/etc/passwd`.
pub fn uid_of(user: &str, users: &str) -> Option<u32> {
    users.lines().map(|l| l.split(':').collect::<Vec<_>>()).find(|f| f[0] == user)?.get(2)?.parse().ok()
}

/// One line, and the file that may come with it.
fn question(s: &UnixStream) -> std::io::Result<(Vec<u8>, Option<File>)> {
    let (mut line, mut file, mut buf) = (vec![], None, [0; 1024]);
    while !line.ends_with(b"\n") {
        let mut space = [std::mem::MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(1))];
        let mut control = RecvAncillaryBuffer::new(&mut space);
        let n = recvmsg(s, &mut [IoSliceMut::new(&mut buf)], &mut control, RecvFlags::CMSG_CLOEXEC)?.bytes;
        for m in control.drain() {
            if let RecvAncillaryMessage::ScmRights(fds) = m {
                file = fds.last().map(File::from).or(file);
            }
        }
        if n == 0 || line.len() + n > MAX_QUESTION as usize {
            return Err(ErrorKind::InvalidData.into());
        }
        line.extend_from_slice(&buf[..n]);
    }
    Ok((line, file))
}

/// Whoever asked closed its side.
fn gone(s: &UnixStream) -> bool {
    let mut p = [PollFd::new(s, PollFlags::RDHUP | PollFlags::HUP)];
    poll(&mut p, Some(&Timespec { tv_sec: 0, tv_nsec: 0 })).is_ok_and(|n| n > 0) && p[0].revents().intersects(PollFlags::RDHUP | PollFlags::HUP | PollFlags::ERR)
}

fn value(v: impl Serialize) -> Result<serde_json::Value> {
    serde_json::to_value(v).map_err(|e| Fault::Failed(e.to_string()))
}

fn attend(uid: u32, s: UnixStream) -> std::io::Result<()> {
    let peer = sockopt::socket_peercred(&s)?.uid.as_raw();
    if peer != uid {
        eprintln!("Refused: user {peer} is not the one of the VM manager");
        return Ok(());
    }
    s.set_read_timeout(Some(Duration::from_secs(5)))?;
    s.set_write_timeout(Some(Duration::from_secs(5)))?;
    let (line, file) = question(&s)?;
    let answer = match (serde_json::from_slice(&line), file) {
        (Ok(Ask::Try { pair, seconds }), _) => crate::try_it::try_it(pair, seconds, || gone(&s)).and_then(value),
        (Ok(Ask::Capture { card, mac, seconds, mib, whole }), Some(f)) => {
            println!("Capturing the card {} for up to {seconds} seconds", card.name());
            crate::capture::capture(&card, mac, seconds, mib, whole, f, || gone(&s)).and_then(value)
        }
        _ => Err(Fault::Refused("the question is not understood".into())),
    };
    if let Err(Fault::Failed(e)) = &answer {
        eprintln!("Failed: {e}");
    }
    (&s).write_all(&serde_json::to_vec(&answer)?)
}

/// It ends when nobody has asked for `idle`. Whoever asks at that moment is not lost: it goes on waiting in the socket,
/// which is of systemd, and starts it again.
pub fn serve(uid: u32, listener: UnixListener, idle: Duration) -> anyhow::Result<()> {
    sockopt::set_socket_timeout(&listener, sockopt::Timeout::Recv, Some(idle))?;
    let talks = Arc::new(AtomicUsize::new(0));
    for s in listener.incoming() {
        match s {
            Ok(s) if talks.fetch_add(1, Ordering::SeqCst) >= MAX_TALKS => {
                talks.fetch_sub(1, Ordering::SeqCst);
                let full: Result<()> = Err(Fault::Refused("several people are looking at the traffic of this node already: try again in a moment".into()));
                let _ = (&s).write_all(&serde_json::to_vec(&full)?);
            }
            Ok(s) => {
                let place = Place(talks.clone());
                std::thread::spawn(move || {
                    let _place = place;
                    let _ = attend(uid, s);
                });
            }
            Err(e) if e.kind() == ErrorKind::WouldBlock => {
                if talks.load(Ordering::SeqCst) == 0 {
                    return Ok(());
                }
            }
            Err(_) => std::thread::sleep(Duration::from_millis(100)),
        }
    }
    Ok(())
}

struct Place(Arc<AtomicUsize>);

impl Drop for Place {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}
