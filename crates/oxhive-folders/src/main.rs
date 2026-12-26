#[cfg(not(test))]
#[macro_use]
#[path = "../../oxhive-supervisor/src/shared/say.rs"]
mod say;

use clap::{Parser, Subcommand};
use std::path::PathBuf;

/// Oxhive: folders of the node for its machines. It runs as root.
#[derive(Parser)]
#[command(version)]
struct Cli {
    /// Which folders may be used. Only root may write to it
    #[arg(long, global = true, default_value = "/etc/oxhive/folders.toml")]
    config: PathBuf,
    /// Folder for the sockets
    #[arg(long, global = true, default_value = "/run/oxhive-folders")]
    run_dir: PathBuf,
    #[command(subcommand)]
    command: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Serve the VM manager
    Serve,
    /// Show the folders of the configuration and whether they can be used
    Check,
    /// Used by this program for itself
    #[command(hide = true)]
    Alone,
}

#[cfg(target_os = "linux")]
fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    if matches!(cli.command, Cmd::Alone) {
        oxhive_folders::alone::run();
    }
    let folders = oxhive_folders::serve::Folders::new(oxhive_folders::config::load(&cli.config)?, cli.run_dir);
    match cli.command {
        Cmd::Serve => folders.serve()?,
        _ if !folders.check() => std::process::exit(1),
        _ => {}
    }
    Ok(())
}

#[cfg(not(target_os = "linux"))]
fn main() -> anyhow::Result<()> {
    let _ = Cli::parse();
    anyhow::bail!("folders of the node are only for Linux")
}
