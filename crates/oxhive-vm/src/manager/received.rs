//! Backups of other servers kept in this node by `oxhive-far`. Here only its keys are given and
//! taken away: the files belong to that process, which goes on without this one.

use super::*;
use oxhive_far::{Address, Keys, May, code};

const PORT: u16 = 8190;

/// Another server that will send its backups here.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Sender {
    /// Its folder: lowercase letters, digits and hyphens.
    name: String,
    /// It may delete and replace too. Without it, nobody destroys from there what is already here.
    #[serde(default)]
    deletes: bool,
    #[serde(default)]
    most_gib: Option<u64>,
    /// Name or address by which that server finds this node. Without it, the last one.
    #[serde(default)]
    address: Option<String>,
    #[serde(default)]
    port: Option<u16>,
}

impl Manager {
    pub(super) fn received(&self) -> anyhow::Result<Keys> {
        Keys::open(&self.data.join("received"))
    }

    pub async fn senders(&self) -> Result<Value> {
        let keys = self.received()?;
        let listed = tokio::task::spawn_blocking(move || -> anyhow::Result<Value> {
            let items = keys.list()?.into_iter().map(|k| {
                // One repository inside each folder, which is what `code` says.
                let records = std::fs::read_dir(keys.folder(&k.bucket).join("node/backups")).into_iter().flatten().flatten();
                let times: Vec<u64> = records.filter_map(|f| Some(f.metadata().ok()?.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs())).collect();
                json!({ "name": k.bucket, "key": k.key, "deletes": k.may == May::All, "most_gib": k.most_gib, "backups": times.len(), "last": times.iter().max() })
            });
            let items: Vec<Value> = items.collect();
            Ok(json!({ "items": items, "address": keys.address() }))
        });
        let mut v = listed.await??;
        // It only opens its port when there is a key, so before the first one nothing is wrong.
        let port = v["address"]["port"].as_u64().and_then(|p| u16::try_from(p).ok()).filter(|_| v["items"].as_array().is_some_and(|i| !i.is_empty()));
        v["answers"] = match port {
            None => Value::Null,
            Some(p) => json!(matches!(tokio::time::timeout(Duration::from_millis(700), tokio::net::TcpStream::connect(("127.0.0.1", p))).await, Ok(Ok(_)))),
        };
        let new = std::fs::metadata(self.data.join("received/keys.json")).and_then(|m| m.modified()).is_ok_and(|t| t.elapsed().is_ok_and(|e| e < Duration::from_secs(20)));
        v["starting"] = json!(new && v["answers"] == false);
        Ok(v)
    }

    /// The code to paste in the other server. It is shown once.
    pub fn add_sender(&self, s: Sender) -> Result<Value> {
        let keys = self.received()?;
        let bad = |e: anyhow::Error| Error::bad(format!("{e:#}"));
        if keys.list()?.iter().any(|k| k.bucket == s.name) {
            return Err(Error::conflict(format!("There is already a server called {}: take its key away first if you want to give it another", s.name)));
        }
        let before = keys.address();
        let at = match s.address {
            Some(a) => Address::new(a.trim(), s.port.or(before.map(|b| b.port)).unwrap_or(PORT)).map_err(bad)?,
            None => before.ok_or_else(|| Error::bad("Say by which name or address the other server finds this node"))?,
        };
        let certificate = keys.set_address(&at).map_err(bad)?;
        let k = keys.add(&s.name, if s.deletes { May::All } else { May::Add }, s.most_gib).map_err(bad)?;
        Ok(json!({ "code": code(&k, &at, &certificate) }))
    }

    /// It cannot send anything more. What it sent stays.
    pub fn remove_sender(&self, key: &str) -> Result<()> {
        self.received()?.remove(key).map_err(|e| Error::not_found(format!("{e:#}")))
    }
}
