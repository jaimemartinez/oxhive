use anyhow::{Context, Result, bail, ensure};
use clap::{Args, Parser, Subcommand};
use oxhive_cluster::identity::{self, Identity, Invite};
use oxhive_cluster::model::{Capacity, NodeSpec};
use oxhive_cluster::node::{Settings, Node};
use oxhive_cluster::noise::{self, NoiseTransport};
use oxhive_cluster::api;
use std::io::{Read, Write};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

/// Oxhive cluster membership, shared state and HA leases.
#[derive(Parser)]
#[command(version)]
struct Cli {
    /// Data directory (default: .oxhive/cluster in your home directory)
    #[arg(long, global = true, env = "OXHIVE_CLUSTER_DATA")]
    data: Option<PathBuf>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Args)]
struct NewNode {
    #[arg(long)]
    name: String,
    /// host:port address where other nodes reach this one. It cannot be changed later
    #[arg(long)]
    address: String,
    /// Failure domain: rack, room, site…
    #[arg(long, default_value = "main")]
    domain: String,
    /// CPUs this node contributes (default: all of the host's)
    #[arg(long)]
    cpus: Option<u32>,
    /// Memory this node contributes, in MiB
    #[arg(long)]
    memory_mib: u64,
}

#[derive(Subcommand)]
enum Command {
    /// Create a new cluster with this node
    Init(NewNode),
    /// Join this node to a cluster using an invite
    Join {
        /// Invite; use "-" to read it from standard input and keep it out of shell history
        invite: String,
        #[command(flatten)]
        new_node: NewNode,
    },
    /// Ask the running node for a single-use invite
    Invite {
        #[arg(long, default_value_t = 10, value_parser = clap::value_parser!(u64).range(1..=60))]
        minutes: u64,
    },
    /// Start the node
    Serve {
        /// Local API address
        #[arg(long, default_value = "127.0.0.1:8701")]
        api: SocketAddr,
        /// Where to listen for other nodes (default: the advertised address)
        #[arg(long)]
        listen: Option<String>,
        /// Shut down cleanly when standard input is closed
        #[arg(long)]
        supervised: bool,
    },
}

impl NewNode {
    fn data(self) -> Result<NodeSpec> {
        let cpus = self.cpus.unwrap_or_else(|| std::thread::available_parallelism().map_or(1, |n| n.get() as u32));
        let d = NodeSpec {
            name: self.name,
            address: self.address,
            domain: self.domain,
            capacity: Capacity { cpus, memory_mib: self.memory_mib },
        };
        d.validate().map_err(anyhow::Error::msg)?;
        Ok(d)
    }
}

/// On its own thread: a pending stdin read must not hold up the runtime's shutdown.
async fn stdin_closed() {
    let (tx, rx) = tokio::sync::oneshot::channel::<()>();
    std::thread::spawn(move || {
        let _ = std::io::copy(&mut std::io::stdin(), &mut std::io::sink());
        drop(tx);
    });
    let _ = rx.await;
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    let dir = match cli.data {
        Some(d) => d,
        None => std::env::home_dir().context("cannot find your home directory; use --data")?.join(".oxhive/cluster"),
    };
    let dir = std::path::absolute(dir)?;
    std::fs::create_dir_all(&dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))?;
    }
    match cli.command {
        Command::Init(new_node) => {
            Identity::founder(new_node.data()?).save(&dir)?;
            println!("Cluster created. Start it with `oxhive-cluster serve`.");
        }
        Command::Join { invite, new_node } => {
            // Before spending the invite.
            Identity::ensure_unused(&dir)?;
            let data = new_node.data()?;
            let text = if invite == "-" {
                let mut s = String::new();
                std::io::stdin().read_line(&mut s)?;
                s
            } else {
                invite
            };
            let me = noise::join_cluster(&Invite::parse(&text)?, data).await?;
            me.save(&dir)?;
            println!("Node {} admitted. Start it with `oxhive-cluster serve`: it will vote once caught up.", me.id);
            if me.seeds.len() == 1 {
                eprintln!("WARNING: 2 voters tolerate no failures. Add a third node.");
            }
        }
        Command::Invite { minutes } => {
            println!("{}", create_invite(&dir, minutes)?);
            eprintln!("Works only once, for {minutes} min. Treat it like a password.");
        }
        Command::Serve { api, listen, supervised } => serve(&dir, api, listen, supervised).await?,
    }
    Ok(())
}

fn read_token(dir: &Path) -> Result<String> {
    let t = std::fs::read_to_string(identity::token_path(dir)).context("cannot read api.token")?;
    Ok(t.trim().into())
}

async fn serve(dir: &Path, api_addr: SocketAddr, listen: Option<String>, supervised: bool) -> Result<()> {
    ensure!(api_addr.ip().is_loopback(), "the API can only listen on this host (127.0.0.1)");
    let lock = std::fs::File::create(dir.join("lock"))?;
    lock.try_lock().context("another oxhive-cluster is already using this data directory")?;

    let me = Arc::new(Identity::load(dir)?);
    let token = read_token(dir)?;
    let bind_addr = listen.unwrap_or_else(|| me.data.address.clone());
    let peers = tokio::net::TcpListener::bind(&bind_addr).await.with_context(|| format!("cannot listen on {bind_addr}"))?;
    let http = tokio::net::TcpListener::bind(api_addr).await.with_context(|| format!("cannot listen on {api_addr}"))?;
    let transport = Arc::new(NoiseTransport(me.clone()));
    // The supervisor would take a slow drive for a node that hangs.
    let http = http.into_std()?;
    let starting = tokio::spawn(axum::serve(tokio::net::TcpListener::from_std(http.try_clone()?)?, api::starting()).into_future());
    let node = Node::open(me.clone(), &identity::log_path(dir), transport, Settings::default()).await?;
    starting.abort();
    let _ = starting.await;
    let http = tokio::net::TcpListener::from_std(http)?;
    let serve_peers = tokio::spawn(noise::serve(peers, node.clone()));

    // For `invite`, which runs as a separate process.
    let api_addr = http.local_addr()?;
    identity::write_private(&dir.join("api.addr"), api_addr.to_string().as_bytes())?;
    println!("Node {} ({}). API on http://{api_addr}, nodes on {bind_addr}", me.id, me.data.name);

    let stop = Arc::new(tokio::sync::Notify::new());
    let notice = stop.clone();
    let mut web = tokio::spawn(
        axum::serve(http, api::routes(node.clone(), token))
            .with_graceful_shutdown(async move { notice.notified().await })
            .into_future(),
    );
    let fault = tokio::select! {
        _ = tokio::signal::ctrl_c() => None,
        _ = stdin_closed(), if supervised => None,
        e = node.fault() => Some(e),
        r = &mut web => Some(format!("the API has stopped: {r:?}")),
    };
    println!("Shutting down; running machines keep running.");
    stop.notify_one();
    if !web.is_finished() {
        let _ = tokio::time::timeout(Duration::from_secs(5), web).await;
    }
    serve_peers.abort();
    node.close().await;
    drop(lock);
    match fault {
        // The supervisor restarts this process; the host and the VMs are left alone.
        Some(e) => bail!("the cluster module has stopped: {e}"),
        None => Ok(()),
    }
}

/// Minimal HTTP against our own API on loopback.
fn create_invite(dir: &Path, minutes: u64) -> Result<String> {
    let not_running = "the node is not running: start `oxhive-cluster serve` first";
    let addr: SocketAddr = std::fs::read_to_string(dir.join("api.addr")).context(not_running)?.trim().parse()?;
    ensure!(addr.ip().is_loopback(), "api.addr does not point to this host");
    let mut s = std::net::TcpStream::connect_timeout(&addr, Duration::from_secs(3)).context(not_running)?;
    s.set_read_timeout(Some(Duration::from_secs(10)))?;
    let body = format!("{{\"minutes\":{minutes}}}");
    write!(
        s,
        "POST /v1/invites HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {}\r\n\
         Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        read_token(dir)?,
        body.len()
    )?;
    let mut r = String::new();
    s.take(64 * 1024).read_to_string(&mut r)?;
    let (_, json) = r.split_once("\r\n\r\n").context("unexpected response")?;
    let v: serde_json::Value = serde_json::from_str(json).context("unexpected response")?;
    match v["invite"].as_str() {
        Some(i) => Ok(i.into()),
        None => bail!("{}", v["message"].as_str().unwrap_or("unexpected response")),
    }
}
