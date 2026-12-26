#[cfg(not(test))]
#[macro_use]
#[path = "../../oxhive-supervisor/src/shared/say.rs"]
mod say;

use clap::{Parser, Subcommand};
use std::path::PathBuf;

/// Oxhive: network drives for the VM manager. It runs as root.
#[derive(Parser)]
#[command(version)]
struct Cli {
    #[command(subcommand)]
    command: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Serve the VM manager
    Serve {
        /// The only user that is served, who also gets the drives
        #[arg(long, default_value = "oxhive")]
        user: String,
        /// Folder for the socket
        #[arg(long, default_value = "/run/oxhive-shares")]
        run_dir: PathBuf,
        /// Folder for the drives, and for what has to be connected, passwords included
        #[arg(long, default_value = "/var/lib/oxhive-shares")]
        dir: PathBuf,
    },
    /// For itself: connects or disconnects one drive
    #[command(hide = true)]
    Once,
}

#[cfg(target_os = "linux")]
fn main() -> anyhow::Result<()> {
    match Cli::parse().command {
        Cmd::Serve { user, run_dir, dir } => oxhive_shares::serve::Server::new(&user, run_dir, dir)?.serve(),
        Cmd::Once => oxhive_shares::mount::work(),
    }
}

#[cfg(not(target_os = "linux"))]
fn main() -> anyhow::Result<()> {
    let _ = Cli::parse();
    anyhow::bail!("network drives are only connected from here on Linux")
}
