#[path = "../../oxhive-supervisor/src/shared/threads.rs"]
mod threads;

#[cfg(not(test))]
#[macro_use]
#[path = "../../oxhive-supervisor/src/shared/say.rs"]
mod say;

use anyhow::{Context, Result, ensure};
use clap::{Parser, Subcommand};
use oxhive_balance::{api, service::Service, source::Source, token, write_private};
use oxhive_ha::shared::HttpShared;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::Duration;

/// Rules between the machines of an Oxhive cluster, and which of them is worth moving. It moves nothing by itself unless it is chosen.
#[derive(Parser)]
#[command(version)]
struct Cli {
    /// Data folder of Oxhive (default: .oxhive in your home folder); this module uses `balance` inside
    #[arg(long, global = true, env = "OXHIVE_DATA")]
    data: Option<PathBuf>,
    #[command(subcommand)]
    command: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Look at the nodes and answer
    Serve {
        /// This machine only
        #[arg(long, default_value = "127.0.0.1:8098")]
        listen: SocketAddr,
        /// Address of oxhive-vm
        #[arg(long, default_value = "127.0.0.1:8080")]
        vm: SocketAddr,
        /// Data folder of oxhive-cluster (default: `cluster` in the data folder)
        #[arg(long, env = "OXHIVE_CLUSTER_DATA")]
        cluster_dir: Option<PathBuf>,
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
    let Cmd::Serve { listen, vm, cluster_dir, supervised } = cli.command;
    ensure!(listen.ip().is_loopback() && vm.ip().is_loopback(), "--listen and --vm must be addresses of this machine");
    let dir = data.join("balance");
    std::fs::create_dir_all(&dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))?;
    }
    // Two would write over each other when each machine arrived.
    let lock = std::fs::File::create(dir.join("lock"))?;
    lock.try_lock().context("another oxhive-balance is already using this data folder")?;

    let own = token(&dir.join("api.token"))?;
    let source = Source { vm, token: token(&dir.join("reader.token"))? };
    let shared = HttpShared { dir: cluster_dir.unwrap_or_else(|| data.join("cluster")), limit: Duration::from_secs(10), which: Default::default() };
    let service = Service::new(source, shared, dir.join("seen.json"));
    let listener = tokio::net::TcpListener::bind(listen).await.with_context(|| format!("cannot listen on {listen}"))?;
    let addr = listener.local_addr()?;
    write_private(&dir.join("api.addr"), addr.to_string().as_bytes())?;
    println!("Looking at the nodes, on http://{addr}");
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
