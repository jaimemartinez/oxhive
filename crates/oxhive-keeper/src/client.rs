//! The side of the VM manager. It blocks, for no longer than `limit`.

use crate::proto::{Ask, Fault, Result};
use serde::de::DeserializeOwned;
use std::path::Path;
use std::time::Duration;

const NOT_RUNNING: &str = "the service that looks after how the node is set up (oxhive-keeper) is not running";

/// It takes five seconds to start again, and before answering it undoes what was left.
#[cfg(unix)]
const TO_COME: Duration = Duration::from_secs(15);

/// While it starts again (by itself, or in an update) its folder is there and the socket is not, and it is waited for. When it is
/// stopped there is no folder, and that is said at once.
#[cfg(unix)]
pub fn ask<T: DeserializeOwned>(socket: &Path, ask: &Ask, limit: Duration) -> Result<T> {
    use crate::proto::MAX_ANSWER;
    use std::io::{ErrorKind, Read, Write};
    use std::os::unix::net::UnixStream;
    let since = std::time::Instant::now();
    let coming = || since.elapsed() < TO_COME.min(limit) && socket.parent().is_some_and(Path::exists);
    let nap = || std::thread::sleep(Duration::from_millis(200));
    // Whatever changes something is never sent twice.
    let looks = matches!(ask, Ask::Look { .. } | Ask::Parts {} | Ask::Show { .. } | Ask::Showback { .. });
    let talk = |mut s: UnixStream| {
        s.set_read_timeout(Some(limit))?;
        s.set_write_timeout(Some(limit))?;
        let mut line = serde_json::to_vec(ask)?;
        line.push(b'\n');
        s.write_all(&line)?;
        let mut out = vec![];
        s.take(MAX_ANSWER).read_to_end(&mut out)?;
        std::io::Result::Ok(out)
    };
    loop {
        let s = match UnixStream::connect(socket) {
            Ok(s) => s,
            Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::ConnectionRefused) => {
                if coming() { nap(); continue }
                return Err(Fault::Absent(NOT_RUNNING.into()));
            }
            Err(e) => return Err(Fault::Absent(format!("cannot talk to the service that looks after how the node is set up (oxhive-keeper): {e}"))),
        };
        let out = match talk(s) {
            Ok(out) => out,
            Err(e) if matches!(e.kind(), ErrorKind::ConnectionReset | ErrorKind::BrokenPipe) => vec![],
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => return Err(Fault::Absent("the service that looks after how the node is set up (oxhive-keeper) does not answer".into())),
            Err(e) => return Err(Fault::Absent(format!("cannot talk to the service that looks after how the node is set up (oxhive-keeper): {e}"))),
        };
        // It ends without a word if it dies halfway or does not know who we are.
        match serde_json::from_slice::<Result<T>>(&out) {
            Ok(r) => return r,
            Err(_) if out.is_empty() && looks && coming() => nap(),
            Err(_) => return Err(Fault::Absent("the service that looks after how the node is set up (oxhive-keeper) did not give a complete answer".into())),
        }
    }
}

#[cfg(not(unix))]
pub fn ask<T: DeserializeOwned>(_: &Path, _: &Ask, _: Duration) -> Result<T> {
    Err(Fault::Absent(NOT_RUNNING.into()))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::proto::Want;
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::UnixListener;
    use std::time::Instant;

    #[test]
    fn it_waits_for_one_that_starts_again_and_not_for_one_that_is_stopped() {
        let dir = std::env::temp_dir().join(format!("oxhive-keeper-client-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (at, long) = (dir.join("vm.sock"), Duration::from_secs(20));
        let ask = |a: Ask| super::ask::<u8>(&at, &a, long);
        let since = Instant::now();
        assert_eq!(ask(Ask::Look { want: Want::default() }), Err(Fault::Absent(NOT_RUNNING.into())));
        assert!(since.elapsed() < Duration::from_secs(1));
        // A socket that nobody listens to, then none, then one that dies without a word the first time.
        std::fs::create_dir_all(&dir).unwrap();
        drop(UnixListener::bind(&at).unwrap());
        let there = at.clone();
        let keeper = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(1));
            std::fs::remove_file(&there).unwrap();
            std::thread::sleep(Duration::from_secs(1));
            let l = UnixListener::bind(&there).unwrap();
            let mut got = vec![];
            for answer in ["", r#"{"Ok":7}"#, r#"{"Ok":8}"#, ""] {
                let (s, _) = l.accept().unwrap();
                let mut line = String::new();
                BufReader::new(&s).read_line(&mut line).unwrap();
                got.push(line.contains("confirm"));
                (&s).write_all(answer.as_bytes()).unwrap();
            }
            got
        });
        let confirm = || Ask::Confirm { id: "1".into(), by: "ana".into() };
        assert_eq!(ask(Ask::Look { want: Want::default() }), Ok(7));
        assert_eq!(ask(confirm()), Ok(8));
        // It may have been done: it is not asked again.
        assert!(ask(confirm()).is_err());
        assert_eq!(keeper.join().unwrap(), [false, false, true, true]);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
