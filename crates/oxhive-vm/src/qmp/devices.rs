//! Devices of the node, which QEMU receives open: it cannot open any by itself.

use super::{Connection, Endpoint, PATIENT, connect};
use anyhow::{Context, Result, anyhow};
use serde_json::json;
use std::os::fd::OwnedFd;

impl Connection {
    /// Answers with the number that `device` has there. It stays open until somebody removes it, and
    /// `opaque` says what it is to whoever asks later.
    pub async fn hand(&mut self, ep: &Endpoint, opaque: &str, device: &OwnedFd) -> Result<u64> {
        let mut client = self.0.take();
        let reply = tokio::time::timeout(PATIENT, async {
            let c = match &mut client {
                Some(c) => c,
                None => client.insert(connect(ep).await?),
            };
            c.send_with("add-fd", json!({ "opaque": opaque }), device).await?;
            c.reply().await
        }).await.context("QEMU did not take the device in time")??;
        self.0 = client;
        let r = reply.map_err(|e| anyhow!("QEMU did not take the device: {e}"))?;
        r["fdset-id"].as_u64().context("QEMU did not say what number it gave to the device")
    }
}
