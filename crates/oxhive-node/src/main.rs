#[cfg(not(test))]
#[macro_use]
#[path = "../../oxhive-supervisor/src/shared/say.rs"]
mod say;

use clap::{Parser, Subcommand};

/// Oxhive: reads the health of the drives and the messages of the services for the VM manager.
/// It runs as root and changes nothing.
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
        /// The only user that is served
        #[arg(long, default_value = "oxhive")]
        user: String,
        /// Folder for the socket
        #[arg(long, default_value = "/run/oxhive-node")]
        run_dir: std::path::PathBuf,
    },
    /// Wrap the key of the encrypted disks with the TPM, for the VM manager
    Seal {
        /// The only user that is served
        #[arg(long, default_value = "oxhive")]
        user: String,
        /// Folder for the socket
        #[arg(long, default_value = "/run/oxhive-seal")]
        run_dir: std::path::PathBuf,
    },
    /// Show the drives of the node and how they are; fails if one is wearing out or failing
    Drives {
        #[arg(long)]
        json: bool,
    },
}

#[cfg(unix)]
fn main() -> anyhow::Result<()> {
    use anyhow::Context;
    use oxhive_node::{drives::{Places, Watcher}, proto::Health, seal::Sealer, serve::{Node, uid_of}};
    let uid = |user: String| uid_of(&user, &std::fs::read_to_string("/etc/passwd")?).with_context(|| format!("there is no user {user:?} in /etc/passwd"));
    match Cli::parse().command {
        Cmd::Serve { user, run_dir } => Node::new(uid(user)?, Places::default()).serve(run_dir),
        Cmd::Seal { user, run_dir } => Sealer::default().serve(uid(user)?, run_dir),
        Cmd::Drives { json } => {
            let all = Watcher::new(Places::default()).look().map_err(anyhow::Error::msg)?;
            if json {
                println!("{}", serde_json::to_string_pretty(&all)?);
            } else {
                for d in &all.drives {
                    let how = match d.health {
                        Health::Good => "good",
                        Health::Worn => "WEARING OUT",
                        Health::Failing => "FAILING",
                        Health::Unknown => "not known",
                    };
                    println!("{:<10} {:<12} {} ({} GiB)", d.name, how, d.model.as_deref().unwrap_or("-"), d.size >> 30);
                    d.why.iter().chain(&d.notes).for_each(|w| println!("           {w}"));
                }
            }
            if all.drives.iter().any(|d| matches!(d.health, Health::Worn | Health::Failing)) {
                std::process::exit(1);
            }
            Ok(())
        }
    }
}

#[cfg(not(unix))]
fn main() -> anyhow::Result<()> {
    let _ = Cli::parse();
    anyhow::bail!("this service only exists on Linux")
}
