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
    /// Dirección de /status y /healthz; solo loopback.
    pub listen: SocketAddr,
    pub policy: Policy,
    pub log: Log,
    pub modules: Vec<Module>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Module {
    pub name: String,
    /// Nombre suelto: junto a `oxhive` y, si no está, en el PATH. Ruta relativa: desde el fichero.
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
    /// Fallos dentro de la ventana para pasar a «failed».
    pub max_failures: u32,
    pub failure_window_secs: f64,
    pub failed_retry_secs: f64,
    /// Tiempo sano tras el que se olvidan los fallos.
    pub reset_after_secs: f64,
    pub health_interval_secs: f64,
    pub health_timeout_secs: f64,
    /// Comprobaciones fallidas seguidas para darlo por colgado.
    pub health_failures: u32,
    /// Margen para la primera respuesta tras arrancar.
    pub start_grace_secs: f64,
    /// Plazo de cierre ordenado antes de matar el proceso.
    pub stop_grace_secs: f64,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Log {
    pub max_bytes: u64,
    /// Copias antiguas que se conservan.
    pub keep: u32,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            listen: DEFAULT_LISTEN.parse().unwrap(),
            policy: Policy::default(),
            log: Log::default(),
            modules: vec![Module {
                name: "vm".into(),
                command: "oxhive-vm".into(),
                args: vec!["serve".into()],
                env: BTreeMap::new(),
                health_url: Some(HealthUrl::parse("http://127.0.0.1:8080/healthz").unwrap()),
            }],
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
            start_grace_secs: 30.0,
            stop_grace_secs: 15.0,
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

/// `http://host:puerto/ruta` en loopback, ya validada.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(try_from = "String")]
pub struct HealthUrl {
    pub addr: SocketAddr,
    pub path: String,
}

impl HealthUrl {
    pub fn parse(url: &str) -> Result<Self> {
        let rest = url.strip_prefix("http://").context("health_url debe empezar por http://")?;
        let (host, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
        let host = host.strip_prefix("localhost:").map_or(host.to_string(), |p| format!("127.0.0.1:{p}"));
        let addr: SocketAddr = host.parse().context("health_url necesita una IP y un puerto")?;
        ensure!(addr.ip().is_loopback() && addr.port() != 0, "health_url debe apuntar a un puerto de este equipo");
        ensure!(path.bytes().all(|b| b.is_ascii_graphic()), "health_url contiene caracteres no válidos");
        Ok(Self { addr, path: if path.is_empty() { "/".into() } else { path.into() } })
    }
}

impl TryFrom<String> for HealthUrl {
    type Error = String;
    fn try_from(s: String) -> Result<Self, String> {
        Self::parse(&s).map_err(|e| format!("{e:#}"))
    }
}

impl Config {
    /// Lee el fichero o, si no se indica ninguno, usa la configuración por defecto.
    pub fn load(file: Option<&Path>) -> Result<Self> {
        let (mut cfg, base) = match file {
            Some(f) => {
                let f = std::path::absolute(f)?;
                let text = std::fs::read_to_string(&f).with_context(|| format!("no puedo leer {}", f.display()))?;
                let cfg: Self = toml::from_str(&text).with_context(|| format!("{} no es válido", f.display()))?;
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
        ensure!(self.listen.ip().is_loopback(), "listen debe ser una dirección de este equipo (127.0.0.1)");
        ensure!(!self.modules.is_empty(), "no hay ningún módulo configurado");
        let p = &self.policy;
        for (key, v) in [
            ("restart_base_secs", p.restart_base_secs),
            ("restart_max_secs", p.restart_max_secs),
            ("failure_window_secs", p.failure_window_secs),
            ("failed_retry_secs", p.failed_retry_secs),
            ("reset_after_secs", p.reset_after_secs),
            ("health_interval_secs", p.health_interval_secs),
            ("health_timeout_secs", p.health_timeout_secs),
            ("start_grace_secs", p.start_grace_secs),
            ("stop_grace_secs", p.stop_grace_secs),
        ] {
            ensure!((0.001..=1e7).contains(&v), "policy.{key} está fuera de rango");
        }
        ensure!(p.restart_max_secs >= p.restart_base_secs, "policy.restart_max_secs es menor que restart_base_secs");
        ensure!(p.max_failures > 0 && p.health_failures > 0, "max_failures y health_failures deben ser mayores que 0");
        ensure!(self.log.max_bytes >= 1024 && self.log.keep <= 100, "log: max_bytes mínimo 1024 y keep máximo 100");

        let mut seen = HashSet::new();
        for m in &self.modules {
            check_name(&m.name)?;
            ensure!(seen.insert(&m.name), "el módulo «{}» está repetido", m.name);
            ensure!(!m.command.as_os_str().is_empty(), "el módulo «{}» no tiene command", m.name);
        }
        Ok(())
    }
}

/// El nombre acaba en un nombre de fichero: lista blanca y sin nombres reservados de Windows.
fn check_name(name: &str) -> Result<()> {
    let ok = (1..=32).contains(&name.len())
        && name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"-_".contains(&b))
        && name.as_bytes()[0].is_ascii_alphanumeric();
    let device = matches!(name, "con" | "prn" | "aux" | "nul")
        || (name.len() == 4 && (name.starts_with("com") || name.starts_with("lpt")) && name.as_bytes()[3].is_ascii_digit());
    if !ok || device {
        bail!("nombre de módulo no válido: {name:?} (minúsculas, cifras, «-» y «_»; máximo 32)");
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
    fn ejemplo_completo() {
        let c = parse(include_str!("../oxhive.example.toml")).unwrap();
        assert_eq!(c.modules[0].name, "vm");
        assert_eq!(c.modules[0].health_url.as_ref().unwrap().path, "/healthz");
        Config::default().validate().unwrap();
    }

    #[test]
    fn rechaza_nombres_peligrosos_y_repetidos() {
        for n in ["", "../x", "a/b", "a\\b", "A", "nul", "com1", "-a", "a b", "a.b", "ñ", &"a".repeat(33)] {
            assert!(check_name(n).is_err(), "{n:?}");
        }
        for n in ["vm", "store-2", "a_b", "common"] {
            check_name(n).unwrap();
        }
        let m = "[[modules]]\nname='a'\ncommand='x'\n";
        parse(m).unwrap();
        assert!(parse(&m.repeat(2)).unwrap_err().to_string().contains("repetido"));
    }

    #[test]
    fn rechaza_valores_erroneos() {
        let m = "\n[[modules]]\nname='a'\ncommand='x'\n";
        for bad in [
            "listen='0.0.0.0:80'",
            "otra=1",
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
    fn urls_de_salud() {
        assert_eq!(HealthUrl::parse("http://localhost:81").unwrap(), HealthUrl { addr: "127.0.0.1:81".parse().unwrap(), path: "/".into() });
        assert!(HealthUrl::parse("http://[::1]:81/x").is_ok());
        for u in ["https://127.0.0.1:1/", "http://10.0.0.1:80/", "http://ejemplo:80/", "http://127.0.0.1/", "http://127.0.0.1:1/a b", "http://127.0.0.1:1/\r\nX:"] {
            assert!(HealthUrl::parse(u).is_err(), "{u}");
        }
    }

    #[test]
    fn resuelve_rutas() {
        let exe = std::env::current_exe().unwrap();
        let (dir, name) = (exe.parent().unwrap(), Path::new(exe.file_stem().unwrap()));
        assert_eq!(resolve(name, Path::new("cfg"), Some(dir)), dir.join(name).with_extension(std::env::consts::EXE_EXTENSION));
        assert_eq!(resolve(Path::new("no-existe"), Path::new("cfg"), Some(dir)), Path::new("no-existe"));
        assert_eq!(resolve(Path::new("bin/x"), Path::new("cfg"), Some(dir)), Path::new("cfg").join("bin/x"));
    }
}
