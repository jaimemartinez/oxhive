#[cfg(target_os = "linux")]
#[path = "../../oxhive-supervisor/src/shared/threads.rs"]
mod threads;

#[cfg(not(test))]
#[macro_use]
#[path = "../../oxhive-supervisor/src/shared/say.rs"]
mod say;

#[cfg(target_os = "linux")]
mod handover;

use clap::Parser;
#[cfg(target_os = "linux")]
use oxhive_front::{Front, Plan, Times};
use std::path::PathBuf;

/// Shares the connections to each service among its machines.
#[derive(Parser)]
#[command(version)]
struct Cli {
    /// What to share, written by oxhive-net. It is read again when it changes
    #[arg(long, env = "OXHIVE_FRONT_PLAN", default_value = "/run/oxhive-net/services.json")]
    plan: PathBuf,
    /// Socket that says how it goes to whoever connects
    #[arg(long, env = "OXHIVE_FRONT_SOCKET", default_value = "/run/oxhive-front/state.sock")]
    socket: PathBuf,
    /// Seconds that what is open has to end, when another version takes over with SIGHUP
    #[arg(long, env = "OXHIVE_FRONT_LEAVE", default_value_t = 300)]
    leave: u64,
    /// It takes over from the one that started it, which is in its standard input
    #[arg(long, hide = true)]
    after: bool,
}

#[cfg(not(target_os = "linux"))]
fn main() -> std::process::ExitCode {
    let cli = Cli::parse();
    eprintln!("Error: {} and {}: this only works on Linux", cli.plan.display(), cli.socket.display());
    std::process::ExitCode::FAILURE
}

#[cfg(target_os = "linux")]
fn main() -> std::process::ExitCode {
    threads::run(begin())
}

#[cfg(target_os = "linux")]
async fn begin() -> std::process::ExitCode {
    use std::process::ExitCode;
    use tokio::signal::unix::{SignalKind, signal};
    let cli = Cli::parse();
    unix::room();
    let b = std::sync::Arc::new(Front::new(Times::default()));
    let before = match cli.after.then(|| handover::take(&b)).transpose() {
        Ok(s) => s,
        Err(e) => {
            eprintln!("Error: it could not take over: {e}");
            return ExitCode::FAILURE;
        }
    };
    let mut end = signal(SignalKind::terminate()).expect("signals");
    let mut change = signal(SignalKind::hangup()).expect("signals");
    let socket = match unix::open(&cli.socket) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("Error: {}: {e}", cli.socket.display());
            return ExitCode::FAILURE;
        }
    };
    let follows = tokio::spawn(unix::follow(b.clone(), cli.plan));
    let tells = tokio::spawn(unix::tell(b.clone(), socket));
    let old = before.map(|s| tokio::spawn(handover::took(b.clone(), s)));
    tokio::select! {
        _ = end.recv() => return ExitCode::SUCCESS,
        _ = tokio::signal::ctrl_c() => return ExitCode::SUCCESS,
        _ = change.recv() => {}
    }
    if let Some(o) = old.filter(|_| b.programs() >= handover::OLD) {
        // Each one ends when nobody listens to it.
        eprintln!("WARNING: there were {} updates in a row, and what was open before them is cut", handover::OLD);
        o.abort();
        b.before(None);
    }
    // The plan stays as it is until the other one follows it.
    follows.abort();
    let giver = b.clone();
    let (other, to) = match tokio::task::spawn_blocking(move || handover::give(&giver)).await.map_err(std::io::Error::other).flatten() {
        Ok(o) => o,
        Err(e) => {
            // What is installed begins from nothing instead, which cuts what is open.
            eprintln!("Error: the installed version could not take over, so it is started again: {e}");
            return ExitCode::FAILURE;
        }
    };
    if let Err(e) = handover::tell_systemd(other.id()) {
        eprintln!("WARNING: systemd does not know that the service is now process {}: {e}", other.id());
    }
    tells.abort();
    b.leave();
    tokio::select! {
        _ = end.recv() => {}
        _ = tokio::signal::ctrl_c() => {}
        () = handover::end(b, other, to, std::time::Duration::from_secs(cli.leave)) => {}
    }
    ExitCode::SUCCESS
}

#[cfg(target_os = "linux")]
mod unix {
    use super::{Front, PathBuf, Plan};
    use std::io::ErrorKind::NotFound;
    use std::path::Path;
    use std::sync::Arc;
    use std::time::Duration;
    use tokio::io::AsyncWriteExt;
    use tokio::net::UnixListener;

    fn read(path: &Path) -> Result<Option<(Vec<u8>, Plan)>, String> {
        match std::fs::read(path) {
            Ok(b) => serde_json::from_slice(&b).map(|p| Some((b, p))).map_err(|e| format!("{} is not understood: {e}", path.display())),
            // Without the module that writes it, everything stays as it is.
            Err(e) if e.kind() == NotFound => Ok(None),
            Err(e) => Err(format!("{} cannot be read: {e}", path.display())),
        }
    }

    /// Each connection is two files, and many systems begin with a thousand for each program.
    pub fn room() {
        use rustix::process::{Resource, getrlimit, setrlimit};
        let mut l = getrlimit(Resource::Nofile);
        l.current = l.maximum;
        if let Err(e) = setrlimit(Resource::Nofile, l) {
            eprintln!("WARNING: with so few open files there is room for few connections: {e}");
        }
    }

    pub async fn follow(b: Arc<Front>, path: PathBuf) {
        let (mut last, mut said) = (Vec::new(), None);
        loop {
            let problem = match read(&path) {
                Ok(Some((bytes, plan))) => {
                    if bytes != last {
                        b.follow(&plan);
                        last = bytes;
                    }
                    None
                }
                Ok(None) => None,
                Err(e) => Some(e),
            };
            if problem != said {
                problem.iter().for_each(|p| eprintln!("WARNING: {p}. What there was goes on."));
                b.say(problem.clone());
                said = problem;
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
    }

    /// Over the one of a program that was killed, or that this one takes over from: there is always one.
    pub fn open(socket: &Path) -> std::io::Result<UnixListener> {
        let new = socket.with_extension("new");
        match std::fs::remove_file(&new) {
            Err(e) if e.kind() != NotFound => return Err(e),
            _ => {}
        }
        let l = UnixListener::bind(&new)?;
        // Whoever writes the plan has not even the power of root over the files of others. The kernel
        // says who is at the other end, and the rest are told nothing.
        std::fs::set_permissions(&new, std::os::unix::fs::PermissionsExt::from_mode(0o666))?;
        std::fs::rename(new, socket)?;
        Ok(l)
    }

    pub async fn tell(b: Arc<Front>, l: UnixListener) {
        let me = rustix::process::geteuid().as_raw();
        loop {
            let Ok((mut s, _)) = l.accept().await else {
                tokio::time::sleep(Duration::from_millis(100)).await;
                continue;
            };
            if !s.peer_cred().is_ok_and(|c| c.uid() == 0 || c.uid() == me) {
                continue;
            }
            let b = b.clone();
            tokio::spawn(async move {
                let text = serde_json::to_vec(&b.report()).unwrap_or_default();
                let _ = tokio::time::timeout(Duration::from_secs(5), s.write_all(&text)).await;
            });
        }
    }
}
