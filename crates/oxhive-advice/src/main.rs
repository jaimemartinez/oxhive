#[path = "../../oxhive-supervisor/src/shared/threads.rs"]
mod threads;

#[cfg(not(test))]
#[macro_use]
#[path = "../../oxhive-supervisor/src/shared/say.rs"]
mod say;

use anyhow::{Context, Result, ensure};
use clap::{Parser, Subcommand};
use oxhive_advice::{api, service::Service, source::Source, later, token, write_private};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::Duration;

/// Capacity, waste, what-if and costs of an Oxhive node. It only reads: it never does anything by itself.
#[derive(Parser)]
#[command(version)]
struct Cli {
    /// Data folder of Oxhive (default: .oxhive in your home folder); this module uses `advice` inside
    #[arg(long, global = true, env = "OXHIVE_DATA")]
    data: Option<PathBuf>,
    #[command(subcommand)]
    command: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Look at the node and answer
    Serve {
        /// This machine only
        #[arg(long, default_value = "127.0.0.1:8097")]
        listen: SocketAddr,
        /// Address of oxhive-vm
        #[arg(long, default_value = "127.0.0.1:8080")]
        vm: SocketAddr,
        /// Shut down cleanly when standard input closes
        #[arg(long)]
        supervised: bool,
    },
}

/// In its own thread: a pending stdin read must not hold up the runtime shutdown.
async fn stdin_closed() {
    let (tx, rx) = tokio::sync::oneshot::channel::<()>();
    std::thread::spawn(move || {
        let _ = std::io::copy(&mut std::io::stdin(), &mut std::io::sink());
        drop(tx);
    });
    let _ = rx.await;
}

fn main() -> Result<()> {
    threads::run(begin())
}

async fn begin() -> Result<()> {
    let cli = Cli::parse();
    let data = match cli.data {
        Some(d) => d,
        None => std::env::home_dir().context("cannot find your home folder; use --data")?.join(".oxhive"),
    };
    let data = std::path::absolute(data)?;
    let Cmd::Serve { listen, vm, supervised } = cli.command;
    ensure!(listen.ip().is_loopback(), "--listen must be an address of this machine");
    let dir = data.join("advice");
    std::fs::create_dir_all(&dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))?;
    }
    // Two would write over each other what a person decided.
    let lock = std::fs::File::create(dir.join("lock"))?;
    lock.try_lock().context("another oxhive-advice is already using this data folder")?;

    let own = token(&dir.join("api.token"))?;
    let source = Source::new(vm, token(&dir.join("reader.token"))?)?;
    let service = Service::open(&dir, data.join("watch"), source);
    let listener = tokio::net::TcpListener::bind(listen).await.with_context(|| format!("cannot listen on {listen}"))?;
    let addr = listener.local_addr()?;
    later::write(dir.join("api.addr"), addr.to_string().into(), write_private);
    println!("Looking at the node, on http://{addr}");
    tokio::spawn(service.clone().run());

    let (asked, wait) = tokio::sync::oneshot::channel::<()>();
    let server = axum::serve(listener, api::router(service, &own)).with_graceful_shutdown(async move {
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = stdin_closed(), if supervised => {}
        }
        let _ = asked.send(());
    });
    // A connection left open must not hold up the exit.
    tokio::select! {
        r = server => r?,
        _ = async { let _ = wait.await; tokio::time::sleep(Duration::from_secs(5)).await } => {}
    }
    drop(lock);
    Ok(())
}
