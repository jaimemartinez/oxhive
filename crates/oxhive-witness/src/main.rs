#[path = "../../oxhive-supervisor/src/shared/threads.rs"]
mod threads;

#[macro_use]
#[path = "../../oxhive-supervisor/src/shared/say.rs"]
mod say;

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use oxhive_witness::serve::{Folder, serve};
use oxhive_witness::wire::hex;
use std::path::PathBuf;

/// The third vote of clusters of two nodes. It has no machines and cannot read what it keeps.
#[derive(Parser)]
#[command(version)]
struct Cli {
    /// Where it keeps its key and the votes
    #[arg(long, global = true, env = "OXHIVE_WITNESS_DATA", default_value = "/var/lib/oxhive-witness")]
    data: PathBuf,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Wait for the nodes
    Serve {
        #[arg(long, env = "OXHIVE_WITNESS_LISTEN", default_value = "[::]:7443")]
        listen: String,
    },
    /// A code for the page of a cluster of two nodes. It works once
    Code {
        /// host:port where both nodes reach this computer
        #[arg(long, env = "OXHIVE_WITNESS_ADDRESS")]
        address: String,
        #[arg(long, default_value_t = 30, value_parser = clap::value_parser!(u64).range(1..=60))]
        minutes: u64,
    },
    /// Which votes it keeps
    List,
}

fn main() -> Result<()> {
    threads::run(begin())
}

async fn begin() -> Result<()> {
    let cli = Cli::parse();
    match cli.command {
        Command::Serve { listen } => {
            let l = tokio::net::TcpListener::bind(&listen).await.with_context(|| format!("cannot listen on {listen}"))?;
            println!("Waiting for nodes on {listen}. `oxhive-witness code` gives a code for a new cluster.");
            #[cfg(unix)]
            let mut end = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
            #[cfg(unix)]
            let ended = async { end.recv().await };
            #[cfg(not(unix))]
            let ended = std::future::pending::<()>();
            tokio::select! {
                r = serve(l, &cli.data) => r?,
                _ = tokio::signal::ctrl_c() => {}
                _ = ended => {}
            }
        }
        Command::Code { address, minutes } => {
            println!("{}", Folder::open(&cli.data)?.code(&address, minutes)?.text());
            eprintln!("Paste it in the page of the cluster. It works only once, for {minutes} min.");
        }
        Command::List => {
            let all = Folder::open(&cli.data)?.stores();
            for (store, members) in &all {
                println!("{}  of the nodes with the keys {}", &store[..16], members.map(|m| hex(&m[..8])).join(" and "));
            }
            println!("{} in all.", all.len());
        }
    }
    Ok(())
}
