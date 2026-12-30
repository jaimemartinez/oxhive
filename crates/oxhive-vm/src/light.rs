//! What a page asks again and again travels light: an answer that is the same as the one it already
//! has is a `304` without a body, and the rest goes compressed.
//!
//! The page keeps the last ones in memory. Nothing is left for the browser to write on its disk.

use axum::{
    body::{Body, HttpBody, to_bytes},
    extract::Request,
    http::{HeaderMap, HeaderValue, Method, StatusCode, header},
    middleware::Next,
    response::{IntoResponse, Response},
};
use flate2::{Compression, write::GzEncoder};
use sha2::{Digest, Sha256};
use std::io::Write;

/// Below this, compressing saves less than it says.
const SMALL: usize = 512;
/// What is larger, or of unknown length, goes as it comes.
const LARGE: usize = 4 << 20;

/// Only what is read: the answers that show a secret once are to a `POST`, and are not compressed.
pub async fn lighten(req: Request, next: Next) -> Response {
    let read = *req.method() == Method::GET;
    let (known, zip) = (req.headers().get(header::IF_NONE_MATCH).cloned(), takes_gzip(req.headers()));
    let res = next.run(req).await;
    let json = res.headers().get(header::CONTENT_TYPE).is_some_and(|k| k == "application/json");
    let whole = res.body().size_hint().exact().is_some_and(|n| n <= LARGE as u64);
    if !read || !json || !whole || res.status() != StatusCode::OK || res.headers().contains_key(header::CONTENT_ENCODING) {
        return res;
    }
    let (mut parts, body) = res.into_parts();
    let Ok(body) = to_bytes(body, LARGE).await else { return StatusCode::BAD_GATEWAY.into_response() };
    let tag = tag_of(&body);
    let same = known.as_ref().and_then(|k| k.to_str().ok()).is_some_and(|k| k.split(',').any(|k| k.trim() == tag));
    if let Ok(tag) = HeaderValue::from_str(&tag) {
        parts.headers.insert(header::ETAG, tag);
    }
    parts.headers.append(header::VARY, HeaderValue::from_static("accept-encoding"));
    if same {
        parts.status = StatusCode::NOT_MODIFIED;
        parts.headers.remove(header::CONTENT_TYPE);
        parts.headers.remove(header::CONTENT_LENGTH);
        return Response::from_parts(parts, Body::empty());
    }
    if zip && body.len() >= SMALL && let Some(small) = gzip(&body) {
        parts.headers.remove(header::CONTENT_LENGTH);
        parts.headers.insert(header::CONTENT_ENCODING, HeaderValue::from_static("gzip"));
        return Response::from_parts(parts, Body::from(small));
    }
    Response::from_parts(parts, Body::from(body))
}

/// Weak, because it is the same with and without compression.
fn tag_of(body: &[u8]) -> String {
    let hex: String = Sha256::digest(body)[..16].iter().map(|b| format!("{b:02x}")).collect();
    format!("W/\"{hex}\"")
}

fn gzip(body: &[u8]) -> Option<Vec<u8>> {
    let mut z = GzEncoder::new(Vec::with_capacity(body.len() / 8), Compression::fast());
    z.write_all(body).ok()?;
    z.finish().ok()
}

pub(crate) fn takes_gzip(h: &HeaderMap) -> bool {
    h.get_all(header::ACCEPT_ENCODING).iter().filter_map(|v| v.to_str().ok()).flat_map(|v| v.split(',')).any(|one| {
        let mut one = one.split(';').map(str::trim);
        let refused = |q: &str| q.strip_prefix("q=").is_some_and(|q| q.parse::<f32>().is_ok_and(|q| q == 0.0));
        one.next().is_some_and(|name| name.eq_ignore_ascii_case("gzip")) && !one.any(refused)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{Json, Router, middleware::from_fn, routing::get};
    use flate2::read::GzDecoder;
    use serde_json::json;
    use std::io::Read;
    use tower::ServiceExt;

    async fn ask(method: &str, path: &str, headers: &[(&str, &str)]) -> (StatusCode, HeaderMap, Vec<u8>) {
        let list = async || Json(json!(vec!["the same words again and again"; 100]));
        let app = Router::new()
            .route("/list", get(list).post(list))
            .route("/short", get(async || Json(json!([]))))
            .route("/fails", get(async || (StatusCode::CONFLICT, Json(json!({ "error": "x".repeat(2000) })))))
            .route("/image", get(async || ([(header::CONTENT_TYPE, "image/png")], vec![0u8; 5000])))
            .route("/stream", get(async || {
                let parts = futures_util::stream::iter([Ok::<_, std::io::Error>("[]")]);
                ([(header::CONTENT_TYPE, "application/json")], Body::from_stream(parts))
            }))
            .layer(from_fn(lighten));
        let mut r = Request::builder().method(method).uri(path);
        for (k, v) in headers {
            r = r.header(*k, *v);
        }
        let res = app.oneshot(r.body(Body::empty()).unwrap()).await.unwrap();
        let (status, headers) = (res.status(), res.headers().clone());
        (status, headers, to_bytes(res.into_body(), usize::MAX).await.unwrap().to_vec())
    }

    #[tokio::test]
    async fn what_did_not_change_has_no_body() {
        let (status, h, whole) = ask("GET", "/list", &[]).await;
        assert!(status == StatusCode::OK && !h.contains_key(header::CONTENT_ENCODING));
        let tag = h[header::ETAG].to_str().unwrap().to_string();
        for known in [tag.clone(), format!("W/\"old\", {tag}")] {
            let (status, h, body) = ask("GET", "/list", &[("if-none-match", &known), ("accept-encoding", "gzip")]).await;
            assert_eq!((status, body.len(), h[header::ETAG].to_str().unwrap()), (StatusCode::NOT_MODIFIED, 0, tag.as_str()));
            assert!(!h.contains_key(header::CONTENT_TYPE) && !h.contains_key(header::CONTENT_ENCODING));
        }
        let (status, _, body) = ask("GET", "/list", &[("if-none-match", "W/\"old\"")]).await;
        assert!(status == StatusCode::OK && body == whole);
        assert_ne!(ask("GET", "/short", &[]).await.1[header::ETAG], tag.as_str());
    }

    #[tokio::test]
    async fn the_rest_is_compressed_for_whoever_understands_it() {
        let whole = ask("GET", "/list", &[]).await;
        let (_, h, small) = ask("GET", "/list", &[("accept-encoding", "br, GZIP;q=0.5")]).await;
        assert_eq!((&h[header::CONTENT_ENCODING], &h[header::VARY], &h[header::ETAG]), (&"gzip".parse().unwrap(), &"accept-encoding".parse().unwrap(), &whole.1[header::ETAG]));
        let mut back = vec![];
        GzDecoder::new(&small[..]).read_to_end(&mut back).unwrap();
        assert!(back == whole.2 && small.len() * 10 < whole.2.len());
        for no in ["br", "gzip;q=0", "gzip; q=0.0", "x-gzip-not"] {
            assert!(!ask("GET", "/list", &[("accept-encoding", no)]).await.1.contains_key(header::CONTENT_ENCODING), "{no}");
        }
        assert!(!ask("GET", "/short", &[("accept-encoding", "gzip")]).await.1.contains_key(header::CONTENT_ENCODING));
    }

    #[tokio::test]
    async fn nothing_else_is_touched() {
        for (method, path, status, size) in [("POST", "/list", 200, None), ("GET", "/fails", 409, None), ("GET", "/image", 200, Some(5000)), ("GET", "/stream", 200, Some(2))] {
            let (got, h, body) = ask(method, path, &[("accept-encoding", "gzip")]).await;
            assert_eq!(got, status, "{path}");
            assert!(!h.contains_key(header::ETAG) && !h.contains_key(header::CONTENT_ENCODING), "{path}");
            assert!(size.is_none_or(|s| s == body.len()), "{path}");
        }
    }
}
