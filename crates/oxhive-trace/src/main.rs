use clap::{Parser, Subcommand};

/// Oxhive: looks at what goes by the card of one machine when a person asks, for the VM manager. systemd starts it.
#[derive(Parser)]
#[command(version)]
struct Cli {
    #[command(subcommand)]
    command: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Answer at the socket that comes open as the standard input, until nobody asks
    Serve {
        /// The only user that is served
        #[arg(long, default_value = "oxhive")]
        user: String,
    },
}

#[cfg(target_os = "linux")]
fn main() -> anyhow::Result<()> {
    use anyhow::Context;
    use oxhive_trace::serve;
    let Cmd::Serve { user } = Cli::parse().command;
    let uid = serve::uid_of(&user, &std::fs::read_to_string("/etc/passwd")?).with_context(|| format!("there is no user {user:?} in /etc/passwd"))?;
    let socket = std::os::fd::AsFd::as_fd(&std::io::stdin()).try_clone_to_owned()?;
    serve::serve(uid, socket.into(), serve::IDLE)
}

#[cfg(not(target_os = "linux"))]
fn main() -> anyhow::Result<()> {
    let _ = Cli::parse();
    anyhow::bail!("this service only exists on Linux")
}
