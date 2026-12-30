//! Tells systemd, for as long as it is true, that this service does its work. A process that hangs keeps
//! its connections open, so nobody else can know that it has to be killed and started again.

use std::io;
use std::os::unix::net::{SocketAddr, UnixDatagram};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

/// A question that takes this long is not going to be answered. Slow drives do not make it wait.
const STUCK: Duration = Duration::from_secs(30);

/// Nothing if systemd did not ask for it. `alive` returns if what everything else needs works.
pub fn start(alive: impl Fn() + Send + 'static) -> io::Result<()> {
    let (Some(to), Some(every)) = (std::env::var_os("NOTIFY_SOCKET"), std::env::var("WATCHDOG_USEC").ok().and_then(|v| v.parse().ok()).map(Duration::from_micros)) else {
        return Ok(());
    };
    let to = address(&to)?;
    let s = UnixDatagram::unbound()?;
    // Better to miss one than to wait in it.
    s.set_nonblocking(true)?;
    let last = Arc::new(Mutex::new(Instant::now()));
    let (seen, every) = (last.clone(), (every / 5).clamp(Duration::from_millis(20), Duration::from_secs(1)));
    std::thread::spawn(move || {
        loop {
            alive();
            *seen.lock().unwrap_or_else(PoisonError::into_inner) = Instant::now();
            std::thread::sleep(every);
        }
    });
    std::thread::spawn(move || {
        let mut told = false;
        loop {
            let stuck = last.lock().unwrap_or_else(PoisonError::into_inner).elapsed() > STUCK;
            if !stuck {
                let _ = s.send_to_addr(b"WATCHDOG=1", &to);
            } else if !told {
                eprintln!("Something has been stuck for {} s: systemd has to start this service again", STUCK.as_secs());
            }
            told = stuck;
            std::thread::sleep(every);
        }
    });
    Ok(())
}

/// One that begins with @ is not in any folder.
fn address(to: &std::ffi::OsStr) -> io::Result<SocketAddr> {
    use std::os::unix::ffi::OsStrExt;
    #[cfg(target_os = "linux")]
    if let Some(name) = to.as_bytes().strip_prefix(b"@") {
        use std::os::linux::net::SocketAddrExt;
        return SocketAddr::from_abstract_name(name);
    }
    SocketAddr::from_pathname(to)
}
