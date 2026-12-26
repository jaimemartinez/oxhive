//! Files that arrive from a browser: the discs and the images to import. Each one is written beside its
//! place, with `.part` at the end of its name, and gets its name when it is whole.
//!
//! A computer that goes away in the middle, because its network fell or it was closed, says nothing: the
//! connection stays open here with nobody at the other end. So an upload that is silent for long is given
//! up, and before that it leaves its place to whoever sends the same file again.

use crate::error::{Error, Result};
use crate::manager::free_space;
use axum::{body::Body, http::StatusCode};
use futures_util::StreamExt;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::AsyncWriteExt;
use tokio::sync::Notify;

/// Never fills the disk completely: the running machines need it.
const KEEP_FREE: u64 = 1 << 30;

struct Going {
    /// Since when it waits for the other side; nothing while it writes or ends.
    silent: Mutex<Option<Instant>>,
    over: Notify,
}

pub struct Uploads {
    going: Mutex<HashMap<PathBuf, Arc<Going>>>,
    /// Without anything arriving, after this another one can take its place…
    yields: Duration,
    /// …and after this it ends by itself.
    ends: Duration,
}

impl Default for Uploads {
    fn default() -> Self {
        Self::new(Duration::from_secs(10), Duration::from_secs(60))
    }
}

impl Uploads {
    fn new(yields: Duration, ends: Duration) -> Self {
        Self { going: Default::default(), yields, ends }
    }

    /// Why a file with that name and size would not be taken now. Asked before sending it: a browser that is
    /// still sending does not read the reason of a refusal.
    pub fn refuses(&self, dir: &Path, name: &str, size: u64) -> Result<()> {
        self.taken(&self.going.lock().unwrap(), dir, name)?;
        if free_space(dir)? < size.saturating_add(KEEP_FREE) { Err(full()) } else { Ok(()) }
    }

    fn taken(&self, going: &HashMap<PathBuf, Arc<Going>>, dir: &Path, name: &str) -> Result<()> {
        if dir.join(name).exists() {
            return Err(Error::conflict("A file with that name already exists"));
        }
        let alive = |g: &Arc<Going>| g.silent.lock().unwrap().is_none_or(|since| since.elapsed() < self.yields);
        if going.get(&part_of(dir, name)).is_some_and(alive) {
            return Err(Error::conflict(format!("An upload with that name is already in progress. If its connection was cut, try again in {} seconds", self.yields.as_secs())));
        }
        Ok(())
    }

    /// Its place, and the file where it is written.
    fn begin(&self, dir: &Path, name: &str) -> Result<(Place<'_>, std::fs::File)> {
        let part = part_of(dir, name);
        let mut going = self.going.lock().unwrap();
        self.taken(&going, dir, name)?;
        // What another one left there is of no use.
        if let Err(e) = std::fs::remove_file(&part)
            && e.kind() != std::io::ErrorKind::NotFound
        {
            return Err(e.into());
        }
        let file = std::fs::OpenOptions::new().write(true).create_new(true).open(&part)?;
        let me = Arc::new(Going { silent: Mutex::new(None), over: Notify::new() });
        if let Some(before) = going.insert(part.clone(), me.clone()) {
            before.over.notify_one();
        }
        Ok((Place { all: self, part, me }, file))
    }

    /// `whole_disc` refuses one whose end is missing, unless its sum already says that it is whole.
    pub async fn receive(&self, dir: PathBuf, name: &str, body: Body, sum: Option<String>, whole_disc: bool) -> Result<StatusCode> {
        let (place, file) = self.begin(&dir, name)?;
        let mut file = tokio::fs::File::from_std(file);
        let mut stream = body.into_data_stream();
        let mut unchecked = u64::MAX;
        let mut seen = sum.is_some().then(Sha256::new);
        loop {
            *place.me.silent.lock().unwrap() = Some(Instant::now());
            let chunk = tokio::select! {
                next = tokio::time::timeout(self.ends, stream.next()) => next,
                () = place.me.over.notified() => return Err(replaced()),
            };
            *place.me.silent.lock().unwrap() = None;
            let chunk = match chunk {
                Err(_) => return Err(Error { status: StatusCode::REQUEST_TIMEOUT, message: format!("Nothing arrived for {} seconds, so the upload was given up", self.ends.as_secs()) }),
                Ok(None) => break,
                Ok(Some(chunk)) => chunk?,
            };
            unchecked = unchecked.saturating_add(chunk.len() as u64);
            if unchecked > 64 << 20 {
                unchecked = 0;
                if free_space(&dir)? < KEEP_FREE {
                    return Err(full());
                }
            }
            if let Some(s) = &mut seen {
                s.update(&chunk);
            }
            file.write_all(&chunk).await?;
        }
        let seen = seen.map(|s| s.finalize().iter().map(|b| format!("{b:02x}")).collect::<String>());
        if seen != sum {
            return Err(Error::bad("It was not kept: its SHA-256 is not the one given, so the file is damaged or is another one"));
        }
        file.sync_all().await?;
        drop(file);
        if sum.is_none() && whole_disc {
            let part = place.part.clone();
            if let Some((_, why)) = tokio::task::spawn_blocking(move || crate::manager::disc_cut(&part)).await?? {
                return Err(Error::bad(format!("It was not kept: {why}")));
            }
        }
        place.keep(&dir.join(name))?;
        Ok(StatusCode::CREATED)
    }
}

fn part_of(dir: &Path, name: &str) -> PathBuf {
    dir.join(format!("{name}.part"))
}

fn full() -> Error {
    Error::conflict("Not enough free space on this node")
}

fn replaced() -> Error {
    Error::conflict("The same file was sent again, and that upload took the place of this one")
}

/// The name that an upload has while it lasts. What is not kept is deleted with it, also if the browser hangs up.
struct Place<'a> {
    all: &'a Uploads,
    part: PathBuf,
    me: Arc<Going>,
}

impl Place<'_> {
    fn mine(&self, going: &HashMap<PathBuf, Arc<Going>>) -> bool {
        going.get(&self.part).is_some_and(|g| Arc::ptr_eq(g, &self.me))
    }

    fn keep(&self, to: &Path) -> Result<()> {
        let going = self.all.going.lock().unwrap();
        if !self.mine(&going) {
            return Err(replaced());
        }
        Ok(std::fs::rename(&self.part, to)?)
    }
}

impl Drop for Place<'_> {
    fn drop(&mut self) {
        let mut going = self.all.going.lock().unwrap();
        // The one that took its place has another file with that name.
        if self.mine(&going) {
            going.remove(&self.part);
            let _ = std::fs::remove_file(&self.part);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{Router, extract::{Path as Name, State}, routing::put};
    use tokio::io::AsyncReadExt;
    use tokio::net::TcpStream;

    type Node = (Arc<Uploads>, PathBuf);

    struct Folder(PathBuf);

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// A server that takes files, as the real one does.
    async fn node(yields: u64, ends: u64) -> (Folder, Node, std::net::SocketAddr) {
        let dir = Folder(std::env::temp_dir().join(format!("oxhive-uploads-{}", crate::auth::random_hex(6).unwrap())));
        std::fs::create_dir(&dir.0).unwrap();
        let node: Node = (Arc::new(Uploads::new(Duration::from_millis(yields), Duration::from_millis(ends))), dir.0.clone());
        let take = async |State((u, dir)): State<Node>, Name(name): Name<String>, body: Body| u.receive(dir, &name, body, None, false).await;
        let app = Router::new().route("/{name}", put(take)).with_state(node.clone());
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let at = l.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(l, app).await });
        (dir, node, at)
    }

    /// A browser that says that it will send `size` bytes and sends only these.
    async fn sends(at: std::net::SocketAddr, name: &str, size: usize, now: &[u8]) -> TcpStream {
        let mut s = TcpStream::connect(at).await.unwrap();
        s.write_all(format!("PUT /{name} HTTP/1.1\r\nhost: x\r\ncontent-length: {size}\r\nconnection: close\r\n\r\n").as_bytes()).await.unwrap();
        s.write_all(now).await.unwrap();
        s
    }

    async fn answer(mut s: TcpStream) -> String {
        let mut b = vec![];
        let _ = tokio::time::timeout(Duration::from_secs(10), s.read_to_end(&mut b)).await.expect("it does not answer");
        String::from_utf8(b).unwrap()
    }

    async fn until(what: impl Fn() -> bool) {
        for _ in 0..500 {
            if what() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("it does not happen");
    }

    #[tokio::test]
    async fn an_upload_whose_computer_is_gone_ends_and_frees_its_name() {
        let (_keep, (all, dir), at) = node(100_000, 400).await;
        let part = dir.join("a.iso.part");
        // The connection stays open, and nothing more comes.
        let gone = sends(at, "a.iso", 10, b"12345").await;
        until(|| part.exists()).await;
        assert!(all.refuses(&dir, "a.iso", 10).unwrap_err().message.contains("already in progress"));
        until(|| !part.exists()).await;
        assert!(answer(gone).await.starts_with("HTTP/1.1 408"));
        all.refuses(&dir, "a.iso", 10).unwrap();
        let again = sends(at, "a.iso", 10, b"1234567890").await;
        assert!(answer(again).await.starts_with("HTTP/1.1 201"));
        assert_eq!(std::fs::read(dir.join("a.iso")).unwrap(), b"1234567890");
        assert!(all.refuses(&dir, "a.iso", 10).unwrap_err().message.contains("already exists"));
        assert!(all.going.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn the_same_file_sent_again_takes_the_place_of_one_that_went_silent() {
        let (_keep, (all, dir), at) = node(300, 100_000).await;
        let part = dir.join("a.iso.part");
        let gone = sends(at, "a.iso", 10, b"xxxxx").await;
        until(|| part.exists()).await;
        // Not while it could still be alive.
        assert!(answer(sends(at, "a.iso", 10, b"1234567890").await).await.contains("already in progress"));
        until(|| all.refuses(&dir, "a.iso", 10).is_ok()).await;
        let mut again = sends(at, "a.iso", 10, b"12345").await;
        assert!(answer(gone).await.contains("took the place"));
        // The first one, on its way out, takes nothing of the second.
        assert!(part.exists());
        again.write_all(b"67890").await.unwrap();
        assert!(answer(again).await.starts_with("HTTP/1.1 201"));
        assert_eq!(std::fs::read(dir.join("a.iso")).unwrap(), b"1234567890");
        assert!(!part.exists() && all.going.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_slow_upload_is_not_given_up() {
        let (_keep, (_, dir), at) = node(200, 400).await;
        let mut slow = sends(at, "a.iso", 10, b"0").await;
        for n in 1..10 {
            tokio::time::sleep(Duration::from_millis(100)).await;
            slow.write_all(n.to_string().as_bytes()).await.unwrap();
        }
        assert!(answer(slow).await.starts_with("HTTP/1.1 201"));
        assert_eq!(std::fs::read(dir.join("a.iso")).unwrap(), b"0123456789");
    }

    #[tokio::test]
    async fn a_file_that_does_not_fit_is_refused_before_it_is_sent() {
        let (_keep, (all, dir), _) = node(1, 1).await;
        assert!(all.refuses(&dir, "a.iso", u64::MAX).unwrap_err().message.contains("free space"));
    }
}
