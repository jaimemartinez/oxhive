use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use std::collections::{BTreeMap, HashSet};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub const DEFAULT_LISTEN: &str = "127.0.0.1:8090";

#[derive(Clone, Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    /// Address of /status and /healthz; loopback only.
    pub listen: SocketAddr,
    pub policy: Policy,
    pub log: Log,
    pub modules: Vec<Module>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Module {
    pub name: String,
    /// Bare name: next to `oxhive` or, failing that, in the PATH. Relative path: from the config file.
    pub command: PathBuf,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    pub health_url: Option<HealthUrl>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Policy {
    pub restart_base_secs: f64,
    pub restart_max_secs: f64,
    /// Failures within the window to become "failed".
    pub max_failures: u32,
    pub failure_window_secs: f64,
    pub failed_retry_secs: f64,
    /// Healthy time after which failures are forgotten.
    pub reset_after_secs: f64,
    pub health_interval_secs: f64,
    pub health_timeout_secs: f64,
    /// Consecutive failed checks to consider it hung.
    pub health_failures: u32,
    /// Without one good answer, for one that is seen to advance. The consensus and the availability do not have it.
    pub slow_secs: f64,
    /// Time allowed for the first answer after starting.
    pub start_grace_secs: f64,
    /// Time for a clean shutdown before killing the process.
    pub stop_grace_secs: f64,
    /// How long one that does not answer is given while the whole server is short of memory.
    #[serde(skip)]
    pub starved_secs: f64,
    /// Where the kernel says how much the server waits for memory.
    #[serde(skip)]
    pub pressure: PathBuf,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Log {
    pub max_bytes: u64,
    /// Old copies to keep.
    pub keep: u32,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            listen: DEFAULT_LISTEN.parse().unwrap(),
            policy: Policy::default(),
            log: Log::default(),
            // The ones every node wants; the others need decisions of their own.
            modules: [("vm", "oxhive-vm", 8080), ("watch", "oxhive-watch", 8094), ("advice", "oxhive-advice", 8097)]
                .map(|(name, command, port)| Module {
                    name: name.into(),
                    command: command.into(),
                    args: vec!["serve".into()],
                    env: BTreeMap::new(),
                    health_url: Some(HealthUrl::parse(&format!("http://127.0.0.1:{port}/healthz")).unwrap()),
                })
                .into(),
        }
    }
}

impl Default for Policy {
    fn default() -> Self {
        Self {
            restart_base_secs: 1.0,
            restart_max_secs: 30.0,
            max_failures: 5,
            failure_window_secs: 600.0,
            failed_retry_secs: 300.0,
            reset_after_secs: 120.0,
            health_interval_secs: 5.0,
            health_timeout_secs: 3.0,
            health_failures: 3,
            slow_secs: 120.0,
            start_grace_secs: 30.0,
            stop_grace_secs: 15.0,
            starved_secs: 300.0,
            pressure: "/proc/pressure/memory".into(),
        }
    }
}

impl Default for Log {
    fn default() -> Self {
        Self { max_bytes: 10 * 1024 * 1024, keep: 3 }
    }
}

impl Policy {
    pub fn failure_window(&self) -> Duration {
        Duration::from_secs_f64(self.failure_window_secs)
    }
    pub fn stop_grace(&self) -> Duration {
        Duration::from_secs_f64(self.stop_grace_secs)
    }
}

/// `http://host:port/path` on loopback, already validated.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(try_from = "String")]
pub struct HealthUrl {
    pub addr: SocketAddr,
    pub path: String,
}

impl HealthUrl {
    pub fn parse(url: &str) -> Result<Self> {
        let rest = url.strip_prefix("http://").context("health_url must start with http://")?;
        let (host, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
        let host = host.strip_prefix("localhost:").map_or(host.to_string(), |p| format!("127.0.0.1:{p}"));
        let addr: SocketAddr = host.parse().context("health_url needs an IP and a port")?;
        ensure!(addr.ip().is_loopback() && addr.port() != 0, "health_url must point to a port on this machine");
        ensure!(path.bytes().all(|b| b.is_ascii_graphic()), "health_url contains invalid characters");
        Ok(Self { addr, path: if path.is_empty() { "/".into() } else { path.into() } })
    }
}

impl TryFrom<String> for HealthUrl {
    type Error = String;
    fn try_from(s: String) -> Result<Self, String> {
        Self::parse(&s).map_err(|e| format!("{e:#}"))
    }
}

impl Module {
    /// Without these, the protected machines of the node stop: they keep the priority that the
    /// supervisor was given. The rest does not, and the machines least of all.
    pub fn goes_first(&self) -> bool {
        self.command.file_stem().is_some_and(|n| n == "oxhive-cluster" || n == "oxhive-ha")
    }
}

impl Config {
    /// Reads the file or, if none is given, uses the default configuration.
    pub fn load(file: Option<&Path>) -> Result<Self> {
        let (mut cfg, base) = match file {
            Some(f) => {
                let f = std::path::absolute(f)?;
                let text = std::fs::read_to_string(&f).with_context(|| format!("cannot read {}", f.display()))?;
                let cfg: Self = toml::from_str(&text).with_context(|| format!("{} is not valid", f.display()))?;
                (cfg, f.parent().map(Path::to_path_buf).unwrap_or_default())
            }
            None => (Self::default(), PathBuf::new()),
        };
        cfg.validate()?;
        let exe_dir = std::env::current_exe().ok().and_then(|e| e.parent().map(Path::to_path_buf));
        for m in &mut cfg.modules {
            m.command = resolve(&m.command, &base, exe_dir.as_deref());
        }
        Ok(cfg)
    }

    pub fn validate(&self) -> Result<()> {
        ensure!(self.listen.ip().is_loopback(), "listen must be an address of this machine (127.0.0.1)");
        ensure!(!self.modules.is_empty(), "no modules configured");
        let p = &self.policy;
        for (key, v) in [
            ("restart_base_secs", p.restart_base_secs),
            ("restart_max_secs", p.restart_max_secs),
            ("failure_window_secs", p.failure_window_secs),
            ("failed_retry_secs", p.failed_retry_secs),
            ("reset_after_secs", p.reset_after_secs),
            ("health_interval_secs", p.health_interval_secs),
            ("health_timeout_secs", p.health_timeout_secs),
            ("slow_secs", p.slow_secs),
            ("start_grace_secs", p.start_grace_secs),
            ("stop_grace_secs", p.stop_grace_secs),
        ] {
            ensure!((0.001..=1e7).contains(&v), "policy.{key} is out of range");
        }
        ensure!(p.restart_max_secs >= p.restart_base_secs, "policy.restart_max_secs is lower than restart_base_secs");
        ensure!(p.max_failures > 0 && p.health_failures > 0, "max_failures and health_failures must be greater than 0");
        ensure!(self.log.max_bytes >= 1024 && self.log.keep <= 100, "log: max_bytes must be at least 1024 and keep at most 100");

        let mut seen = HashSet::new();
        for m in &self.modules {
            check_name(&m.name)?;
            ensure!(seen.insert(&m.name), "duplicate module \"{}\"", m.name);
            ensure!(!m.command.as_os_str().is_empty(), "module \"{}\" has no command", m.name);
        }
        Ok(())
    }
}

/// The name ends up in a file name: allowlist, and no reserved Windows names.
fn check_name(name: &str) -> Result<()> {
    let ok = (1..=32).contains(&name.len())
        && name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"-_".contains(&b))
        && name.as_bytes()[0].is_ascii_alphanumeric();
    let device = matches!(name, "con" | "prn" | "aux" | "nul")
        || (name.len() == 4 && (name.starts_with("com") || name.starts_with("lpt")) && name.as_bytes()[3].is_ascii_digit());
    if !ok || device {
        bail!("invalid module name: {name:?} (lowercase, digits, '-' and '_'; at most 32)");
    }
    Ok(())
}

fn resolve(cmd: &Path, base: &Path, exe_dir: Option<&Path>) -> PathBuf {
    if cmd.components().count() > 1 || cmd.is_absolute() {
        return base.join(cmd);
    }
    let sibling = exe_dir.map(|d| {
        let mut name = cmd.as_os_str().to_owned();
        if cmd.extension().is_none() {
            name.push(std::env::consts::EXE_SUFFIX);
        }
        d.join(name)
    });
    sibling.filter(|p| p.is_file()).unwrap_or_else(|| cmd.to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(s: &str) -> Result<Config> {
        let c: Config = toml::from_str(s)?;
        c.validate()?;
        Ok(c)
    }

    #[test]
    fn complete_example() {
        let c = parse(include_str!("../oxhive.example.toml")).unwrap();
        assert_eq!(c.modules[0].name, "vm");
        assert_eq!(c.modules[0].health_url.as_ref().unwrap().path, "/healthz");
        Config::default().validate().unwrap();
    }

    #[test]
    fn rejects_dangerous_and_duplicate_names() {
        for n in ["", "../x", "a/b", "a\\b", "A", "nul", "com1", "-a", "a b", "a.b", "ñ", &"a".repeat(33)] {
            assert!(check_name(n).is_err(), "{n:?}");
        }
        for n in ["vm", "store-2", "a_b", "common"] {
            check_name(n).unwrap();
        }
        let m = "[[modules]]\nname='a'\ncommand='x'\n";
        parse(m).unwrap();
        assert!(parse(&m.repeat(2)).unwrap_err().to_string().contains("duplicate"));
    }

    #[test]
    fn rejects_wrong_values() {
        let m = "\n[[modules]]\nname='a'\ncommand='x'\n";
        for bad in [
            "listen='0.0.0.0:80'",
            "other=1",
            "[policy]\nrestart_base_secs=nan",
            "[policy]\nstop_grace_secs=-1.0",
            "[policy]\nmax_failures=0",
            "[log]\nmax_bytes=0",
        ] {
            assert!(parse(&format!("{bad}{m}")).is_err(), "{bad}");
        }
        assert!(parse("modules=[]").is_err());
    }

    #[test]
    fn only_the_consensus_and_the_availability_go_first() {
        let c = parse(include_str!("../../../packaging/etc/oxhive.toml")).unwrap();
        assert!(!c.modules.is_empty() && !c.modules.iter().any(Module::goes_first));
        let first = |command: &str| Module { name: "x".into(), command: command.into(), args: vec![], env: BTreeMap::new(), health_url: None }.goes_first();
        assert!(first("oxhive-cluster") && first("/usr/lib/oxhive/oxhive-ha") && first("oxhive-ha.exe"));
        assert!(!first("oxhive-vm") && !first("/opt/oxhive-ha/other"));
    }

    #[test]
    fn health_urls() {
        assert_eq!(HealthUrl::parse("http://localhost:81").unwrap(), HealthUrl { addr: "127.0.0.1:81".parse().unwrap(), path: "/".into() });
        assert!(HealthUrl::parse("http://[::1]:81/x").is_ok());
        for u in ["https://127.0.0.1:1/", "http://10.0.0.1:80/", "http://example:80/", "http://127.0.0.1/", "http://127.0.0.1:1/a b", "http://127.0.0.1:1/\r\nX:"] {
            assert!(HealthUrl::parse(u).is_err(), "{u}");
        }
    }

    #[test]
    fn resolves_paths() {
        let exe = std::env::current_exe().unwrap();
        let (dir, name) = (exe.parent().unwrap(), Path::new(exe.file_stem().unwrap()));
        assert_eq!(resolve(name, Path::new("cfg"), Some(dir)), dir.join(name).with_extension(std::env::consts::EXE_EXTENSION));
        assert_eq!(resolve(Path::new("missing"), Path::new("cfg"), Some(dir)), Path::new("missing"));
        assert_eq!(resolve(Path::new("bin/x"), Path::new("cfg"), Some(dir)), Path::new("cfg").join("bin/x"));
    }
}
