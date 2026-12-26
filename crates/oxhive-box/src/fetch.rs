//! Downloads images, in a process that owns nothing: another user, with an empty folder to write in.
//! It runs only when a person asks for it, and only talks to the server that they named. What it
//! brings is checked afterwards by whoever started it.

use crate::proto::{Pulling, Result, System, failed, refused};
use crate::reference::{Reference, is_digest, parse};
use crate::unpack::hex;
use base64::Engine;
use rustls::CertificateError;
use rustls::pki_types::ServerName;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs::OpenOptions;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{IpAddr, TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use url::Url;

pub const MAX_MANIFEST: u64 = 4 << 20;
pub const MAX_CONFIG: u64 = 8 << 20;
const MAX_LIST: u64 = 64 << 20;
pub const MAX_LAYERS: usize = 200;
const TRIES: u32 = 4;

#[derive(Serialize, Deserialize)]
pub struct Job {
    /// Nothing for the list of systems.
    pub reference: Option<String>,
    pub user: String,
    pub password: String,
    pub plain: Vec<String>,
    pub systems: String,
    pub dir: PathBuf,
    /// Those that are already here.
    pub have: Vec<String>,
    /// The most that fits.
    pub room: u64,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Said {
    Progress(Pulling),
    Systems(Vec<System>),
    /// The manifest of an image, or the only file of a system.
    Got { digest: String, name: String, system: bool },
    Failed(String),
}

fn say(s: &Said) {
    let mut o = std::io::stdout().lock();
    let _ = serde_json::to_writer(&mut o, s);
    let _ = o.write_all(b"\n").and_then(|()| o.flush());
}

/// The whole process `oxhive-box fetch`.
pub fn main() {
    let work = || -> Result<Said> {
        let mut line = String::new();
        std::io::stdin().take(1 << 20).read_to_string(&mut line)?;
        let job: Job = serde_json::from_str(&line)?;
        let web = Web::new(&job)?;
        match &job.reference {
            None => Ok(Said::Systems(web.systems()?.into_iter().map(|(_, s, _, _)| s).collect())),
            Some(r) => match parse(r)? {
                Reference::System { name, release } => web.system(&format!("system:{name}/{release}")),
                r => web.image(&r),
            },
        }
    };
    say(&work().unwrap_or_else(|e| Said::Failed(e.message)));
}

/// `amd64`, as images call it.
pub fn arch() -> &'static str {
    match std::env::consts::ARCH {
        "x86_64" => "amd64",
        "aarch64" => "arm64",
        other => other,
    }
}

struct Web<'a> {
    job: &'a Job,
    tls: Arc<rustls::ClientConfig>,
}

trait Wire: Read + Write {}
impl<T: Read + Write> Wire for T {}

struct Reply {
    status: u16,
    heads: BTreeMap<String, String>,
    body: Box<dyn BufRead>,
}

/// The pieces of a body that comes without its size.
struct Chunks<R> {
    from: R,
    left: u64,
    begun: bool,
    done: bool,
}

fn line(from: &mut impl BufRead) -> std::io::Result<String> {
    let mut l = String::new();
    from.take(16 << 10).read_line(&mut l)?;
    if l.ends_with('\n') { Ok(l.trim_end().to_string()) } else { Err(std::io::ErrorKind::UnexpectedEof.into()) }
}

impl<R: BufRead> Read for Chunks<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.left == 0 && !self.done {
            if self.begun {
                line(&mut self.from)?;
            }
            let size = line(&mut self.from)?;
            self.left = u64::from_str_radix(size.split(';').next().unwrap_or_default().trim(), 16).map_err(std::io::Error::other)?;
            (self.begun, self.done) = (true, self.left == 0);
        }
        if self.done || buf.is_empty() {
            return Ok(0);
        }
        let most = buf.len().min(self.left.try_into().unwrap_or(usize::MAX));
        let n = self.from.read(&mut buf[..most])?;
        if n == 0 {
            return Err(std::io::ErrorKind::UnexpectedEof.into());
        }
        self.left -= n as u64;
        Ok(n)
    }
}

/// The node itself and what only its own programs should reach are not image servers.
fn is_foreign(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => !(v.is_loopback() || v.is_link_local() || v.is_unspecified() || v.is_multicast() || v.is_broadcast()),
        IpAddr::V6(v) => match v.to_ipv4_mapped() {
            Some(v4) => is_foreign(v4.into()),
            None => !(v.is_loopback() || v.is_unspecified() || v.is_multicast() || v.segments()[0] & 0xffc0 == 0xfe80),
        },
    }
}

/// Whoever has a registry of their own meets these, so each one says what to do.
fn distrust(host: &str, why: &CertificateError) -> String {
    match why {
        CertificateError::UnknownIssuer => format!("The certificate of {host} is signed by somebody that this node does not know. If the server is yours, put the certificate of whoever signed it in /usr/local/share/ca-certificates, with a name that ends in .crt, run update-ca-certificates and try again"),
        CertificateError::Expired | CertificateError::ExpiredContext { .. } => format!("The certificate of {host} has expired. Renew it on that server. If it is not old, the clock of this node is wrong"),
        CertificateError::NotValidYet | CertificateError::NotValidYetContext { .. } => format!("The certificate of {host} is not valid yet: the clock of this node, or of that server, is wrong"),
        CertificateError::NotValidForName | CertificateError::NotValidForNameContext { .. } => format!("The certificate of {host} is of another name. Write the server as its certificate calls it, or give it one for {host}"),
        // Only the text tells this one apart.
        other if format!("{other:?}").contains("CaUsedAsEndEntity") => format!("The certificate of {host} is not valid for a server: it is that of an authority, which signs others. Sign one with it for {host}, and use that one on the server"),
        // The library gives the names of its types for most of them, which tell nothing to whoever reads this.
        CertificateError::Other(rustls::OtherError(e)) if e.to_string().chars().all(|c| c.is_lowercase() || " ,.'-".contains(c)) => format!("The certificate of {host} is not valid for a server: {e}"),
        CertificateError::Revoked => format!("The certificate of {host} was withdrawn by whoever signed it. Get another one for that server"),
        _ => format!("The certificate of {host} is damaged, or was not made for a server. Make another one for it, with its name, and try again"),
    }
}

impl<'a> Web<'a> {
    fn new(job: &'a Job) -> Result<Self> {
        let mut roots = rustls::RootCertStore::empty();
        roots.add_parsable_certificates(rustls_native_certs::load_native_certs().certs);
        let tls = rustls::ClientConfig::builder_with_provider(Arc::new(rustls::crypto::aws_lc_rs::default_provider()))
            .with_safe_default_protocol_versions()
            .map_err(|e| failed(e.to_string()))?
            .with_root_certificates(roots)
            .with_no_client_auth();
        Ok(Self { job, tls: Arc::new(tls) })
    }

    fn is_plain(&self, host: &str) -> bool {
        self.job.plain.iter().any(|p| p == host)
    }

    fn connect(&self, url: &Url) -> Result<Box<dyn Wire>> {
        let host = url.host_str().ok_or_else(|| failed("an address without a server"))?;
        let port = url.port_or_known_default().unwrap_or(443);
        let named = format!("{host}:{port}");
        let plain = url.scheme() == "http";
        if plain && !self.is_plain(&named) {
            return Err(refused(format!("{host} does not use encryption. Whoever manages the node can allow it with --plain-registry {named}")));
        }
        let all = (host.trim_matches(['[', ']']), port).to_socket_addrs().map_err(|_| failed(format!("Cannot find the server {host}. This node may have no internet access, or no name server")))?;
        let mut last = failed(format!("{host} is an address of this node, and not of an image server"));
        for a in all.filter(|a| is_foreign(a.ip()) || self.is_plain(&named)).take(4) {
            match TcpStream::connect_timeout(&a, Duration::from_secs(10)) {
                Ok(s) => {
                    s.set_read_timeout(Some(Duration::from_secs(60)))?;
                    s.set_write_timeout(Some(Duration::from_secs(60)))?;
                    if plain {
                        return Ok(Box::new(s));
                    }
                    let name = ServerName::try_from(host.to_string()).map_err(|_| failed("an address without a valid server"))?;
                    let c = rustls::ClientConnection::new(self.tls.clone(), name).map_err(|e| failed(e.to_string()))?;
                    return Ok(Box::new(rustls::StreamOwned::new(c, s)));
                }
                Err(e) => last = failed(format!("Cannot reach the server {host} ({e}). This node may have no internet access")),
            }
        }
        Err(last)
    }

    fn once(&self, url: &Url, heads: &[(&str, String)]) -> Result<Reply> {
        let host = &url[url::Position::BeforeHost..url::Position::AfterPort];
        let cut = |e: std::io::Error| failed(match e.get_ref().and_then(|e| e.downcast_ref()) {
            Some(rustls::Error::InvalidCertificate(why)) => distrust(host, why),
            _ => format!("The connection with {host} was cut: {e}"),
        });
        let mut s = self.connect(url)?;
        let mut ask = format!("GET {} HTTP/1.1\r\nHost: {host}\r\nUser-Agent: oxhive\r\nConnection: close\r\n", &url[url::Position::BeforePath..url::Position::AfterQuery]);
        for (k, v) in heads {
            if v.contains(['\r', '\n']) {
                return Err(refused("The name or the password have characters that cannot be used"));
            }
            ask += &format!("{k}: {v}\r\n");
        }
        s.write_all(format!("{ask}\r\n").as_bytes()).and_then(|()| s.flush()).map_err(cut)?;
        let mut s = BufReader::with_capacity(256 << 10, s);
        let first = line(&mut s).map_err(cut)?;
        let status = first.strip_prefix("HTTP/1.").and_then(|r| r.split(' ').nth(1)?.parse().ok()).ok_or_else(|| failed(format!("{host} did not answer as an image server")))?;
        let mut heads = BTreeMap::new();
        loop {
            let l = line(&mut s).map_err(cut)?;
            if l.is_empty() {
                break;
            }
            if heads.len() > 200 {
                return Err(failed(format!("{host} did not answer as an image server")));
            }
            if let Some((k, v)) = l.split_once(':') {
                heads.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
            }
        }
        let body: Box<dyn BufRead> = if heads.get("transfer-encoding").is_some_and(|t| t.eq_ignore_ascii_case("chunked")) {
            Box::new(BufReader::new(Chunks { from: s, left: 0, begun: false, done: false }))
        } else if let Some(n) = heads.get("content-length").and_then(|n| n.parse().ok()) {
            Box::new(s.take(n))
        } else {
            Box::new(s)
        };
        Ok(Reply { status, heads, body })
    }

    /// Follows where it leads, without taking the password along to another server.
    fn get(&self, url: &Url, heads: &[(&str, String)]) -> Result<Reply> {
        let (mut url, mut heads) = (url.clone(), heads.to_vec());
        for _ in 0..6 {
            let r = self.once(&url, &heads)?;
            if !matches!(r.status, 301 | 302 | 303 | 307 | 308) {
                return Ok(r);
            }
            let to = r.heads.get("location").and_then(|l| url.join(l).ok()).ok_or_else(|| failed("the server leads nowhere"))?;
            if to.scheme() != "https" && url.scheme() == "https" {
                return Err(refused("The server leads to another one without encryption"));
            }
            if to.origin() != url.origin() {
                heads.retain(|(k, _)| *k != "Authorization");
            }
            url = to;
        }
        Err(failed("the server leads from one place to another without end"))
    }

    fn whole(&self, r: Reply, most: u64) -> Result<Vec<u8>> {
        let mut out = vec![];
        r.body.take(most + 1).read_to_end(&mut out).map_err(|e| failed(format!("The download was cut: {e}")))?;
        if out.len() as u64 > most { Err(refused("The server sent more than an image can have")) } else { Ok(out) }
    }

    /// Goes on where a previous attempt was left, and gives it its name once it is whole.
    fn file(&self, url: &Url, heads: &[(&str, String)], digest: &str, size: u64, at: &mut Pulling) -> Result<()> {
        let name = digest.trim_start_matches("sha256:");
        let part = self.job.dir.join(format!("{name}.part"));
        let before = at.done;
        let mut tries = 0;
        loop {
            let mut f = OpenOptions::new().read(true).append(true).create(true).open(&part)?;
            let mut sum = Sha256::new();
            let (mut got, mut buf) = (0, vec![0; 64 << 10]);
            loop {
                let n = f.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                sum.update(&buf[..n]);
                got += n as u64;
            }
            if got > size {
                f.set_len(0)?;
                (got, sum) = (0, Sha256::new());
            }
            if got < size {
                let mut h = heads.to_vec();
                if got > 0 {
                    h.push(("Range", format!("bytes={got}-")));
                }
                let r = self.get(url, &h);
                let more = r.and_then(|r| {
                    match r.status {
                        206 if got > 0 => {}
                        200 => {
                            f.set_len(0)?;
                            (got, sum) = (0, Sha256::new());
                        }
                        s => return Err(refused(format!("The server refused part of the image (code {s})"))),
                    }
                    let (mut body, mut buf, mut told) = (r.body, vec![0; 256 << 10], 0);
                    loop {
                        let n = body.read(&mut buf).map_err(|e| failed(format!("The download was cut: {e}")))?;
                        got += n as u64;
                        if n == 0 || got > size {
                            break;
                        }
                        sum.update(&buf[..n]);
                        f.write_all(&buf[..n])?;
                        at.done = before + got;
                        if got - told > 1 << 20 {
                            told = got;
                            say(&Said::Progress(at.clone()));
                        }
                    }
                    if got < size { Err(failed("The download was cut")) } else { Ok(()) }
                });
                if let Err(e) = more {
                    tries += 1;
                    if tries >= TRIES || e.why == crate::proto::Why::Refused {
                        return Err(e);
                    }
                    std::thread::sleep(Duration::from_secs(1 << tries));
                    continue;
                }
            }
            if got != size || hex(&sum.finalize()) != name {
                let _ = std::fs::remove_file(&part);
                return Err(refused("What was downloaded is not what the image declares: its checksum is different. Nothing was kept"));
            }
            crate::image::keep(&f, &part)?;
            std::fs::rename(&part, self.job.dir.join(name))?;
            at.done = before + size;
            say(&Said::Progress(at.clone()));
            return Ok(());
        }
    }

    fn keep(&self, digest: &str, data: &[u8]) -> Result<()> {
        std::fs::write(self.job.dir.join(digest.trim_start_matches("sha256:")), data)?;
        Ok(())
    }

    // ---- Images ----

    /// What to answer to a registry that asks who we are.
    fn token(&self, ask: &str, scope: &str) -> Result<String> {
        let own = (!self.job.user.is_empty()).then(|| format!("Basic {}", base64::prelude::BASE64_STANDARD.encode(format!("{}:{}", self.job.user, self.job.password))));
        let Some(rest) = ask.strip_prefix("Bearer ") else {
            return own.ok_or_else(|| refused("That server asks for a user and a password"));
        };
        let field = |k: &str| rest.split_once(&format!("{k}=\"")).and_then(|(_, r)| r.split_once('"')).map(|(v, _)| v.to_string());
        let mut url = field("realm").and_then(|r| Url::parse(&r).ok()).ok_or_else(|| failed("the server asks for something that is not understood"))?;
        if let Some(s) = field("service") {
            url.query_pairs_mut().append_pair("service", &s);
        }
        url.query_pairs_mut().append_pair("scope", scope);
        let r = self.get(&url, &own.map(|o| ("Authorization", o)).into_iter().collect::<Vec<_>>())?;
        if r.status != 200 {
            return Err(refused(if self.job.user.is_empty() { "That image does not exist, or it asks for a user and a password" } else { "The server does not accept that user and password" }));
        }
        let v: Value = serde_json::from_slice(&self.whole(r, 1 << 20)?)?;
        let t = v["token"].as_str().or(v["access_token"].as_str()).ok_or_else(|| failed("the server did not give a permission to download"))?;
        Ok(format!("Bearer {t}"))
    }

    fn image(&self, r: &Reference) -> Result<Said> {
        let Reference::Registry { host, repository, tag, digest } = r else { unreachable!("systems go apart") };
        let server = if host == "docker.io" { "registry-1.docker.io" } else { host };
        let scheme = if self.is_plain(server) { "http" } else { "https" };
        let url = |rest: &str| Url::parse(&format!("{scheme}://{server}/v2/{repository}/{rest}")).map_err(|e| refused(e.to_string()));
        let accept = ["application/vnd.oci.image.index.v1+json", "application/vnd.oci.image.manifest.v1+json", "application/vnd.docker.distribution.manifest.list.v2+json", "application/vnd.docker.distribution.manifest.v2+json"].join(", ");
        let mut heads = vec![("Accept", accept)];
        let mut wanted = digest.clone();
        let mut at = Pulling { reference: r.to_string(), ..Default::default() };
        // An index, and then the image for this processor.
        for _ in 0..3 {
            let u = url(&format!("manifests/{}", wanted.as_ref().unwrap_or(tag)))?;
            let mut reply = self.get(&u, &heads)?;
            if reply.status == 401 && heads.len() == 1 {
                let ask = reply.heads.get("www-authenticate").cloned().unwrap_or_default();
                heads.push(("Authorization", self.token(&ask, &format!("repository:{repository}:pull"))?));
                reply = self.get(&u, &heads)?;
            }
            match reply.status {
                200 => {}
                401 | 403 => return Err(refused(format!("{server} does not let us download {r}. If it is private, give a user and a password"))),
                404 => return Err(refused(format!("{server} has no image called {r}"))),
                429 => return Err(refused(format!("{server} says that this node has downloaded too much. Try again later, or with a user of that server"))),
                s => return Err(failed(format!("{server} answered with code {s}"))),
            }
            let data = self.whole(reply, MAX_MANIFEST)?;
            let sum = format!("sha256:{}", hex(&Sha256::digest(&data)));
            if wanted.as_ref().is_some_and(|w| *w != sum) {
                return Err(refused("The server gave something else than the image that was asked for: its checksum is different"));
            }
            let v: Value = serde_json::from_slice(&data).map_err(|_| refused(format!("{server} did not give an image")))?;
            if let Some(all) = v["manifests"].as_array() {
                let fits = |m: &&Value| m["platform"]["os"] == "linux" && m["platform"]["architecture"] == arch();
                let found = all.iter().find(fits).and_then(|m| m["digest"].as_str()).filter(|d| is_digest(d));
                wanted = Some(found.ok_or_else(|| refused(format!("{r} has no version for the processor of this node ({})", arch())))?.to_string());
                continue;
            }
            let m = Manifest::read(&data)?;
            let all: Vec<&Blob> = m.layers.iter().map(|(b, _)| b).chain([&m.config]).filter(|b| !self.job.have.contains(&b.digest)).collect();
            at.total = all.iter().map(|b| b.size).sum();
            if at.total > self.job.room {
                return Err(refused(format!("The image takes {} MiB and there is no room for it on this node", at.total >> 20)));
            }
            say(&Said::Progress(at.clone()));
            for b in all {
                if !self.job.dir.join(&b.digest[7..]).exists() {
                    // Their servers do not want what the registry does.
                    let own: Vec<_> = heads.iter().filter(|(k, _)| *k == "Authorization").cloned().collect();
                    self.file(&url(&format!("blobs/{}", b.digest))?, &own, &b.digest, b.size, &mut at)?;
                }
            }
            self.keep(&sum, &data)?;
            return Ok(Said::Got { digest: sum, name: r.to_string(), system: false });
        }
        Err(refused(format!("{r} is a list of lists of images")))
    }

    // ---- Systems ----

    /// Name, what is shown, address and sum of the newest version of each.
    fn systems(&self) -> Result<Vec<(String, System, String, String)>> {
        let base = Url::parse(&self.job.systems).map_err(|e| refused(e.to_string()))?;
        let r = self.get(&base.join("streams/v1/images.json").map_err(|e| refused(e.to_string()))?, &[])?;
        if r.status != 200 {
            return Err(failed(format!("The server of the systems answered with code {}", r.status)));
        }
        let v: Value = serde_json::from_slice(&self.whole(r, MAX_LIST)?).map_err(|_| failed("The server of the systems did not give a list"))?;
        let mut out = vec![];
        for p in v["products"].as_object().into_iter().flat_map(|o| o.values()) {
            // The rest are not Linux, or do not start like the others.
            if p["arch"] != arch() || p["variant"].as_str().is_some_and(|v| v != "default") || p["os"].as_str().is_some_and(|o| ["FreeBSD", "NetBSD", "NixOS"].contains(&o)) {
                continue;
            }
            let Some(newest) = p["versions"].as_object().and_then(|o| o.iter().max_by_key(|(k, _)| k.as_str().to_string())).map(|(_, v)| v) else { continue };
            let Some(f) = newest["items"].as_object().and_then(|o| o.values().find(|f| f["ftype"] == "root.tar.xz")) else { continue };
            let (Some(os), Some(release), Some(size), Some(sum), Some(path)) = (p["os"].as_str(), p["release"].as_str(), f["size"].as_u64(), f["sha256"].as_str(), f["path"].as_str()) else { continue };
            let reference = format!("system:{}/{release}", os.to_ascii_lowercase());
            let digest = format!("sha256:{sum}");
            if parse(&reference).is_err() || !is_digest(&digest) {
                continue;
            }
            let title = p["release_title"].as_str().filter(|t| t.len() < 60).unwrap_or(release);
            out.push((reference.clone(), System { reference, title: format!("{os} {title}"), size }, path.to_string(), digest));
        }
        out.sort_by(|a, b| a.1.title.cmp(&b.1.title));
        if out.is_empty() { Err(failed("The server of the systems has none for the processor of this node")) } else { Ok(out) }
    }

    fn system(&self, reference: &str) -> Result<Said> {
        let (_, s, path, digest) = self.systems()?.into_iter().find(|(r, ..)| r == reference).ok_or_else(|| refused("That system is not in the list any more. Choose another one"))?;
        let mut at = Pulling { reference: reference.into(), done: 0, total: s.size };
        if s.size > self.job.room {
            return Err(refused(format!("The system takes {} MiB and there is no room for it on this node", s.size >> 20)));
        }
        if !self.job.have.contains(&digest) && !self.job.dir.join(&digest[7..]).exists() {
            let base = Url::parse(&self.job.systems).map_err(|e| refused(e.to_string()))?;
            self.file(&base.join(&path).map_err(|e| refused(e.to_string()))?, &[], &digest, s.size, &mut at)?;
        }
        Ok(Said::Got { digest, name: s.title, system: true })
    }
}

// ---- What an image declares ----

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Blob {
    pub digest: String,
    pub size: u64,
}

#[derive(Debug)]
pub struct Manifest {
    pub config: Blob,
    pub layers: Vec<(Blob, crate::unpack::Pack)>,
}

impl Manifest {
    pub fn read(data: &[u8]) -> Result<Self> {
        use crate::unpack::Pack;
        let v: Value = serde_json::from_slice(data).map_err(|_| refused("That is not an image"))?;
        let blob = |v: &Value, most: u64| {
            let (digest, size) = (v["digest"].as_str().filter(|d| is_digest(d)), v["size"].as_u64().filter(|s| (1..=most).contains(s)));
            digest.zip(size).map(|(d, size)| Blob { digest: d.into(), size }).ok_or_else(|| refused("The image declares a part without a valid checksum or size"))
        };
        let layers = v["layers"].as_array().ok_or_else(|| refused("That is not an image that can run: it has no layers"))?;
        if layers.len() > MAX_LAYERS {
            return Err(refused("The image has too many layers"));
        }
        let layers = layers.iter().map(|l| {
            let pack = match l["mediaType"].as_str().unwrap_or_default() {
                "application/vnd.oci.image.layer.v1.tar" | "application/vnd.docker.image.rootfs.diff.tar" => Pack::Plain,
                "application/vnd.oci.image.layer.v1.tar+gzip" | "application/vnd.docker.image.rootfs.diff.tar.gzip" => Pack::Gzip,
                "application/vnd.oci.image.layer.v1.tar+zstd" => Pack::Zstd,
                other => return Err(refused(format!("That is not an image of a container: it has parts of type {other:.80}"))),
            };
            Ok((blob(l, 64 << 30)?, pack))
        });
        Ok(Self { layers: layers.collect::<Result<_>>()?, config: blob(&v["config"], MAX_CONFIG)? })
    }
}

/// A folder of this node with nothing but what is being downloaded.
pub fn clean(dir: &Path) {
    for f in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let _ = std::fs::remove_file(f.path());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_body_in_pieces() {
        let read = |t: &str| {
            let mut out = String::new();
            Chunks { from: t.as_bytes(), left: 0, begun: false, done: false }.read_to_string(&mut out).map(|_| out)
        };
        assert_eq!(read("3\r\nabc\r\n2;x=1\r\nde\r\n0\r\n\r\n").unwrap(), "abcde");
        // A cut is not an end.
        for cut in ["3\r\nab", "3\r\nabc\r\n", "", "zz\r\n"] {
            assert!(read(cut).is_err(), "{cut:?}");
        }
    }

    #[test]
    fn the_node_is_not_an_image_server() {
        for bad in ["127.0.0.1", "169.254.169.254", "0.0.0.0", "::1", "::ffff:127.0.0.1", "fe80::1", "224.0.0.1"] {
            assert!(!is_foreign(bad.parse().unwrap()), "{bad}");
        }
        assert!(is_foreign("192.0.2.1".parse().unwrap()) && is_foreign("10.0.0.5".parse().unwrap()) && is_foreign("2001:db8::1".parse().unwrap()));
    }

    #[test]
    fn a_certificate_that_is_not_trusted_says_what_to_do() {
        let of = |e| distrust("registry.example.com", &e);
        assert!(of(CertificateError::UnknownIssuer).contains("update-ca-certificates"));
        assert!(of(CertificateError::Expired).contains("Renew it"));
        assert!(of(CertificateError::NotValidForName).contains("of another name"));
        let odd = |t: &'static str| of(CertificateError::Other(rustls::OtherError(Arc::new(std::io::Error::other(t)))));
        assert!(odd("CaUsedAsEndEntity").contains("Sign one with it") && odd("strange").ends_with("a server: strange"), "{}", odd("strange"));
        for text in [odd("UnsupportedCertVersion"), of(CertificateError::BadEncoding), of(CertificateError::BadSignature)] {
            assert!(text.contains("Make another one for it") && !text.contains("Unsupported") && !text.contains("Bad"), "{text}");
        }
        // This is how it arrives from the connection.
        let e = std::io::Error::new(std::io::ErrorKind::InvalidData, rustls::Error::InvalidCertificate(CertificateError::UnknownIssuer));
        assert!(matches!(e.get_ref().and_then(|e| e.downcast_ref()), Some(rustls::Error::InvalidCertificate(_))));
    }

    #[test]
    fn a_manifest_without_sums_is_not_an_image() {
        use serde_json::json;
        let d = format!("sha256:{}", "0".repeat(64));
        let good = json!({ "config": { "digest": d, "size": 10 }, "layers": [{ "mediaType": "application/vnd.oci.image.layer.v1.tar+gzip", "digest": d, "size": 5 }] });
        assert_eq!(Manifest::read(good.to_string().as_bytes()).unwrap().layers.len(), 1);
        for (path, value) in [("/layers/0/digest", json!("md5:1")), ("/layers/0/digest", json!("sha256:../../x")), ("/layers/0/size", json!(-1)), ("/layers/0/mediaType", json!("application/x")), ("/config/size", json!(1u64 << 40)), ("/layers", json!(null))] {
            let mut v = good.clone();
            *v.pointer_mut(path).unwrap() = value;
            assert!(Manifest::read(v.to_string().as_bytes()).is_err(), "{path}");
        }
    }
}
