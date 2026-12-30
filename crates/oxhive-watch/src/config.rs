use crate::chat::Chat;
use crate::guard::{self, Reach};
use crate::rules::Rule;
use anyhow::{Context, Result, bail, ensure};
use reqwest::Url;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fmt;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub rules: Rules,
    pub webhooks: Vec<Webhook>,
    pub email: Vec<Email>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Rules {
    /// Whole rules (`backup`) or one of their subjects (`backup:100`).
    pub disabled: Vec<String>,
    pub disk_free_percent: f64,
    /// Warn when the drive fills up within these hours at the present rate.
    pub disk_full_hours: u64,
}

impl Default for Rules {
    fn default() -> Self {
        Self { disabled: vec![], disk_free_percent: 10.0, disk_full_hours: 24 }
    }
}

/// Never shown: neither in logs nor in replies.
#[derive(Clone, Default)]
pub struct Secret(pub String);

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("***")
    }
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Webhook {
    pub name: String,
    pub url: String,
    pub secret_file: PathBuf,
    /// Allows addresses of this machine and of private networks, and plain `http://`.
    #[serde(default)]
    pub allow_private: bool,
    /// Extra certificate authority in PEM.
    pub ca_file: Option<PathBuf>,
    #[serde(skip)]
    pub secret: Secret,
    /// Added from the page and not by root in the file.
    #[serde(skip)]
    pub page: bool,
    /// It is written as that service wants, and not signed.
    #[serde(skip)]
    pub chat: Option<Chat>,
}

/// Without the address: many services put a password in it.
impl fmt::Debug for Webhook {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "Webhook({}, {})", self.name, self.host())
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Tls {
    /// From the first byte, usually on port 465.
    #[default]
    Implicit,
    /// Required, not "if the server offers it"; usually on port 587.
    Starttls,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Email {
    pub name: String,
    pub server: String,
    pub port: Option<u16>,
    #[serde(default)]
    pub tls: Tls,
    pub from: String,
    pub to: Vec<String>,
    pub user: Option<String>,
    pub password_file: Option<PathBuf>,
    pub ca_file: Option<PathBuf>,
    #[serde(skip)]
    pub password: Secret,
    /// These two are only of those added from the page: the server that root writes is not questioned.
    #[serde(skip)]
    pub allow_private: bool,
    #[serde(skip)]
    pub page: bool,
}

impl Webhook {
    pub fn host(&self) -> String {
        Url::parse(&self.url).ok().and_then(|u| u.host_str().map(str::to_owned)).unwrap_or_default()
    }

    pub fn reach(&self) -> Reach {
        if self.page { Reach::Page { inside: self.allow_private, plain: self.url.starts_with("http:") } } else { Reach::File { private: self.allow_private } }
    }

    fn check(&self) -> Result<()> {
        // The errors must not repeat the address.
        let url = Url::parse(&self.url).context("the url is not valid")?;
        let host = url.host_str().context("the url has no host")?;
        match url.scheme() {
            "https" => {}
            "http" if self.allow_private => {}
            "http" => bail!("http:// is not encrypted: use https://, or allow_private = true inside your own network"),
            _ => bail!("the url must start with https://"),
        }
        ensure!(url.username().is_empty() && url.password().is_none(), "the url cannot carry a user or password");
        // Names are checked when connecting.
        if let Ok(ip) = host.trim_matches(['[', ']']).parse() {
            ensure!(guard::allowed(ip, self.allow_private), "the address {ip} is not allowed (see allow_private)");
        }
        ensure!(self.secret.0.len() >= 16, "the secret needs at least 16 characters");
        Ok(())
    }
}

fn read_secret(base: &Path, file: &Path) -> Result<Secret> {
    let file = base.join(file);
    let text = std::fs::read_to_string(&file).with_context(|| format!("cannot read {}", file.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&file)?.permissions().mode();
        ensure!(mode & 0o007 == 0, "everybody can read {}: run chmod o= on it", file.display());
    }
    let text = text.trim();
    ensure!(!text.is_empty(), "{} is empty", file.display());
    Ok(Secret(text.into()))
}

pub fn check_name(name: &str) -> Result<()> {
    let ok = (1..=32).contains(&name.len()) && name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    ensure!(ok, "invalid destination name {name:?} (lowercase, digits and '-'; at most 32)");
    Ok(())
}

impl Config {
    /// Without a file there are no destinations, but alerts still show in the interface.
    pub fn load(file: &Path) -> Result<Self> {
        let text = match std::fs::read_to_string(file) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => return Err(e).with_context(|| format!("cannot read {}", file.display())),
        };
        let base = file.parent().unwrap_or(Path::new("."));
        Self::parse(&text, base).with_context(|| format!("{} is not valid", file.display()))
    }

    pub fn parse(text: &str, base: &Path) -> Result<Self> {
        // The message of the parser quotes the line, and that line may be the url.
        let mut c: Self = toml::from_str(text).map_err(|e| {
            let line = e.span().map_or(0, |s| text[..s.start.min(text.len())].lines().count().max(1));
            // Nor the value it did not expect.
            anyhow::anyhow!("line {line}: {}", e.message().split('"').next().unwrap_or_default())
        })?;
        let r = &c.rules;
        ensure!((0.0..=90.0).contains(&r.disk_free_percent), "disk_free_percent goes from 0 to 90");
        ensure!((1..=720).contains(&r.disk_full_hours), "disk_full_hours goes from 1 to 720");
        for d in &r.disabled {
            ensure!(Rule::of(d).is_some(), "unknown rule {d:?} in disabled");
        }
        let mut seen = HashSet::new();
        for name in c.webhooks.iter().map(|w| &w.name).chain(c.email.iter().map(|e| &e.name)) {
            check_name(name)?;
            ensure!(seen.insert(name.clone()), "there are two destinations called {name}");
        }
        let absolute = |f: &mut Option<PathBuf>| *f = f.take().map(|f| base.join(f));
        for w in &mut c.webhooks {
            absolute(&mut w.ca_file);
            (|| {
                w.secret = read_secret(base, &w.secret_file)?;
                w.check()
            })()
            .with_context(|| format!("webhook {}", w.name))?;
        }
        for e in &mut c.email {
            absolute(&mut e.ca_file);
            (|| {
                ensure!(!e.to.is_empty(), "it has no recipients");
                ensure!(e.user.is_some() == e.password_file.is_some(), "user and password_file go together");
                if let Some(f) = &e.password_file {
                    e.password = read_secret(base, f)?;
                }
                anyhow::Ok(())
            })()
            .with_context(|| format!("email {}", e.name))?;
        }
        Ok(c)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("oxhive-watch-config-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        crate::write_private(&d.join("s"), b"0123456789abcdef-private\n").unwrap();
        d
    }

    #[test]
    fn the_example_is_valid() {
        let d = dir("example");
        for f in ["hook.secret", "mail.password"] {
            crate::write_private(&d.join(f), b"0123456789abcdef").unwrap();
        }
        let c = Config::parse(include_str!("../watch.example.toml"), &d).unwrap();
        assert_eq!((c.webhooks.len(), c.email.len()), (1, 1));
        assert_eq!(c.webhooks[0].secret.0, "0123456789abcdef");
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn refuses_what_is_unsafe_and_never_repeats_secrets() {
        let d = dir("bad");
        let hook = |url: &str, more: &str| {
            Config::parse(&format!("[[webhooks]]\nname='a'\nurl='{url}'\nsecret_file='s'\n{more}"), &d)
        };
        let c = hook("https://hooks.example.com/T0KEN", "").unwrap();
        assert!(!format!("{c:?}").contains("T0KEN") && !format!("{c:?}").contains("private"));
        for url in [
            "http://hooks.example.com/T0KEN", "https://127.0.0.1/T0KEN", "https://2130706433/T0KEN", "https://0x7f.1/T0KEN",
            "https://[::1]/T0KEN", "https://169.254.169.254/T0KEN", "https://u:p@example.com/T0KEN", "ftp://example.com/T0KEN", "T0KEN",
        ] {
            let e = format!("{:#}", hook(url, "").unwrap_err());
            assert!(!e.contains("T0KEN"), "{e}");
        }
        hook("http://127.0.0.1:9/x", "allow_private=true").unwrap();
        assert!(hook("http://169.254.169.254/x", "allow_private=true").is_err());
        let e = format!("{:#}", Config::parse("[[webhooks]]\nurl = 'https://x/T0KEN' oops\n", &d).unwrap_err());
        assert!(e.contains("line 2") && !e.contains("T0KEN"), "{e}");
        for bad in ["other=1", "[rules]\ndisabled=['nope']", "[rules]\ndisk_full_hours=0", "[[email]]\nname='a'\nserver='s'\nfrom='a@b'\nto=[]"] {
            assert!(Config::parse(bad, &d).is_err(), "{bad}");
        }
        Config::parse("[rules]\ndisabled=['backup', 'module:vm']", &d).unwrap();
        std::fs::remove_dir_all(d).unwrap();
    }
}
