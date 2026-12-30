#[path = "../../oxhive-supervisor/src/shared/threads.rs"]
mod threads;

#[cfg(not(test))]
#[macro_use]
#[path = "../../oxhive-supervisor/src/shared/say.rs"]
mod say;

use anyhow::{Context, Result, ensure};
use clap::{Parser, Subcommand};
use oxhive_watch::{api, config::Config, engine::Engine, notify::Sender, source, later, token, write_private};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::Duration;

/// Metrics for Prometheus and alerts of an Oxhive node.
#[derive(Parser)]
#[command(version)]
struct Cli {
    /// Data folder of Oxhive (default: .oxhive in your home folder); this module uses `watch` inside
    #[arg(long, global = true, env = "OXHIVE_DATA")]
    data: Option<PathBuf>,
    /// Destinations and rules (default: `watch.toml` in the folder of this module)
    #[arg(long, global = true)]
    config: Option<PathBuf>,
    #[command(subcommand)]
    command: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Watch the node
    Serve {
        /// This machine only; for others there is --metrics-listen
        #[arg(long, default_value = "127.0.0.1:8094")]
        listen: SocketAddr,
        /// Also serve the metrics, and nothing else, on this address
        #[arg(long)]
        metrics_listen: Option<SocketAddr>,
        /// Address of oxhive-vm
        #[arg(long, default_value = "127.0.0.1:8080")]
        vm: SocketAddr,
        /// Status address of the supervisor
        #[arg(long, default_value = "127.0.0.1:8090")]
        supervisor: SocketAddr,
        /// Data folder of oxhive-cluster (default: `cluster` in the data folder)
        #[arg(long, env = "OXHIVE_CLUSTER_DATA")]
        cluster_dir: Option<PathBuf>,
        /// Shut down cleanly when standard input closes
        #[arg(long)]
        supervised: bool,
    },
    /// Check the configuration without sending anything
    Check,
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

fn senders(c: &Config) -> Result<Vec<(String, Sender)>> {
    let hooks = c.webhooks.iter().map(|w| Ok((w.name.clone(), Sender::webhook(w).with_context(|| format!("webhook {}", w.name))?)));
    let mail = c.email.iter().map(|e| Ok((e.name.clone(), Sender::email(e).with_context(|| format!("email {}", e.name))?)));
    hooks.chain(mail).collect()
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
    let dir = data.join("watch");
    let file = std::path::absolute(cli.config.unwrap_or_else(|| dir.join("watch.toml")))?;
    let config = Config::load(&file)?;
    let senders = senders(&config)?;
    let Cmd::Serve { listen, metrics_listen, vm, supervisor, cluster_dir, supervised } = cli.command else {
        println!("The configuration is valid. Destinations: {}", senders.iter().map(|s| s.0.as_str()).collect::<Vec<_>>().join(", "));
        return Ok(());
    };
    ensure!(listen.ip().is_loopback(), "--listen must be an address of this machine; see --metrics-listen");
    std::fs::create_dir_all(&dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))?;
    }
    // Two would notify everything twice.
    let lock = std::fs::File::create(dir.join("lock"))?;
    lock.try_lock().context("another oxhive-watch is already using this data folder")?;

    let (own, metrics) = (token(&dir.join("api.token"))?, token(&dir.join("metrics.token"))?);
    let notices = token(&dir.join("notice.token"))?;
    let mut engine = Engine::new(config, supervised);
    engine.config_file = file.display().to_string();
    let watch = api::Watch::open(engine, dir.join("state.json"));
    let listener = tokio::net::TcpListener::bind(listen).await.with_context(|| format!("cannot listen on {listen}"))?;
    let remote = match metrics_listen {
        Some(a) => Some(tokio::net::TcpListener::bind(a).await.with_context(|| format!("cannot listen on {a}"))?),
        None => None,
    };
    let addr = listener.local_addr()?;
    later::write(dir.join("api.addr"), addr.to_string().into(), write_private);
    println!("Watching the node. Metrics at http://{addr}/metrics, with the token in {}", dir.join("metrics.token").display());

    let cluster_dir = cluster_dir.unwrap_or_else(|| data.join("cluster"));
    let sources = source::Sources { vm, supervisor, cluster_dir, token: own.clone(), client: source::client()? };
    tokio::spawn(watch.clone().run(sources));
    for (name, sender) in senders {
        watch.attend(&name, sender);
    }
    watch.attend_added();
    if let Some(l) = remote {
        eprintln!("Metrics also at http://{}/metrics. The token travels without encryption: use a network you trust or an HTTPS proxy.", l.local_addr()?);
        let app = api::metrics_router(watch.clone(), &metrics);
        tokio::spawn(async move { axum::serve(l, app).await });
    }
    let stop = async move {
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = stdin_closed(), if supervised => {}
        }
    };
    let (asked, wait) = tokio::sync::oneshot::channel::<()>();
    let server = axum::serve(listener, api::router(watch.clone(), &own, &metrics).merge(api::notices_router(watch.clone(), &notices))).with_graceful_shutdown(async move {
        stop.await;
        let _ = asked.send(());
    });
    // A connection left open must not hold up the exit.
    tokio::select! {
        r = server => r?,
        _ = async { let _ = wait.await; tokio::time::sleep(Duration::from_secs(5)).await } => {}
    }
    watch.save().await;
    drop(lock);
    Ok(())
}
