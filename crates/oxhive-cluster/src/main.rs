#[path = "../../oxhive-supervisor/src/shared/threads.rs"]
mod threads;

#[cfg(not(test))]
#[macro_use]
#[path = "../../oxhive-supervisor/src/shared/say.rs"]
mod say;

use anyhow::{Context, Result, bail, ensure};
use clap::{Args, Parser, Subcommand};
use oxhive_cluster::identity::{self, Identity, Invite};
use oxhive_cluster::memory;
use oxhive_cluster::model::{Capacity, NodeSpec, Removal};
use oxhive_cluster::node::{Settings, Node};
use oxhive_cluster::noise::{self, NoiseTransport};
use oxhive_cluster::{api, later, storage};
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
    /// Memory this node contributes, in MiB (default: what the host has, read again if it changes)
    #[arg(long, value_parser = clap::value_parser!(u64).range(1..))]
    memory_mib: Option<u64>,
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
    /// Take a node out of the cluster for ever. It says first what would happen
    Remove {
        /// Its name
        name: String,
    },
    /// The others are lost for ever: this node goes on as the only one of its cluster. With the service stopped
    GoOnAlone {
        /// Begin above this number too, if a machine says that another cluster started it with it
        #[arg(long, default_value_t = 0)]
        above: u64,
    },
    /// Change the memory that this node contributes. It takes effect in a minute, without restarting anything
    Memory {
        /// `automatic`, which is what the host has at each moment, or how much, in MiB
        #[arg(value_parser = amount)]
        memory: Amount,
    },
    /// Read and write the file of a third vote, for the node that begins it
    #[command(name = "keep-vote", hide = true)]
    KeepVote { path: PathBuf },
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

#[derive(Clone, Copy)]
struct Amount(Option<u64>);

fn amount(s: &str) -> Result<Amount, String> {
    match s {
        "automatic" => Ok(Amount(None)),
        n => n.parse().ok().filter(|n| *n > 0).map(|n| Amount(Some(n))).ok_or("it has to be `automatic` or a number of MiB".into()),
    }
}

impl NewNode {
    fn data(self) -> Result<NodeSpec> {
        let cpus = self.cpus.unwrap_or_else(|| std::thread::available_parallelism().map_or(1, |n| n.get() as u32));
        let d = NodeSpec {
            name: self.name,
            address: self.address,
            domain: self.domain,
            capacity: Capacity { cpus, memory_mib: self.memory_mib.unwrap_or_else(memory::total_mib) },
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

fn main() -> Result<()> {
    threads::run(begin())
}

async fn begin() -> Result<()> {
    let cli = Cli::parse();
    if let Command::KeepVote { path } = &cli.command {
        return Ok(oxhive_cluster::third::apart::keep(path)?);
    }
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
            let _alone = alone(&dir)?;
            Identity::ensure_unused(&dir)?;
            let chosen = new_node.memory_mib;
            let me = Identity::founder(new_node.data()?);
            let above = identity::new_index(&dir)?;
            memory::write(&dir, chosen)?;
            me.save(&dir, Some(above))?;
            println!("Cluster created. Start it with `oxhive-cluster serve`.");
        }
        Command::Join { invite, new_node } => {
            // Before spending the invite.
            let _alone = alone(&dir)?;
            Identity::ensure_unused(&dir)?;
            let chosen = new_node.memory_mib;
            let data = new_node.data()?;
            let text = if invite == "-" {
                eprintln!("Paste the invitation, and press Enter:");
                let mut s = String::new();
                std::io::stdin().read_line(&mut s)?;
                s
            } else {
                invite
            };
            let me = noise::join_cluster(&Invite::parse(&text)?, data, identity::highest_epoch(&dir)).await?;
            memory::write(&dir, chosen)?;
            me.save(&dir, None)?;
            println!("Node {} admitted. Start it with `oxhive-cluster serve`: it will vote once caught up.", me.id);
            if me.seeds.len() == 1 {
                eprintln!("WARNING: 2 voters tolerate no failures. Add a third node, or choose a shared drive or a witness for the third vote.");
            }
        }
        Command::Invite { minutes } => {
            println!("{}", create_invite(&dir, minutes)?);
            eprintln!("Works only once, for {minutes} min. Treat it like a password.");
        }
        Command::Remove { name } => remove(&dir, &name)?,
        Command::GoOnAlone { above } => go_on_alone(&dir, above)?,
        Command::Memory { memory: Amount(chosen) } => {
            memory::change(&dir, chosen)?;
            println!("From now on this node contributes {} MiB{}.", chosen.unwrap_or_else(memory::total_mib), if chosen.is_none() { ", all that it has, and what it has if that changes" } else { "" });
        }
        Command::KeepVote { .. } => {}
        Command::Serve { api, listen, supervised } => serve(&dir, api, listen, supervised).await?,
    }
    Ok(())
}

fn remove(dir: &Path, name: &str) -> Result<()> {
    let state = local(dir, "GET", "/v1/cluster", "")?;
    let node = state["nodes"].as_array().into_iter().flatten().find(|n| n["name"] == name).with_context(|| format!("there is no node called {name}"))?;
    let path = format!("/v1/nodes/{}", node["id"]);
    let r: Removal = serde_json::from_value(local(dir, "GET", &format!("{path}/removal"), "")?)?;
    println!("Nodes that vote: {} now, {} without {name}, of which {} answer.", r.votes, r.votes_after, r.answering);
    println!("Places taken by removed nodes: {} of {}.", r.places_taken, r.places);
    if let Some(e) = r.refused {
        bail!("{e}");
    }
    if !r.off.is_empty() {
        println!("These do not answer either: {}.", r.off.join(", "));
    }
    if !r.answers {
        println!("{name} does not answer. What was protected there starts elsewhere once its lease has ended, and not sooner.");
    }
    println!("It is for ever: to come back it has to join as a new node.");
    ask(&format!("Write {name} to confirm: "), |s| s == name)?;
    let by = std::env::var("SUDO_USER").or_else(|_| std::env::var("USER")).unwrap_or_else(|_| "the command line".into());
    local(dir, "DELETE", &path, &serde_json::json!({ "by": by }).to_string())?;
    println!("Done.");
    Ok(())
}

const SENTENCE: &str = "the others are switched off";

fn go_on_alone(dir: &Path, above: u64) -> Result<()> {
    let _alone = alone(dir)?;
    let (me, log) = (Identity::load(dir)?, identity::log_path(dir));
    if let Some(g) = identity::removed(&log)? {
        bail!("this node was removed from the cluster by {}: begin another one with `init`, or join one", g.by);
    }
    let written = std::fs::metadata(&log)?.modified()?.elapsed().unwrap_or_default().as_secs() / 60;
    let (_, data) = storage::last_known(&log)?;
    // It may have been stopped before it wrote that down.
    if let Some(g) = data.gone().into_iter().find(|g| g.id == me.id) {
        bail!("this node was removed from the cluster by {}: begin another one with `init`, or join one", g.by);
    }
    let lost: Vec<String> = data.present().into_values().filter(|n| n.id != me.id).map(|n| n.data.name).collect();
    if !lost.is_empty() {
        println!("{} will be the only node of its cluster, and these will be out for ever: {}.", me.data.name, lost.join(", "));
        println!("It last saved something of the cluster {written} minutes ago. What the others agreed after it was cut off from them is lost:");
        println!("machines that were protected, moved or changed since then are as they were before. Look at them one by one.");
        println!();
        println!("If one of them is still running, a machine could run twice and its disk be lost. Each one that works again has to join as a new node.");
        println!("Its machines start here once nothing has written beside their disks for 30 s.");
        ask("Write the names of the nodes that are out, separated by spaces: ", |s| {
            let (mut a, mut b): (Vec<_>, Vec<_>) = (s.split_whitespace().collect(), lost.iter().map(String::as_str).collect());
            a.sort();
            b.sort();
            a == b
        })?;
        ask(&format!("Go and look at them. Then write: {SENTENCE}\n"), |s| s == SENTENCE)?;
    }
    let at = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?.as_secs();
    storage::go_on_alone(&log, me.id, me.peer(), identity::new_index(dir)?.max(above.saturating_add(1)), &format!("{} (it went on alone)", me.data.name), at)?;
    println!("Done. Start the service, and invite the nodes that come next.");
    Ok(())
}

fn ask(what: &str, good: impl Fn(&str) -> bool) -> Result<()> {
    print!("{what}");
    std::io::stdout().flush()?;
    let mut s = String::new();
    std::io::stdin().read_line(&mut s)?;
    ensure!(good(s.trim()), "that is not what was asked: nothing was changed");
    Ok(())
}

fn alone(dir: &Path) -> Result<std::fs::File> {
    let lock = std::fs::File::create(dir.join("lock"))?;
    lock.try_lock().context("another oxhive-cluster is already using this data directory: if it is the service, stop it first")?;
    Ok(lock)
}

fn read_token(dir: &Path) -> Result<String> {
    let t = std::fs::read_to_string(identity::token_path(dir)).context("cannot read api.token")?;
    Ok(t.trim().into())
}

async fn serve(dir: &Path, api_addr: SocketAddr, listen: Option<String>, supervised: bool) -> Result<()> {
    ensure!(api_addr.ip().is_loopback(), "the API can only listen on this host (127.0.0.1)");
    let lock = alone(dir)?;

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
    later::write(dir.join("api.addr"), api_addr.to_string().into(), identity::write_private);
    println!("Node {} ({}). API on http://{api_addr}, nodes on {bind_addr}", me.id, me.data.name);

    let (telling, at) = (node.clone(), dir.to_path_buf());
    let telling = tokio::spawn(async move { memory::tell(&telling, &at).await });
    let stop = Arc::new(tokio::sync::Notify::new());
    let notice = stop.clone();
    let mut web = tokio::spawn(
        axum::serve(http, api::routes(node.clone(), token, dir.to_path_buf()))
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
    telling.abort();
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
    let v = local(dir, "POST", "/v1/invites", &format!("{{\"minutes\":{minutes}}}"))?;
    Ok(v["invite"].as_str().context("unexpected response")?.into())
}

/// Asks the node that runs here.
fn local(dir: &Path, method: &str, path: &str, body: &str) -> Result<serde_json::Value> {
    let not_running = "the node is not running: start `oxhive-cluster serve` first";
    let addr: SocketAddr = std::fs::read_to_string(dir.join("api.addr")).context(not_running)?.trim().parse()?;
    ensure!(addr.ip().is_loopback(), "api.addr does not point to this host");
    let mut s = std::net::TcpStream::connect_timeout(&addr, Duration::from_secs(3)).context(not_running)?;
    s.set_read_timeout(Some(Duration::from_secs(15)))?;
    write!(
        s,
        "{method} {path} HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {}\r\n\
         Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        read_token(dir)?,
        body.len()
    )?;
    let mut r = String::new();
    s.take(4 << 20).read_to_string(&mut r)?;
    let (head, json) = r.split_once("\r\n\r\n").context("unexpected response")?;
    let good = head.split(' ').nth(1).is_some_and(|c| c.starts_with('2'));
    if good && json.is_empty() {
        return Ok(serde_json::Value::Null);
    }
    let v: serde_json::Value = serde_json::from_str(json).context("unexpected response")?;
    ensure!(good, "{}", v["message"].as_str().unwrap_or("unexpected response"));
    Ok(v)
}
