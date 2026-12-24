//! Runs the tools of the system: never through a shell, with nothing of our environment, with
//! limits of time and output, and never two at once for the same pool.

use crate::proto::{Fault, Result, Why};
use std::io::Read;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::{Mutex, MutexGuard, TryLockError};
use std::time::{Duration, Instant};

/// To look at something, and to change it.
pub const LOOK: Duration = Duration::from_secs(10);
pub const CHANGE: Duration = Duration::from_secs(45);
const WAIT_TURN: Duration = Duration::from_secs(12);
const MAX_OUTPUT: u64 = 8 << 20;
const MAX_ERROR: u64 = 16 << 10;
const PLACES: [&str; 6] = ["/usr/sbin", "/sbin", "/usr/bin", "/bin", "/usr/lib/udev", "/lib/udev"];

pub fn failed(message: impl Into<String>) -> Fault {
    Fault::new(Why::Failed, message)
}

/// The pool cannot even be looked at. These messages follow its name.
pub fn absent(e: Fault) -> Fault {
    if e.why == Why::Failed { Fault::new(Why::Absent, format!("cannot be read: {}", e.message)) } else { e }
}

fn silent() -> Fault {
    Fault::new(Why::Absent, "does not answer: one of its drives may be missing. Look at the system log")
}

/// The turn of a pool. Whoever asks something of a pool that hangs may not even end by force; until
/// it ends, nobody else is sent after it.
#[derive(Default)]
pub struct Lane(Mutex<Option<Child>>);

pub struct Turn<'a> {
    stuck: MutexGuard<'a, Option<Child>>,
    /// Instead of `PLACES`.
    tools: Option<PathBuf>,
}

impl Lane {
    pub fn turn(&self, tools: Option<PathBuf>) -> Result<Turn<'_>> {
        let since = Instant::now();
        let mut stuck = loop {
            match self.0.try_lock() {
                Ok(g) => break g,
                Err(TryLockError::Poisoned(p)) => break p.into_inner(),
                Err(TryLockError::WouldBlock) if since.elapsed() > WAIT_TURN => return Err(Fault::new(Why::Absent, "is busy with something else. Try again in a while")),
                Err(TryLockError::WouldBlock) => std::thread::sleep(Duration::from_millis(20)),
            }
        };
        if let Some(c) = stuck.as_mut() {
            if !matches!(c.try_wait(), Ok(Some(_))) {
                return Err(silent());
            }
            *stuck = None;
        }
        Ok(Turn { stuck, tools })
    }
}

/// In a thread of its own, so that a full pipe holds nobody up.
fn collect(from: impl Read + Send + 'static, most: u64) -> std::sync::mpsc::Receiver<Option<String>> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let (mut from, mut out) = (from, vec![]);
        let whole = from.by_ref().take(most).read_to_end(&mut out).is_ok() && (out.len() as u64) < most;
        // Or it would wait for us for ever.
        let _ = std::io::copy(&mut from, &mut std::io::sink());
        let _ = tx.send(whole.then(|| String::from_utf8_lossy(&out).into_owned()));
    });
    rx
}

impl Turn<'_> {
    fn find(&self, tool: &str) -> Result<PathBuf> {
        let at = |d: PathBuf| Some(d.join(tool)).filter(|p| p.is_file());
        let found = match &self.tools {
            Some(d) => at(d.clone()),
            None => PLACES.iter().find_map(|d| at(d.into())),
        };
        found.ok_or_else(|| Fault::new(Why::Absent, format!("cannot be used: {tool} is not installed on this node")))
    }

    /// What it wrote, or its error.
    pub fn run(&mut self, tool: &str, args: &[&str], limit: Duration) -> Result<String> {
        use std::os::unix::process::CommandExt;
        let mut child = Command::new(self.find(tool)?)
            .args(args)
            .env_clear()
            .envs([("PATH", "/usr/sbin:/usr/bin:/sbin:/bin"), ("LC_ALL", "C")])
            .current_dir("/")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .process_group(0)
            .spawn()
            .map_err(|e| failed(format!("could not run {tool}: {e}")))?;
        let out = collect(child.stdout.take().unwrap(), MAX_OUTPUT);
        let error = collect(child.stderr.take().unwrap(), MAX_ERROR);
        let since = Instant::now();
        let mut asked = false;
        let status = loop {
            match child.try_wait() {
                Ok(Some(s)) => break s,
                Err(e) => return Err(failed(format!("lost track of {tool}: {e}"))),
                Ok(None) => {}
            }
            if !asked && since.elapsed() > limit {
                asked = true;
                // Never by force: LVM would leave the pool suspended, and its machines with it.
                if let Some(pid) = rustix::process::Pid::from_raw(child.id() as i32) {
                    let _ = rustix::process::kill_process(pid, rustix::process::Signal::TERM);
                }
            }
            if since.elapsed() > limit + Duration::from_secs(2) {
                eprintln!("Warning: {tool} does not end. Nothing else is done in that pool until it does");
                *self.stuck = Some(child);
                return Err(silent());
            }
            std::thread::sleep(Duration::from_millis(5));
        };
        if asked && !status.success() {
            return Err(silent());
        }
        let text = |rx: std::sync::mpsc::Receiver<Option<String>>| rx.recv_timeout(Duration::from_secs(2)).ok().flatten();
        if !status.success() {
            let error = text(error).unwrap_or_default();
            // LVM says a lot before the reason.
            let lines: Vec<&str> = error.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with("WARNING")).collect();
            let mut why = lines.join("; ");
            why.truncate(why.floor_char_boundary(600));
            return Err(failed(format!("{tool}: {}", if why.is_empty() { status.to_string() } else { why })));
        }
        text(out).ok_or_else(|| failed(format!("{tool} wrote too much")))
    }
}

/// Another program may look at a device for a moment, as udev does after each change.
pub fn insist<T>(mut f: impl FnMut() -> Result<T>) -> Result<T> {
    let since = Instant::now();
    loop {
        match f() {
            // Not for long: the rest of the pool is waiting. LVM already insists by itself.
            Err(e) if e.why == Why::Busy && since.elapsed() < Duration::from_secs(4) => std::thread::sleep(Duration::from_millis(400)),
            done => return done,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tool_that_hangs_or_talks_too_much_is_cut_short() {
        let lane = Lane::default();
        let mut t = lane.turn(None).unwrap();
        assert_eq!(t.run("echo", &["a", "$(id); b"], LOOK).unwrap(), "a $(id); b\n", "there is no shell");
        assert_eq!(t.run("env", &[], LOOK).unwrap().lines().count(), 2, "nothing of our environment");
        let begun = Instant::now();
        assert_eq!(t.run("sleep", &["60"], Duration::from_millis(200)).unwrap_err().why, Why::Absent);
        assert!(begun.elapsed() < Duration::from_secs(5));
        assert!(t.run("head", &["-c", "20000000", "/dev/zero"], LOOK).unwrap_err().message.contains("too much"));
        assert!(t.run("ls", &["/none"], LOOK).unwrap_err().message.contains("No such file"));
        assert!(t.run("oxhive-none", &[], LOOK).unwrap_err().message.contains("not installed"));
    }

    #[test]
    fn nobody_follows_one_that_is_stuck() {
        let lane = Lane::default();
        lane.turn(None).unwrap().stuck.replace(Command::new("sleep").arg("1").spawn().unwrap());
        assert!(lane.turn(None).err().unwrap().message.contains("does not answer"));
        std::thread::sleep(Duration::from_millis(1300));
        assert!(lane.turn(None).is_ok());
    }
}
