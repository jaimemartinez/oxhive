//! The little that is needed of S3: signed requests to read, write, list and delete objects, with
//! retries and never above the speed that was asked for.

use crate::far::LANES;
use crate::key::hex;
use anyhow::{Context, Result, ensure};
use hmac::{Hmac, KeyInit, Mac};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::io::{self, ErrorKind, Read};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use ureq::http::{Request, Response};
use ureq::{Agent, Body, SendBody, tls};

/// For one operation with all its retries. The locks count on it.
pub(crate) const PATIENCE: Duration = Duration::from_secs(300);
const PIECE: usize = 16 << 10;
/// What was not used for this long can still be: whoever sleeps always wakes up a little late.
const SPARE: Duration = Duration::from_millis(150);
/// What the first line of an answer and its headers take, more or less.
const HEADERS: usize = 200;
/// Nothing of a repository is larger.
const MOST: u64 = 64 << 20;

/// How to reach a bucket. Kept in a file that only the server can read.
#[derive(Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Bucket {
    /// With `http` or `https`, and nothing after the port.
    pub url: String,
    pub bucket: String,
    /// Inside the bucket. Empty for all of it.
    #[serde(default)]
    pub folder: String,
    #[serde(default = "region")]
    pub region: String,
    pub key: String,
    pub secret: String,
    /// KiB each second, in each direction. None for all that there is.
    #[serde(default)]
    pub limit: Option<u32>,
    /// Certificate of the server, in PEM, if no known authority signed it.
    #[serde(default)]
    pub ca: Option<String>,
}

fn region() -> String {
    "us-east-1".into()
}

impl std::fmt::Debug for Bucket {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(&self.place())
    }
}

impl Bucket {
    /// For people, without secrets.
    pub fn place(&self) -> String {
        format!("{}/{}{}{}", self.url.trim_end_matches('/'), self.bucket, if self.folder.is_empty() { "" } else { "/" }, self.folder)
    }

    pub fn check(&self) -> Result<()> {
        let host = self.url.strip_prefix("https://").or_else(|| self.url.strip_prefix("http://")).context("the address must start with https:// or http://")?;
        ensure!(!host.is_empty() && host.bytes().all(|b| b.is_ascii_alphanumeric() || b".-:[]".contains(&b)), "the address is only the name of the server and, if needed, its port");
        let plain = |s: &str| s.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b));
        ensure!((3..=63).contains(&self.bucket.len()) && plain(&self.bucket) && !self.bucket.starts_with('.'), "that is not the name of a bucket");
        ensure!(self.folder.is_empty() || self.folder.len() <= 200 && self.folder.split('/').all(|p| !p.is_empty() && plain(p) && !p.starts_with('.')), "the folder can only have letters, digits, dots, hyphens and underscores");
        ensure!(!self.region.is_empty() && plain(&self.region), "that is not a region");
        ensure!(!self.key.is_empty() && self.key.bytes().all(|b| b.is_ascii_graphic() && !b"/,=".contains(&b)) && !self.secret.is_empty(), "the key and its secret are needed");
        ensure!(self.limit.is_none_or(|l| l >= 128), "the limit of the network cannot be under 128 KiB/s");
        Ok(())
    }
}

/// Seconds since 1970 as year, month, day and seconds of the day.
fn civil(t: u64) -> (u64, u64, u64, u64) {
    let z = t / 86400 + 719_468;
    let (era, doe) = (z / 146_097, z % 146_097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + u64::from(m <= 2), m, doy - (153 * mp + 2) / 5 + 1, t % 86400)
}

fn seconds(y: u64, m: u64, d: u64, h: u64, min: u64, s: u64) -> Option<u64> {
    if !(1970..3000).contains(&y) || !(1..=12).contains(&m) || !(1..=31).contains(&d) || h > 23 || min > 59 || s > 60 {
        return None;
    }
    let y = if m <= 2 { y - 1 } else { y };
    let (era, yoe) = (y / 400, y % 400);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let days = era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468;
    Some(days * 86400 + h * 3600 + min * 60 + s)
}

/// `20261224T101500Z`.
pub fn stamp(t: u64) -> String {
    let (y, m, d, s) = civil(t);
    format!("{y:04}{m:02}{d:02}T{:02}{:02}{:02}Z", s / 3600, s / 60 % 60, s % 60)
}

/// Of `stamp`, and of `2026-12-24T10:15:00.000Z`.
pub fn unstamp(s: &str) -> Option<u64> {
    let digits: Vec<u64> = s.split('.').next()?.bytes().filter(u8::is_ascii_digit).map(|b| u64::from(b - b'0')).collect();
    let n = |r: std::ops::Range<usize>| digits[r].iter().fold(0, |a, d| a * 10 + d);
    if digits.len() != 14 { None } else { seconds(n(0..4), n(4..6), n(6..8), n(8..10), n(10..12), n(12..14)) }
}

/// `Thu, 24 Dec 2026 10:15:00 GMT`.
fn date(s: &str) -> Option<u64> {
    const MONTHS: &str = "JanFebMarAprMayJunJulAugSepOctNovDec";
    let mut p = s.split_once(", ")?.1.split(' ');
    let (d, m, y, t) = (p.next()?.parse().ok()?, MONTHS.find(p.next()?)? as u64 / 3 + 1, p.next()?.parse().ok()?, p.next()?);
    let mut t = t.split(':').map(|n| n.parse().ok());
    seconds(y, m, d, t.next()??, t.next()??, t.next()??)
}

fn encode(s: &str, slash: bool) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~".contains(&b) || b == b'/' && slash { out.push(b.into()) } else { out.push_str(&format!("%{b:02X}")) }
    }
    out
}

fn mac(key: &[u8], text: &str) -> Vec<u8> {
    let mut m = Hmac::<Sha256>::new_from_slice(key).expect("any length");
    m.update(text.as_bytes());
    m.finalize().into_bytes().to_vec()
}

pub fn sha256(b: &[u8]) -> String {
    hex(&Sha256::digest(b))
}

fn base64(b: &[u8]) -> String {
    const ALL: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let three = |c: &[u8]| {
        let n = c.iter().chain(&[0; 2]).take(3).fold(0u32, |a, b| a << 8 | u32::from(*b));
        (0..4usize).map(|i| if i <= c.len() { ALL[(n >> (18 - 6 * i) & 63) as usize].into() } else { '=' }).collect::<String>()
    };
    b.chunks(3).map(three).collect()
}

/// The query, in the order and form in which it is signed.
pub fn query(pairs: &[(&str, &str)]) -> String {
    let mut all: Vec<String> = pairs.iter().map(|(k, v)| format!("{}={}", encode(k, false), encode(v, false))).collect();
    all.sort();
    all.join("&")
}

/// What is signed of a request.
pub struct Signed<'a> {
    pub method: &'a str,
    pub path: &'a str,
    pub query: &'a str,
    /// In order.
    pub headers: &'a [(String, String)],
    /// Of the body.
    pub hash: &'a str,
}

/// The signature of a request, the same for who asks and for who answers.
pub fn sign(secret: &str, region: &str, stamp: &str, request: &Signed) -> String {
    let Signed { method, path, query, headers, hash } = request;
    let lines: String = headers.iter().map(|(k, v)| format!("{k}:{}\n", v.trim())).collect();
    let names: Vec<&str> = headers.iter().map(|h| h.0.as_str()).collect();
    let request = format!("{method}\n{path}\n{query}\n{lines}\n{}\n{hash}", names.join(";"));
    let day = &stamp[..8];
    let text = format!("AWS4-HMAC-SHA256\n{stamp}\n{day}/{region}/s3/aws4_request\n{}", sha256(request.as_bytes()));
    let key = [region, "s3", "aws4_request"].iter().fold(mac(format!("AWS4{secret}").as_bytes(), day), |k, part| mac(&k, part));
    hex(&mac(&key, &text))
}

/// Shares a speed among all the threads that ask.
struct Tap {
    speed: AtomicU64,
    /// When the next byte may go.
    next: Mutex<Instant>,
}

impl Tap {
    fn take(&self, bytes: usize) {
        let speed = self.speed.load(Ordering::Relaxed);
        if speed == 0 {
            return;
        }
        let wait = {
            let mut next = self.next.lock().unwrap();
            let now = Instant::now();
            let start = (*next).max(now.checked_sub(SPARE).unwrap_or(now));
            *next = start + Duration::from_secs_f64(bytes as f64 / speed as f64);
            start.saturating_duration_since(now)
        };
        std::thread::sleep(wait);
    }
}

struct Slow<'a, R>(R, &'a Tap);

impl<R: Read> Read for Slow<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let most = buf.len().min(PIECE);
        let n = self.0.read(&mut buf[..most])?;
        self.1.take(n);
        Ok(n)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Object {
    /// Without the folder of the repository.
    pub name: String,
    pub size: u64,
    /// By the clock of the server.
    pub modified: u64,
}

pub(crate) struct S3 {
    pub bucket: Bucket,
    agent: Agent,
    up: Tap,
    down: Tap,
}

struct Answer {
    status: u16,
    body: Vec<u8>,
    /// By the clock of the server.
    now: Option<u64>,
}

fn between<'a>(s: &'a str, tag: &str) -> Option<&'a str> {
    let at = s.find(&format!("<{tag}>"))? + tag.len() + 2;
    Some(&s[at..at + s[at..].find(&format!("</{tag}>"))?])
}

impl S3 {
    pub fn new(bucket: Bucket) -> Result<Self> {
        bucket.check()?;
        let mut tls = tls::TlsConfig::builder();
        if let Some(pem) = &bucket.ca {
            let certs = tls::parse_pem(pem.as_bytes()).filter_map(|p| match p { Ok(tls::PemItem::Certificate(c)) => Some(c), _ => None }).collect::<Vec<_>>();
            ensure!(!certs.is_empty(), "the certificate of the server is not in PEM");
            tls = tls.root_certs(tls::RootCerts::from(certs));
        }
        let agent = Agent::config_builder()
            .http_status_as_error(false)
            .max_redirects(0)
            .timeout_connect(Some(Duration::from_secs(20)))
            .max_idle_connections(LANES)
            .max_idle_connections_per_host(LANES)
            .user_agent("oxhive")
            .tls_config(tls.build())
            .build()
            .into();
        let speed = u64::from(bucket.limit.unwrap_or(0)) << 10;
        let tap = || Tap { speed: speed.into(), next: Mutex::new(Instant::now()) };
        Ok(Self { bucket, agent, up: tap(), down: tap() })
    }

    fn once(&self, method: &str, path: &str, query: &str, new: bool, body: &[u8], (left, asks): (Duration, bool)) -> Result<Answer, ureq::Error> {
        let b = &self.bucket;
        let host = b.url.split_once("://").map_or("", |u| u.1);
        let (at, hash) = (stamp(SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())), sha256(body));
        let mut headers = vec![("host".to_string(), host.to_string())];
        if new {
            headers.push(("if-none-match".into(), "*".into()));
        }
        if method == "PUT" {
            // A bucket that keeps what is written for a time does not take anything without it.
            headers.push(("x-amz-checksum-sha256".into(), base64(&Sha256::digest(body))));
        }
        headers.extend([("x-amz-content-sha256".into(), hash.clone()), ("x-amz-date".into(), at.clone())]);
        let signed = sign(&b.secret, &b.region, &at, &Signed { method, path, query, headers: &headers, hash: &hash });
        let names: Vec<&str> = headers.iter().map(|h| h.0.as_str()).collect();
        let auth = format!("AWS4-HMAC-SHA256 Credential={}/{}/{}/s3/aws4_request, SignedHeaders={}, Signature={signed}", b.key, &at[..8], b.region, names.join(";"));
        let url = format!("{}{path}{}{query}", b.url, if query.is_empty() { "" } else { "?" });
        // With small chunks it is a good part of what goes.
        self.up.take(url.len() + auth.len() + headers.iter().map(|(k, v)| k.len() + v.len() + 4).sum::<usize>() + 80);
        let mut req = Request::builder().method(method).uri(url).header("authorization", auth);
        for (k, v) in &headers[1..] {
            req = req.header(k, v);
        }
        let mut res: Response<Body> = if method == "PUT" {
            let mut slow = Slow(body, &self.up);
            if asks {
                req = req.header("expect", "100-continue");
            }
            let req = req.header("content-length", body.len()).body(SendBody::from_reader(&mut slow))?;
            self.agent.run(self.agent.configure_request(req).timeout_global(Some(left)).build())?
        } else {
            self.agent.run(self.agent.configure_request(req.body(SendBody::none())?).timeout_global(Some(left)).build())?
        };
        let now = res.headers().get("date").and_then(|d| date(d.to_str().ok()?));
        let mut out = vec![];
        self.down.take(HEADERS);
        if method != "HEAD" {
            Slow(res.body_mut().with_config().limit(MOST).reader(), &self.down).read_to_end(&mut out).map_err(ureq::Error::Io)?;
        }
        Ok(Answer { status: res.status().as_u16(), body: out, now })
    }

    /// Until there is an answer that means something, or the patience ends.
    fn ask(&self, method: &str, name: &str, query: &str, new: bool, body: &[u8]) -> io::Result<Answer> {
        let folder = &self.bucket.folder;
        let mut path = format!("/{}", self.bucket.bucket);
        if !name.is_empty() {
            path += &format!("{}{folder}/{}", if folder.is_empty() { "" } else { "/" }, encode(name, true));
        }
        let start = Instant::now();
        let mut pause = Duration::from_millis(400);
        let (mut asks, mut tries, mut failing) = (false, 0, None);
        loop {
            let left = PATIENCE.saturating_sub(start.elapsed());
            let why = match self.once(method, &path, query, new, body, (left.max(Duration::from_secs(1)), asks)) {
                Ok(a) if a.status < 300 => return Ok(a),
                Ok(a) => {
                    let text = String::from_utf8_lossy(&a.body).into_owned();
                    let code = between(&text, "Code").unwrap_or("").to_string();
                    let say = |what: &str| format!("{what} ({}{}{code})", a.status, if code.is_empty() { "" } else { " " });
                    match (a.status, code.as_str()) {
                        (404, "NoSuchBucket") => return Err(io::Error::other(format!("there is no bucket {}", self.bucket.bucket))),
                        // Some storages look for the one that must not be there, and complain.
                        (404, _) if new => return Err(io::Error::new(ErrorKind::Unsupported, say("the storage cannot write only what is not there"))),
                        (404, _) => return Err(io::Error::new(ErrorKind::NotFound, "it is not there")),
                        (412, _) => return Err(ErrorKind::AlreadyExists.into()),
                        (_, "RequestTimeTooSkewed") => return Err(io::Error::other("the clock of this node and that of the storage are too far apart")),
                        (_, "RequestTimeout" | "SlowDown" | "BadDigest" | "XAmzContentSHA256Mismatch") | (408 | 409 | 429 | 500..=599, _) if a.status != 501 && a.status != 507 => say("the storage does not answer well"),
                        (507, _) => return Err(io::Error::new(ErrorKind::StorageFull, "there is no space left in the storage")),
                        (401 | 403, _) => return Err(io::Error::new(ErrorKind::PermissionDenied, say("the storage refuses it with this key"))),
                        (501, _) => return Err(io::Error::new(ErrorKind::Unsupported, say("the storage does not know how to do it"))),
                        _ => return Err(io::Error::other(say("the storage refuses it"))),
                    }
                }
                Err(e) => {
                    // Perhaps it answered without waiting for the whole body and hung up, and that
                    // answer was lost. From now on it is asked before the body is sent.
                    asks = true;
                    format!("the storage cannot be reached: {e}")
                }
            };
            // From the first failure: on a slow line, what fails may have been going well for longer.
            tries += 1;
            let failing = failing.get_or_insert_with(Instant::now).elapsed();
            if start.elapsed() + pause > PATIENCE || tries >= 3 && failing + pause > self.give_up() {
                return Err(io::Error::new(ErrorKind::TimedOut, why));
            }
            std::thread::sleep(pause);
            pause = (pause * 2).min(Duration::from_secs(15));
        }
    }

    fn give_up(&self) -> Duration {
        if cfg!(test) { Duration::from_secs(4) } else { Duration::from_secs(45) }
    }

    pub fn get(&self, name: &str) -> io::Result<Vec<u8>> {
        self.ask("GET", name, "", false, &[]).map(|a| a.body)
    }

    pub fn has(&self, name: &str) -> io::Result<bool> {
        match self.ask("HEAD", name, "", false, &[]) {
            Ok(_) => Ok(true),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(false),
            Err(e) => Err(e),
        }
    }

    /// When it was, by the clock of the server.
    pub fn put(&self, name: &str, data: &[u8]) -> io::Result<u64> {
        self.ask("PUT", name, "", false, data).map(|a| a.now.unwrap_or(0))
    }

    /// Unless there is one already, whatever it has.
    pub fn add(&self, name: &str, data: &[u8]) -> io::Result<u64> {
        match self.ask("PUT", name, "", true, data) {
            Ok(a) => Ok(a.now.unwrap_or(0)),
            Err(e) if e.kind() == ErrorKind::AlreadyExists => Ok(u64::MAX),
            Err(e) if e.kind() == ErrorKind::Unsupported => self.put(name, data),
            Err(e) => Err(e),
        }
    }

    /// Never in the place of another: false if there is one, unless it is this same one, which
    /// arrived although the answer did not.
    pub fn put_new(&self, name: &str, data: &[u8]) -> io::Result<bool> {
        // Some storages ignore the condition without a word, and would replace it.
        if self.has(name)? {
            return Ok(self.get(name)? == data);
        }
        match self.ask("PUT", name, "", true, data) {
            Ok(_) => Ok(true),
            Err(e) if e.kind() == ErrorKind::AlreadyExists => Ok(self.get(name)? == data),
            // The random part of the name is what is left.
            Err(e) if e.kind() == ErrorKind::Unsupported => self.put(name, data).map(|_| true),
            Err(e) => Err(e),
        }
    }

    pub fn delete(&self, name: &str) -> io::Result<()> {
        self.ask("DELETE", name, "", false, &[]).map(|_| ())
    }

    /// Everything whose name starts like that, and the time in the server.
    pub fn list(&self, prefix: &str) -> io::Result<(Vec<Object>, u64)> {
        let folder = if self.bucket.folder.is_empty() { String::new() } else { format!("{}/", self.bucket.folder) };
        let (mut all, mut token, full) = (vec![], None::<String>, format!("{folder}{prefix}"));
        loop {
            let mut pairs = vec![("list-type", "2"), ("prefix", &*full)];
            if let Some(t) = &token {
                pairs.push(("continuation-token", t));
            }
            let a = self.ask("GET", "", &query(&pairs), false, &[])?;
            let bad = || io::Error::other("the storage answers something strange");
            let text = String::from_utf8(a.body).map_err(|_| bad())?;
            // Half a list would be taken for things that are missing.
            if !text.trim_end().ends_with("</ListBucketResult>") {
                return Err(bad());
            }
            for part in text.split("<Contents>").skip(1) {
                let get = |tag| between(part, tag).ok_or_else(bad);
                let name = get("Key")?.strip_prefix(&folder).ok_or_else(bad)?.to_string();
                all.push(Object { name, size: get("Size")?.parse().map_err(|_| bad())?, modified: unstamp(get("LastModified")?).ok_or_else(bad)? });
            }
            if between(&text, "IsTruncated") != Some("true") {
                return Ok((all, a.now.ok_or_else(|| io::Error::other("the storage does not say what time it is"))?));
            }
            token = Some(between(&text, "NextContinuationToken").ok_or_else(bad)?.replace("&amp;", "&").replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\""));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::net::{TcpListener, TcpStream};

    /// What a storage does with a request once it has its headers.
    #[derive(Clone, Copy, PartialEq)]
    enum Does {
        /// Takes it all, says yes and waits for the next one.
        Takes,
        /// Hangs up after so many milliseconds, without reading the body.
        HangsUp(u64),
        /// Says no without reading the body, and hangs up. The answer only arrives if nobody is
        /// sending: otherwise the system throws it away with what was not read.
        Refuses,
    }

    /// One for each request, and the last one for all the others. Counts them.
    fn storage(does: &'static [Does]) -> (S3, std::sync::Arc<AtomicU64>) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", l.local_addr().unwrap());
        let count = std::sync::Arc::new(AtomicU64::new(0));
        let n = count.clone();
        std::thread::spawn(move || {
            for c in l.incoming() {
                let n = n.clone();
                std::thread::spawn(move || while attend(c.as_ref().unwrap(), does, &n).is_some() {});
            }
        });
        let bucket = Bucket { url, bucket: "copies".into(), folder: "node".into(), region: "us-east-1".into(), key: "k".into(), secret: "s".into(), limit: None, ca: None };
        (S3::new(bucket).unwrap(), count)
    }

    fn attend(mut c: &TcpStream, does: &[Does], n: &AtomicU64) -> Option<()> {
        let (mut head, mut one) = (vec![], [0]);
        while !head.ends_with(b"\r\n\r\n") {
            c.read_exact(&mut one).ok()?;
            head.push(one[0]);
        }
        let head = String::from_utf8(head).unwrap().to_lowercase();
        let asks = head.contains("expect: 100-continue");
        match does[(n.fetch_add(1, Ordering::SeqCst) as usize).min(does.len() - 1)] {
            Does::Takes => {
                if asks {
                    c.write_all(b"HTTP/1.1 100 Continue\r\n\r\n").ok()?;
                }
                let size = head.split("content-length: ").nth(1)?.split("\r\n").next()?.parse().ok()?;
                c.read_exact(&mut vec![0; size]).ok()?;
                c.write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 0\r\n\r\n").ok()
            }
            Does::HangsUp(after) => {
                std::thread::sleep(Duration::from_millis(after));
                None
            }
            Does::Refuses => {
                if asks {
                    let _ = c.write_all(b"HTTP/1.1 403 Forbidden\r\ncontent-length: 40\r\nconnection: close\r\n\r\n<Error><Code>AccessDenied</Code></Error>");
                }
                None
            }
        }
    }

    #[test]
    fn a_connection_that_is_cut_is_only_another_try() {
        // The second one goes through the connection of the first, which hangs up just then.
        let (s, n) = storage(&[Does::Takes, Does::HangsUp(0), Does::HangsUp(0), Does::Takes]);
        let data = vec![7; 1 << 20];
        s.put("a", &data).unwrap();
        s.put("b", &data).unwrap();
        assert_eq!(n.load(Ordering::SeqCst), 4);
    }

    /// Nothing had failed until then, so its time to give up had not begun.
    #[test]
    fn one_that_is_cut_after_a_long_time_is_tried_again() {
        let (s, _) = storage(&[Does::HangsUp(5000), Does::HangsUp(0), Does::Takes]);
        assert!(s.give_up() < Duration::from_secs(5));
        s.put("a", &vec![7; 1 << 20]).unwrap();
    }

    #[test]
    fn an_answer_that_does_not_wait_for_the_body_is_heard() {
        let (s, n) = storage(&[Does::Refuses]);
        let e = s.put("a", &vec![7; 8 << 20]).unwrap_err();
        assert!(e.kind() == ErrorKind::PermissionDenied && e.to_string().contains("403 AccessDenied"), "{e}");
        assert_eq!(n.load(Ordering::SeqCst), 2, "the second time");
    }

    #[test]
    fn dates_go_and_come_back() {
        for t in [0, 951_782_400, 1_709_164_799, 1_798_110_900, 4_102_444_799] {
            assert_eq!(unstamp(&stamp(t)), Some(t));
        }
        assert_eq!(stamp(1_440_938_160), "20150830T123600Z");
        assert_eq!((unstamp("2015-08-30T12:36:00.000Z"), date("Sun, 30 Aug 2015 12:36:00 GMT")), (Some(1_440_938_160), Some(1_440_938_160)));
        assert!(unstamp("2015-13-30T12:36:00Z").is_none() && unstamp("x").is_none() && date("yesterday").is_none());
    }

    #[test]
    fn base64_like_everybody() {
        for (a, b) in [("", ""), ("f", "Zg=="), ("fo", "Zm8="), ("foo", "Zm9v"), ("foobar", "Zm9vYmFy")] {
            assert_eq!(base64(a.as_bytes()), b);
        }
        assert_eq!(base64(&[0xfb, 0xff, 0xfe]), "+//+");
    }

    /// The example of the documentation of Amazon, "GET Bucket (List Objects)".
    #[test]
    fn signs_like_amazon_says() {
        let empty = sha256(b"");
        let h: Vec<(String, String)> = [("host", "examplebucket.s3.amazonaws.com"), ("x-amz-content-sha256", &empty), ("x-amz-date", "20130524T000000Z")].map(|(k, v)| (k.into(), v.into())).into();
        let s = sign("wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY", "us-east-1", "20130524T000000Z", &Signed { method: "GET", path: "/", query: &query(&[("prefix", "J"), ("max-keys", "2")]), headers: &h, hash: &empty });
        assert_eq!(s, "34b48302e7b5fa45bde8084f4b7868a86f0a534bc59db6670ed5711ef69dc6f7");
    }

    #[test]
    fn what_is_not_a_bucket_is_refused() {
        let good = Bucket { url: "https://s3.example.com:9000".into(), bucket: "copies".into(), folder: "node-1/a".into(), region: region(), key: "K".into(), secret: "S".into(), limit: None, ca: None };
        good.check().unwrap();
        for bad in [Bucket { url: "ftp://x".into(), ..good.clone() }, Bucket { url: "http://x/y".into(), ..good.clone() }, Bucket { url: "http://a@b".into(), ..good.clone() }, Bucket { bucket: "a/b".into(), ..good.clone() }, Bucket { folder: "../x".into(), ..good.clone() }, Bucket { folder: "a//b".into(), ..good.clone() }, Bucket { secret: String::new(), ..good.clone() }, Bucket { limit: Some(1), ..good.clone() }] {
            assert!(bad.check().is_err(), "{bad:?}");
        }
        assert!(!format!("{good:?}").contains('S'), "the secret is not told");
    }
}
