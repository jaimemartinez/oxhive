#[path = "../../oxhive-supervisor/src/shared/threads.rs"]
mod threads;

#[cfg(not(test))]
#[macro_use]
#[path = "../../oxhive-supervisor/src/shared/say.rs"]
mod say;

use anyhow::{Context, Result, ensure};
use clap::{Parser, Subcommand};
use oxhive_far::{Address, Far, Keys, May, code, tls};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Keeps the encrypted backups of other Oxhive servers
#[derive(Parser)]
#[command(version)]
struct Cli {
    /// Folder with the keys and the backups, better on a drive of its own
    #[arg(long)]
    dir: PathBuf,
    #[command(subcommand)]
    what: What,
}

#[derive(Subcommand)]
enum What {
    /// Answers to the other servers
    Serve {
        #[arg(long, default_value = "0.0.0.0:8190")]
        listen: SocketAddr,
        /// Listens only while there is a key, at the port that was given with it: nothing is open
        /// in a node that keeps no backups of others
        #[arg(long, conflicts_with_all = ["plain_http", "names", "listen"])]
        when_needed: bool,
        /// Without HTTPS: only behind a proxy or a private tunnel that has it
        #[arg(long)]
        plain_http: bool,
        /// Name or address by which the other servers find this one. It goes in the certificate
        #[arg(long = "name")]
        names: Vec<String>,
        /// Shut down when standard input closes
        #[arg(long)]
        supervised: bool,
    },
    /// Makes a key and shows, once, what has to be written in the other server
    AddKey {
        /// Each server has its own
        bucket: String,
        #[arg(long, value_enum, default_value = "add")]
        may: May,
        /// Most that it can take
        #[arg(long)]
        most_gib: Option<u64>,
        /// Name or address by which the other server finds this one, if it changed or was never said
        #[arg(long)]
        name: Option<String>,
        #[arg(long, default_value_t = 8190)]
        port: u16,
        /// Nobody can delete what arrives for so many days, whatever key they have
        #[arg(long)]
        lock_days: Option<u32>,
    },
    /// Changes for how many days nobody can delete what arrives in a bucket. More days count for what is there too, and fewer
    /// only for what arrives later
    Lock { bucket: String, days: u32 },
    RemoveKey { key: String },
    Keys,
}

/// Opens and closes the port as keys come and go.
async fn when_needed(dir: &Path) -> Result<()> {
    let keys = Keys::open(dir)?;
    let wanted = || keys.address().filter(|_| keys.list().is_ok_and(|k| !k.is_empty()));
    loop {
        let Some(at) = wanted() else {
            tokio::time::sleep(Duration::from_secs(2)).await;
            continue;
        };
        let changed = async {
            while wanted().as_ref() == Some(&at) {
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
        };
        let work = async {
            // Of both kinds, where the system lets one socket have them.
            let l = match tokio::net::TcpListener::bind(("::", at.port)).await {
                Ok(l) if cfg!(target_os = "linux") => l,
                _ => tokio::net::TcpListener::bind(("0.0.0.0", at.port)).await.with_context(|| format!("cannot listen on port {}", at.port))?,
            };
            println!("Listening on {}", l.local_addr()?);
            tls::serve(l, Far::new(Keys::open(dir)?), Some(dir)).await
        };
        tokio::select! {
            r = work => {
                r?;
            }
            () = changed => println!("No longer listening on port {}", at.port),
        }
    }
}

/// In its own thread: a pending stdin read must not hold up the runtime shutdown.
async fn stdin_closed() {
    let (tx, rx) = tokio::sync::oneshot::channel::<()>();
    std::thread::spawn(move || {
        let _ = std::io::copy(&mut std::io::stdin(), &mut std::io::sink());
        drop(tx);
    });
    let _ = rx.await;
}

fn main() -> Result<()> {
    threads::run(begin())
}

async fn begin() -> Result<()> {
    let cli = Cli::parse();
    let keys = Keys::open(&cli.dir)?;
    match cli.what {
        What::Serve { when_needed: true, supervised, .. } => tokio::select! {
            r = when_needed(&cli.dir) => r,
            _ = tokio::signal::ctrl_c() => Ok(()),
            _ = stdin_closed(), if supervised => Ok(()),
        },
        What::Serve { listen, plain_http, names, supervised, .. } => {
            if !plain_http {
                ensure!(cli.dir.join("certificate.pem").exists() || !names.is_empty(), "say with --name how the other servers find this one, or use --plain-http behind something with HTTPS");
                tls::certificate(&cli.dir, &names)?;
            }
            let l = tokio::net::TcpListener::bind(listen).await.with_context(|| format!("cannot listen on {listen}"))?;
            println!("Listening on {}", l.local_addr()?);
            tokio::select! {
                r = tls::serve(l, Far::new(keys), (!plain_http).then_some(&*cli.dir)) => r,
                _ = tokio::signal::ctrl_c() => Ok(()),
                _ = stdin_closed(), if supervised => Ok(()),
            }
        }
        What::AddKey { bucket, may, most_gib, name, port, lock_days } => {
            let at = match name {
                Some(n) => Some(Address::new(&n, port)?),
                None => keys.address(),
            };
            let certificate = at.as_ref().map(|a| keys.set_address(a)).transpose()?;
            let k = keys.add(&bucket, may, most_gib)?;
            if let Some(days) = lock_days
                && let Err(e) = keys.lock(&bucket, days)
            {
                keys.remove(&k.key)?;
                return Err(e);
            }
            println!("Bucket  {}\nKey     {}\nSecret  {}", k.bucket, k.key, k.secret);
            if let (Some(a), Some(c)) = (&at, &certificate) {
                println!("\nOr paste this in the other server, in \"Backups\", \"Second copy\":\n{}", code(&k, a, c));
            }
            Ok(())
        }
        What::Lock { bucket, days } => keys.lock(&bucket, days),
        What::RemoveKey { key } => keys.remove(&key),
        What::Keys => {
            for k in keys.list()? {
                let days = keys.promise(&k.bucket)?.map_or(0, |p| p.days());
                let locked = if days > 0 { format!("  (nobody can delete what arrives for {days} days)") } else { String::new() };
                println!("{}  {}  {}{locked}", k.key, k.bucket, if k.may == May::Add { "adds, and cannot delete" } else { "adds and deletes" });
            }
            Ok(())
        }
    }
}
