//! Works on a repository without Oxhive, for the day everything else is gone.

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use oxhive_backup::Repo;
use std::fs::File;
use std::io::{Seek, SeekFrom, Write};
use std::path::PathBuf;

#[derive(Parser)]
#[command(version, about = "Inspects, verifies and recovers Oxhive backups")]
struct Cli {
    /// Folder of the repository
    #[arg(long)]
    repo: PathBuf,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// List the backups, newest first
    List,
    /// Print the configuration saved with a backup
    Config { id: String },
    /// Read a backup again and check every checksum
    Verify { id: String },
    /// Write a disk to a new raw image
    Extract { id: String, disk: String, output: PathBuf },
    /// Delete the data no backup uses
    Clean,
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    // Opening creates; here a mistyped path must be an error.
    if !cli.repo.join("format.json").is_file() {
        bail!("{} is not a backup repository", cli.repo.display());
    }
    let repo = Repo::open(&cli.repo)?;
    match cli.command {
        Command::List => {
            let (good, bad) = repo.list()?;
            for l in good {
                let b = l.backup;
                let state = match l.verified {
                    None => "not verified".into(),
                    Some(v) if v.damaged == 0 => "verified".into(),
                    Some(v) => format!("DAMAGED ({} places)", v.damaged),
                };
                let disks: Vec<_> = b.disks.iter().map(|d| format!("{} {} bytes", d.name, d.size)).collect();
                println!("{}  {}  {state}  [{}]", b.id, b.meta.label, disks.join(", "));
            }
            for id in bad {
                println!("{id}  UNREADABLE RECORD");
            }
        }
        Command::Config { id } => println!("{}", serde_json::to_string_pretty(&repo.get(&id)?.meta.config)?),
        Command::Verify { id } => {
            let r = repo.verify(&id, &mut |_| Ok(()))?;
            for d in &r.damage {
                eprintln!("{} is damaged at byte {}", d.disk, d.offset);
            }
            if !r.damage.is_empty() {
                bail!("the backup is damaged");
            }
            println!("Every checksum is correct");
        }
        Command::Extract { id, disk, output } => {
            let b = repo.get(&id)?;
            let d = b.disks.iter().find(|d| d.name == disk).with_context(|| format!("the backup has no {disk}"))?;
            let mut f = File::create_new(&output).with_context(|| format!("cannot create {}", output.display()))?;
            f.set_len(d.size)?;
            repo.restore(d, &mut |at, data| {
                f.seek(SeekFrom::Start(at))?;
                Ok(f.write_all(data)?)
            })?;
            f.sync_all()?;
        }
        Command::Clean => match repo.clean()? {
            Some(n) => println!("{n} bytes freed"),
            None => bail!("the repository is in use; try again later"),
        },
    }
    Ok(())
}
