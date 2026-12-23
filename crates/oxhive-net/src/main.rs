use clap::{Args, Parser, Subcommand};
use oxhive_net::api::{self, App, DynHost};
use oxhive_net::engine::{Engine, Options, Preview};
use oxhive_net::explain::{Query, Verdict, explain};
use oxhive_net::host::SystemHost;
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
        /// VM or IPv4 address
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
    Desired::from_json(&s)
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
        Ok(Engine { host: Box::new(SystemHost), dir: data_dir(cli.data.clone())?, node })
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
            let a = e.apply(&load(&target.file)?, &Options { accept_risk, confirm_secs }, &|id| spawn_watcher(&e.dir, id))?;
            warn(&a.warnings);
            println!("{}", if a.changed { "Applied." } else { "No changes." });
            if let Some(p) = a.pending {
                println!("It will be undone in {} s unless you run: oxhive-net confirm {}", p.seconds, p.id);
            }
        }
        Cmd::Confirm { id } => {
            engine(String::new())?.confirm(&id)?;
            println!("Confirmado.");
        }
        Cmd::Revert => {
            println!("{}", if engine(String::new())?.revert()? { "Undone." } else { "There was nothing to undo." });
        }
        Cmd::Watch { id } => engine(String::new())?.watch(&id)?,
        Cmd::Serve { listen, node, token_file, restore, supervised } => {
            serve(engine(node)?, listen, token_file, restore, supervised)?;
        }
    }
    Ok(ExitCode::SUCCESS)
}

#[tokio::main]
async fn serve(engine: Engine<DynHost>, listen: SocketAddr, token_file: Option<PathBuf>, restore: bool, supervised: bool) -> Result<()> {
    if !listen.ip().is_loopback() {
        return Err(Error::invalid("This module only listens on this machine (127.0.0.1)"));
    }
    let token_file = token_file.unwrap_or_else(|| engine.dir.join("token"));
    let token = api::load_token(&token_file)?;
    // A failure here does not prevent starting: validate and explain are still useful.
    match engine.recover() {
        Ok(Some(id)) => {
            eprintln!("WARNING: change {id} is still unconfirmed.");
            spawn_watcher(&engine.dir, &id)?;
        }
        Ok(None) if restore => match engine.restore() {
            Ok(a) => warn(&a.map(|a| a.warnings).unwrap_or_default()),
            Err(e) => eprintln!("WARNING: could not put the network back: {e}"),
        },
        Ok(None) => {}
        Err(e) => eprintln!("WARNING: could not undo the pending change: {e}"),
    }
    let dir = engine.dir.clone();
    let app = App { engine: Arc::new(engine), token: token.into(), guard: Arc::new(move |id| spawn_watcher(&dir, id)) };
    let listener = tokio::net::TcpListener::bind(listen).await?;
    println!("oxhive-net at http://{}  (token: {})", listener.local_addr()?, token_file.display());
    axum::serve(listener, api::router(app))
        .with_graceful_shutdown(async move {
            tokio::select! {
                _ = tokio::signal::ctrl_c() => {}
                _ = stdin_closed(), if supervised => {}
            }
            println!("Shutting down; the applied networks keep working.");
        })
        .await?;
    Ok(())
}
