//! A WebSocket as browsers open it, with the least that these tests need.
#![allow(dead_code)] // Not every suite uses all of it.

use axum::{Router, extract::connect_info::MockConnectInfo};
use std::net::SocketAddr;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

pub enum Frame {
    Text(serde_json::Value),
    Binary(Vec<u8>),
    Closed,
}

pub struct Socket(TcpStream);

/// Serves it on loopback until the test ends.
pub async fn served(app: &Router) -> SocketAddr {
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let at = l.local_addr().unwrap();
    let app = app.clone().layer(MockConnectInfo(SocketAddr::from(([127, 0, 0, 1], 1))));
    tokio::spawn(async move { axum::serve(l, app).await });
    at
}

impl Socket {
    /// `Err` with the status if it is not accepted.
    pub async fn open(at: SocketAddr, path: &str, cookie: &str, origin: &str) -> Result<Self, u16> {
        let mut s = TcpStream::connect(at).await.unwrap();
        let origin = if origin.is_empty() { format!("http://{at}") } else { origin.into() };
        s.write_all(format!("GET {path} HTTP/1.1\r\nhost: {at}\r\norigin: {origin}\r\ncookie: {cookie}\r\nconnection: Upgrade\r\nupgrade: websocket\r\nsec-websocket-version: 13\r\nsec-websocket-key: dGhlIHNhbXBsZSBub25jZQ==\r\n\r\n").as_bytes()).await.unwrap();
        let mut head = vec![];
        while !head.ends_with(b"\r\n\r\n") {
            head.push(tokio::time::timeout(Duration::from_secs(20), s.read_u8()).await.expect("no answer").expect("closed with no answer"));
        }
        let head = String::from_utf8(head).unwrap();
        let status = head.split(' ').nth(1).unwrap().parse().unwrap();
        if status != 101 {
            return Err(status);
        }
        assert!(head.to_lowercase().contains("sec-websocket-accept: s3pplmbitxaq9kygzzhzrbk+xoo="), "{head}");
        Ok(Self(s))
    }

    pub async fn send(&mut self, kind: u8, body: &[u8]) {
        assert!(body.len() < 126);
        let mut m = vec![0x80 | kind, 0x80 | body.len() as u8, 0, 0, 0, 0];
        m.extend(body);
        // It may have been closed from the other side.
        let _ = self.0.write_all(&m).await;
    }

    /// The beginning of a message of that size, and nothing of what it has.
    pub async fn announce(&mut self, kind: u8, size: u64) {
        let _ = self.0.write_all(&[&[0x80 | kind, 0xff][..], &size.to_be_bytes(), &[0; 4]].concat()).await;
    }

    pub async fn next(&mut self) -> Frame {
        tokio::time::timeout(Duration::from_secs(30), self.read()).await.expect("nothing comes").unwrap_or(Frame::Closed)
    }

    async fn read(&mut self) -> std::io::Result<Frame> {
        loop {
            let kind = self.0.read_u8().await? & 15;
            let n = match self.0.read_u8().await? {
                126 => self.0.read_u16().await? as usize,
                127 => self.0.read_u64().await? as usize,
                n => n as usize,
            };
            let mut b = vec![0; n];
            self.0.read_exact(&mut b).await?;
            return Ok(match kind {
                1 => Frame::Text(serde_json::from_slice(&b).unwrap()),
                2 => Frame::Binary(b),
                8 => Frame::Closed,
                _ => continue,
            });
        }
    }
}
