//! Status over HTTP (read-only) and a minimal loopback client.

use crate::supervisor::{ModuleStatus, StatusReader};
use anyhow::{Context, Result, bail, ensure};
use axum::{Json, Router, routing::get};
use serde::{Deserialize, Serialize};
use std::net::SocketAddr;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

#[derive(Serialize, Deserialize)]
pub struct Status {
    pub version: String,
    pub modules: Vec<ModuleStatus>,
}

pub fn router(reader: StatusReader) -> Router {
    Router::new().route("/healthz", get(async || "ok")).route(
        "/status",
        get(async move || Json(Status { version: env!("CARGO_PKG_VERSION").into(), modules: reader.get() })),
    )
}

/// Serves the status. If the port is taken, the modules work all the same and it is retried.
pub async fn serve(addr: SocketAddr, reader: StatusReader) {
    let mut warned = false;
    loop {
        let result = match TcpListener::bind(addr).await {
            Ok(l) => {
                warned = false;
                axum::serve(l, router(reader.clone())).await
            }
            Err(e) => Err(e),
        };
        if let Err(e) = result && !warned {
            crate::note(format_args!("cannot serve the status on {addr}: {e}; will keep trying"));
            warned = true;
        }
        tokio::time::sleep(Duration::from_secs(5)).await;
    }
}

/// GET that requires a 200. Without `body`, returns as soon as the status line arrives.
pub async fn fetch(addr: SocketAddr, path: &str, body: bool, timeout: Duration) -> Result<Vec<u8>> {
    let work = async {
        let mut s = TcpStream::connect(addr).await?;
        s.write_all(format!("GET {path} HTTP/1.0\r\nHost: {addr}\r\nConnection: close\r\n\r\n").as_bytes()).await?;
        let (mut buf, mut chunk) = (Vec::new(), [0; 4096]);
        loop {
            let n = s.read(&mut chunk).await?;
            buf.extend_from_slice(&chunk[..n]);
            if n == 0 || (!body && buf.contains(&b'\n')) {
                break;
            }
            ensure!(buf.len() < 1 << 20, "response too large");
        }
        let line = buf.split(|b| *b == b'\n').next().unwrap_or_default();
        let code = line.split(|b| b.is_ascii_whitespace()).nth(1).unwrap_or_default();
        if !line.starts_with(b"HTTP/1.") || code != b"200" {
            bail!("unexpected response: {}", String::from_utf8_lossy(&line[..line.len().min(60)]).trim().escape_debug());
        }
        let start = buf.windows(4).position(|w| w == b"\r\n\r\n").map_or(buf.len(), |i| i + 4);
        Ok(buf.split_off(start))
    };
    tokio::time::timeout(timeout, work).await.context("no answer in time")?
}

pub async fn fetch_status(addr: SocketAddr) -> Result<Status> {
    let body = fetch(addr, "/status", true, Duration::from_secs(5))
        .await
        .with_context(|| format!("no answer from oxhive on {addr}; is it running?"))?;
    serde_json::from_slice(&body).context("the response is not from oxhive")
}
