//! Keeps the backups of other servers. It speaks the part of S3 that a repository needs, so the
//! servers do the same with this as with any storage, and each key may have the right to add
//! without that of deleting. What arrives is encrypted: here nobody can read it.

#[cfg(not(test))]
#[macro_use]
#[path = "../../oxhive-supervisor/src/shared/say.rs"]
mod say;

mod keys;
mod locks;
mod shelf;
pub mod tls;

pub use keys::{Address, Key, Keys, May, code};
pub use locks::Promise;
pub use shelf::Shelf;

use axum::body::{Body, to_bytes};
use axum::extract::{Request, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use oxhive_backup::s3::{Signed, query as signed_query, http_date, iso, sha256, sign, unstamp};
use shelf::{NOW, Refusal};
use std::cell::Cell;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// The largest object that a repository has is a little over 1 MiB. There is some room.
const MOST: usize = 65 << 20;
const PAGE: usize = 1000;
const PART: u64 = 256 << 10;
const TURNS: u32 = 128;
/// What S3 allows between the two clocks.
const SKEW: u64 = 15 * 60;
/// That what is sent need not be locked.
const LOOSE: &str = "x-oxhive-loose";

pub struct Far {
    pub keys: Keys,
    /// Of `PART` each, for the memory: a small chunk does not wait behind the large ones.
    pub turns: tokio::sync::Semaphore,
    ticks: AtomicU64,
}

impl Far {
    pub fn new(keys: Keys) -> Arc<Self> {
        let far = Self { keys, turns: tokio::sync::Semaphore::new(TURNS as usize), ticks: AtomicU64::new(0) };
        // First the clock: what is locked needs it.
        far.tick();
        if let Err(e) = far.keys.tidy() {
            eprintln!("What was left halfway could not be deleted: {e:#}");
        }
        Arc::new(far)
    }

    pub(crate) fn tick(&self) {
        // Once a day.
        if self.ticks.fetch_add(1, Ordering::Relaxed) % 288 == 287
            && let Err(e) = self.keys.tidy()
        {
            eprintln!("What nobody needs any more could not be deleted: {e:#}");
        }
        if let Err(e) = self.keys.tick() {
            eprintln!("Error: the clock of what is locked could not be kept: {e:#}");
        }
    }
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

struct Failure(StatusCode, &'static str);

impl IntoResponse for Failure {
    fn into_response(self) -> Response {
        (self.0, [(header::CONTENT_TYPE, "application/xml")], format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?><Error><Code>{}</Code></Error>", self.1)).into_response()
    }
}

const DENIED: Failure = Failure(StatusCode::FORBIDDEN, "AccessDenied");
const BAD: Failure = Failure(StatusCode::BAD_REQUEST, "InvalidRequest");

impl From<Refusal> for Failure {
    fn from(r: Refusal) -> Self {
        match r {
            Refusal::Missing => Failure(StatusCode::NOT_FOUND, "NoSuchKey"),
            Refusal::Exists => Failure(StatusCode::PRECONDITION_FAILED, "PreconditionFailed"),
            Refusal::Denied => DENIED,
            Refusal::Name => Failure(StatusCode::BAD_REQUEST, "InvalidArgument"),
            Refusal::Full => Failure(StatusCode::INSUFFICIENT_STORAGE, "InsufficientStorage"),
            Refusal::Io(e) => {
                eprintln!("Error: {e}");
                Failure(StatusCode::INTERNAL_SERVER_ERROR, "InternalError")
            }
        }
    }
}

/// Without `%`, or nothing if it is not text.
fn decode(s: &str) -> Option<String> {
    let mut out = vec![];
    let mut b = s.bytes();
    while let Some(c) = b.next() {
        out.push(if c == b'%' { u8::from_str_radix(std::str::from_utf8(&[b.next()?, b.next()?]).ok()?, 16).ok()? } else { c });
    }
    String::from_utf8(out).ok()
}

/// Takes the same time whatever they are.
fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0, |d, (x, y)| d | (x ^ y)) == 0
}

fn header<'a>(h: &'a HeaderMap, name: &str) -> Option<&'a str> {
    h.get(name)?.to_str().ok()
}

/// Whose key signed the request, and the hash that the body must have.
fn signer(far: &Far, method: &Method, path: &str, query: &[(String, String)], h: &HeaderMap) -> Result<(Key, String), Failure> {
    let unknown = Cell::new(false);
    let find = || {
        let (mut credential, mut names, mut signature) = (None, None, None);
        for part in header(h, "authorization")?.strip_prefix("AWS4-HMAC-SHA256 ")?.split(',') {
            let (k, v) = part.trim().split_once('=')?;
            *match k { "Credential" => &mut credential, "SignedHeaders" => &mut names, "Signature" => &mut signature, _ => return None } = Some(v);
        }
        let c: Vec<&str> = credential?.split('/').collect();
        let [key, day, region, "s3", "aws4_request"] = c[..] else { return None };
        let (at, hash) = (header(h, "x-amz-date")?, header(h, "x-amz-content-sha256")?);
        let names: Vec<&str> = names?.split(';').collect();
        // Everything that changes the meaning has to be signed.
        let must = ["host", "x-amz-content-sha256", "x-amz-date"];
        if !must.iter().all(|m| names.contains(m)) || ["if-none-match", LOOSE].iter().any(|n| h.contains_key(*n) && !names.contains(n)) || !at.starts_with(day) || day.len() != 8 {
            return None;
        }
        let headers = names.iter().map(|n| Some((n.to_string(), header(h, n)?.to_string()))).collect::<Option<Vec<_>>>()?;
        let k = far.keys.find(key).inspect_err(|_| unknown.set(true)).ok()??;
        let pairs: Vec<(&str, &str)> = query.iter().map(|(k, v)| (&**k, &**v)).collect();
        let good = sign(&k.secret, region, at, &Signed { method: method.as_str(), path, query: &signed_query(&pairs), headers: &headers, hash });
        same(&good, signature?).then(|| (k, hash.to_string(), unstamp(at)))
    };
    let found = find();
    if unknown.get() {
        // With "bad key", a copy that is well set up would stop for a reason that is not true.
        return Err(Failure(StatusCode::SERVICE_UNAVAILABLE, "ServiceUnavailable"));
    }
    let (key, hash, at) = found.ok_or(Failure(StatusCode::FORBIDDEN, "SignatureDoesNotMatch"))?;
    if at.is_none_or(|t| t.abs_diff(now()) > SKEW) {
        return Err(Failure(StatusCode::FORBIDDEN, "RequestTimeTooSkewed"));
    }
    Ok((key, hash))
}

async fn work<T: Send + 'static>(f: impl FnOnce() -> Result<T, Refusal> + Send + 'static) -> Result<T, Failure> {
    Ok(tokio::task::spawn_blocking(f).await.map_err(|_| Failure(StatusCode::INTERNAL_SERVER_ERROR, "InternalError"))??)
}

async fn answer(far: &Far, req: Request) -> Result<Response, Failure> {
    let (parts, body) = req.into_parts();
    let path = parts.uri.path().to_string();
    let query: Vec<(String, String)> = parts.uri.query().unwrap_or("").split('&').filter(|p| !p.is_empty())
        .map(|p| { let (k, v) = p.split_once('=').unwrap_or((p, "")); Some((decode(k)?, decode(v)?)) }).collect::<Option<_>>().ok_or(BAD)?;
    // Before anything is read: without a key nobody takes our memory.
    let (key, hash) = signer(far, &parts.method, &path, &query, &parts.headers)?;
    // One that does not say how much it brings counts as a whole chunk.
    let size: u64 = header(&parts.headers, "content-length").map_or(1 << 20, |l| l.parse().unwrap_or(1 << 20));
    let turns = if parts.method == Method::PUT { size.div_ceil(PART).clamp(1, u64::from(TURNS)) as u32 } else { 1 };
    let _turn = far.turns.acquire_many(turns).await.map_err(|_| BAD)?;
    let body = tokio::time::timeout(Duration::from_secs(300), to_bytes(body, MOST)).await.map_err(|_| Failure(StatusCode::REQUEST_TIMEOUT, "RequestTimeout"))?.map_err(|_| BAD)?;
    if sha256(&body) != hash {
        return Err(Failure(StatusCode::BAD_REQUEST, "XAmzContentSHA256Mismatch"));
    }
    let path = decode(&path).ok_or(BAD)?;
    let (bucket, name) = path.trim_start_matches('/').split_once('/').unwrap_or((path.trim_start_matches('/'), ""));
    if bucket != key.bucket {
        return Err(DENIED);
    }
    let shelf = far.keys.shelf(&key).map_err(|e| {
        eprintln!("Error: {e:#}");
        Failure(StatusCode::SERVICE_UNAVAILABLE, "ServiceUnavailable")
    })?;
    let name = name.to_string();
    let get = |k: &str| query.iter().find(|q| q.0 == k).map(|q| q.1.clone());
    let ok = |s: StatusCode| s.into_response();
    // As a storage says it, for whoever asks.
    let dated = |mut res: Response, until: Option<u64>| {
        if let Some(t) = until {
            res.headers_mut().insert("x-amz-object-lock-mode", HeaderValue::from_static("COMPLIANCE"));
            res.headers_mut().insert("x-amz-object-lock-retain-until-date", iso(t).parse().expect("only digits"));
        }
        res
    };
    let xml = |s: String| ([(header::CONTENT_TYPE, "application/xml")], s).into_response();
    match parts.method {
        Method::GET if name.is_empty() && get("object-lock").is_some() => {
            let days = shelf.promise.as_ref().map_or(0, Promise::days);
            let room = work(move || shelf.room()).await?;
            let mut res = xml(format!("<ObjectLockConfiguration><Days>{days}</Days></ObjectLockConfiguration>"));
            res.headers_mut().insert("x-oxhive-room", room.into());
            Ok(res)
        }
        Method::GET if name.is_empty() && get("versions").is_some() => {
            let (prefix, after) = (get("prefix").unwrap_or_default(), get("key-marker"));
            let (found, more) = work(move || shelf.versions(&prefix, after.as_deref(), PAGE)).await?;
            let mut out = format!("<ListVersionsResult><IsTruncated>{more}</IsTruncated>");
            if more && let Some((last, _)) = found.last() {
                out += &format!("<NextKeyMarker>{}</NextKeyMarker>", last.name);
            }
            for (f, id) in found {
                let latest = id == NOW;
                out += &format!("<Version><Key>{}</Key><VersionId>{id}</VersionId><IsLatest>{latest}</IsLatest><LastModified>{}</LastModified><Size>{}</Size></Version>", f.name, iso(f.modified), f.size);
            }
            Ok(xml(out + "</ListVersionsResult>"))
        }
        Method::GET if name.is_empty() => {
            if get("list-type").as_deref() != Some("2") {
                return Err(Failure(StatusCode::NOT_IMPLEMENTED, "NotImplemented"));
            }
            let (prefix, after) = (get("prefix").unwrap_or_default(), get("continuation-token"));
            let (found, more) = work(move || shelf.list(&prefix, after.as_deref(), PAGE)).await?;
            let mut out = format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?><ListBucketResult><IsTruncated>{more}</IsTruncated>");
            if more && let Some(last) = found.last() {
                out += &format!("<NextContinuationToken>{}</NextContinuationToken>", last.name);
            }
            // The names only have characters that mean nothing in XML.
            for f in found {
                let loose = if f.loose { "<Loose>true</Loose>" } else { "" };
                out += &format!("<Contents><Key>{}</Key><LastModified>{}</LastModified><Size>{}</Size>{loose}</Contents>", f.name, iso(f.modified), f.size);
            }
            Ok(xml(out + "</ListBucketResult>"))
        }
        Method::GET => {
            let id = get("versionId");
            let (data, until) = work(move || match id.filter(|id| id != NOW) {
                Some(id) => Ok((shelf.before(&name, &id)?, None)),
                None => Ok((shelf.read(&name)?, shelf.date(&name)?)),
            }).await?;
            Ok(dated(Body::from(data).into_response(), until))
        }
        Method::HEAD => {
            let until = work(move || { shelf.has(&name)?; shelf.until(&name) }).await?;
            Ok(dated(ok(StatusCode::OK), until))
        }
        // That would be to change only one of those that a name had, or its time.
        Method::PUT | Method::DELETE if ["versionId", "retention"].iter().any(|k| get(k).is_some()) => Err(DENIED),
        Method::PUT => {
            let new = parts.headers.contains_key("if-none-match");
            let loose = parts.headers.contains_key(LOOSE);
            work(move || shelf.write(&name, &body, new, loose)).await.map(|()| ok(StatusCode::OK))
        }
        Method::DELETE => work(move || shelf.delete(&name)).await.map(|()| ok(StatusCode::NO_CONTENT)),
        _ => Err(Failure(StatusCode::METHOD_NOT_ALLOWED, "MethodNotAllowed")),
    }
}

pub async fn handle(State(far): State<Arc<Far>>, req: Request) -> Response {
    let mut res = answer(&far, req).await.unwrap_or_else(IntoResponse::into_response);
    res.headers_mut().insert(header::SERVER, HeaderValue::from_static("oxhive-far"));
    // The clock by which what is here is counted, also for whoever compares.
    if let Some(now) = far.keys.now() {
        res.headers_mut().insert(header::DATE, http_date(now).parse().expect("only letters and digits"));
    }
    res
}
