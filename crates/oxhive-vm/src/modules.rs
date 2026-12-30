//! Reads the other modules over loopback. They are optional: if one is missing or broken, the
//! answer says so and nothing else is affected. Their tokens never reach the browser.

use crate::error::{Error, Result};
use anyhow::{Context, bail, ensure};
use axum::http::StatusCode;
use serde_json::{Value, json};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

const MAX_REPLY: u64 = 8 << 20;

pub struct Modules {
    /// Data folder of `oxhive-cluster`, with its `api.addr` and `api.token`.
    pub cluster_dir: PathBuf,
    pub supervisor: SocketAddr,
}

pub(crate) async fn call(addr: SocketAddr, method: &str, path: &str, token: &str, body: &str, limit: Duration) -> anyhow::Result<(u16, Vec<u8>)> {
    ensure!(addr.ip().is_loopback(), "{addr} is not on this machine");
    let connect = async {
        // On loopback a listener accepts at once; Windows takes seconds to refuse when there is none.
        let connect = tokio::time::timeout(Duration::from_millis(500), tokio::net::TcpStream::connect(addr));
        Ok(connect.await.map_err(|_| std::io::Error::from(std::io::ErrorKind::ConnectionRefused))??)
    };
    exchange(connect, &addr.to_string(), method, path, token, body, limit).await
}

pub(crate) async fn exchange<S: AsyncRead + AsyncWrite + Unpin>(
    connect: impl Future<Output = anyhow::Result<S>>,
    host: &str,
    method: &str,
    path: &str,
    token: &str,
    body: &str,
    limit: Duration,
) -> anyhow::Result<(u16, Vec<u8>)> {
    let work = async {
        let mut s = connect.await?;
        let auth = if token.is_empty() { String::new() } else { format!("Authorization: Bearer {token}\r\n") };
        let head = format!(
            "{method} {path} HTTP/1.0\r\nHost: {host}\r\n{auth}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        s.write_all(head.as_bytes()).await?;
        s.write_all(body.as_bytes()).await?;
        let mut reply = Vec::new();
        s.take(MAX_REPLY).read_to_end(&mut reply).await?;
        let end = reply.windows(4).position(|w| w == b"\r\n\r\n").context("incomplete reply")?;
        let head = String::from_utf8_lossy(&reply[..end]);
        if !head.starts_with("HTTP/1.") {
            bail!("it does not speak HTTP");
        }
        let status = head.split_whitespace().nth(1).and_then(|c| c.parse().ok()).context("reply without a status")?;
        Ok((status, reply.split_off(end + 4)))
    };
    tokio::time::timeout(limit, work).await.context("no answer in time")?
}

/// `absent` when nobody is listening; `error` when something is, but it does not answer properly.
pub(crate) fn outcome(reply: anyhow::Result<(u16, Vec<u8>)>) -> Value {
    let refused = |e: &anyhow::Error| {
        e.downcast_ref::<std::io::Error>().is_some_and(|e| e.kind() == std::io::ErrorKind::ConnectionRefused)
    };
    match reply {
        Ok((200, body)) => match serde_json::from_slice::<Value>(&body) {
            Ok(data) => json!({ "state": "ok", "data": data }),
            Err(_) => json!({ "state": "error", "message": "unexpected reply" }),
        },
        Ok((status, _)) => json!({ "state": "error", "message": format!("replied with code {status}") }),
        Err(e) if refused(&e) => json!({ "state": "absent" }),
        Err(e) => json!({ "state": "error", "message": format!("{e:#}") }),
    }
}

impl Modules {
    /// `None` if this node was never added to a cluster.
    async fn cluster_access(&self) -> Option<anyhow::Result<(SocketAddr, String)>> {
        let addr = tokio::fs::read_to_string(self.cluster_dir.join("api.addr")).await.ok()?;
        let token = tokio::fs::read_to_string(self.cluster_dir.join("api.token")).await;
        Some((|| {
            let token = token.context("cannot read the cluster token")?.trim().to_string();
            ensure!(token.bytes().all(|b| b.is_ascii_graphic()), "the cluster token is damaged");
            Ok((addr.trim().parse().context("the cluster address is damaged")?, token))
        })())
    }

    /// Also while its module is stopped.
    pub fn in_cluster(&self) -> bool {
        self.cluster_dir.join("api.addr").exists()
    }

    pub async fn cluster(&self) -> Value {
        match self.cluster_access().await {
            None => json!({ "state": "absent" }),
            Some(Err(e)) => json!({ "state": "error", "message": format!("{e:#}") }),
            Some(Ok((addr, token))) => outcome(call(addr, "GET", "/v1/cluster", &token, "", Duration::from_secs(2)).await),
        }
    }

    /// The same, with the documents that its modules share.
    pub async fn shared(&self) -> Value {
        match self.cluster_access().await {
            None => json!({ "state": "absent" }),
            Some(Err(e)) => json!({ "state": "error", "message": format!("{e:#}") }),
            Some(Ok((addr, token))) => outcome(call(addr, "GET", "/v1/state", &token, "", Duration::from_secs(3)).await),
        }
    }

    /// Whether a majority answers this node now. What the status says is of some moment ago, so the cluster is asked
    /// to delete something that does not exist: it is only answered once most of them wrote it down, and it leaves nothing.
    pub async fn decides(&self, limit: Duration) -> bool {
        let Some(Ok((addr, token))) = self.cluster_access().await else { return false };
        call(addr, "PUT", "/v1/records/way-check", &token, r#"{"expect":0}"#, limit).await.is_ok_and(|(status, _)| status == 200)
    }

    /// Of all the nodes in it. `None` if there is none or it does not answer.
    pub async fn cluster_names(&self) -> Option<Vec<String>> {
        let v = self.cluster().await;
        Some(v["data"]["nodes"].as_array()?.iter().filter_map(|n| n["name"].as_str().map(Into::into)).collect())
    }

    /// Something of its records. The status is told apart from an answer that never came.
    async fn records(&self, method: &str, path: &str, body: &str) -> anyhow::Result<(u16, Vec<u8>)> {
        let (addr, token) = self.cluster_access().await.context("this node is not in a cluster")??;
        // The cluster itself gives up after 5 s.
        call(addr, method, path, &token, body, Duration::from_secs(8)).await
    }

    pub async fn supervisor(&self) -> Value {
        outcome(call(self.supervisor, "GET", "/status", "", "", Duration::from_secs(2)).await)
    }

    pub async fn set_maintenance(&self, node: u64, active: bool) -> Result<()> {
        self.ask_cluster("PUT", &format!("/v1/nodes/{node}/maintenance"), Some(json!({ "active": active }))).await.map(|_| ())
    }

    pub async fn ask_cluster(&self, method: &str, path: &str, body: Option<Value>) -> Result<Value> {
        // The cluster itself gives up after 5 s, and asks each node before removing one.
        self.ask_cluster_for(method, path, body, Duration::from_secs(15)).await
    }

    pub async fn ask_cluster_for(&self, method: &str, path: &str, body: Option<Value>, limit: Duration) -> Result<Value> {
        let (addr, token) = self.cluster_access().await.ok_or_else(|| Error::not_found("This node is not in a cluster"))??;
        let body = body.map(|b| b.to_string()).unwrap_or_default();
        let (status, reply) = call(addr, method, path, &token, &body, limit).await?;
        let reply: Value = serde_json::from_slice(&reply).unwrap_or_default();
        if (200..300).contains(&status) {
            return Ok(reply);
        }
        let message = reply["message"].as_str().map(str::to_owned);
        // A 401 would look like an expired browser session.
        let status = StatusCode::from_u16(status).ok().filter(|s| *s != StatusCode::UNAUTHORIZED).unwrap_or(StatusCode::BAD_GATEWAY);
        Err(Error { status, message: message.unwrap_or_else(|| "The cluster refused the change".into()) })
    }
}

fn why(status: u16, reply: &[u8]) -> anyhow::Error {
    let said = serde_json::from_slice::<Value>(reply).ok().and_then(|v| v["message"].as_str().map(str::to_owned));
    anyhow::anyhow!(said.unwrap_or_else(|| format!("the cluster module replied with code {status}")))
}

impl crate::manager::Shelf for std::sync::Arc<Modules> {
    fn look<'a>(&'a self, prefix: &'a str, names: bool) -> std::pin::Pin<Box<dyn Future<Output = anyhow::Result<crate::manager::Look>> + Send + 'a>> {
        Box::pin(async move {
            match self.records("GET", &format!("/v1/records?prefix={prefix}&names={names}"), "").await? {
                (200, body) => serde_json::from_slice(&body).context("unexpected reply of the cluster module"),
                (404 | 405, _) => bail!("the cluster module of this node is older and does not keep it"),
                (status, body) => Err(why(status, &body)),
            }
        })
    }

    fn put<'a>(&'a self, key: &'a str, value: Option<String>, expect: u64) -> std::pin::Pin<Box<dyn Future<Output = anyhow::Result<Option<u64>>> + Send + 'a>> {
        Box::pin(async move {
            let body = json!({ "value": value, "expect": expect }).to_string();
            match self.records("PUT", &format!("/v1/records/{key}"), &body).await? {
                (200, body) => Ok(Some(serde_json::from_slice::<Value>(&body)?["version"].as_u64().context("unexpected reply of the cluster module")?)),
                (409, _) => Ok(None),
                (status, body) => Err(why(status, &body)),
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Serves one canned reply and returns what it received.
    async fn serve(reply: &'static str) -> (SocketAddr, tokio::task::JoinHandle<String>) {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        let task = tokio::spawn(async move {
            let (mut s, _) = l.accept().await.unwrap();
            let mut got = vec![0; 4096];
            let n = s.read(&mut got).await.unwrap();
            s.write_all(reply.as_bytes()).await.unwrap();
            String::from_utf8_lossy(&got[..n]).into_owned()
        });
        (addr, task)
    }

    fn modules(name: &str, addr: SocketAddr) -> Modules {
        let cluster_dir = std::env::temp_dir().join(format!("oxhive-modules-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&cluster_dir).unwrap();
        std::fs::write(cluster_dir.join("api.addr"), addr.to_string()).unwrap();
        std::fs::write(cluster_dir.join("api.token"), "abc\n").unwrap();
        Modules { cluster_dir, supervisor: addr }
    }

    #[tokio::test]
    async fn tells_missing_broken_and_working_modules_apart() {
        let (addr, got) = serve("HTTP/1.0 200 OK\r\n\r\n{\"quorum\":true}").await;
        let m = modules("ok", addr);
        assert_eq!(m.cluster().await, json!({ "state": "ok", "data": { "quorum": true } }));
        assert!(got.await.unwrap().contains("Authorization: Bearer abc\r\n"));
        // Reserved but not listening, so that no other test can take the port meanwhile.
        let closed = tokio::net::TcpSocket::new_v4().unwrap();
        closed.bind("127.0.0.1:0".parse().unwrap()).unwrap();
        assert_eq!(modules("ok", closed.local_addr().unwrap()).supervisor().await["state"], "absent");

        let (addr, got) = serve("garbage\r\n\r\n").await;
        let v = modules("ok", addr).supervisor().await;
        assert_eq!(v["state"], "error");
        assert!(!got.await.unwrap().contains("Bearer"), "the supervisor must not get the cluster token");

        std::fs::remove_dir_all(&m.cluster_dir).unwrap();
        assert_eq!(m.cluster().await["state"], "absent");
    }

    #[tokio::test]
    async fn refusals_keep_their_message_but_never_look_like_a_closed_session() {
        let (addr, _got) = serve("HTTP/1.0 503 X\r\n\r\n{\"error\":\"no_quorum\",\"message\":\"no quorum\"}").await;
        let m = modules("refuse", addr);
        let e = m.set_maintenance(1, true).await.unwrap_err();
        assert_eq!((e.status, e.message.as_str()), (StatusCode::SERVICE_UNAVAILABLE, "no quorum"));
        let (addr, _got) = serve("HTTP/1.0 401 X\r\n\r\n{}").await;
        std::fs::write(m.cluster_dir.join("api.addr"), addr.to_string()).unwrap();
        assert_eq!(m.set_maintenance(1, true).await.unwrap_err().status, StatusCode::BAD_GATEWAY);
        std::fs::write(m.cluster_dir.join("api.addr"), "10.0.0.1:80").unwrap();
        assert!(m.set_maintenance(1, true).await.unwrap_err().message.contains("not on this machine"));
        std::fs::remove_dir_all(&m.cluster_dir).unwrap();
    }
}
