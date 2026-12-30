//! The sums that whoever makes an image publishes beside it.

use super::Fail::{self, Final};
use super::net::{Client, Limits, check_url};
use axum::http::StatusCode;
use futures_util::stream::{self, StreamExt};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256, Sha512};
use std::io::Read;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use url::Url;

const MAX: usize = 1 << 20;
/// How they are usually called. `*` is the name of the image. The last three are those of OpenBSD and NetBSD, and of the disks of FreeBSD.
const USUAL: [&str; 16] = ["SHA256SUMS", "SHA256SUMS.txt", "*.sha256", "*.SHA256", "*.SHA256SUM", "*.sha256sum", "sha256sums.txt", "sha256sum.txt", "SHA256SUM", "CHECKSUM", "*.CHECKSUM", "SHA512SUMS", "*.sha512", "SHA256", "SHA512", "CHECKSUM.SHA256"];

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "sum", rename_all = "lowercase")]
pub enum Sum {
    Sha256(String),
    Sha512(String),
}

impl Sum {
    pub fn parse(text: &str) -> Result<Self, String> {
        let t = text.trim().to_ascii_lowercase();
        let hex = t.bytes().all(|b| b.is_ascii_hexdigit());
        match t.len() {
            64 if hex => Ok(Self::Sha256(t)),
            128 if hex => Ok(Self::Sha512(t)),
            32 | 40 if hex => Err("That is an MD5 or SHA-1 sum, which can be forged: use the SHA-256 or SHA-512 one".into()),
            _ => Err("A SHA-256 has 64 digits and a SHA-512 has 128, from 0 to 9 and from a to f".into()),
        }
    }
}

/// The last part of an address, as its author wrote it.
pub fn last_part(url: &Url) -> String {
    let raw = url.path().rsplit('/').next().unwrap_or_default().replace('+', "%2B");
    url::form_urlencoded::parse(format!("v={}", raw.replace('&', "%26")).as_bytes()).next().map(|(_, v)| v.into_owned()).unwrap_or_default()
}

/// The sum of that file in a list, in the formats of `sha256sum` and of BSD. A list that gives two
/// different ones says nothing.
pub fn find(text: &str, file: &str) -> Option<Sum> {
    let base = |n: &str| n.trim_start_matches('*').rsplit('/').next().unwrap_or_default().to_string();
    let mut found: Vec<Sum> = vec![];
    let lines: Vec<&str> = text.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    for l in &lines {
        let bsd = l.split_once(" (").and_then(|(kind, rest)| ["SHA256", "SHA512"].contains(&kind).then(|| rest.rsplit_once(") = ")).flatten()).map(|(n, s)| (s, n));
        let pair = bsd.or_else(|| l.split_once([' ', '\t']).map(|(s, n)| (s, n.trim())));
        match pair {
            Some((sum, name)) if base(name) == file => found.extend(Sum::parse(sum).ok()),
            // A file with only the sum is about the image whose name it has.
            None if lines.len() == 1 => found.extend(Sum::parse(l).ok()),
            _ => {}
        }
    }
    found.dedup();
    // Some lists have both kinds.
    let short = found.iter().filter(|s| matches!(s, Sum::Sha256(_))).count();
    match found.len() {
        1 => found.pop(),
        2 if short == 1 => found.into_iter().find(|s| matches!(s, Sum::Sha256(_))),
        _ => None,
    }
}

/// The sum of `file` in the list at that address, always encrypted: a list that anybody could change proves nothing.
pub async fn read(client: &Client, limits: &Limits, list: &Url, file: &str) -> Result<Sum, Fail> {
    let limits = Limits { plain: limits.plain && cfg!(test), ..limits.clone() };
    let mut a = client.get(list, &limits, &[]).await?;
    if a.status != StatusCode::OK {
        return Err(Final(format!("The list of sums answers with error {}", a.status.as_u16())));
    }
    let text = a.start(MAX).await?;
    find(&String::from_utf8_lossy(&text), file).ok_or_else(|| Final(format!("The list of sums does not have one for {file}")))
}

/// The lists of those who put in their name what they are about, which goes in that of the image in another order.
fn own_names(file: &str) -> Vec<String> {
    if !file.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b)) {
        return vec![];
    }
    if file.starts_with("FreeBSD-") {
        // `FreeBSD-15.2-RELEASE-amd64-bootonly.iso.xz`: one list for each kind of computer.
        let name = file.strip_suffix(".xz").unwrap_or(file);
        let name = name.strip_suffix(".iso").or(name.strip_suffix(".img")).unwrap_or(name);
        let of = ["-bootonly", "-disc1", "-dvd1", "-mini-memstick", "-memstick"].iter().find_map(|k| name.strip_suffix(k)).unwrap_or(name);
        return vec![format!("CHECKSUM.SHA256-{of}")];
    }
    // `Fedora-Workstation-Live-44-1.7.x86_64.iso` and `Fedora-Server-dvd-x86_64-44-1.7.iso`.
    let Some(rest) = file.strip_prefix("Fedora-") else { return vec![] };
    let Some((arch, (before, after))) = ["x86_64", "aarch64", "ppc64le", "s390x"].iter().find_map(|a| Some((a, rest.split_once(a)?))) else { return vec![] };
    let mut parts: Vec<&str> = before.trim_end_matches(['.', '-']).split('-').collect();
    if let Some(version) = after.strip_prefix('-') {
        parts.extend(version.split('-'));
    }
    let Some(at) = parts.iter().position(|p| p.starts_with(|c: char| c.is_ascii_digit())).filter(|at| *at > 0) else { return vec![] };
    let Some(made) = parts.get(at + 1).map(|p| p.split('.').take_while(|n| n.parse::<u64>().is_ok()).collect::<Vec<_>>().join(".")).filter(|m| !m.is_empty()) else { return vec![] };
    // By the edition. The desktops that are not one have a list for all of them.
    [parts[0], "Spins", "Labs"].iter().map(|of| format!("Fedora-{of}-{}-{made}-{arch}-CHECKSUM", parts[at])).collect()
}

/// How many are asked for at once. The server of Proxmox takes thirteen, most of them for what it does not have, for an attack, and
/// then it does not answer at all for a while: nor when the image itself is asked for.
const AT_ONCE: usize = 3;

/// Looks for one where they usually are, in their order, and for no more once there is one.
pub async fn beside(client: &Client, limits: &Limits, url: &Url) -> Option<(Url, Sum)> {
    let file = last_part(url);
    let raw = url.path().rsplit('/').next().unwrap_or_default().to_string();
    let names = own_names(&file).into_iter().chain(USUAL.iter().map(|n| n.replace('*', &raw)));
    let lists: Vec<Url> = names.filter_map(|n| {
        let mut u = url.join(&format!("./{n}")).ok()?;
        u.set_query(None);
        check_url(u.as_str()).ok()
    }).collect();
    let file = &file;
    let mut answers = stream::iter(lists).map(|u| async move { read(client, limits, &u, file).await.ok().map(|s| (u, s)) }).buffered(AT_ONCE);
    let first = async {
        while let Some(a) = answers.next().await {
            if a.is_some() {
                return a;
            }
        }
        None
    };
    tokio::time::timeout(std::time::Duration::from_secs(15), first).await.ok()?
}

/// Reads the whole file again, as it was written. Nothing if it is told to stop.
pub fn of_file(path: &Path, want: &Option<Sum>, done: &AtomicU64, stop: &AtomicBool) -> std::io::Result<Option<bool>> {
    fn over<D: Digest>(path: &Path, done: &AtomicU64, stop: &AtomicBool) -> std::io::Result<Option<String>> {
        let (mut f, mut d, mut buf) = (std::fs::File::open(path)?, D::new(), vec![0; 1 << 20]);
        done.store(0, Ordering::Relaxed);
        loop {
            if stop.load(Ordering::Relaxed) {
                return Ok(None);
            }
            let n = f.read(&mut buf)?;
            if n == 0 {
                return Ok(Some(d.finalize().iter().map(|b| format!("{b:02x}")).collect()));
            }
            d.update(&buf[..n]);
            done.fetch_add(n as u64, Ordering::Relaxed);
        }
    }
    Ok(match want {
        None => Some(true),
        Some(Sum::Sha256(s)) => over::<Sha256>(path, done, stop)?.map(|x| x == *s),
        Some(Sum::Sha512(s)) => over::<Sha512>(path, done, stop)?.map(|x| x == *s),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_sum_of_a_file_in_the_lists_that_are_published() {
        let (a, b, long) = ("a".repeat(64), "b".repeat(64), "c".repeat(128));
        let is = |s: &str| Some(Sum::parse(s).unwrap());
        for (text, want) in [
            (format!("{a}  x.iso\n{b}  other.iso\n"), is(&a)),
            (format!("{a} *x.iso\r\n"), is(&a)),
            (format!("{b}  ./images/x.iso\n"), is(&b)),
            (format!("-----BEGIN PGP SIGNED MESSAGE-----\nHash: SHA256\n\n# x.iso: 5 bytes\nSHA256 (x.iso) = {a}\n"), is(&a)),
            (format!("{}\n", a.to_uppercase()), is(&a)),
            (format!("SHA512 (x.iso) = {long}\nSHA256 (x.iso) = {a}\n"), is(&a)),
            (format!("{long}  x.iso"), is(&long)),
            // Two that disagree, another file, a sum that can be forged, a page.
            (format!("{a}  x.iso\n{b}  x.iso\n"), None),
            (format!("{a}  yx.iso\n"), None),
            (format!("{a}  x.iso.torrent\n"), None),
            (format!("{}  x.iso\n", "a".repeat(32)), None),
            ("<html>x.iso</html>".into(), None),
            (String::new(), None),
        ] {
            assert_eq!(find(&text, "x.iso"), want, "{text}");
        }
        assert!(Sum::parse(&"a".repeat(40)).unwrap_err().contains("forged"));
        assert!(Sum::parse("abc").is_err() && Sum::parse(&"g".repeat(64)).is_err());
    }

    /// As they were in their servers in December of 2026.
    #[test]
    fn knows_how_fedora_and_freebsd_call_theirs() {
        for (file, list) in [
            ("Fedora-Workstation-Live-44-1.7.x86_64.iso", "Fedora-Workstation-44-1.7-x86_64-CHECKSUM"),
            ("Fedora-KDE-Desktop-Live-44-1.7.x86_64.iso", "Fedora-KDE-44-1.7-x86_64-CHECKSUM"),
            ("Fedora-Server-dvd-x86_64-44-1.7.iso", "Fedora-Server-44-1.7-x86_64-CHECKSUM"),
            ("Fedora-Everything-netinst-x86_64-44-1.7.iso", "Fedora-Everything-44-1.7-x86_64-CHECKSUM"),
            ("Fedora-Silverblue-ostree-x86_64-44-1.7.iso", "Fedora-Silverblue-44-1.7-x86_64-CHECKSUM"),
            ("Fedora-Cloud-Base-Generic-44-1.7.x86_64.qcow2", "Fedora-Cloud-44-1.7-x86_64-CHECKSUM"),
            ("Fedora-Cloud-Base-Vagrant-libvirt-44-1.7.x86_64.vagrant.libvirt.box", "Fedora-Cloud-44-1.7-x86_64-CHECKSUM"),
            ("FreeBSD-15.2-RELEASE-amd64-bootonly.iso", "CHECKSUM.SHA256-FreeBSD-15.2-RELEASE-amd64"),
            ("FreeBSD-15.2-RELEASE-amd64-mini-memstick.img.xz", "CHECKSUM.SHA256-FreeBSD-15.2-RELEASE-amd64"),
            ("FreeBSD-15.2-RELEASE-arm64-aarch64-ROCK64.img.xz", "CHECKSUM.SHA256-FreeBSD-15.2-RELEASE-arm64-aarch64-ROCK64"),
        ] {
            assert_eq!(own_names(file).first().map(String::as_str), Some(list), "{file}");
        }
        assert!(own_names("Fedora-Xfce-Live-44-1.7.x86_64.iso").contains(&"Fedora-Spins-44-1.7-x86_64-CHECKSUM".to_string()));
        for other in ["debian-13.iso", "Fedora-.iso", "Fedora-x86_64.iso", "Fedora-44-1.7.x86_64.iso", "Fedora-Live-44.x86_64.iso", "Fedora-a/../b-44-1.7.x86_64.iso", ""] {
            assert!(own_names(other).is_empty(), "{other}");
        }
    }

    #[test]
    fn the_name_is_the_one_of_the_address() {
        for (url, name) in [("https://example.com/a/x%20y.iso?token=1", "x y.iso"), ("https://example.com/a+b&c.iso", "a+b&c.iso"), ("https://example.com/", "")] {
            assert_eq!(last_part(&Url::parse(url).unwrap()), name);
        }
    }
}
