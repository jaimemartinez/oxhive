#[cfg(not(test))]
#[macro_use]
#[path = "../../oxhive-supervisor/src/shared/say.rs"]
mod say;

use clap::{Parser, Subcommand};
use std::net::Ipv4Addr;
use std::path::PathBuf;

/// Oxhive: Linux containers for the VM manager, always without privileges. This module runs as root.
#[derive(Parser)]
#[command(version)]
struct Cli {
    #[command(flatten)]
    options: Options,
    #[command(subcommand)]
    command: Cmd,
}

#[derive(clap::Args)]
struct Options {
    /// Folder for images, containers and volumes
    #[arg(long, default_value = "/var/lib/oxhive-box")]
    data: PathBuf,
    /// Folder for the socket and for what runs
    #[arg(long, default_value = "/run/oxhive-box")]
    run_dir: PathBuf,
    /// User that runs oxhive-vm: the only one that is answered, besides root
    #[arg(long, default_value = "oxhive")]
    vm_user: String,
    /// Program that runs containers in the OCI format: runc or crun
    #[arg(long, default_value = "runc")]
    runtime: String,
    /// First address of the /16 for containers behind NAT
    #[arg(long, default_value = "10.213.0.0")]
    network: Ipv4Addr,
    /// Image server of the local network without encryption, as host:port; can be repeated
    #[arg(long)]
    plain_registry: Vec<String>,
    /// Three letters for the names of what is made in the kernel, to have two on one node
    #[arg(long, default_value = "oxc", hide = true)]
    prefix: String,
    /// First of the users of the node for containers
    #[arg(long, default_value_t = 2_500_000_000, hide = true)]
    first_user: u32,
    /// With less MiB than these free on the drive, containers wait
    #[arg(long, default_value_t = 1024)]
    reserve_mib: u64,
    /// Where the list of systems is
    #[arg(long, default_value = "https://images.linuxcontainers.org", hide = true)]
    systems: String,
}

#[derive(Subcommand)]
enum Cmd {
    /// Serve the VM manager. Containers go on when this ends
    Serve,
    /// Show whether containers can run on this node
    Check,
    /// Stop every container and take away what this module made in the kernel. It deletes no data
    StopAll,
    /// The same if the node is shutting down, and otherwise nothing
    Leave,
    #[command(hide = true)]
    Fetch,
    #[command(hide = true)]
    Unpack,
    #[command(hide = true)]
    Hold,
    #[command(hide = true)]
    Translate { root: PathBuf, name: String, with: PathBuf },
    #[command(hide = true)]
    Keep { order: PathBuf, unit: String },
}

#[cfg(target_os = "linux")]
mod linux {
    use super::*;
    use anyhow::{Context, ensure};
    use oxhive_box::{boxes::Boxes, config::Config, fetch, keep, proto, serve, translate, unpack};
    use std::io::Read;

    fn user(name: &str) -> anyhow::Result<u32> {
        if let Ok(n) = name.parse() {
            return Ok(n);
        }
        let all = std::fs::read_to_string("/etc/passwd")?;
        let id = all.lines().map(|l| l.split(':').collect::<Vec<_>>()).find(|f| f.len() > 2 && f[0] == name).and_then(|f| f[2].parse().ok());
        id.with_context(|| format!("there is no user {name} on this node: say which one runs oxhive-vm with --vm-user"))
    }

    fn open(o: Options) -> anyhow::Result<std::sync::Arc<Boxes>> {
        ensure!(rustix::process::geteuid().is_root(), "containers are made by root: run this as root");
        ensure!(o.prefix.len() == 3 && o.prefix.bytes().all(|b| b.is_ascii_lowercase()), "the prefix has three small letters");
        ensure!(o.network.octets()[2..] == [0, 0], "the network has to end in .0.0");
        ensure!(o.first_user >= 1 << 20 && o.first_user <= 3_200_000_000, "the first user has to be between 1048576 and 3200000000");
        for d in [&o.data, &o.run_dir] {
            ensure!(d.is_absolute() && d.to_str().is_some_and(|t| !t.contains([' ', '\\', '\n', ','])), "{} has to be a whole path without spaces", d.display());
        }
        let mut c = Config::new(o.data, o.run_dir, user(&o.vm_user)?, std::env::current_exe()?);
        (c.runtime, c.net, c.plain, c.prefix, c.base) = (o.runtime, o.network, o.plain_registry, o.prefix, o.first_user);
        (c.systems, c.reserve) = (o.systems, o.reserve_mib << 20);
        Boxes::open(c).map_err(|e| anyhow::anyhow!(e.message))
    }

    /// It is started only by this program, but whoever runs it gets no more than they had.
    fn confined() {
        // SAFETY: plain calls with numbers.
        unsafe {
            libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0);
            for (what, most) in [(libc::RLIMIT_AS, 1u64 << 30), (libc::RLIMIT_NOFILE, 64), (libc::RLIMIT_CORE, 0), (libc::RLIMIT_NPROC, 64)] {
                libc::setrlimit(what, &libc::rlimit { rlim_cur: most, rlim_max: most });
            }
        }
    }

    pub fn main(cli: Cli) -> anyhow::Result<()> {
        match cli.command {
            Cmd::Serve => serve::serve(open(cli.options)?)?,
            Cmd::StopAll => open(cli.options)?.stop_all(30),
            Cmd::Leave => {
                let out = std::process::Command::new("systemctl").arg("is-system-running").output();
                // If it cannot be known, they go on: it is systemd that ends them if the node leaves.
                if out.is_ok_and(|o| o.stdout.starts_with(b"stopping")) {
                    open(cli.options)?.stop_all(75);
                }
            }
            Cmd::Check => {
                let s = open(cli.options)?.status();
                println!("{}", s.runtime);
                s.warnings.iter().for_each(|w| println!("Warning: {w}"));
                s.problems.iter().for_each(|p| println!("Problem: {p}"));
                if !s.problems.is_empty() {
                    std::process::exit(1);
                }
                println!("Containers can run on this node");
            }
            Cmd::Fetch => {
                confined();
                fetch::main();
            }
            Cmd::Unpack => {
                let done: proto::Result<unpack::Unpacked> = unpack::main();
                println!("{}", serde_json::to_string(&done)?);
            }
            Cmd::Hold => {
                unpack::separate(0)?;
                let _ = std::io::stdin().read(&mut [0]);
            }
            Cmd::Translate { root, name, with } => translate::enter(&root, &name, &with).context("its programs cannot be translated")?,
            Cmd::Keep { order, unit } => keep::main(&serde_json::from_slice(&std::fs::read(order)?)?, &unit)?,
        }
        Ok(())
    }
}

#[cfg(target_os = "linux")]
fn main() -> anyhow::Result<()> {
    linux::main(Cli::parse())
}

#[cfg(not(target_os = "linux"))]
fn main() -> anyhow::Result<()> {
    let _ = Cli::parse();
    anyhow::bail!("Containers are only available on Linux")
}
