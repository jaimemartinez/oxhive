//! The connection to the screen of QEMU. It listens nowhere: one end of a pair is handed to it through
//! the control socket, so whoever cannot give it orders cannot look either. On Windows the same is
//! done with a socket copied for its process.

use super::{Client, Connection, Endpoint, QUICK, connect};
use crate::agent::{Line, line_of};
use crate::screen::{Door, Opening, TOOLS, Wire, Wires};
use anyhow::{Result, anyhow};
use serde_json::json;

const NAME: &str = "oxhive-screen";

fn door(at: Endpoint) -> Door {
    Box::new(move || -> Opening { Box::pin(open(at.clone())) })
}

async fn open(at: Endpoint) -> Option<Box<dyn Wire>> {
    match at {
        Endpoint::Tcp(p) => tokio::net::TcpStream::connect(("127.0.0.1", p)).await.ok().map(|s| Box::new(s) as _),
        #[cfg(unix)]
        Endpoint::Unix(p) => tokio::net::UnixStream::connect(p).await.ok().map(|s| Box::new(s) as _),
        #[cfg(not(unix))]
        Endpoint::Unix(_) => None,
    }
}

impl Connection {
    /// The screen and, if the machine has a port for them, the tools inside.
    pub async fn wires(&mut self, ep: &Endpoint, pid: u32, tools: &std::path::Path) -> Result<Wires> {
        let screen = self.screen(ep, pid).await?;
        // Without them the screen is seen just the same.
        let chardevs = match self.execute(ep, "query-chardev", None).await {
            Ok(v) => v,
            Err(_) => self.execute(ep, "query-chardev", None).await.unwrap_or_default(),
        };
        let port = chardevs.as_array().into_iter().flatten().find(|c| c["label"] == TOOLS).map(|c| {
            // They may open it later.
            let mut c = c.clone();
            c["frontend-open"] = true.into();
            line_of(&json!([c]), TOOLS, tools)
        });
        let tools = match port {
            Some(Line::Open(at)) => Some(door(at)),
            _ => None,
        };
        Ok(Wires { screen, tools })
    }

    /// `pid` is the process of QEMU.
    async fn screen(&mut self, ep: &Endpoint, pid: u32) -> Result<Box<dyn Wire>> {
        let mut client = self.0.take();
        let all = async {
            let c = match &mut client {
                Some(c) => c,
                None => client.insert(connect(ep).await?),
            };
            let ours = c.hand_socket(pid).await?;
            let add = json!({ "protocol": "vnc", "fdname": NAME, "skipauth": true });
            let done = c.execute("add_client", Some(add)).await?;
            Ok::<_, anyhow::Error>(done.map(|_| ours))
        };
        let r = tokio::time::timeout(QUICK, all).await.map_err(|_| anyhow::anyhow!("QEMU did not answer in time"))??;
        self.0 = client;
        r.map_err(|e| anyhow!("This machine was started without a live screen: shut it down and start it to have one ({e})"))
    }
}

#[cfg(target_os = "linux")]
impl Client {
    async fn hand_socket(&mut self, _: u32) -> Result<Box<dyn Wire>> {
        let (ours, theirs) = std::os::unix::net::UnixStream::pair()?;
        ours.set_nonblocking(true)?;
        self.send_with("getfd", json!({ "fdname": NAME }), &theirs.into()).await?;
        self.reply().await?.map_err(|e| anyhow!("QEMU did not take the socket: {e}"))?;
        Ok(Box::new(tokio::net::UnixStream::from_std(ours)?))
    }
}

#[cfg(windows)]
impl Client {
    async fn hand_socket(&mut self, pid: u32) -> Result<Box<dyn Wire>> {
        use base64::{Engine, engine::general_purpose::STANDARD};
        use std::os::windows::io::AsRawSocket;
        use windows_sys::Win32::Networking::WinSock::{WSADuplicateSocketW, WSAPROTOCOL_INFOW};
        let door = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await?;
        let ours = tokio::net::TcpStream::connect(door.local_addr()?).await?;
        // Another program could have come in first.
        let theirs = loop {
            let (s, from) = door.accept().await?;
            if from == ours.local_addr()? {
                break s;
            }
        };
        ours.set_nodelay(true)?;
        theirs.set_nodelay(true)?;
        let theirs = theirs.into_std()?;
        let mut info: WSAPROTOCOL_INFOW = unsafe { std::mem::zeroed() };
        // SAFETY: the socket is open and `info` has the size and shape that the call writes.
        let failed = unsafe { WSADuplicateSocketW(theirs.as_raw_socket() as usize, pid, &mut info) } != 0;
        anyhow::ensure!(!failed, "Windows did not let QEMU have the socket: {}", std::io::Error::last_os_error());
        // SAFETY: it is plain data that was just filled in.
        let bytes = unsafe { std::slice::from_raw_parts((&raw const info).cast::<u8>(), size_of::<WSAPROTOCOL_INFOW>()) };
        let args = json!({ "info": STANDARD.encode(bytes), "fdname": NAME });
        self.execute("get-win32-socket", Some(args)).await?.map_err(|e| anyhow!("QEMU did not take the socket: {e}"))?;
        Ok(Box::new(ours))
    }
}

#[cfg(not(any(target_os = "linux", windows)))]
impl Client {
    async fn hand_socket(&mut self, _: u32) -> Result<Box<dyn Wire>> {
        anyhow::bail!("The live screen is only available on Linux and Windows")
    }
}
