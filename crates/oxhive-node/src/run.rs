//! Runs the tools of the system: never through a shell, with nothing of our environment, and with
//! limits of time and output.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const PLACES: [&str; 4] = ["/usr/sbin", "/sbin", "/usr/bin", "/bin"];

/// `tools` is where the tests have theirs.
pub fn find(tools: Option<&Path>, tool: &str) -> Option<PathBuf> {
    let at = |d: &Path| Some(d.join(tool)).filter(|p| p.is_file());
    match tools {
        Some(d) => at(d),
        None => PLACES.iter().find_map(|d| at(Path::new(d))),
    }
}

/// What it wrote, whatever its exit code: smartctl puts in it bits about the drive. It may take
/// longer than `limit` if the kernel does not let it end, as with a drive that hangs.
pub fn run(tool: &Path, args: &[&str], limit: Duration, most: u64) -> Result<Vec<u8>, String> {
    run_with(tool, args, b"", limit, most).map(|(out, _)| out)
}

/// The same with something to read, which has to fit in a pipe, and also with what it said as errors.
pub fn run_with(tool: &Path, args: &[&str], input: &[u8], limit: Duration, most: u64) -> Result<(Vec<u8>, String), String> {
    let name = tool.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let mut child = Command::new(tool)
        .args(args)
        .env_clear()
        .envs([("PATH", "/usr/sbin:/usr/bin:/sbin:/bin"), ("LC_ALL", "C")])
        .current_dir("/")
        .stdin(if input.is_empty() { Stdio::null() } else { Stdio::piped() })
        .stdout(Stdio::piped())
        .stderr(if input.is_empty() { Stdio::null() } else { Stdio::piped() })
        .spawn()
        .map_err(|e| format!("could not run {name}: {e}"))?;
    let out = child.stdout.take().expect("asked for");
    if let Some(mut to) = child.stdin.take() {
        // If it ended without reading it, it says why.
        let _ = to.write_all(input);
    }
    let said = child.stderr.take().map(|s| std::thread::spawn(move || {
        let (mut from, mut out) = (s, vec![]);
        let _ = from.by_ref().take(4096).read_to_end(&mut out);
        let _ = std::io::copy(&mut from, &mut std::io::sink());
        String::from_utf8_lossy(&out).into_owned()
    }));
    // In a thread of its own, so that a full pipe holds nobody up.
    let reader = std::thread::spawn(move || {
        let (mut from, mut out) = (out, vec![]);
        let whole = from.by_ref().take(most).read_to_end(&mut out).is_ok() && (out.len() as u64) < most;
        let _ = std::io::copy(&mut from, &mut std::io::sink());
        whole.then_some(out)
    });
    let since = Instant::now();
    let mut late = false;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Err(e) => return Err(format!("lost track of {name}: {e}")),
            Ok(None) => {}
        }
        if !late && since.elapsed() > limit {
            late = true;
            // It only reads, so nothing is left halfway.
            let _ = child.kill();
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    if late {
        return Err(format!("{name} did not end in {} seconds", limit.as_secs()));
    }
    let out = reader.join().ok().flatten().ok_or_else(|| format!("{name} wrote too much"))?;
    Ok((out, said.and_then(|s| s.join().ok()).unwrap_or_default()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tool_that_hangs_or_talks_too_much_is_cut_short() {
        let run = |tool: &str, args: &[&str], limit| super::run(&find(None, tool).unwrap(), args, limit, 1000);
        let long = Duration::from_secs(10);
        assert_eq!(run("echo", &["$(id); b"], long).unwrap(), b"$(id); b\n", "there is no shell");
        assert_eq!(run("env", &[], long).unwrap().split(|b| *b == b'\n').count(), 3, "nothing of our environment");
        assert!(run("sleep", &["60"], Duration::from_millis(200)).unwrap_err().contains("did not end"));
        assert!(run("head", &["-c", "2000000", "/dev/zero"], long).unwrap_err().contains("too much"));
        assert!(find(None, "oxhive-none").is_none());
    }
}
