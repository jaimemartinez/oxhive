//! Works on a repository without Oxhive, for the day everything else is gone.

use anyhow::{Context, Result, ensure};
use clap::{Parser, Subcommand};
use oxhive_backup::{Bucket, Confirmed, Cost, RecoveryKey, Repo, Report, Secret, Selection};
use std::fs::File;
use std::io::{IsTerminal, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Parser)]
#[command(version, about = "Inspects, verifies, copies and recovers Oxhive backups")]
struct Cli {
    /// Folder of the repository
    #[arg(long)]
    repo: PathBuf,
    /// File with the passphrase or the recovery key, if the repository is encrypted
    #[arg(long, global = true)]
    key_file: Option<PathBuf>,
    /// Use what there was at that moment, in a storage that locks: 2026-12-24T10:15, in UTC. It can only be read.
    /// With milliseconds, as history says it, what there was just before
    #[arg(long, global = true, value_parser = moment)]
    at: Option<u64>,
    #[command(subcommand)]
    command: Command,
}

/// In milliseconds. Without them, all that second.
fn moment(s: &str) -> Result<u64, String> {
    let (s, part) = s.split_once('.').unwrap_or((s, "999"));
    let digits = s.bytes().filter(u8::is_ascii_digit).count();
    let whole = match digits { 8 => format!("{s}T00:00:00"), 12 => format!("{s}:00"), _ => s.into() };
    let part = part.trim_end_matches('Z');
    let ms = (part.len() == 3 && part.bytes().all(|b| b.is_ascii_digit())).then(|| part.parse::<u64>().ok()).flatten();
    ms.and_then(|ms| Some(oxhive_backup::s3::unstamp(&whole)? * 1000 + ms)).ok_or_else(|| "write it like this, in UTC: 2026-12-24T10:15".into())
}

fn iso_ms(t: u64) -> String {
    oxhive_backup::s3::iso_ms(t)
}

fn said(t: u64) -> String {
    oxhive_backup::s3::iso(t)
}

#[derive(Subcommand)]
enum Command {
    /// Create a repository, encrypted with the passphrase in --key-file
    Init {
        /// Anyone who can read the folder will be able to read the disks
        #[arg(long, conflicts_with_all = ["key_file", "recovery_file"])]
        unencrypted: bool,
        /// Write the recovery key to this new file instead of asking for it to be typed back
        #[arg(long)]
        recovery_file: Option<PathBuf>,
    },
    /// Change the passphrase to the one in another file. The backups are not rewritten
    Passphrase { new_key_file: PathBuf },
    /// Replace the recovery key
    RecoveryKey {
        /// Write it to this new file instead of asking for it to be typed back
        #[arg(long)]
        recovery_file: Option<PathBuf>,
    },
    /// Copy the backups another repository lacks. Nothing is ever deleted there
    Sync {
        /// Folder of the other repository, which must exist: see init
        #[arg(long)]
        to: PathBuf,
        /// File with the passphrase or the recovery key of the other repository
        #[arg(long)]
        to_key_file: Option<PathBuf>,
        /// Only the backups of this owner; can be repeated
        #[arg(long)]
        owner: Vec<String>,
        /// Only this many of each owner, starting with the newest
        #[arg(long, value_parser = clap::value_parser!(u32).range(1..))]
        newest: Option<u32>,
        /// Allow copying encrypted backups to a repository without encryption
        #[arg(long)]
        decrypt: bool,
    },
    /// List the backups, newest first
    List,
    /// Print the configuration saved with a backup
    Config { id: String },
    /// Read a backup again and check every checksum
    Verify { id: String },
    /// Put back what a backup lacks from another repository that still has it, and read it again
    Repair {
        id: String,
        /// Folder of the other repository
        #[arg(long)]
        from: PathBuf,
        /// File with the passphrase or the recovery key of the other repository
        #[arg(long)]
        from_key_file: Option<PathBuf>,
    },
    /// Write a disk to a new raw image
    Extract { id: String, disk: String, output: PathBuf },
    /// Forbid deleting a backup for some days from now. It can be extended, never shortened
    Protect {
        id: String,
        #[arg(value_parser = clap::value_parser!(u32).range(1..=i64::from(oxhive_backup::LONGEST_DAYS)))]
        days: u32,
    },
    /// Delete a backup, unless it is protected or in use
    Delete { id: String },
    /// Note that a machine no longer needs a backup, for when its server is gone for good
    Release { id: String, user: String },
    /// Delete the data no backup uses
    Clean,
    /// Try whether nobody can delete what is locked in a storage, with a small object
    TryLock,
    /// Say when backups were deleted or written over in a storage that locks them
    History,
    /// Put back all that was deleted or written over after --at
    GoBack,
}

/// Gives the key to a person, or to a file, before anything depends on it.
fn keep(key: RecoveryKey, file: Option<&Path>, repo: &Path) -> Result<Confirmed> {
    let mut typed = String::new();
    if let Some(path) = file {
        key.save(path, &[repo])?;
        typed = std::fs::read_to_string(path)?;
        println!("Recovery key written to {}. Move it away from this machine.", path.display());
    } else {
        ensure!(std::io::stdin().is_terminal(), "nobody can type the recovery key back: use --recovery-file");
        println!("Recovery key, shown only now:\n\n    {}\n", *key.reveal());
        println!("If you lose both the passphrase and this key, the backups are lost: nobody can recover them.");
        println!("Print it or write it down, away from this machine. Then type it here:");
        std::io::stdin().read_line(&mut typed)?;
    }
    key.confirm(&typed).context("nothing has been changed")
}

fn say(r: &Report) -> Result<()> {
    for d in &r.damage {
        eprintln!("{} is damaged at byte {}", d.disk, d.offset);
    }
    ensure!(r.damage.is_empty(), "the backup is damaged");
    println!("Every checksum is correct");
    Ok(())
}

fn main() -> Result<()> {
    let done = run();
    oxhive_backup::say_over();
    done
}

fn run() -> Result<()> {
    let cli = Cli::parse();
    let dir = cli.repo.as_path();
    let secret = cli.key_file.as_ref().map(|f| Secret::from_file(f, &[dir])).transpose()?;
    if let Command::Init { unencrypted, recovery_file } = &cli.command {
        ensure!(!["format.json", "backups"].iter().any(|f| dir.join(f).exists()), "there is already a repository in {}", dir.display());
        if *unencrypted {
            Repo::open(dir)?;
        } else {
            let secret = secret.context("give a passphrase with --key-file, or use --unencrypted")?;
            ensure!(!matches!(secret, Secret::Recovery(_)), "that is a recovery key: choose a passphrase of your own");
            let recovery = keep(RecoveryKey::generate()?, recovery_file.as_deref(), dir)?;
            Repo::create_encrypted(dir, &secret, &recovery, Cost::default())?;
        }
        println!("Repository created in {}", dir.display());
        return Ok(());
    }
    match cli.command {
        Command::TryLock => {
            let holds = oxhive_backup::try_lock(&Bucket::read(dir)?, oxhive_backup::USUAL_LOCK)?;
            match holds.days {
                0 if holds.ours => println!("It is another server of Oxhive, and it locks nothing: whoever runs it can choose that"),
                d if holds.ours => println!("It is another server of Oxhive: nobody can delete there what arrives, for {d} days"),
                _ => holds.seen.iter().for_each(|s| println!("{s}")),
            }
            return Ok(());
        }
        Command::History => {
            let all = oxhive_backup::history(&Bucket::read(dir)?, secret.as_ref())?;
            for c in &all.changes {
                println!("{} to {}: {} backups deleted, {} written over{}", said(c.from), said(c.to), c.deleted, c.replaced, if c.keys { ", and what opens them changed" } else { "" });
            }
            for p in &all.points {
                println!("To have {} lost backups back: go-back --at {}", p.backups, iso_ms(p.at));
            }
            if all.changes.is_empty() {
                println!("Nothing was deleted or written over");
            } else if secret.is_none() {
                println!("Give the passphrase or the recovery key with --key-file, and it says to when it can go back");
            } else if all.points.is_empty() {
                println!("With that passphrase or recovery key there is no lost backup to have back");
            }
            return Ok(());
        }
        Command::GoBack => {
            let at = cli.at.context("say to which moment with --at")?;
            let b = Repo::go_back(dir, secret.as_ref().context("give the passphrase or the recovery key with --key-file")?, at)?;
            println!("Put back: {} backups and {} pieces", b.backups, b.pieces);
            if b.hidden > 0 {
                println!("{} later backups were made with other keys, and are not shown any more", b.hidden);
            }
            return Ok(());
        }
        _ => {}
    }
    let repo = match cli.at {
        Some(at) => Repo::open_past(dir, secret.as_ref().context("give the passphrase or the recovery key with --key-file")?, at)?,
        None => Repo::open_existing(dir, secret.as_ref())?,
    };
    match cli.command {
        Command::Init { .. } | Command::TryLock | Command::History | Command::GoBack => unreachable!("done above"),
        Command::Passphrase { new_key_file } => {
            repo.set_passphrase(&Secret::from_file(&new_key_file, &[dir])?, Cost::default())?;
            println!("Passphrase changed. The recovery key is still the same.");
        }
        Command::RecoveryKey { recovery_file } => {
            ensure!(repo.encrypted(), "this repository is not encrypted");
            repo.set_recovery(&keep(RecoveryKey::generate()?, recovery_file.as_deref(), dir)?)?;
            println!("Recovery key replaced. The previous one no longer works.");
        }
        Command::Sync { to, to_key_file, owner, newest, decrypt } => {
            let secret = to_key_file.map(|f| Secret::from_file(&f, &[dir, &to])).transpose()?;
            let other = Repo::open_existing(&to, secret.as_ref()).context("cannot use the destination")?;
            let what = Selection { owners: owner, newest: newest.map(|n| n as usize), decrypt, loose: None };
            let r = repo.sync(&other, &what, &mut |_| Ok(()))?;
            for b in &r.copied {
                println!("{}  {}  {}", b.id, b.meta.owner, b.meta.label);
            }
            for (id, e) in &r.failed {
                eprintln!("{id} was not copied: {e:#}");
            }
            println!("{} copied, {} repaired, {} already there, {} bytes written", r.copied.len(), r.repaired.len(), r.already, r.added);
            if let Some(more) = r.resent() {
                println!("{more}");
            }
            ensure!(r.failed.is_empty(), "{} backups cannot be read in the source", r.failed.len());
            let none = r.copied.len() + r.repaired.len() + r.already == 0;
            ensure!(!none || what.owners.is_empty(), "there are no backups of {}", what.owners.join(", "));
        }
        Command::List => {
            let (good, bad) = repo.list()?;
            for l in good {
                let b = l.backup;
                let state = match l.verified {
                    None => "not verified".into(),
                    Some(v) if v.damaged == 0 => "verified".into(),
                    Some(v) => format!("DAMAGED ({} place{}{})", v.damaged, if v.damaged == 1 { "" } else { "s" }, if v.shared_with.is_some() { ", shared with another backup" } else { "" }),
                };
                let disks: Vec<_> = b.disks.iter().map(|d| format!("{} {} bytes", d.name, d.size)).collect();
                let guard = l.guard.reason().map(|r| format!("  ({r})")).unwrap_or_default();
                println!("{}  {}  {}  {state}  [{}]{guard}", b.id, b.meta.owner, b.meta.label, disks.join(", "));
            }
            for id in bad {
                println!("{id}  UNREADABLE RECORD");
            }
        }
        Command::Config { id } => println!("{}", serde_json::to_string_pretty(&repo.get(&id)?.meta.config)?),
        Command::Verify { id } => {
            say(&repo.verify(&id, &mut |_| Ok(()))?)?;
        }
        Command::Repair { id, from, from_key_file } => {
            let secret = from_key_file.map(|f| Secret::from_file(&f, &[dir, &from])).transpose()?;
            let other = Repo::open_existing(&from, secret.as_ref()).context("cannot use the other repository")?;
            // First, so that what is damaged is set aside.
            let mut found = repo.verify(&id, &mut |_| Ok(()))?;
            if !found.damage.is_empty() {
                let back = repo.repair_from(&id, &other, &mut || Ok(()))?;
                println!("Pieces put back: {}", back.len());
                found = repo.verify_repaired(&id, &found, &mut |_| Ok(()))?;
                let again = repo.lost_again(&back)?;
                if again > 0 {
                    println!("Of those, damaged again when they were read: {again}. Do not trust that drive");
                }
            }
            say(&found)?;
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
        Command::Protect { id, days } => {
            let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
            repo.protect(&id, now + u64::from(days) * 86400)?;
            println!("Oxhive will not delete it for {days} days, whoever asks");
        }
        Command::Delete { id } => {
            repo.delete(&id)?;
            println!("Deleted. Its space is freed with clean");
        }
        Command::Release { id, user } => repo.leave(&id, &user)?,
        Command::Clean => {
            let begun = std::time::Instant::now();
            // A program that starts another one still has the lock for an instant.
            let freed = loop {
                match repo.clean_told()? {
                    None if begun.elapsed().as_secs() < 3 => std::thread::sleep(std::time::Duration::from_millis(50)),
                    done => break done,
                }
            };
            let done = freed.context("the repository is in use; try again later")?;
            println!("{} bytes freed", done.freed);
            if let Some(until) = done.until {
                println!("{} bytes that nothing uses cannot be deleted yet. The last ones can from {}", done.held, said(until));
            }
        }
    }
    Ok(())
}
