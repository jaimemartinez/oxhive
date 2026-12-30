#[path = "shared/threads.rs"]
mod threads;

#[cfg(not(test))]
#[macro_use]
#[path = "shared/say.rs"]
mod say;

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use oxhive_supervisor::{config::Config, http, supervisor::{State, Supervisor}};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Oxhive: starts the modules separately, watches them and restarts them.
#[derive(Parser)]
#[command(name = "oxhive", version)]
struct Cli {
    #[command(subcommand)]
    command: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Start the modules and watch them until stopped with Ctrl-C
    Run {
        /// TOML file; without it, `oxhive-vm`, `oxhive-watch` and `oxhive-advice` are started
        #[arg(long)]
        config: Option<PathBuf>,
        /// Data folder (default: .oxhive in your home folder)
        #[arg(long, env = "OXHIVE_DATA")]
        data: Option<PathBuf>,
        /// Shut down cleanly when standard input closes
        #[arg(long)]
        supervised: bool,
    },
    /// Show the status of the modules
    Status {
        /// TOML file to take the address from
        #[arg(long)]
        config: Option<PathBuf>,
        /// Supervisor address
        #[arg(long, conflicts_with = "config")]
        listen: Option<SocketAddr>,
        #[arg(long)]
        json: bool,
    },
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().thread_stack_size(threads::STACK).build()?;
    let result = rt.block_on(async {
        match cli.command {
            Cmd::Run { config, data, supervised } => run(config.as_deref(), data, supervised).await,
            Cmd::Status { config, listen, json } => status(config.as_deref(), listen, json).await,
        }
    });
    // A stuck disk operation must not hold up the exit.
    rt.shutdown_timeout(Duration::from_secs(1));
    result
}

async fn run(config: Option<&Path>, data: Option<PathBuf>, supervised: bool) -> Result<()> {
    keep_stdio_private();
    let cfg = Config::load(config)?;
    let data = match data {
        Some(d) => d,
        None => std::env::home_dir().context("cannot find your home folder; use --data")?.join(".oxhive"),
    };
    std::fs::create_dir_all(&data).with_context(|| format!("cannot create {}", data.display()))?;
    // Two supervisors would start the same modules twice.
    let lock = std::fs::File::create(data.join("supervisor.lock"))?;
    lock.try_lock().context("another oxhive is already running with this data folder")?;

    // Before starting anything: an early signal must already shut down cleanly.
    let stop = stop_requested(supervised)?;
    let listen = cfg.listen;
    let sup = Supervisor::start(cfg, &data)?;
    let server = tokio::spawn(http::serve(listen, sup.status()));
    stop.await;
    let reader = sup.status();
    sup.shutdown().await;
    server.abort();
    for m in reader.get().iter().filter(|m| m.state != State::Stopped) {
        use std::io::Write;
        let _ = writeln!(std::io::stderr(), "oxhive: [{}] has still not closed (PID {:?})", m.name, m.pid);
    }
    drop(lock);
    Ok(())
}

/// Installs the stop handlers and returns a future that waits for any of them.
fn stop_requested(supervised: bool) -> Result<impl Future<Output = ()>> {
    let (tx, mut rx) = tokio::sync::mpsc::channel::<()>(1);
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        for kind in [SignalKind::interrupt(), SignalKind::terminate(), SignalKind::hangup()] {
            let (mut s, tx) = (signal(kind)?, tx.clone());
            tokio::spawn(async move {
                s.recv().await;
                let _ = tx.send(()).await;
            });
        }
    }
    #[cfg(windows)]
    {
        use tokio::signal::windows;
        macro_rules! on {
            ($($event:ident),*) => {$({
                let (mut s, tx) = (windows::$event()?, tx.clone());
                tokio::spawn(async move {
                    s.recv().await;
                    let _ = tx.send(()).await;
                });
            })*};
        }
        on!(ctrl_c, ctrl_break, ctrl_close, ctrl_shutdown);
    }
    if supervised {
        let tx = tx.clone();
        // In its own thread: a pending stdin read must not hold up the runtime shutdown.
        std::thread::spawn(move || {
            let _ = std::io::copy(&mut std::io::stdin(), &mut std::io::sink());
            let _ = tx.blocking_send(());
        });
    }
    Ok(async move {
        let _tx = tx;
        rx.recv().await;
    })
}

/// Prevents the modules and their VMs from inheriting the supervisor's output: on Windows they
/// would keep it open after it closes and block whoever is reading it.
fn keep_stdio_private() {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::{HANDLE_FLAG_INHERIT, SetHandleInformation};
        use windows_sys::Win32::System::Console::{GetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE};
        for id in [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
            // SAFETY: only changes a flag on our own handle; if it is invalid, the call fails with no effect.
            unsafe { SetHandleInformation(GetStdHandle(id), HANDLE_FLAG_INHERIT, 0) };
        }
    }
}

async fn status(config: Option<&Path>, listen: Option<SocketAddr>, json: bool) -> Result<()> {
    let addr = match listen {
        Some(a) => a,
        None => Config::load(config)?.listen,
    };
    let st = http::fetch_status(addr).await?;
    if json {
        println!("{}", serde_json::to_string_pretty(&st)?);
        return Ok(());
    }
    println!("{:<20} {:<9} {:>8} {:>10}  LAST EXIT", "MODULE", "STATE", "PID", "RESTARTS");
    for m in st.modules {
        let state = match m.state {
            State::Starting => "starting",
            State::Running if m.healthy == Some(false) => "unhealthy",
            State::Running => "running",
            State::Backoff => "backoff",
            State::Failed => "FAILED",
            State::Stopping => "stopping",
            State::Stopped => "stopped",
        };
        let pid = m.pid.map_or("-".into(), |p| p.to_string());
        println!("{:<20} {state:<9} {pid:>8} {:>10}  {}", m.name, m.restarts, m.last_exit.as_deref().unwrap_or("-"));
    }
    Ok(())
}
