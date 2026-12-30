#[path = "../../oxhive-supervisor/src/shared/threads.rs"]
mod threads;

#[cfg(not(test))]
#[macro_use]
#[path = "../../oxhive-supervisor/src/shared/say.rs"]
mod say;

use clap::{Args, Parser, Subcommand};
use oxhive_net::api::{self, App, DynHost};
use oxhive_net::engine::{Engine, Options, Preview};
use oxhive_net::explain::{Query, Verdict, explain};
use oxhive_net::host::{Simulated, SystemHost};
use oxhive_net::manage::Limits;
use oxhive_net::model::Service;
use oxhive_net::{Desired, Error, Result};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;

/// Oxhive virtual networks, declared by intent.
#[derive(Parser)]
#[command(version)]
struct Cli {
    /// Data folder (default: .oxhive/net in your home folder)
    #[arg(long, global = true, env = "OXHIVE_NET_DATA")]
    data: Option<PathBuf>,
    #[command(subcommand)]
    command: Cmd,
}

#[derive(Args)]
struct Target {
    /// Declaration in JSON
    #[arg(long)]
    file: PathBuf,
    /// Name of this node in the declaration
    #[arg(long, env = "OXHIVE_NODE")]
    node: String,
}

#[derive(Subcommand)]
enum Cmd {
    /// Serve the API on 127.0.0.1
    Serve {
        #[arg(long, default_value = "127.0.0.1:8084")]
        listen: SocketAddr,
        #[arg(long, env = "OXHIVE_NODE")]
        node: String,
        /// Private file with the token (default: `token` in the data folder)
        #[arg(long)]
        token_file: Option<PathBuf>,
        /// On start, put back the last applied network (useful after a reboot)
        #[arg(long)]
        restore: bool,
        /// User that runs the machines, by name or number. It alone may open their interfaces and use
        /// the socket
        #[arg(long, env = "OXHIVE_VM_USER")]
        vm_user: Option<String>,
        /// Socket for the machine manager (Unix); only made if there is a --vm-user
        #[arg(long, default_value = "/run/oxhive-net/vm.sock")]
        vm_socket: PathBuf,
        /// Only physical interfaces and bridges that the machine manager may use, separated by commas. By default,
        /// all but those that the node needs for itself
        #[arg(long, value_delimiter = ',', env = "OXHIVE_NET_UPLINKS")]
        uplinks: Option<Vec<String>>,
        /// UDP port where the other nodes find this one, for the networks between nodes. It is the
        /// only one that has to be open between them
        #[arg(long, default_value_t = oxhive_net::model::MESH_PORT, value_parser = clap::value_parser!(u16).range(1..), env = "OXHIVE_NET_NODES_PORT")]
        nodes_port: u16,
        /// What the program that shares the connections to the services has to do is written here
        #[arg(long, default_value = oxhive_net::front::PLAN, env = "OXHIVE_FRONT_PLAN")]
        front_plan: PathBuf,
        /// Socket where that program says how it goes
        #[arg(long, default_value = oxhive_net::front::SOCKET, env = "OXHIVE_FRONT_SOCKET")]
        front_socket: PathBuf,
        /// Try it on an imaginary node: the network of this one is neither read nor changed
        #[arg(long)]
        simulate: bool,
        /// Shut down cleanly when standard input is closed
        #[arg(long)]
        supervised: bool,
    },
    /// Check a declaration
    Validate {
        #[arg(long)]
        file: PathBuf,
    },
    /// Show what would be done on an empty node, without querying the system
    Simulate {
        #[command(flatten)]
        target: Target,
    },
    /// Explain whether A can reach B; exits with code 1 if it cannot
    Explain {
        #[arg(long)]
        file: PathBuf,
        /// Machine, or an address of IPv4 or IPv6
        from: String,
        to: String,
        /// tcp/443, udp/53 or icmp
        service: String,
        #[arg(long)]
        json: bool,
    },
    /// Show the pending changes on this node
    Plan {
        #[command(flatten)]
        target: Target,
    },
    /// Apply the declaration on this node
    Apply {
        #[command(flatten)]
        target: Target,
        /// Only show the changes
        #[arg(long)]
        dry_run: bool,
        /// Allow attaching the management interface to a switch; undone unless you confirm
        #[arg(long)]
        accept_risk: bool,
        /// Seconds to confirm a risky change
        #[arg(long, default_value_t = 60)]
        confirm_secs: u64,
    },
    /// Accept a risky change for good
    Confirm { id: String },
    /// Undo the unconfirmed or half-applied change
    Revert,
    #[command(hide = true)]
    Watch { id: String },
}

fn load(file: &Path) -> Result<Desired> {
    let s = std::fs::read_to_string(file).map_err(|e| Error::invalid(format!("{}: {e}", file.display())))?;
    let d = Desired::from_json(&s)?;
    d.check_members()?;
    Ok(d)
}

fn show(p: &Preview) {
    if p.steps.is_empty() {
        println!("No changes.");
    }
    for s in &p.steps {
        print!("{}", s.command().1);
    }
    for t in &p.taps {
        println!("# {} in {}: tap {} (MTU {}) plugged into {}", t.vm, t.network, t.name, t.mtu, t.bridge);
    }
    p.risks.iter().for_each(|r| eprintln!("RISK: {r}"));
    warn(&p.warnings);
}

fn warn(w: &[String]) {
    w.iter().for_each(|w| eprintln!("WARNING: {w}"));
}

/// Separate process in its own group: it survives if this one dies or the session drops.
fn spawn_watcher(dir: &Path, id: &str) -> Result<()> {
    let mut c = std::process::Command::new(std::env::current_exe()?);
    c.arg("--data").arg(dir).args(["watch", id]);
    c.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut c, 0);
    let mut child = c.spawn()?;
    std::thread::spawn(move || child.wait()); // no zombie processes in server mode
    Ok(())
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

fn main() -> ExitCode {
    match run(Cli::parse()) {
        Ok(code) => code,
        Err(e) => {
            eprintln!("Error: {e}");
            ExitCode::from(2)
        }
    }
}

fn data_dir(data: Option<PathBuf>) -> Result<PathBuf> {
    let d = match data {
        Some(d) => d,
        None => std::env::home_dir()
            .ok_or_else(|| Error::invalid("Cannot find your home folder; use --data"))?
            .join(".oxhive")
            .join("net"),
    };
    let d = std::path::absolute(d)?;
    std::fs::create_dir_all(&d)?;
    #[cfg(unix)]
    std::fs::set_permissions(&d, std::os::unix::fs::PermissionsExt::from_mode(0o700))?;
    Ok(d)
}

fn run(cli: Cli) -> Result<ExitCode> {
    let engine = |node: String| -> Result<Engine<DynHost>> {
        let dir = data_dir(cli.data.clone())?;
        Ok(Engine { host: Box::new(SystemHost::new(Engine::<DynHost>::key_file(&dir))), dir, node })
    };
    match cli.command {
        Cmd::Validate { file } => {
            warn(&load(&file)?.warnings());
            println!("The declaration is valid.");
        }
        Cmd::Simulate { target } => show(&api::simulated(&load(&target.file)?, &target.node)?),
        Cmd::Explain { file, from, to, service, json } => {
            let service: Service = service.parse().map_err(Error::invalid)?;
            let e = explain(&load(&file)?, &Query { from, to, service })?;
            if json {
                println!("{}", serde_json::to_string_pretty(&e)?);
            } else {
                println!("{}", e.summary);
            }
            return Ok(if e.verdict == Verdict::Allowed { ExitCode::SUCCESS } else { ExitCode::FAILURE });
        }
        Cmd::Plan { target } | Cmd::Apply { target, dry_run: true, .. } => {
            show(&engine(target.node)?.preview(&load(&target.file)?)?);
        }
        Cmd::Apply { target, accept_risk, confirm_secs, .. } => {
            let e = engine(target.node)?;
            let a = e.apply(&load(&target.file)?, &Options { accept_risk, always_confirm: false, confirm_secs }, &|id| spawn_watcher(&e.dir, id))?;
            warn(&a.warnings);
            println!("{}", if a.changed { "Applied." } else { "No changes." });
            if let Some(p) = a.pending {
                println!("It will be undone in {} s unless you run: oxhive-net confirm {}", p.seconds, p.id);
            }
        }
        Cmd::Confirm { id } => {
            engine(String::new())?.confirm(&id)?;
            println!("Confirmed.");
        }
        Cmd::Revert => {
            println!("{}", if engine(String::new())?.revert()? { "Undone." } else { "There was nothing to undo." });
        }
        Cmd::Watch { id } => engine(String::new())?.watch(&id)?,
        Cmd::Serve { listen, node, token_file, restore, vm_user, vm_socket, uplinks, nodes_port, front_plan, front_socket, simulate, supervised } => {
            let owner = vm_user.as_deref().map(user_id).transpose()?;
            let limits = Limits { owner: owner.unwrap_or(0), uplinks: uplinks.map(|u| u.into_iter().collect()), port: nodes_port };
            let mut engine = engine(node)?;
            if simulate {
                eprintln!("WARNING: this node is simulated; nothing is really connected.");
                engine.host = Box::new(Simulated::default());
                // What is declared for the real node has to stay as it is.
                engine.dir = engine.dir.join("simulated");
                std::fs::create_dir_all(&engine.dir)?;
            }
            let token_file = token_file.unwrap_or_else(|| engine.dir.join("token"));
            let token = api::load_token(&token_file)?.into();
            let engine = Arc::new(engine);
            let e = engine.clone();
            // The separate process would act on the real node.
            let guard: api::SpawnGuard = if simulate {
                Arc::new(move |id| {
                    let (e, id) = (e.clone(), id.to_string());
                    std::thread::spawn(move || e.watch(&id));
                    Ok(())
                })
            } else {
                Arc::new(move |id| spawn_watcher(&e.dir, id))
            };
            #[cfg(not(target_os = "linux"))]
            drop(front_plan);
            #[cfg(target_os = "linux")]
            if !simulate {
                oxhive_net::service::run(engine.clone());
                oxhive_net::cards::watch();
                oxhive_net::guard::watch(engine.clone());
                oxhive_net::door::watch(engine.clone());
                oxhive_net::front::watch(engine.clone(), front_plan);
                let e = engine.clone();
                std::thread::spawn(move || e.watch_looking());
                let e = engine.clone();
                std::thread::spawn(move || e.watch_seen());
            }
            let e = engine.clone();
            threads::run(serve(App { engine, token, guard, limits, front: front_socket.into() }, listen, &token_file, restore || simulate, owner.map(|_| vm_socket), supervised))?;
            if !simulate {
                e.stop_looking();
                e.stop_seen();
                #[cfg(target_os = "linux")]
                oxhive_net::guard::let_go(&e);
            }
        }
    }
    Ok(ExitCode::SUCCESS)
}

/// The users that run services are always in this file.
fn user_id(user: &str) -> Result<u32> {
    if let Ok(id) = user.parse() {
        return Ok(id);
    }
    let all = std::fs::read_to_string("/etc/passwd")?;
    let id = all.lines().map(|l| l.split(':').collect::<Vec<_>>()).find(|f| f[0] == user).and_then(|f| f.get(2)?.parse().ok());
    id.ok_or_else(|| Error::invalid(format!("There is no user {user:?} in /etc/passwd")))
}

/// Without secrets: the kernel says which user is at the other end, and only root can be behind
/// the socket. With a port, another program could take it while this one is stopped.
#[cfg(unix)]
mod socket {
    use super::*;
    use axum::extract::{ConnectInfo, Request, connect_info::Connected};
    use axum::middleware::{Next, from_fn};
    use axum::response::{IntoResponse, Response};
    use axum::serve::IncomingStream;
    use std::os::unix::fs::{FileTypeExt, PermissionsExt};
    use tokio::net::UnixListener;

    #[derive(Clone)]
    struct Peer(Option<u32>);

    impl Connected<IncomingStream<'_, UnixListener>> for Peer {
        fn connect_info(s: IncomingStream<'_, UnixListener>) -> Self {
            Peer(s.io().peer_cred().ok().map(|c| c.uid()))
        }
    }

    pub fn serve(app: App, path: &Path) -> Result<()> {
        if let Some(dir) = path.parent().filter(|d| !d.exists()) {
            std::fs::create_dir_all(dir)?;
            std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o755))?;
        }
        // Left by a previous run. Anything else is not ours to delete.
        if std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_socket()) {
            std::fs::remove_file(path)?;
        }
        let listener = UnixListener::bind(path)?;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o666))?;
        let owner = app.limits.owner;
        let guard = move |ConnectInfo(peer): ConnectInfo<Peer>, req: Request, next: Next| async move {
            if peer.0.is_some_and(|uid| uid == owner || uid == 0) {
                return next.run(req).await;
            }
            let e = serde_json::json!({ "error": "oxhive-net does not serve this user; look at its --vm-user" });
            (axum::http::StatusCode::FORBIDDEN, axum::Json(e)).into_response() as Response
        };
        let service = api::vm_routes().with_state(app).layer(from_fn(guard)).into_make_service_with_connect_info::<Peer>();
        tokio::spawn(async move { axum::serve(listener, service).await });
        println!("The machine manager is served at {}", path.display());
        Ok(())
    }
}

#[cfg(not(unix))]
mod socket {
    use super::*;
    pub fn serve(_: App, _: &Path) -> Result<()> {
        Err(Error::Unsupported("The socket for the machine manager only works on Linux".into()))
    }
}

/// As `kill` does, and most of what starts and stops programs.
async fn told_to_end() {
    #[cfg(unix)]
    if let Ok(mut s) = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
        s.recv().await;
        return;
    }
    std::future::pending().await
}

async fn serve(app: App, listen: SocketAddr, token_file: &Path, restore: bool, vm_socket: Option<PathBuf>, supervised: bool) -> Result<()> {
    if !listen.ip().is_loopback() {
        return Err(Error::invalid("This module only listens on this machine (127.0.0.1)"));
    }
    // A failure here does not prevent starting: validate and explain are still useful.
    match app.engine.recover() {
        Ok(Some(id)) => {
            eprintln!("WARNING: change {id} is still unconfirmed.");
            (app.guard)(&id)?;
        }
        Ok(None) if restore => match app.engine.restore() {
            Ok(a) => warn(&a.map(|a| a.warnings).unwrap_or_default()),
            Err(e) => eprintln!("WARNING: could not put the network back: {e}"),
        },
        Ok(None) => {}
        Err(e) => eprintln!("WARNING: could not undo the pending change: {e}"),
    }
    let listener = tokio::net::TcpListener::bind(listen).await?;
    println!("oxhive-net at http://{}  (token: {})", listener.local_addr()?, token_file.display());
    if let Some(path) = vm_socket {
        socket::serve(app.clone(), &path)?;
    }
    axum::serve(listener, api::router(app))
        .with_graceful_shutdown(async move {
            tokio::select! {
                _ = tokio::signal::ctrl_c() => {}
                _ = told_to_end() => {}
                _ = stdin_closed(), if supervised => {}
            }
            println!("Shutting down; the applied networks keep working.");
        })
        .await?;
    Ok(())
}
