//! The little that is needed of S3: signed requests to read, write, list and delete objects, with
//! retries and never above the speed that was asked for.

use crate::far::LANES;
use crate::term::LONGEST_LOCK;
use crate::key::hex;
use anyhow::{Context, Result, ensure};
use hmac::{Hmac, KeyInit, Mac};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::io::{self, ErrorKind, Read};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use ureq::http::{Request, Response};
use ureq::{Agent, Body, SendBody, tls};

/// For one operation with all its retries. The locks count on it.
pub(crate) const PATIENCE: Duration = Duration::from_secs(300);
/// For whoever is asked before the body is sent, which gets it then anyway: some never answer this.
const BEFORE_BODY: Duration = Duration::from_secs(1);
/// The same if it is lost that time too. One that is busy takes a while to refuse it, and what is sent without
/// waiting makes its answer be lost.
const BUSY: Duration = Duration::from_secs(if cfg!(test) { 4 } else { 10 });
/// So many of those in a row for nothing, and there are no more: a line that always fails would add one to each
/// chunk. Until it answers one, those of one second are left.
const VAIN: u64 = 12;
const PIECE: usize = 16 << 10;
/// What was not used for this long can still be: whoever sleeps always wakes up a little late.
const SPARE: Duration = Duration::from_millis(150);
/// What the first line of an answer and its headers take, more or less.
const HEADERS: usize = 200;
/// Nothing of a repository is larger.
const MOST: u64 = 64 << 20;
/// Pages of a list without any name, which a storage may give while it looks for more.
const EMPTY_PAGES: usize = 50;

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
    /// KiB each second of what is sent there. None for all that there is.
    #[serde(default)]
    pub limit: Option<u32>,
    /// The same for what is read from there, as when a machine is restored. A program of an earlier
    /// version refuses a file that has it, so it is never written here but in `beside`.
    #[serde(default, skip_serializing)]
    pub limit_back: Option<u32>,
    /// Certificate of the server, in PEM, if no known authority signed it.
    #[serde(default)]
    pub ca: Option<String>,
    /// Days during which the storage lets nobody delete what is added. Beside, for the same reason as `limit_back`.
    #[serde(default, skip_serializing)]
    pub lock_days: Option<u32>,
}

fn region() -> String {
    "us-east-1".into()
}

impl std::fmt::Debug for Bucket {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(&self.place())
    }
}

/// What is written beside the file of the bucket, and may be lost without losing the place.
#[derive(Default, Serialize, Deserialize)]
struct Beside {
    #[serde(default)]
    limit_back: Option<u32>,
    #[serde(default)]
    lock_days: Option<u32>,
}

impl Bucket {
    pub fn beside(at: &Path) -> PathBuf {
        at.with_extension("beside.json")
    }

    /// From its file, and what is beside it.
    pub fn read(at: &Path) -> Result<Self> {
        let mut b: Self = serde_json::from_slice(&std::fs::read(at)?).with_context(|| format!("{} does not say where a repository is", at.display()))?;
        match std::fs::read(Self::beside(at)) {
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            // Without knowing it, copies that nobody should delete would go as any other.
            f => {
                let own: Beside = serde_json::from_slice(&f?).with_context(|| format!("{} is damaged: choose the place of the second copy again", Self::beside(at).display()))?;
                (b.limit_back, b.lock_days) = (own.limit_back, own.lock_days);
            }
        }
        Ok(b)
    }

    /// Before the file of the bucket itself.
    pub fn write_beside(&self, at: &Path) -> Result<()> {
        let file = Self::beside(at);
        if self.limit_back.is_none() && self.lock_days.is_none() && !file.exists() {
            return Ok(());
        }
        let new = file.with_extension("new");
        std::fs::write(&new, serde_json::to_vec(&Beside { limit_back: self.limit_back, lock_days: self.lock_days })?)?;
        Ok(std::fs::rename(new, file)?)
    }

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
        ensure!(self.lock_days.is_none_or(|d| (0..=LONGEST_LOCK).contains(&d)), "copies can be kept from being deleted for 1 to {LONGEST_LOCK} days");
        ensure!([self.limit, self.limit_back].into_iter().flatten().all(|l| l >= 128), "the limit of the network cannot be under 128 KiB/s");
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
    if digits.len() < 14 { None } else { seconds(n(0..4), n(4..6), n(6..8), n(8..10), n(10..12), n(12..14)) }
}

/// `2026-12-24T10:15:00Z`, as the dates of the locks go.
pub fn iso(t: u64) -> String {
    let s = stamp(t);
    format!("{}-{}-{}T{}:{}:{}Z", &s[..4], &s[4..6], &s[6..8], &s[9..11], &s[11..13], &s[13..15])
}

/// The same, of milliseconds: `2026-12-24T10:15:00.000Z`.
pub fn iso_ms(t: u64) -> String {
    iso(t / 1000).replace('Z', &format!(".{:03}Z", t % 1000))
}

/// As `date` reads it.
pub fn http_date(t: u64) -> String {
    let (y, m, d, s) = civil(t);
    let day = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"][(t / 86400 % 7) as usize];
    let m = (m as usize - 1) * 3;
    format!("{day}, {d:02} {} {y:04} {:02}:{:02}:{:02} GMT", &MONTHS[m..m + 3], s / 3600, s / 60 % 60, s % 60)
}

const MONTHS: &str = "JanFebMarAprMayJunJulAugSepOctNovDec";

/// `Thu, 24 Dec 2026 10:15:00 GMT`.
fn date(s: &str) -> Option<u64> {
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

/// Remembers when it was first read.
struct Seen<R>(R, Option<Instant>);

impl<R: Read> Read for Seen<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.1.get_or_insert_with(Instant::now);
        self.0.read(buf)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Object {
    /// Without the folder of the repository.
    pub name: String,
    pub size: u64,
    /// By the clock of the server.
    pub modified: u64,
    /// In a server of ours, that it was left without a lock.
    pub loose: bool,
}

pub(crate) struct S3 {
    pub bucket: Bucket,
    agent: Agent,
    up: Tap,
    down: Tap,
    /// It cannot write only what is not there. Asking each time would cost a try and a pause for each chunk.
    plain: AtomicBool,
    /// Long waits in a row that nobody answered.
    vain: AtomicU64,
    /// How many seconds the clock of the storage is ahead of this one.
    ahead: AtomicI64,
    /// It keeps all that a name has had, and what is deleted here has to stop taking space there.
    purges: bool,
}

#[derive(Default)]
pub(crate) struct Answer {
    status: u16,
    pub body: Vec<u8>,
    /// By the clock of the server.
    pub now: Option<u64>,
    /// Until when nobody can delete it, if the storage says that nobody can.
    pub until: Option<u64>,
    /// Which one of those with that name it is, where they are all kept.
    pub version: Option<String>,
    /// It is `oxhive-far` who answers.
    pub ours: bool,
    /// Bytes that still fit there, if it is ours.
    pub room: Option<u64>,
}

/// What a request says besides its name and its contents.
#[derive(Clone, Copy, Default)]
pub(crate) struct Also {
    /// Unless there is one already.
    pub new: bool,
    /// Nobody can delete it until then.
    pub until: Option<u64>,
    /// Asks to go over the weaker kind of lock, the one that some keys can go over.
    pub bypass: bool,
    /// In a server of ours, that this one is not to be kept from being deleted.
    pub loose: bool,
}

impl Also {
    pub fn until(until: Option<u64>) -> Self {
        Self { until, ..Self::default() }
    }

    fn headers(&self) -> Vec<(String, String)> {
        let mut all = vec![];
        if self.bypass {
            all.push(("x-amz-bypass-governance-retention".into(), "true".into()));
        }
        if let Some(t) = self.until {
            all.push(("x-amz-object-lock-mode".into(), MODE.into()));
            all.push(("x-amz-object-lock-retain-until-date".into(), iso(t)));
        }
        if self.loose {
            all.push(("x-oxhive-loose".into(), "1".into()));
        }
        all
    }
}

/// The kind of lock that not even the owner of the account takes away.
const MODE: &str = "COMPLIANCE";

/// One of those that a name has had, where the storage keeps them.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Version {
    pub name: String,
    pub id: String,
    pub size: u64,
    /// Milliseconds, by the clock of the storage.
    pub at: u64,
    /// It only says that the name was deleted then.
    pub gone: bool,
    latest: bool,
}

/// Of the end of a date, the milliseconds.
fn milliseconds(s: &str) -> Option<u64> {
    let part = s.split_once('.').map_or("", |p| p.1);
    let part: String = part.chars().take_while(char::is_ascii_digit).chain("000".chars()).take(3).collect();
    Some(unstamp(s)? * 1000 + part.parse::<u64>().ok()?)
}

fn between<'a>(s: &'a str, tag: &str) -> Option<&'a str> {
    let at = s.find(&format!("<{tag}>"))? + tag.len() + 2;
    Some(&s[at..at + s[at..].find(&format!("</{tag}>"))?])
}

/// If its certificate is what fails, what to do about it: waiting cures none of these. Only the text of
/// the error tells them apart, and `said` is how the library tells it to a person.
fn distrust(error: &str, said: &str, given: bool) -> Option<String> {
    if !error.contains("InvalidCertificate") {
        return None;
    }
    let is = |names: &[&str]| names.iter().any(|n| error.contains(n));
    let why = if is(&["CaUsedAsEndEntity"]) {
        "the certificate of the storage is that of an authority, which signs others, and not one for a server. Make another one with the extension basicConstraints=CA:FALSE, or sign one with it, and use that one in the storage"
    } else if is(&["NotValidForName"]) {
        "the certificate of the storage is of another name. Write the address with the name that its certificate has, or give it one for this address"
    } else if is(&["Expired"]) {
        "the certificate of the storage has expired. If it is not old, the clock of this node is wrong"
    } else if is(&["NotValidYet"]) {
        "the certificate of the storage is not valid yet: the clock of this node, or of the storage, is wrong"
    } else if is(&["UnknownIssuer", "BadSignature"]) && given {
        // The second is one made again with the same name.
        "the certificate of the storage is not signed by the one that was given as its own. If the storage has a new one, paste it in \"Certificate of its own\""
    } else if is(&["UnknownIssuer"]) {
        "the certificate of the storage is signed by somebody that this node does not know. If the storage is yours, paste the certificate of whoever signed it in \"Certificate of its own\""
    } else {
        // Also what the library may add some day: with its own words it can be looked for.
        return Some(format!("the certificate of the storage is damaged, or was not made for a server ({said})"));
    };
    Some(why.into())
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
        let tap = |limit: Option<u32>| Tap { speed: (u64::from(limit.unwrap_or(0)) << 10).into(), next: Mutex::new(Instant::now()) };
        let (up, down) = (tap(bucket.limit), tap(bucket.limit_back));
        let purges = bucket.lock_days.is_some();
        Ok(Self { bucket, agent, up, down, plain: AtomicBool::new(false), vain: AtomicU64::new(0), ahead: AtomicI64::new(0), purges })
    }

    /// The time there, more or less.
    pub fn now(&self) -> u64 {
        SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs()).saturating_add_signed(self.ahead.load(Ordering::Relaxed))
    }

    fn once(&self, method: &str, path: &str, query: &str, also: Also, body: &[u8], (left, asks): (Duration, Option<Duration>)) -> Result<Answer, ureq::Error> {
        let b = &self.bucket;
        let host = b.url.split_once("://").map_or("", |u| u.1);
        let (at, hash) = (stamp(SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())), sha256(body));
        let mut headers = vec![("host".to_string(), host.to_string())];
        if also.new {
            headers.push(("if-none-match".into(), "*".into()));
        }
        if method == "PUT" {
            // A bucket that keeps what is written for a time does not take anything without it.
            headers.push(("x-amz-checksum-sha256".into(), base64(&Sha256::digest(body))));
        }
        headers.extend([("x-amz-content-sha256".into(), hash.clone()), ("x-amz-date".into(), at.clone())]);
        headers.extend(also.headers());
        headers.sort();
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
            let (begun, mut slow) = (Instant::now(), Seen(Slow(body, &self.up), None));
            if asks.is_some() {
                req = req.header("expect", "100-continue");
            }
            let req = req.header("content-length", body.len()).body(SendBody::from_reader(&mut slow))?;
            let res = self.agent.run(self.agent.configure_request(req).timeout_global(Some(left)).timeout_await_100(asks).build());
            match (asks, slow.1) {
                (Some(wait), Some(at)) if at - begun >= wait => _ = self.vain.fetch_add(u64::from(wait == BUSY), Ordering::Relaxed),
                // It said yes, or no without the body.
                (Some(_), Some(_)) => self.vain.store(0, Ordering::Relaxed),
                (Some(_), None) if res.is_ok() => self.vain.store(0, Ordering::Relaxed),
                _ => {}
            }
            res?
        } else {
            self.agent.run(self.agent.configure_request(req.body(SendBody::none())?).timeout_global(Some(left)).build())?
        };
        let said = |name: &str| res.headers().get(name).and_then(|v| v.to_str().ok()).map(str::to_string);
        let now = said("date").and_then(|d| date(&d));
        if let Some(there) = now {
            let here = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
            self.ahead.store(there as i64 - here as i64, Ordering::Relaxed);
        }
        let until = said("x-amz-object-lock-mode").filter(|m| m == MODE).and_then(|_| unstamp(&said("x-amz-object-lock-retain-until-date")?));
        let (version, ours) = (said("x-amz-version-id"), said("server").as_deref() == Some("oxhive-far"));
        let room = said("x-oxhive-room").and_then(|r| r.parse().ok());
        let mut out = vec![];
        self.down.take(HEADERS);
        if method != "HEAD" {
            Slow(res.body_mut().with_config().limit(MOST).reader(), &self.down).read_to_end(&mut out).map_err(ureq::Error::Io)?;
        }
        Ok(Answer { status: res.status().as_u16(), body: out, now, until, version, ours, room })
    }

    fn ask(&self, method: &str, name: &str, query: &str, new: bool, body: &[u8]) -> io::Result<Answer> {
        self.insist(method, name, query, Also { new, ..Default::default() }, body, &mut 0)
    }

    /// Until there is an answer that means something, or the patience ends. `again`: how many times more.
    fn insist(&self, method: &str, name: &str, query: &str, also: Also, body: &[u8], again: &mut u32) -> io::Result<Answer> {
        let folder = &self.bucket.folder;
        let mut path = format!("/{}", self.bucket.bucket);
        if !name.is_empty() {
            path += &format!("{}{folder}/{}", if folder.is_empty() { "" } else { "/" }, encode(name, true));
        }
        let new = also.new;
        let start = Instant::now();
        let mut pause = Duration::from_millis(400);
        let (mut lost, mut tries, mut failing) = (0, 0, None);
        loop {
            let left = PATIENCE.saturating_sub(start.elapsed());
            let asks = match lost {
                0 => None,
                1 => Some(BEFORE_BODY),
                _ if self.vain.load(Ordering::Relaxed) >= VAIN => Some(BEFORE_BODY),
                _ => Some(BUSY),
            };
            let why = match self.once(method, &path, query, also, body, (left.max(Duration::from_secs(1)), asks)) {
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
                        // How some say that it is locked.
                        (400, _) if method == "DELETE" => return Err(io::Error::new(ErrorKind::PermissionDenied, say("the storage refuses it"))),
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
                    if let Some(why) = distrust(&format!("{e:?}"), &e.to_string(), self.bucket.ca.is_some()) {
                        return Err(io::Error::other(why));
                    }
                    // Perhaps it answered without waiting for the whole body and hung up, and that
                    // answer was lost. From now on it is asked before the body is sent.
                    lost += 1;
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
            *again += 1;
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
        self.replace(name, data, Also::default(), &mut 0)
    }

    /// The same, for whoever counts the times that it is sent again.
    pub fn replace(&self, name: &str, data: &[u8], also: Also, again: &mut u32) -> io::Result<u64> {
        self.insist("PUT", name, "", also, data, again).map(|a| a.now.unwrap_or(0))
    }

    /// Unless there is one already, whatever it has.
    pub fn add(&self, name: &str, data: &[u8], also: Also, again: &mut u32) -> io::Result<u64> {
        if self.plain.load(Ordering::Relaxed) {
            return self.replace(name, data, also, again);
        }
        match self.insist("PUT", name, "", Also { new: true, ..also }, data, again) {
            Ok(a) => Ok(a.now.unwrap_or(0)),
            Err(e) if e.kind() == ErrorKind::AlreadyExists => Ok(u64::MAX),
            Err(e) if e.kind() == ErrorKind::Unsupported => {
                self.plain.store(true, Ordering::Relaxed);
                self.replace(name, data, also, again)
            }
            Err(e) => Err(e),
        }
    }

    /// Never in the place of another: false if there is one, unless it is this same one, which
    /// arrived although the answer did not.
    pub fn put_new(&self, name: &str, data: &[u8], also: Also) -> io::Result<bool> {
        // Some storages ignore the condition without a word, and would replace it.
        if self.has(name)? {
            return Ok(self.get(name)? == data);
        }
        match self.insist("PUT", name, "", Also { new: true, ..also }, data, &mut 0) {
            Ok(_) => Ok(true),
            Err(e) if e.kind() == ErrorKind::AlreadyExists => Ok(self.get(name)? == data),
            // The random part of the name is what is left.
            Err(e) if e.kind() == ErrorKind::Unsupported => self.replace(name, data, also, &mut 0).map(|_| true),
            Err(e) => Err(e),
        }
    }

    /// Where all that a name had is kept, all of it: otherwise it would only be covered, and go on taking space. If the
    /// key may not do that, it is covered.
    pub fn delete(&self, name: &str) -> io::Result<()> {
        if self.purges {
            match self.purge(name) {
                Err(e) if e.kind() == ErrorKind::PermissionDenied => {
                    if let Some(until) = self.look(name, None).ok().and_then(|a| a.until).filter(|t| *t > self.now()) {
                        return Err(io::Error::new(ErrorKind::PermissionDenied, format!("the storage lets nobody delete it until {}", iso(until))));
                    }
                }
                done => return done,
            }
        }
        self.cover(name)
    }

    /// As any other program deletes: where all is kept, it goes on being there below.
    pub fn cover(&self, name: &str) -> io::Result<()> {
        self.ask("DELETE", name, "", false, &[]).map(|_| ())
    }

    fn purge(&self, name: &str) -> io::Result<()> {
        self.versions(name)?.iter().filter(|v| v.name == name).try_for_each(|v| self.delete_version(name, &v.id, false))
    }

    pub fn delete_version(&self, name: &str, id: &str, bypass: bool) -> io::Result<()> {
        self.insist("DELETE", name, &query(&[("versionId", id)]), Also { bypass, ..Default::default() }, &[], &mut 0).map(|_| ())
    }

    pub fn get_version(&self, name: &str, id: &str) -> io::Result<Vec<u8>> {
        self.ask("GET", name, &query(&[("versionId", id)]), false, &[]).map(|a| a.body)
    }

    /// With what the storage says of it.
    pub fn fetch(&self, name: &str) -> io::Result<Answer> {
        self.ask("GET", name, "", false, &[])
    }

    /// What the storage says of it, without its contents.
    pub fn look(&self, name: &str, version: Option<&str>) -> io::Result<Answer> {
        self.ask("HEAD", name, &version.map_or(String::new(), |id| query(&[("versionId", id)])), false, &[])
    }

    /// The same as `replace`, with all that the storage says.
    pub fn put_told(&self, name: &str, data: &[u8], also: Also) -> io::Result<Answer> {
        self.insist("PUT", name, "", also, data, &mut 0)
    }

    /// Nobody can delete it until then. It can only be put off.
    pub fn retain(&self, name: &str, version: Option<&str>, until: u64, mode: Option<&str>) -> io::Result<()> {
        let mut pairs = vec![("retention", "")];
        pairs.extend(version.map(|id| ("versionId", id)));
        let body = format!("<Retention xmlns=\"http://s3.amazonaws.com/doc/2006-03-01/\"><Mode>{}</Mode><RetainUntilDate>{}</RetainUntilDate></Retention>", mode.unwrap_or(MODE), iso(until));
        self.ask("PUT", name, &query(&pairs), false, body.as_bytes()).map(|_| ())
    }

    /// If it is a server of ours, for how many days it lets nobody delete what arrives, 0 for none, and what still fits.
    pub fn ours(&self) -> io::Result<Option<(u32, Option<u64>)>> {
        match self.ask("GET", "", &query(&[("object-lock", "")]), false, &[]) {
            Ok(a) if a.ours => Ok(Some((between(&String::from_utf8_lossy(&a.body), "Days").and_then(|d| d.parse().ok()).unwrap_or(0), a.room))),
            // Any other, and one of ours of an earlier version. That it does not say it is no failure.
            Err(e) if e.kind() == ErrorKind::TimedOut => Err(e),
            _ => Ok(None),
        }
    }

    /// All that the names that start like that have had: of each name, the newest first.
    pub fn versions(&self, prefix: &str) -> io::Result<Vec<Version>> {
        let folder = if self.bucket.folder.is_empty() { String::new() } else { format!("{}/", self.bucket.folder) };
        let (mut all, mut from, full) = (Vec::<Version>::new(), None::<(String, String)>, format!("{folder}{prefix}"));
        let mut empty = 0;
        loop {
            let mut pairs = vec![("versions", ""), ("prefix", &*full)];
            if let Some((key, id)) = &from {
                pairs.extend([("key-marker", &**key), ("version-id-marker", &**id)].into_iter().filter(|p| !p.1.is_empty()));
            }
            let a = self.ask("GET", "", &query(&pairs), false, &[])?;
            let bad = || io::Error::other("the storage answers something strange about what it keeps");
            let text = String::from_utf8(a.body).map_err(|_| bad())?;
            if !text.trim_end().ends_with("</ListVersionsResult>") {
                return Err(bad());
            }
            let begins = all.len();
            for part in text.replace("<DeleteMarker>", "<Version><Gone/>").split("<Version>").skip(1) {
                let get = |tag| between(part, tag).ok_or_else(bad);
                let gone = part.starts_with("<Gone/>");
                all.push(Version {
                    name: get("Key")?.strip_prefix(&folder).ok_or_else(bad)?.into(),
                    id: get("VersionId")?.into(),
                    size: if gone { 0 } else { get("Size")?.parse().map_err(|_| bad())? },
                    at: milliseconds(get("LastModified")?).ok_or_else(bad)?,
                    gone,
                    latest: get("IsLatest")? == "true",
                });
            }
            if between(&text, "IsTruncated") != Some("true") {
                break;
            }
            let next = |tag| between(&text, tag).unwrap_or("").replace("&amp;", "&");
            let next = (next("NextKeyMarker"), next("NextVersionIdMarker"));
            empty += usize::from(begins == all.len());
            if next.0.is_empty() || from.as_ref() == Some(&next) || empty > EMPTY_PAGES {
                return Err(bad());
            }
            from = Some(next);
        }
        // Some say first those that are there and then those that were deleted.
        all.sort_by(|a, b| a.name.cmp(&b.name).then(b.latest.cmp(&a.latest)).then(b.at.cmp(&a.at)));
        Ok(all)
    }

    /// Everything whose name starts like that, and the time in the server.
    pub fn list(&self, prefix: &str) -> io::Result<(Vec<Object>, u64)> {
        let folder = if self.bucket.folder.is_empty() { String::new() } else { format!("{}/", self.bucket.folder) };
        let (mut all, mut token, full) = (Vec::<Object>::new(), None::<String>, format!("{folder}{prefix}"));
        // Where the last page began, and how many had nothing.
        let (mut page, mut empty) = (0, 0);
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
            let begins = all.len();
            for part in text.split("<Contents>").skip(1) {
                let get = |tag| between(part, tag).ok_or_else(bad);
                let name = get("Key")?.strip_prefix(&folder).ok_or_else(bad)?.to_string();
                all.push(Object { name, size: get("Size")?.parse().map_err(|_| bad())?, modified: unstamp(get("LastModified")?).ok_or_else(bad)?, loose: between(part, "Loose").is_some() });
            }
            if between(&text, "IsTruncated") != Some("true") {
                return Ok((all, a.now.ok_or_else(|| io::Error::other("the storage does not say what time it is"))?));
            }
            // One that says for ever that there is more would never end.
            empty += usize::from(begins == all.len());
            if empty > EMPTY_PAGES || begins > 0 && all.get(begins).is_some_and(|o| o.name == all[page].name) {
                return Err(bad());
            }
            if begins < all.len() {
                page = begins;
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
        /// The same, but busy: it takes so many milliseconds to say it.
        RefusesLate(u64),
        /// As a storage that cannot write only what is not there: says so without reading the body.
        KnowsNoConditions,
        /// Hangs up on who does not ask, and to who asks says nothing until it has the body.
        Mute,
        /// Says that there is more, always after the same page.
        Lists(Option<&'static str>),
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
        let bucket = Bucket { url, bucket: "copies".into(), folder: "node".into(), region: "us-east-1".into(), key: "k".into(), secret: "s".into(), limit: None, limit_back: None, ca: None, lock_days: None };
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
        let what = match does[(n.fetch_add(1, Ordering::SeqCst) as usize).min(does.len() - 1)] {
            Does::KnowsNoConditions if !head.contains("if-none-match") => Does::Takes,
            other => other,
        };
        match what {
            Does::Mute if !asks => None,
            Does::Takes | Does::Mute => {
                if asks && what == Does::Takes {
                    c.write_all(b"HTTP/1.1 100 Continue\r\n\r\n").ok()?;
                }
                let size = head.split("content-length: ").nth(1)?.split("\r\n").next()?.parse().ok()?;
                c.read_exact(&mut vec![0; size]).ok()?;
                c.write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 0\r\n\r\n").ok()
            }
            Does::Lists(names) => {
                let one = names.map(|n| format!("<Contents><Key>node/{n}</Key><Size>1</Size><LastModified>2026-01-01T00:00:00.000Z</LastModified></Contents>")).unwrap_or_default();
                let body = format!("<ListBucketResult><IsTruncated>true</IsTruncated><NextContinuationToken>t</NextContinuationToken>{one}</ListBucketResult>");
                c.write_all(format!("HTTP/1.1 200 OK\r\ndate: Thu, 01 Jan 2026 00:00:00 GMT\r\ncontent-length: {}\r\n\r\n{body}", body.len()).as_bytes()).ok()
            }
            Does::HangsUp(after) => {
                std::thread::sleep(Duration::from_millis(after));
                None
            }
            Does::KnowsNoConditions => {
                if asks {
                    let _ = c.write_all(b"HTTP/1.1 404 Not Found\r\ncontent-length: 37\r\nconnection: close\r\n\r\n<Error><Code>NoSuchKey</Code></Error>");
                }
                None
            }
            Does::Refuses | Does::RefusesLate(_) => {
                if let Does::RefusesLate(ms) = what {
                    std::thread::sleep(Duration::from_millis(ms));
                }
                if asks {
                    let _ = c.write_all(b"HTTP/1.1 403 Forbidden\r\ncontent-length: 40\r\nconnection: close\r\n\r\n<Error><Code>AccessDenied</Code></Error>");
                }
                None
            }
        }
    }

    #[test]
    fn a_list_that_does_not_advance_ends() {
        for (does, most) in [(&[Does::Lists(None)], EMPTY_PAGES + 1), (&[Does::Lists(Some("a"))], 2)] {
            let (s, n) = storage(does);
            assert!(s.list("").unwrap_err().to_string().contains("strange"));
            assert_eq!(n.load(Ordering::SeqCst), most as u64);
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

    /// Whoever sends the body without having heard anything loses the answer, every time.
    #[test]
    fn an_answer_that_takes_long_is_waited_for() {
        let (s, n) = storage(&[Does::RefusesLate(2500)]);
        let e = s.put("a", &vec![7; 8 << 20]).unwrap_err();
        assert!(e.kind() == ErrorKind::PermissionDenied && e.to_string().contains("403 AccessDenied"), "{e}");
        assert_eq!(n.load(Ordering::SeqCst), 3, "the third time");
    }

    /// All that go at once, and none of them waits as for a busy one.
    #[test]
    fn a_storage_that_never_says_whether_it_wants_it_takes_little_more() {
        let (s, n) = storage(&[Does::Mute]);
        let took: Vec<_> = std::thread::scope(|t| {
            let all: Vec<_> = (0..LANES).map(|i| { let s = &s; t.spawn(move || {
                let (begun, mut again) = (Instant::now(), 0);
                s.add(&i.to_string(), &[7; 64 << 10], Also::default(), &mut again).unwrap();
                (begun.elapsed(), again)
            }) }).collect();
            all.into_iter().map(|t| t.join().unwrap()).collect()
        });
        assert!(took.iter().all(|(t, again)| *t >= BEFORE_BODY && *t < BUSY && *again == 1), "{took:?}");
        assert_eq!((n.load(Ordering::SeqCst) as usize, s.vain.load(Ordering::Relaxed)), (LANES * 2, 0));
    }

    /// It never said whether it wanted anything, and even so it is heard when it refuses something, late.
    #[test]
    fn a_late_no_is_heard_after_much_silence() {
        let (s, n) = storage(&[Does::HangsUp(0), Does::Mute, Does::RefusesLate(2500)]);
        s.put("a", &vec![7; 1 << 20]).unwrap();
        let e = s.put("b", &vec![7; 8 << 20]).unwrap_err();
        assert!(e.kind() == ErrorKind::PermissionDenied && n.load(Ordering::SeqCst) == 2 + 3, "{e}");
    }

    #[test]
    fn long_waits_for_nothing_have_an_end() {
        let (s, _) = storage(&[Does::HangsUp(0), Does::HangsUp(0), Does::Mute, Does::HangsUp(0), Does::HangsUp(0), Does::Mute, Does::HangsUp(0), Does::Takes]);
        let took = |vain| { s.vain.store(vain, Ordering::Relaxed); let t = Instant::now(); s.put("a", &vec![7; 1 << 20]).unwrap(); t.elapsed() };
        assert!(took(VAIN - 1) >= BUSY);
        assert_eq!(s.vain.load(Ordering::Relaxed), VAIN);
        assert!(took(VAIN) < BUSY);
        assert_eq!(s.vain.load(Ordering::Relaxed), VAIN);
        took(VAIN);
        assert_eq!(s.vain.load(Ordering::Relaxed), 0, "it answers");
    }

    #[test]
    fn what_a_storage_does_not_know_is_asked_once() {
        let (s, n) = storage(&[Does::KnowsNoConditions]);
        for name in ["a", "b", "c"] {
            s.add(name, &vec![7; 8 << 20], Also::default(), &mut 0).unwrap();
        }
        assert_eq!(n.load(Ordering::SeqCst), 2 + 3);
    }

    #[test]
    fn dates_go_and_come_back() {
        for t in [0, 951_782_400, 1_709_164_799, 1_798_110_900, 4_102_444_799] {
            assert_eq!(unstamp(&stamp(t)), Some(t));
        }
        assert_eq!(stamp(1_440_938_160), "20150830T123600Z");
        assert_eq!((unstamp("2015-08-30T12:36:00.000Z"), date("Sun, 30 Aug 2015 12:36:00 GMT")), (Some(1_440_938_160), Some(1_440_938_160)));
        for t in [0, 951_782_400, 1_798_110_900] {
            assert_eq!((unstamp(&iso(t)), date(&http_date(t))), (Some(t), Some(t)));
        }
        assert_eq!(http_date(1_440_938_160), "Sun, 30 Aug 2015 12:36:00 GMT");
        assert_eq!((milliseconds("2015-08-30T12:36:00.25Z"), milliseconds("2015-08-30T12:36:00Z")), (Some(1_440_938_160_250), Some(1_440_938_160_000)));
        assert!(unstamp("2015-13-30T12:36:00Z").is_none() && unstamp("x").is_none() && date("yesterday").is_none());
    }

    #[test]
    fn what_is_wrong_with_a_certificate_says_what_to_do() {
        let of = |e: &str, given| distrust(&format!("Rustls(InvalidCertificate({e}))"), "in its words", given).unwrap();
        assert!(of("UnknownIssuer", false).contains("Certificate of its own") && of("UnknownIssuer", true).contains("was given"));
        assert!(of("BadSignature", true).contains("a new one") && of("BadSignature", false).contains("damaged"));
        assert!(of("Other(OtherError(CaUsedAsEndEntity))", true).contains("CA:FALSE"));
        assert!(of("NotValidForNameContext { expected: x }", true).contains("another name") && of("ExpiredContext { time: 1 }", true).contains("expired"));
        assert!(of("SomethingNew", true).ends_with("(in its words)"));
        assert_eq!(distrust("Io(Os { code: 111, kind: ConnectionRefused })", "refused", false), None);
    }

    #[test]
    fn base64_like_everybody() {
        for (a, b) in [("", ""), ("f", "Zg=="), ("fo", "Zm8="), ("foo", "Zm9v"), ("foobar", "Zm9vYmFy")] {
            assert_eq!(base64(a.as_bytes()), b);
        }
        assert_eq!(base64(&[0xfb, 0xff, 0xfe]), "+//+");
    }

    #[test]
    fn the_speed_back_is_apart_and_an_earlier_version_reads_the_rest() {
        let dir = std::env::temp_dir().join(format!("oxhive-beside-{}", hex(&crate::key::random::<6>().unwrap())));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("place.json");
        let b = Bucket { url: "https://s3.example.com".into(), bucket: "copies".into(), folder: "node".into(), region: region(), key: "K".into(), secret: "S".into(), limit: Some(512), limit_back: Some(256), ca: None, lock_days: None };
        let save = |b: &Bucket| {
            b.write_beside(&file).unwrap();
            std::fs::write(&file, serde_json::to_vec(b).unwrap()).unwrap();
        };
        save(&b);
        assert!(!std::fs::read_to_string(&file).unwrap().contains("limit_back"), "an earlier version would refuse the whole file");
        assert!(Bucket::read(&file).unwrap() == b);
        let speeds = |b: Bucket| { let s = S3::new(b).unwrap(); [&s.up, &s.down].map(|t| t.speed.load(Ordering::Relaxed) >> 10) };
        assert_eq!(speeds(Bucket::read(&file).unwrap()), [512, 256]);
        // Damaged, it is not known whether what goes there had to be locked. And whoever writes it by hand has it in one file.
        std::fs::write(Bucket::beside(&file), b"{").unwrap();
        assert!(Bucket::read(&file).unwrap_err().to_string().contains("choose the place"));
        save(&Bucket { lock_days: Some(30), ..b.clone() });
        assert_eq!(Bucket::read(&file).unwrap().lock_days, Some(30));
        assert!(!std::fs::read_to_string(&file).unwrap().contains("lock_days"));
        save(&Bucket { limit_back: None, ..b.clone() });
        assert_eq!(speeds(Bucket::read(&file).unwrap()), [512, 0]);
        std::fs::remove_file(Bucket::beside(&file)).unwrap();
        let mut by_hand = serde_json::to_value(&b).unwrap();
        by_hand["limit_back"] = 300.into();
        std::fs::write(&file, by_hand.to_string()).unwrap();
        assert_eq!(speeds(Bucket::read(&file).unwrap()), [512, 300]);
        std::fs::remove_dir_all(dir).unwrap();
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
        let good = Bucket { url: "https://s3.example.com:9000".into(), bucket: "copies".into(), folder: "node-1/a".into(), region: region(), key: "K".into(), secret: "S".into(), limit: None, limit_back: None, ca: None, lock_days: None };
        good.check().unwrap();
        for bad in [Bucket { url: "ftp://x".into(), ..good.clone() }, Bucket { url: "http://x/y".into(), ..good.clone() }, Bucket { url: "http://a@b".into(), ..good.clone() }, Bucket { bucket: "a/b".into(), ..good.clone() }, Bucket { folder: "../x".into(), ..good.clone() }, Bucket { folder: "a//b".into(), ..good.clone() }, Bucket { secret: String::new(), ..good.clone() }, Bucket { limit: Some(1), ..good.clone() }, Bucket { limit_back: Some(127), ..good.clone() }] {
            assert!(bad.check().is_err(), "{bad:?}");
        }
        assert!(!format!("{good:?}").contains('S'), "the secret is not told");
    }
}
