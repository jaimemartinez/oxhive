#[cfg(not(test))]
#[macro_use]
#[path = "../../oxhive-supervisor/src/shared/say.rs"]
mod say;

use clap::{Args, Parser, Subcommand};
use std::net::SocketAddr;
use std::path::PathBuf;

/// Oxhive: changes the version of this node for the VM manager, module by module, and goes back by
/// itself if the new one does not work. It runs as root and only installs what a trusted key signed.
#[derive(Parser)]
#[command(version)]
struct Cli {
    #[command(flatten)]
    at: At,
    #[command(subcommand)]
    command: Cmd,
}

#[derive(Args)]
struct At {
    /// The user of the VM manager, the only one that is served
    #[arg(long, default_value = "oxhive")]
    user: String,
    /// Where the packages and what was done are kept
    #[arg(long, default_value = "/var/lib/oxhive-update")]
    dir: PathBuf,
    /// Address of the supervisor
    #[arg(long, default_value = "127.0.0.1:8090")]
    supervisor: SocketAddr,
}

#[derive(Subcommand)]
enum Cmd {
    /// Serve the VM manager
    Serve {
        /// Folder for the socket
        #[arg(long, default_value = "/run/oxhive-update")]
        run_dir: PathBuf,
    },
    /// After a power cut, before the services start: leave one version whole
    Recover,
    /// Show what is installed and the last update
    Status,
}

#[cfg(target_os = "linux")]
fn main() -> anyhow::Result<()> {
    use anyhow::Context;
    use oxhive_update::serve::{Settings, Updater, recover};
    let cli = Cli::parse();
    let users = std::fs::read_to_string("/etc/passwd")?;
    let uid = users.lines().map(|l| l.split(':').collect::<Vec<_>>()).find(|f| f[0] == cli.at.user).and_then(|f| f.get(2)?.parse().ok());
    let uid = uid.with_context(|| format!("there is no user {:?} in /etc/passwd", cli.at.user))?;
    let set = Settings { dir: cli.at.dir, supervisor: cli.at.supervisor, uid };
    match cli.command {
        Cmd::Serve { run_dir } => std::sync::Arc::new(Updater::new(set)?).serve(&run_dir),
        Cmd::Recover => recover(set),
        Cmd::Status => {
            println!("{}", serde_json::to_string_pretty(&Updater::new(set)?.status())?);
            Ok(())
        }
    }
}

#[cfg(not(target_os = "linux"))]
fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    let _ = (cli.at.user, cli.at.dir, cli.at.supervisor, cli.command);
    anyhow::bail!("this service only exists on Linux")
}
