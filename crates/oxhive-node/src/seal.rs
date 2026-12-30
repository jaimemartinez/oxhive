//! Wraps a key with the TPM of the node, and opens it again. It is a service of its own, which can
//! touch the TPM and nothing else, and it keeps nothing: what it wraps goes back to whoever asked.
//!
//! `systemd-creds` does the work. The key is not tied to how the node started (PCR): an update of the
//! firmware would lock it. So it protects from a drive that is taken out, not from the whole node.

pub use crate::proto::SealAsk as Ask;
use crate::proto::{Fault, Result};
use crate::run;
use crate::serve;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// So that nothing else that the TPM wrapped is taken for this.
const NAME: &str = "--name=oxhive-disks";
/// Some take several seconds.
const LIMIT: Duration = Duration::from_secs(60);
const MOST: u64 = 16 << 10;
/// What systemd loads by itself to use the TPM, and its package in Debian and Ubuntu.
const LIBRARIES: [(&str, &str); 4] = [
    ("libtss2-esys.so.0", "libtss2-esys-3.0.2-0t64"),
    ("libtss2-mu.so.0", "libtss2-mu-4.0.1-0t64"),
    ("libtss2-rc.so.0", "libtss2-rc0t64"),
    ("libtss2-tcti-device.so.0", "libtss2-tcti-device0t64"),
];

#[derive(Default)]
pub struct Sealer {
    /// Where the tests have theirs.
    pub tools: Option<PathBuf>,
    /// Another way to the TPM, as `systemd-creds` takes it: only for trials.
    pub device: Option<String>,
    /// Where the libraries of the system are, if it is not in `/usr`.
    pub usr: Option<PathBuf>,
}

/// Those that are in none of the folders where a distribution has its libraries.
fn missing(usr: &Path) -> Vec<(&'static str, &'static str)> {
    let mut dirs = vec![usr.join("lib"), usr.join("lib64")];
    dirs.extend(std::fs::read_dir(usr.join("lib")).into_iter().flatten().flatten().filter(|d| d.file_name().to_string_lossy().contains("-linux-gnu")).map(|d| d.path()));
    LIBRARIES.into_iter().filter(|(file, _)| !dirs.iter().any(|d| d.join(file).exists())).collect()
}

fn is_key(t: &str) -> bool {
    t.len() == 64 && t.bytes().all(|b| b.is_ascii_hexdigit())
}

impl Sealer {
    fn creds(&self, args: &[&str], input: &[u8]) -> std::result::Result<(Vec<u8>, String), String> {
        let tool = run::find(self.tools.as_deref(), "systemd-creds").ok_or("this system has no systemd-creds")?;
        let device = self.device.as_ref().map(|d| format!("--tpm2-device={d}"));
        let args: Vec<&str> = device.as_deref().into_iter().chain(args.iter().copied()).collect();
        run::run_with(&tool, &args, input, LIMIT, MOST)
    }

    fn worked(&self, args: &[&str], input: &[u8]) -> std::result::Result<String, String> {
        let (out, said) = self.creds(args, input)?;
        let out = String::from_utf8(out).unwrap_or_default().split_whitespace().collect::<String>();
        if out.is_empty() { Err(said.lines().last().map_or("systemd-creds did not say why".into(), |l| l.trim().into())) } else { Ok(out) }
    }

    fn ready(&self) -> Result<()> {
        if self.device.is_some() {
            return Ok(());
        }
        let (out, _) = self.creds(&["has-tpm2"], b"").map_err(Fault::Failed)?;
        let out = String::from_utf8_lossy(&out).into_owned();
        let lacks = |what: &str| out.lines().any(|l| l.trim() == format!("-{what}"));
        // Newer ones say more lines, about each library. The firmware is that of UEFI: a server that starts with BIOS lacks it, and its TPM works
        // all the same, as the key is not tied to how it started.
        if lacks("driver") {
            return Err(Fault::Refused("this node has no TPM 2.0, or it is off in its firmware".into()));
        }
        // The last of them is not among those that it looks at.
        let missing = missing(self.usr.as_deref().unwrap_or(Path::new("/usr")));
        if !missing.is_empty() {
            let (files, packages): (Vec<_>, Vec<_>) = missing.into_iter().unzip();
            return Err(Fault::Refused(format!("systemd needs {} to use the TPM, and this node does not have {}. In a terminal of the node, as root: apt update && apt install {}", files.join(", "), if files.len() == 1 { "it" } else { "them" }, packages.join(" "))));
        }
        if lacks("libraries") {
            return Err(Fault::Refused("systemd does not find the libraries that it needs to use the TPM, although they are there".into()));
        }
        if out.trim().is_empty() || lacks("subsystem") || lacks("system") {
            return Err(Fault::Refused("the TPM of this node cannot be used".into()));
        }
        Ok(())
    }

    fn open(&self, blob: &str) -> Result<String> {
        if blob.is_empty() || !blob.bytes().all(|b| b.is_ascii_alphanumeric() || b"+/=".contains(&b)) {
            return Err(Fault::Refused("that was not wrapped here".into()));
        }
        let key = self.worked(&["decrypt", NAME, "-", "-"], blob.as_bytes()).map_err(|e| match self.ready() {
            Ok(()) => Fault::Failed(format!("the TPM does not open it: {e}")),
            Err(why) => why,
        })?;
        if is_key(&key) { Ok(key) } else { Err(Fault::Failed("the TPM gave something that is not a key".into())) }
    }

    pub fn answer(&self, ask: Ask) -> Result<serde_json::Value> {
        Ok(match ask {
            Ask::Ready {} => self.ready()?.into(),
            Ask::Seal { key } => {
                if !is_key(&key) {
                    return Err(Fault::Refused("that is not a key".into()));
                }
                self.ready()?;
                let args = ["encrypt", "--with-key=tpm2", "--tpm2-pcrs=", NAME, "-", "-"];
                let blob = self.worked(&args, key.as_bytes()).map_err(|e| Fault::Failed(format!("the TPM did not wrap the key: {e}")))?;
                // Before anybody trusts it.
                if self.open(&blob)? != key {
                    return Err(Fault::Failed("the TPM does not give back what it wrapped".into()));
                }
                blob.into()
            }
            Ask::Open { blob } => self.open(&blob)?.into(),
        })
    }

    pub fn serve(self, uid: u32, dir: PathBuf) -> anyhow::Result<()> {
        serve::serve(dir, uid, MOST, move |line| {
            let ask = serde_json::from_slice(line).map_err(|_| Fault::Refused("the question is not understood".into()))?;
            self.answer(ask)
        })
    }
}
