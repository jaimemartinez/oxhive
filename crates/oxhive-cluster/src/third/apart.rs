//! Who touches the file. A drive that hangs keeps whoever asks it something, for ever if it wants, so the file is in the
//! hands of another process that does nothing else and has no key: it is given up when it does not answer, and there
//! is another one. That of a witness is on the network, and it is a connection.

use super::place::{Chosen, Kind};
use super::{High, Memory, Saved};
use crate::identity::write_private;
use crate::model::Secret;
use oxhive_witness::shelf::{self, Disk, Op, Shelf, Work};
use oxhive_witness::wire::Connection;
use std::ffi::OsString;
use std::io::{self, ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::OnceLock;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};
use tokio::time::timeout;

/// Without an answer for this long, it is given up.
const HUNG: Duration = Duration::from_secs(20);
/// Of a witness, whose connection may be dead without anybody saying so.
const LOST: Duration = Duration::from_secs(6);
/// Processes that were given up and have not ended yet. With more, a drive that does not come back would fill the node.
const LEFT: usize = 3;
/// Between two attempts, so that a drive that answers with errors is not asked without rest.
const REST: Duration = Duration::from_millis(500);
/// How the program is told to do this. It is not for people.
pub const COMMAND: &str = "keep-vote";
/// Only for the tests, whose own program is another one.
#[doc(hidden)]
pub static PROGRAM: OnceLock<PathBuf> = OnceLock::new();

const BATCH: u8 = 0;
const CREATE: u8 = 1;
const REMOVE: u8 = 2;

fn read_message(from: &mut impl Read) -> io::Result<Vec<u8>> {
    let mut n = [0; 4];
    from.read_exact(&mut n)?;
    let mut b = vec![0; u32::from_be_bytes(n) as usize];
    from.read_exact(&mut b)?;
    Ok(b)
}

/// What the process apart does, until whoever began it closes its input.
pub fn keep(path: &Path) -> io::Result<()> {
    let (mut from, mut to) = (io::stdin().lock(), io::stdout().lock());
    let mut disk: Option<Disk> = None;
    loop {
        let b = match read_message(&mut from) {
            Err(e) if e.kind() == ErrorKind::UnexpectedEof => return Ok(()),
            b => b?,
        };
        let (kind, rest) = b.split_first().ok_or(ErrorKind::InvalidData)?;
        let done = match *kind {
            BATCH => shelf::decode(rest).and_then(|ops| {
                if disk.is_none() {
                    disk = Some(Disk::open(path, true)?);
                }
                disk.as_ref().expect("just opened").run(&ops)
            }),
            CREATE => shelf::decode(rest).and_then(|ops| {
                match std::fs::create_dir(path.parent().ok_or(ErrorKind::InvalidInput)?) {
                    Err(e) if e.kind() != ErrorKind::AlreadyExists => return Err(e),
                    _ => {}
                }
                shelf::create(path, &ops, true).map(|_| vec![])
            }),
            REMOVE => std::fs::remove_file(path).map(|_| vec![]),
            _ => Err(ErrorKind::InvalidData.into()),
        };
        let b = shelf::encode_done(&done);
        to.write_all(&[&(b.len() as u32).to_be_bytes()[..], &b].concat())?;
        to.flush()?;
    }
}

struct Running {
    child: Child,
    to: ChildStdin,
    from: ChildStdout,
}

/// The file in a drive.
pub struct Apart {
    path: PathBuf,
    now: Option<Running>,
    left: Vec<Child>,
}

impl Apart {
    pub fn new(path: PathBuf) -> Self {
        Self { path, now: None, left: vec![] }
    }

    /// Those that a drive holds.
    fn waiting(&mut self) -> usize {
        self.left.retain_mut(|c| !matches!(c.try_wait(), Ok(Some(_))));
        self.left.len()
    }

    fn start(&mut self) -> io::Result<Running> {
        if self.waiting() >= LEFT {
            return Err(io::Error::other(format!("the drive does not answer, and {} attempts to use it are still waiting", self.left.len())));
        }
        let program: OsString = match PROGRAM.get() {
            Some(p) => p.into(),
            None => std::env::current_exe()?.into(),
        };
        let mut c = Command::new(program);
        c.arg(COMMAND).arg(&self.path).env_clear().stdin(Stdio::piped()).stdout(Stdio::piped()).kill_on_drop(true);
        if cfg!(unix) {
            c.current_dir("/");
        } else if let Some(root) = std::env::var_os("SystemRoot") {
            c.env("SystemRoot", root);
        }
        let mut child = c.spawn()?;
        let (to, from) = (child.stdin.take().ok_or(ErrorKind::BrokenPipe)?, child.stdout.take().ok_or(ErrorKind::BrokenPipe)?);
        Ok(Running { child, to, from })
    }

    async fn ask(&mut self, kind: u8, ops: &[Op]) -> io::Result<Vec<Vec<u8>>> {
        // It leaves its place while it is used: if this is not waited for until its end, it is another one next time.
        let mut r = match self.now.take() {
            Some(r) => r,
            None => self.start()?,
        };
        let body = shelf::encode(ops);
        let asked = async {
            r.to.write_all(&[&(body.len() as u32 + 1).to_be_bytes()[..], &[kind], &body].concat()).await?;
            r.to.flush().await?;
            let n = r.from.read_u32().await? as usize;
            if n > shelf::MOST + 4096 {
                return Err(ErrorKind::InvalidData.into());
            }
            let mut b = vec![0; n];
            r.from.read_exact(&mut b).await?;
            Ok(b)
        };
        let answer = match timeout(HUNG, asked).await {
            Ok(Ok(b)) => b,
            failed => {
                let _ = r.child.start_kill();
                self.left.push(r.child);
                return Err(match failed {
                    Ok(Err(e)) => e,
                    _ => io::Error::other(format!("the drive has not answered for {} s", HUNG.as_secs())),
                });
            }
        };
        let done = shelf::decode_done(&answer);
        if done.is_ok() {
            self.now = Some(r);
        } else {
            // With its file, which may be of a drive that was mounted again since.
            self.left.push(r.child);
            tokio::time::sleep(REST).await;
        }
        done
    }

    pub async fn create(&mut self, first: &[Op]) -> io::Result<()> {
        self.ask(CREATE, first).await.map(|_| ())
    }

    pub async fn remove(&mut self) -> io::Result<()> {
        self.ask(REMOVE, &[]).await.map(|_| ())
    }
}

impl Shelf for Apart {
    fn batch(&mut self, ops: Vec<Op>) -> Work<'_> {
        Box::pin(async move { self.ask(BATCH, &ops).await })
    }

    fn pending(&mut self) -> bool {
        self.waiting() > 0
    }
}

/// The file that a witness keeps.
pub struct Far {
    address: String,
    key: [u8; 32],
    store: [u8; 32],
    private: Secret,
    now: Option<Connection>,
}

impl Far {
    pub fn new(address: String, key: [u8; 32], store: [u8; 32], private: Secret) -> Self {
        Self { address, key, store, private, now: None }
    }
}

impl Shelf for Far {
    fn batch(&mut self, ops: Vec<Op>) -> Work<'_> {
        Box::pin(async move {
            let before = self.now.take();
            let asked = async {
                let mut c = match before {
                    Some(c) => c,
                    None => Connection::open(&self.address, &self.key, &self.private.0).await?,
                };
                let r = c.batch(&self.store, &ops).await?;
                Ok::<_, io::Error>((c, r))
            };
            match timeout(LOST, asked).await {
                Ok(Ok((c, r))) => {
                    self.now = Some(c);
                    Ok(r)
                }
                Ok(Err(e)) => {
                    tokio::time::sleep(REST).await;
                    Err(e)
                }
                Err(_) => Err(io::Error::other(format!("the witness has not answered for {} s", LOST.as_secs()))),
            }
        })
    }
}

/// Of the third vote that was chosen, on this node. `root`: where it has that location.
pub fn open(c: &Chosen, root: Option<&Path>, private: &Secret) -> Result<Box<dyn Shelf>, String> {
    match &c.kind {
        Kind::Drive { .. } => Ok(Box::new(Apart::new(c.file(root.ok_or("this node does not have that location")?)))),
        Kind::Witness { address, key } => Ok(Box::new(Far::new(address.clone(), key.0, c.nonce.0, private.clone()))),
    }
}

/// Beside the log of the node.
pub struct Note {
    path: PathBuf,
    nonce: [u8; 32],
}

fn note_path(log: &Path) -> PathBuf {
    log.with_extension("third.json")
}

impl Note {
    pub fn new(log: &Path, nonce: [u8; 32]) -> Self {
        Self { path: note_path(log), nonce }
    }

    /// Of another one, nothing. One that is damaged is not nothing: then that vote cannot be used.
    pub fn read(&self) -> io::Result<High> {
        match std::fs::read(&self.path) {
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(High::default()),
            b => {
                let (nonce, high): (String, High) = serde_json::from_slice(&b?)?;
                Ok(if nonce == crate::model::to_hex(&self.nonce) { high } else { High::default() })
            }
        }
    }
}

impl Memory for Note {
    fn save(&mut self, h: &High) -> Saved<'_> {
        let (path, bytes) = (self.path.clone(), serde_json::to_vec(&(crate::model::to_hex(&self.nonce), h)));
        Box::pin(async move {
            let bytes = bytes?;
            tokio::task::spawn_blocking(move || write_private(&path, &bytes).map_err(io::Error::other)).await.map_err(io::Error::other)?
        })
    }
}
