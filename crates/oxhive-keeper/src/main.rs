use clap::{Parser, Subcommand};
use std::path::PathBuf;

/// Oxhive: tells how this node is set up, and repairs it when a person accepts the exact change.
/// It runs as root, and by itself it only undoes what nobody confirmed.
#[derive(Parser)]
#[command(version)]
struct Cli {
    #[command(subcommand)]
    command: Cmd,
}

const DATA: &str = "/var/lib/oxhive-keeper";

#[derive(Subcommand)]
enum Cmd {
    /// Serve the VM manager
    Serve {
        /// The only user that is served
        #[arg(long, default_value = "oxhive")]
        user: String,
        /// Folder for the socket
        #[arg(long, default_value = "/run/oxhive-keeper")]
        run_dir: PathBuf,
        #[arg(long, default_value = DATA)]
        data: PathBuf,
    },
    /// Show how the node is, and change nothing
    Look {
        #[arg(long)]
        json: bool,
    },
    /// Undo now the change that waits for a confirmation, from the console of the node
    Undo {
        #[arg(long, default_value = DATA)]
        data: PathBuf,
    },
    /// Show what was changed, as this service wrote it
    Log {
        #[arg(long, default_value = DATA)]
        data: PathBuf,
    },
    /// Leave open what the firewall closes, because nobody is going to look after it
    #[command(hide = true)]
    Release,
    /// Wait for the confirmation of a change, and undo it if nobody gives it
    #[command(hide = true)]
    Watch {
        id: String,
        #[arg(long, default_value = DATA)]
        data: PathBuf,
    },
}

#[cfg(target_os = "linux")]
fn main() -> anyhow::Result<()> {
    use anyhow::Context;
    use oxhive_keeper::{engine::Keeper, host::Host, proto::Want, serve::{Service, uid_of}, things};
    let keeper = |dir| Keeper { host: Host::default(), dir };
    match Cli::parse().command {
        Cmd::Serve { user, run_dir, data } => {
            let uid = uid_of(&user, &std::fs::read_to_string("/etc/passwd")?).with_context(|| format!("there is no user {user:?} in /etc/passwd"))?;
            Service { uid, keeper: keeper(data), program: std::env::current_exe()? }.serve(&run_dir)
        }
        Cmd::Look { json } => {
            let points = things::look_all(&Host::default(), &Want::default());
            if json {
                println!("{}", serde_json::to_string_pretty(&points)?);
                return Ok(());
            }
            for p in points {
                println!("{:<9} {}: {}", match p.good { Some(true) => "good", Some(false) => "DIFFERS", None => "not known" }, p.what, p.is);
                p.notes.iter().chain(&p.unfixed).for_each(|n| println!("          {n}"));
            }
            Ok(())
        }
        Cmd::Undo { data } => {
            let k = keeper(data);
            match k.look(&Want::default())?.pending {
                Some(p) => k.drop_it(&p.id, "the console").map(|left| left.iter().for_each(|l| println!("{l}")))?,
                None => anyhow::bail!("no change waits for a confirmation"),
            }
            Ok(())
        }
        Cmd::Log { data } => { print!("{}", keeper(data).log()); Ok(()) }
        Cmd::Release => things::release(&Host::default()).map_err(anyhow::Error::msg),
        Cmd::Watch { id, data } => Ok(keeper(data).watch(&id)?),
    }
}

#[cfg(not(target_os = "linux"))]
fn main() -> anyhow::Result<()> {
    let _ = Cli::parse();
    anyhow::bail!("this service only exists on Linux")
}
