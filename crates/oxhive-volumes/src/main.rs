#[cfg(not(test))]
#[macro_use]
#[path = "../../oxhive-supervisor/src/shared/say.rs"]
mod say;

use clap::{Parser, Subcommand};
use std::path::PathBuf;

/// Oxhive: LVM and ZFS volumes for the VM manager. It runs as root.
#[derive(Parser)]
#[command(version)]
struct Cli {
    /// Which pools may be used, and by which user. Only root may write to it
    #[arg(long, global = true, default_value = "/etc/oxhive/volumes.toml")]
    config: PathBuf,
    /// Folder for the socket and the links to the devices
    #[arg(long, global = true, default_value = "/run/oxhive-volumes")]
    run_dir: PathBuf,
    #[command(subcommand)]
    command: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Serve the VM manager
    Serve,
    /// Show the pools of the configuration and whether they can be used
    Check,
}

#[cfg(unix)]
fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    let volumes = oxhive_volumes::serve::Volumes::new(oxhive_volumes::config::load(&cli.config)?, cli.run_dir, None);
    match cli.command {
        Cmd::Serve => volumes.serve()?,
        Cmd::Check if !volumes.check() => std::process::exit(1),
        Cmd::Check => {}
    }
    Ok(())
}

#[cfg(not(unix))]
fn main() -> anyhow::Result<()> {
    let _ = Cli::parse();
    anyhow::bail!("LVM and ZFS volumes only exist on Linux")
}
