//! Runs the tools of the system: never through a shell, with nothing of our environment and with
//! limits of time and output.

use crate::config::Config;
use crate::proto::{Fault, Result, Why, failed};
use rustix::fs::{FlockOperation, flock};
use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

pub const SHORT: Duration = Duration::from_secs(30);
pub const LONG: Duration = Duration::from_secs(600);
const MAX_OUTPUT: u64 = 16 << 20;
const PLACES: [&str; 4] = ["/usr/sbin", "/usr/bin", "/sbin", "/bin"];
pub const PATH: &str = "/usr/sbin:/usr/bin:/sbin:/bin";

pub fn find(c: &Config, tool: &str) -> Result<PathBuf> {
    let own = c.tools.iter().map(|t| t.join(tool));
    let absent = || Fault::new(Why::Absent, format!("{tool} is not installed on this node"));
    if tool.starts_with('/') {
        return Some(PathBuf::from(tool)).filter(|p| p.is_file()).ok_or_else(absent);
    }
    own.chain(PLACES.iter().map(|d| PathBuf::from(d).join(tool))).find(|p| p.is_file()).ok_or_else(absent)
}

pub fn command(c: &Config, tool: &str) -> Result<Command> {
    let mut cmd = Command::new(find(c, tool)?);
    cmd.env_clear().env("PATH", PATH).env("LC_ALL", "C").current_dir("/").stdin(Stdio::null());
    Ok(cmd)
}

/// Waits for it, or ends it.
pub fn wait(child: &mut Child, limit: Duration) -> std::io::Result<Option<ExitStatus>> {
    let since = Instant::now();
    let mut pause = Duration::from_millis(2);
    loop {
        if let Some(s) = child.try_wait()? {
            return Ok(Some(s));
        }
        if since.elapsed() > limit {
            let _ = child.kill();
            // In the hands of the kernel it may not end, and there is no use in waiting.
            std::thread::sleep(Duration::from_millis(100));
            let _ = child.try_wait();
            return Ok(None);
        }
        std::thread::sleep(pause);
        pause = (pause * 2).min(Duration::from_millis(50));
    }
}

/// In a thread of its own, so that a full pipe holds nobody up.
fn collect(from: impl Read + Send + 'static) -> std::sync::mpsc::Receiver<String> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let (mut from, mut out) = (from, vec![]);
        let _ = from.by_ref().take(MAX_OUTPUT).read_to_end(&mut out);
        let _ = std::io::copy(&mut from, &mut std::io::sink());
        let _ = tx.send(String::from_utf8_lossy(&out).into_owned());
    });
    rx
}

pub struct Done {
    pub code: Option<i32>,
    pub out: String,
    pub err: String,
}

pub fn output(c: &Config, tool: &str, args: &[&str], input: &str, limit: Duration) -> Result<Done> {
    output_from(c, tool, args, Stdio::piped(), input, limit)
}

fn output_from(c: &Config, tool: &str, args: &[&str], stdin: Stdio, input: &str, limit: Duration) -> Result<Done> {
    let cannot = |e: std::io::Error| failed(format!("could not run {tool}: {e}"));
    let mut child = command(c, tool)?.args(args).stdin(stdin).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().map_err(cannot)?;
    let (out, err) = (collect(child.stdout.take().expect("piped")), collect(child.stderr.take().expect("piped")));
    if let Some(mut stdin) = child.stdin.take() {
        let input = input.to_string();
        std::thread::spawn(move || drop(stdin.write_all(input.as_bytes())));
    }
    let status = wait(&mut child, limit).map_err(cannot)?.ok_or_else(|| failed(format!("{tool} did not finish in time")))?;
    // Something it left running may keep them open.
    let text = |r: std::sync::mpsc::Receiver<String>| r.recv_timeout(Duration::from_secs(2)).unwrap_or_default();
    Ok(Done { code: status.code(), out: text(out), err: text(err) })
}

/// What it wrote, or its error.
pub fn tool(c: &Config, name: &str, args: &[&str], limit: Duration) -> Result<String> {
    // A tool goes on when we die. The next of us waits for those that change a device: one that is left waiting after it was
    // looked at would hold back whoever writes to it, and nobody would know.
    if name == "dmsetup" && let Ok(lock) = devices(c) && flock(&lock, FlockOperation::LockShared).is_ok() {
        return good(name, output_from(c, name, args, lock.into(), "", limit)?);
    }
    good(name, output(c, name, args, "", limit)?)
}

fn devices(c: &Config) -> std::io::Result<File> {
    OpenOptions::new().append(true).create(true).mode(0o600).open(c.run.join("devices.lock"))
}

/// Until none of the tools that another of us left running changes a device, or that time passes.
pub fn others_end(c: &Config, limit: Duration) {
    if let Ok(f) = devices(c) && !lock_within(&f, limit) {
        eprintln!("A tool that was changing a device before does not end");
    }
}

/// Whether nobody else has it, waiting for it that long.
pub fn lock_within(f: &File, limit: Duration) -> bool {
    let since = Instant::now();
    while flock(f, FlockOperation::NonBlockingLockExclusive).is_err() {
        if since.elapsed() > limit {
            return false;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    true
}

/// The same, and the tool has `lock` too: it goes on being locked while the tool runs, even if we die.
pub fn tool_with(c: &Config, lock: &File, name: &str, args: &[&str], limit: Duration) -> Result<String> {
    good(name, output_from(c, name, args, lock.try_clone()?.into(), "", limit)?)
}

fn good(name: &str, d: Done) -> Result<String> {
    if d.code == Some(0) {
        return Ok(d.out);
    }
    let mut why = d.err.trim().chars().take(600).collect::<String>();
    if why.is_empty() {
        why = d.code.map_or("it was ended by force".into(), |c| format!("it failed with code {c}"));
    }
    Err(failed(format!("{name}: {why}")))
}
