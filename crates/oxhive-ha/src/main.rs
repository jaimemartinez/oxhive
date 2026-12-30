#[path = "../../oxhive-supervisor/src/shared/threads.rs"]
mod threads;

#[cfg(not(test))]
#[macro_use]
#[path = "../../oxhive-supervisor/src/shared/say.rs"]
mod say;

use anyhow::{Context, Result, bail, ensure};
use clap::{Args, Parser, Subcommand};
use oxhive_ha::{api, core::Core, driver::HttpDriver, later, model::Settings, runner::Ha, shared::HttpShared};
use std::io::Write;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

/// High availability and maintenance mode of an Oxhive node.
#[derive(Parser)]
#[command(version)]
struct Cli {
    #[command(subcommand)]
    command: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Keep the protected machines of this node, and take over those of others
    Serve(Serve),
}

#[derive(Args)]
struct Serve {
    /// Data folder of Oxhive (default: .oxhive in your home folder); this module uses `ha` inside
    #[arg(long, env = "OXHIVE_DATA")]
    data: Option<PathBuf>,
    /// This machine only
    #[arg(long, default_value = "127.0.0.1:8095")]
    listen: SocketAddr,
    /// Address of the VM manager
    #[arg(long, default_value = "127.0.0.1:8080")]
    vm: SocketAddr,
    /// Data folder of oxhive-cluster (default: `cluster` in the data folder)
    #[arg(long, env = "OXHIVE_CLUSTER_DATA")]
    cluster_dir: Option<PathBuf>,
    /// Without renewing for this long, a node loses its machines. The same on every node
    #[arg(long, default_value_t = 20)]
    lease_secs: u64,
    /// Time reserved to end a machine before its lease does
    #[arg(long, default_value_t = 3)]
    kill_secs: u64,
    /// Time a node must have been present to receive machines; it doubles each time it disappears
    #[arg(long, default_value_t = 60)]
    stable_secs: u64,
    /// Time a guest has to shut down by itself before it is stopped
    #[arg(long, default_value_t = 90)]
    shutdown_secs: u64,
    /// vCPUs offered for each one of the node
    #[arg(long, default_value_t = 4)]
    cpu_overcommit: u64,
    /// Shut down cleanly when standard input closes
    #[arg(long)]
    supervised: bool,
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

/// Replaced in one go; on Unix, only its owner can read it from the very start.
fn write_private(path: &Path, bytes: &[u8]) -> Result<()> {
    let tmp = path.with_extension("tmp");
    let _ = std::fs::remove_file(&tmp);
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    let mut f = o.open(&tmp)?;
    f.write_all(bytes)?;
    f.sync_all()?;
    drop(f);
    Ok(std::fs::rename(&tmp, path)?)
}

fn token(path: &Path) -> Result<String> {
    if let Ok(t) = std::fs::read_to_string(path) {
        ensure!(t.trim().len() >= 32 && t.trim().bytes().all(|b| b.is_ascii_graphic()), "{} is damaged: delete it to get a new one", path.display());
        return Ok(t.trim().into());
    }
    let mut b = [0u8; 32];
    getrandom::fill(&mut b).map_err(|_| anyhow::anyhow!("the system provides no random numbers"))?;
    let t: String = b.iter().map(|x| format!("{x:02x}")).collect();
    later::write(path.into(), t.clone().into(), write_private);
    Ok(t)
}

fn main() -> Result<()> {
    threads::run(begin())
}

async fn begin() -> Result<()> {
    let Cmd::Serve(a) = Cli::parse().command;
    ensure!(a.listen.ip().is_loopback() && a.vm.ip().is_loopback(), "--listen and --vm must be addresses of this machine");
    let settings = Settings {
        lease: a.lease_secs.saturating_mul(1000),
        kill_budget: a.kill_secs.saturating_mul(1000),
        renew_every: a.lease_secs.saturating_mul(250),
        node_stable: a.stable_secs.min(3600) * 1000,
        shutdown: a.shutdown_secs.min(3600) * 1000,
        cpu_overcommit: a.cpu_overcommit.max(1),
        ..Settings::default()
    };
    settings.validate().map_err(anyhow::Error::msg)?;
    let data = match a.data {
        Some(d) => d,
        None => std::env::home_dir().context("cannot find your home folder; use --data")?.join(".oxhive"),
    };
    let data = std::path::absolute(data)?;
    let dir = data.join("ha");
    std::fs::create_dir_all(&dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))?;
    }
    let lock = std::fs::File::create(dir.join("lock"))?;
    lock.try_lock().context("another oxhive-ha is already using this data folder")?;
    let token = token(&dir.join("api.token"))?;

    let listener = tokio::net::TcpListener::bind(a.listen).await.with_context(|| format!("cannot listen on {}", a.listen))?;
    let addr = listener.local_addr()?;

    let which = Arc::new(oxhive_ha::driver::Which::default());
    let shared = HttpShared { dir: a.cluster_dir.unwrap_or_else(|| data.join("cluster")), limit: Duration::from_secs(10), which: which.clone() };
    let driver = HttpDriver { addr: a.vm, token: token.clone(), limit: Duration::from_secs(5), which };
    let ha = Ha::with_past(Core::new(settings), Arc::new(shared), Arc::new(driver), Some(dir.join("stops.json")));
    // Before anything that waits for the disk: its machines may have only seconds left.
    let decisions = tokio::spawn(ha.clone().run());
    let file = dir.join("api.addr");
    tokio::task::spawn_blocking(move || later::write(file, addr.to_string().into(), write_private)).await?;
    println!("High availability at http://{addr}");
    let server = tokio::spawn(axum::serve(listener, api::router(ha, &token)).into_future());
    // Nothing to tidy up: the machines go on until their deadline, and the next process renews it.
    tokio::select! {
        _ = tokio::signal::ctrl_c() => {}
        _ = stdin_closed(), if a.supervised => {}
        // The supervisor starts it again, and it goes on from what it finds.
        r = decisions => bail!("the decisions have stopped: {r:?}"),
        r = server => bail!("the API has stopped: {r:?}"),
    }
    drop(lock);
    Ok(())
}
