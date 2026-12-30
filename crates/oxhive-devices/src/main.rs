#[cfg(not(test))]
#[macro_use]
#[path = "../../oxhive-supervisor/src/shared/say.rs"]
mod say;

use clap::{Parser, Subcommand};

/// Oxhive: gives devices of the node to machines, for the VM manager. It runs as root, refuses what
/// the node itself uses and gives back what no machine has any more.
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
        /// Folder for the socket, and for what has to be given back
        #[arg(long, default_value = "/run/oxhive-devices")]
        run_dir: std::path::PathBuf,
        /// The socket is open already, as the standard input. End when nothing is asked and nothing is given
        #[arg(long)]
        from_systemd: bool,
    },
    /// Show the devices of the node and which ones a machine could have
    List {
        #[arg(long)]
        json: bool,
        #[arg(long, default_value = "/run/oxhive-devices")]
        run_dir: std::path::PathBuf,
    },
}

#[cfg(unix)]
fn main() -> anyhow::Result<()> {
    use anyhow::Context;
    use oxhive_devices::{give::Giver, serve, usb::Places};
    match Cli::parse().command {
        Cmd::Serve { user, run_dir, from_systemd } => {
            let (uid, gid) = serve::ids_of(&user, &std::fs::read_to_string("/etc/passwd")?).with_context(|| format!("there is no user {user:?} in /etc/passwd"))?;
            let giver = Giver::new(Places::default(), &run_dir, gid)?;
            if from_systemd {
                let socket = std::os::fd::AsFd::as_fd(&std::io::stdin()).try_clone_to_owned()?;
                serve::attend_all(giver, uid, socket.into(), Some(serve::IDLE))
            } else {
                serve::serve(giver, uid, &run_dir)
            }
        }
        Cmd::List { json, run_dir } => {
            let all = Giver::new(Places::default(), &run_dir, 0)?.list()?;
            if json {
                println!("{}", serde_json::to_string_pretty(&all)?);
            } else if all.is_empty() {
                println!("There is nothing that could be given");
            }
            for d in all.iter().filter(|_| !json) {
                println!("{:<18} {} ({})", d.what, d.name, d.place);
                d.why.iter().chain(&d.notes).for_each(|w| println!("{:<18} {w}", ""));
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
