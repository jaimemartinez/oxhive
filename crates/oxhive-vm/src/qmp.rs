//! Cliente mínimo de QMP, el protocolo de control de QEMU (JSON por líneas).
//! Se mantiene una conexión por VM, porque QEMU solo atiende a un cliente a la vez.

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader, Lines, ReadHalf, WriteHalf};

const TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Endpoint {
    /// Puerto en 127.0.0.1 (Windows).
    Tcp(u16),
    /// Socket Unix dentro del directorio de datos.
    Unix(String),
}

trait Stream: AsyncRead + AsyncWrite + Send + Unpin {}
impl<T: AsyncRead + AsyncWrite + Send + Unpin> Stream for T {}

struct Client {
    lines: Lines<BufReader<ReadHalf<Box<dyn Stream>>>>,
    tx: WriteHalf<Box<dyn Stream>>,
}

impl Client {
    async fn new(stream: Box<dyn Stream>) -> Result<Self> {
        let (rx, tx) = tokio::io::split(stream);
        let mut c = Self { lines: BufReader::new(rx).lines(), tx };
        if c.read().await?.get("QMP").is_none() {
            bail!("saludo QMP inesperado");
        }
        if let Err(e) = c.execute("qmp_capabilities", None).await? {
            bail!("QMP rechazó la conexión: {e}");
        }
        Ok(c)
    }

    async fn read(&mut self) -> Result<Value> {
        let line = self.lines.next_line().await?.context("QEMU cerró la conexión")?;
        Ok(serde_json::from_str(&line)?)
    }

    /// Error externo: transporte roto. Error interno: QEMU rechazó la orden.
    async fn execute(&mut self, cmd: &str, args: Option<Value>) -> Result<Result<Value, String>> {
        let mut req = json!({ "execute": cmd });
        if let Some(a) = args {
            req["arguments"] = a;
        }
        self.tx.write_all(format!("{req}\n").as_bytes()).await?;
        loop {
            let mut msg = self.read().await?;
            if let Some(e) = msg.get("error") {
                return Ok(Err(e["desc"].as_str().unwrap_or("error de QEMU").into()));
            }
            // Todo lo demás son eventos asíncronos.
            if let Some(r) = msg.get_mut("return") {
                return Ok(Ok(r.take()));
            }
        }
    }
}

async fn connect(ep: &Endpoint) -> Result<Client> {
    let stream: Box<dyn Stream> = match ep {
        Endpoint::Tcp(port) => Box::new(tokio::net::TcpStream::connect(("127.0.0.1", *port)).await?),
        #[cfg(unix)]
        Endpoint::Unix(path) => Box::new(tokio::net::UnixStream::connect(path).await?),
        #[cfg(not(unix))]
        Endpoint::Unix(_) => bail!("los sockets Unix no están disponibles en este sistema"),
    };
    Client::new(stream).await
}

/// Conexión reutilizable. Tras un fallo de transporte se descarta y la siguiente orden reconecta.
#[derive(Default)]
pub struct Connection(Option<Client>);

impl Connection {
    pub async fn execute(&mut self, ep: &Endpoint, cmd: &str, args: Option<Value>) -> Result<Value> {
        // Se saca de `self` mientras se usa: si la petición se cancela a medias, la conexión
        // se cierra en lugar de quedar con una respuesta pendiente.
        let mut client = self.0.take();
        let reply = tokio::time::timeout(TIMEOUT, async {
            let c = match &mut client {
                Some(c) => c,
                None => client.insert(connect(ep).await?),
            };
            c.execute(cmd, args).await
        })
        .await
        .context("QEMU no respondió a tiempo")??;
        self.0 = client;
        reply.map_err(|e| anyhow::anyhow!("{cmd}: {e}"))
    }

    pub fn close(&mut self) {
        self.0 = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn fake(replies: &'static str) -> Result<Result<Value, String>> {
        let (client, server) = tokio::io::duplex(4096);
        tokio::spawn(async move {
            let (rx, mut tx) = tokio::io::split(server);
            let mut rx = BufReader::new(rx).lines();
            tx.write_all(b"{\"QMP\":{}}\n").await.unwrap();
            rx.next_line().await.unwrap();
            tx.write_all(b"{\"return\":{}}\n").await.unwrap();
            rx.next_line().await.unwrap();
            tx.write_all(replies.as_bytes()).await.unwrap();
        });
        Client::new(Box::new(client)).await?.execute("query-status", None).await
    }

    #[tokio::test]
    async fn skips_events_before_the_reply() {
        let r = fake("{\"event\":\"RESUME\"}\n{\"return\":{\"status\":\"running\"}}\n").await.unwrap().unwrap();
        assert_eq!(r["status"], "running");
    }

    #[tokio::test]
    async fn reports_errors_and_disconnects() {
        let e = fake("{\"error\":{\"desc\":\"nope\"}}\n").await.unwrap().unwrap_err();
        assert_eq!(e, "nope");
        assert!(fake("").await.is_err());
    }
}
