#[path = "../../oxhive-supervisor/src/shared/threads.rs"]
mod threads;

#[cfg(not(test))]
#[macro_use]
#[path = "../../oxhive-supervisor/src/shared/say.rs"]
mod say;

use anyhow::{Context, Result, ensure};
use clap::{Parser, Subcommand};
use oxhive_placement as engine;
use serde::{Serialize, de::DeserializeOwned};
use std::net::SocketAddr;

/// Decides and explains which node each virtual machine goes on.
#[derive(Parser)]
#[command(version)]
struct Cli {
    #[command(subcommand)]
    command: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Start the HTTP API (this machine only)
    Serve {
        #[arg(long, default_value = "127.0.0.1:8083")]
        listen: SocketAddr,
        /// Shut down gracefully when standard input closes
        #[arg(long)]
        supervised: bool,
    },
    /// Place VMs: reads the JSON request from standard input and writes the reply
    Place,
    /// Simulate maintenance of a node, same usage as `place`
    Maintenance,
    /// Propose moves that spread the load, same usage as `place`
    Rebalance,
}

fn filter<Q: DeserializeOwned, A: Serialize>(f: fn(Q) -> Result<A, engine::model::InputError>) -> Result<()> {
    let q = serde_json::from_reader(std::io::stdin().lock()).context("invalid request")?;
    println!("{}", serde_json::to_string_pretty(&f(q)?)?);
    Ok(())
}

/// In its own thread: a pending stdin read must not hold up runtime shutdown.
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
    match Cli::parse().command {
        Cmd::Place => filter(engine::place),
        Cmd::Maintenance => filter(engine::maintenance),
        Cmd::Rebalance => filter(engine::rebalance),
        Cmd::Serve { listen, supervised } => {
            ensure!(listen.ip().is_loopback(), "the API has no sessions: it can only listen on this machine");
            let listener = tokio::net::TcpListener::bind(listen).await?;
            println!("Placement at http://{}", listener.local_addr()?);
            axum::serve(listener, engine::api::router())
                .with_graceful_shutdown(async move {
                    tokio::select! {
                        _ = tokio::signal::ctrl_c() => {}
                        _ = stdin_closed(), if supervised => {}
                    }
                })
                .await?;
            Ok(())
        }
    }
}
