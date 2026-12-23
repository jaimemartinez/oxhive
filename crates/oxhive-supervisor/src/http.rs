//! Estado por HTTP (solo lectura) y un cliente mínimo para loopback.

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

/// Sirve el estado. Si el puerto está ocupado, los módulos funcionan igual y se reintenta.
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
            crate::note(format_args!("no puedo servir el estado en {addr}: {e}; seguiré intentándolo"));
            warned = true;
        }
        tokio::time::sleep(Duration::from_secs(5)).await;
    }
}

/// GET que exige un 200. Sin `body` vuelve en cuanto llega la línea de estado.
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
            ensure!(buf.len() < 1 << 20, "respuesta demasiado grande");
        }
        let line = buf.split(|b| *b == b'\n').next().unwrap_or_default();
        let code = line.split(|b| b.is_ascii_whitespace()).nth(1).unwrap_or_default();
        if !line.starts_with(b"HTTP/1.") || code != b"200" {
            bail!("respuesta inesperada: {}", String::from_utf8_lossy(&line[..line.len().min(60)]).trim().escape_debug());
        }
        let start = buf.windows(4).position(|w| w == b"\r\n\r\n").map_or(buf.len(), |i| i + 4);
        Ok(buf.split_off(start))
    };
    tokio::time::timeout(timeout, work).await.context("sin respuesta a tiempo")?
}

pub async fn fetch_status(addr: SocketAddr) -> Result<Status> {
    let body = fetch(addr, "/status", true, Duration::from_secs(5))
        .await
        .with_context(|| format!("no hay respuesta de oxhive en {addr}; ¿está en marcha?"))?;
    serde_json::from_slice(&body).context("la respuesta no es de oxhive")
}
