//! The name of an image, as people write it.

use crate::proto::{Result, refused};

#[derive(Clone, Debug, PartialEq)]
pub enum Reference {
    /// `system:debian/trixie`, from the list of systems.
    System { name: String, release: String },
    Registry { host: String, repository: String, tag: String, digest: Option<String> },
}

const HUB: &str = "docker.io";

pub fn is_digest(d: &str) -> bool {
    d.strip_prefix("sha256:").is_some_and(|h| h.len() == 64 && h.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')))
}

/// Each part of a repository: lower case, digits, and `.`, `_` or `-` between them.
fn is_part(p: &str) -> bool {
    let edge = |c: Option<char>| c.is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit());
    edge(p.chars().next()) && edge(p.chars().last()) && p.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || "._-".contains(c))
}

fn is_tag(t: &str) -> bool {
    (1..=128).contains(&t.len()) && !t.starts_with(['.', '-']) && t.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
}

fn is_host(h: &str) -> bool {
    let (name, port) = h.split_once(':').unwrap_or((h, "443"));
    !name.is_empty() && name.len() < 254 && !name.starts_with(['.', '-']) && name.chars().all(|c| c.is_ascii_alphanumeric() || ".-".contains(c)) && port.parse::<u16>().is_ok_and(|p| p > 0)
}

pub fn parse(text: &str) -> Result<Reference> {
    let text = text.trim();
    if text.len() > 512 {
        return Err(refused("That name is too long"));
    }
    let bad = || refused(format!("{text:?} is not the name of an image. Write it like nginx, nginx:1.29 or ghcr.io/owner/name:tag"));
    if let Some(s) = text.strip_prefix("system:") {
        let (name, release) = s.split_once('/').ok_or_else(bad)?;
        return if is_part(name) && is_tag(release) { Ok(Reference::System { name: name.into(), release: release.into() }) } else { Err(bad()) };
    }
    let (rest, digest) = match text.split_once('@') {
        Some((r, d)) if is_digest(d) => (r, Some(d.to_string())),
        Some(_) => return Err(bad()),
        None => (text, None),
    };
    // A first part with a dot or a port is a server; otherwise it is in Docker Hub.
    let (host, rest) = match rest.split_once('/') {
        Some((h, r)) if h.contains(['.', ':']) || h == "localhost" => (h, r),
        _ => (HUB, rest),
    };
    let (repository, tag) = rest.rsplit_once(':').unwrap_or((rest, "latest"));
    let repository = if host == HUB && !repository.contains('/') { format!("library/{repository}") } else { repository.to_string() };
    if !is_host(host) || !repository.split('/').all(is_part) || !is_tag(tag) {
        return Err(bad());
    }
    Ok(Reference::Registry { host: host.into(), repository, tag: tag.into(), digest })
}

impl std::fmt::Display for Reference {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::System { name, release } => write!(f, "system:{name}/{release}"),
            Self::Registry { host, repository, tag, digest } => {
                if host != HUB {
                    write!(f, "{host}/")?;
                }
                let short = repository.strip_prefix("library/").filter(|_| host == HUB).unwrap_or(repository);
                write!(f, "{short}:{tag}")?;
                digest.as_ref().map_or(Ok(()), |d| write!(f, "@{d}"))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn understands_what_people_write() {
        for (text, host, repository, tag, shown) in [
            ("nginx", "docker.io", "library/nginx", "latest", "nginx:latest"),
            (" nginx:1.29 ", "docker.io", "library/nginx", "1.29", "nginx:1.29"),
            ("grafana/grafana", "docker.io", "grafana/grafana", "latest", "grafana/grafana:latest"),
            ("docker.io/library/redis:7", "docker.io", "library/redis", "7", "redis:7"),
            ("ghcr.io/a/b/c:v1", "ghcr.io", "a/b/c", "v1", "ghcr.io/a/b/c:v1"),
            ("reg.lan:5000/app", "reg.lan:5000", "app", "latest", "reg.lan:5000/app:latest"),
        ] {
            let r = parse(text).unwrap();
            assert_eq!(r, Reference::Registry { host: host.into(), repository: repository.into(), tag: tag.into(), digest: None });
            assert_eq!(r.to_string(), shown);
        }
        let d = format!("sha256:{}", "a".repeat(64));
        assert!(matches!(parse(&format!("nginx@{d}")).unwrap(), Reference::Registry { digest: Some(x), .. } if x == d));
        assert_eq!(parse("system:debian/trixie").unwrap().to_string(), "system:debian/trixie");
        for bad in ["", "Nginx", "a b", "../etc", "nginx:", "nginx:a/b", "nginx@sha256:12", "http://x.y/z", "a..b/../c", "x.y:0/a", "user:pw@x.y/a", "system:debian", "system:../x", "-x.y/a", "a/-b", "nginx?x=1", "x.y/a#b"] {
            assert!(parse(bad).is_err(), "{bad:?}");
        }
    }
}
