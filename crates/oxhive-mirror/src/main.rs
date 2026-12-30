#[cfg(not(test))]
#[macro_use]
#[path = "../../oxhive-supervisor/src/shared/say.rs"]
mod say;

use clap::{Parser, Subcommand};

/// Oxhive: keeps the mirror of the two drives of the system. It runs as root.
#[derive(Parser)]
#[command(version)]
struct Cli {
    #[command(subcommand)]
    command: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Look after the mirror, and serve the VM manager
    Serve {
        /// The only user that is served
        #[arg(long, default_value = "oxhive")]
        user: String,
    },
    /// Put the mirror together while the node starts
    Begin,
    /// Make what every drive starts with the same as the system has, or only look at it
    Start {
        #[arg(long)]
        look: bool,
        /// Read everything from the drives
        #[arg(long)]
        whole: bool,
    },
    /// Say which partitions are halves of a mirror, and which of them it would be started with. It only reads them
    Halves {
        /// Which mirror, as mdadm writes it
        mirror: String,
    },
    /// Show the mirror; fails if a person has something to do
    State {
        #[arg(long)]
        json: bool,
    },
}

#[cfg(target_os = "linux")]
fn main() -> anyhow::Result<()> {
    use anyhow::{Context, Error};
    use oxhive_mirror::{begin, both::{self, Way}, disk::Places, half::{choose, from_uuid}, keeper::Keeper, proto::{Ask, Grave, State}};
    use std::sync::Arc;
    let places = Places::default();
    match Cli::parse().command {
        Cmd::Serve { user } => {
            let uid = oxhive_node::serve::uid_of(&user, &std::fs::read_to_string("/etc/passwd")?).with_context(|| format!("there is no user {user:?} in /etc/passwd"))?;
            let set = both::config().map_err(Error::msg)?;
            both::apart().map_err(Error::msg)?;
            let keeper = Arc::new(Keeper::new(places, set));
            let me = keeper.clone();
            std::thread::spawn(move || me.run());
            oxhive_node::serve::serve(both::RUN.into(), uid, 1 << 12, move |line| {
                let ask = serde_json::from_slice(line).map_err(|_| oxhive_node::proto::Fault::Refused("the question is not understood".into()))?;
                keeper.answer(ask)
            })
        }
        Cmd::Begin => begin::begin(&places).map_err(Error::msg),
        Cmd::Start { look, whole } => {
            both::apart().map_err(Error::msg)?;
            let all = both::look(&places, &both::config().map_err(Error::msg)?, Way { write: !look, deep: whole, ..Way::default() }).map_err(Error::msg)?;
            let mut right = true;
            for (own, f) in &all {
                right &= f.start.is_empty();
                println!("{own}: {}{}", if f.start.is_empty() { "right".into() } else { f.start.join("; ") }, if f.entry == Some(false) { ", without its entry in the firmware" } else { "" });
            }
            anyhow::ensure!(right, "the node may not start from every drive");
            Ok(())
        }
        Cmd::Halves { mirror } => {
            let all = places.halves(&from_uuid(&mirror).context("that is not the identity of a mirror")?);
            let c = choose(&all.iter().map(|h| h.1.clone()).collect::<Vec<_>>());
            let names = |which: &[usize]| which.iter().map(|n| all[*n].0.clone()).collect::<Vec<_>>();
            println!("{}", serde_json::json!({ "with": names(&c.with), "old": names(&c.old), "apart": names(&c.apart), "misses": c.misses }));
            Ok(())
        }
        Cmd::State { json } => {
            // The service knows more: which drive is the one that is gone.
            let s: State = match oxhive_node::client::ask_to("the service of the mirror", std::path::Path::new(oxhive_mirror::proto::SOCKET), &Ask::State {}, std::time::Duration::from_secs(60)) {
                Ok(s) => s,
                Err(_) => Keeper::new(places, both::config().map_err(Error::msg)?).state().map_err(Error::msg)?,
            };
            if json {
                println!("{}", serde_json::to_string_pretty(&s)?);
            } else {
                for h in &s.halves {
                    println!("{:<10} {:<8?} {} {}", h.name.as_deref().unwrap_or("-"), h.how, h.model, h.serial);
                }
                s.says.iter().for_each(|w| println!("{}", w.text));
            }
            if s.says.iter().any(|w| w.grave > Grave::Note) {
                std::process::exit(1);
            }
            Ok(())
        }
    }
}

#[cfg(not(target_os = "linux"))]
fn main() -> anyhow::Result<()> {
    let _ = Cli::parse();
    anyhow::bail!("this service only exists on Linux")
}
