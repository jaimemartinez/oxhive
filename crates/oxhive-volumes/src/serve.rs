//! Answers the VM manager, and nobody else, about the pools that the administrator allows.

use crate::config::Config;
use crate::lvm;
use crate::proto::{Ask, Fault, Kind, MAX_QUESTION, MAX_SIZE, MIB, Pool, Result, State, Volume, Why, is_server, server_of};
use crate::run::{Lane, Turn, failed};
use crate::zfs;
use serde::Serialize;
use std::collections::HashMap;
use std::fs::{File, Permissions};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::{FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

const MAX_VOLUMES: usize = 2000;
const MAX_LOCKS: usize = 1000;
const MAX_TALKS: usize = 32;

pub struct Volumes {
    config: Config,
    lanes: HashMap<String, Lane>,
    /// For the socket, the locks and the links to the devices.
    dir: PathBuf,
    /// Where the tests have theirs.
    tools: Option<PathBuf>,
}

/// What is known of a pool while nobody else touches it.
struct Here<'a> {
    pool: &'a Pool,
    turn: Turn<'a>,
    state: State,
    uuids: HashMap<String, String>,
}

impl Here<'_> {
    fn volume(&self, name: &str) -> Result<Volume> {
        let found = self.state.volumes.iter().find(|v| v.name == name).cloned();
        found.ok_or_else(|| Fault::new(Why::Missing, format!("there is no volume {name} created by Oxhive in pool {}", self.pool.name)))
    }
}

impl Volumes {
    pub fn new(config: Config, dir: PathBuf, tools: Option<PathBuf>) -> Self {
        let lanes = config.pools.iter().map(|p| (p.name.clone(), Lane::default())).collect();
        Self { config, lanes, dir, tools }
    }

    fn folder(&self, pool: &Pool) -> PathBuf {
        self.dir.join("disks").join(&pool.name)
    }

    fn look<'a>(&'a self, pool: &str) -> Result<Here<'a>> {
        let pool = self.config.pools.iter().find(|p| p.name == pool).ok_or_else(|| Fault::new(Why::Refused, "that pool is not among those that the administrator allows"))?;
        let named = |e: Fault| if e.why == Why::Absent { Fault { message: format!("pool {} {}", pool.name, e.message), ..e } } else { e };
        let mut turn = self.lanes[&pool.name].turn(self.tools.clone()).map_err(named)?;
        let (mut state, uuids) = match pool.kind {
            Kind::Lvm => lvm::look(pool, &mut turn).map(|l| (l.state, l.uuids)),
            Kind::Zfs => zfs::look(pool, &mut turn).map(|s| (s, HashMap::new())),
        }
        .map_err(named)?;
        state.folder = self.folder(pool);
        Ok(Here { pool, turn, state, uuids })
    }

    fn answer(&self, ask: Ask) -> Result<serde_json::Value> {
        fn value(v: impl Serialize) -> Result<serde_json::Value> {
            serde_json::to_value(v).map_err(|e| failed(e.to_string()))
        }
        // Before anything else: from here on a name can be an argument.
        let (volume, size) = match &ask {
            Ask::Create { volume, size, .. } | Ask::Grow { volume, size, .. } => (Some(volume), *size),
            Ask::Open { volume, .. } | Ask::Delete { volume, .. } => (Some(volume), MIB),
            _ => (None, MIB),
        };
        if volume.is_some_and(|v| server_of(v).is_none()) {
            return Err(Fault::new(Why::Refused, "that is not the name of a volume of Oxhive"));
        }
        if size == 0 || size % MIB != 0 || size > MAX_SIZE {
            return Err(Fault::new(Why::Refused, "invalid size"));
        }
        match ask {
            Ask::Pools {} => value(&self.config.pools),
            Ask::Look { pool, server } => {
                if !is_server(&server) {
                    return Err(Fault::new(Why::Refused, "invalid server"));
                }
                let mut here = self.look(&pool)?;
                here.state.lock = self.lock_file(&pool, &server).map_err(|e| failed(format!("could not prepare the lock: {e}")))?;
                value(here.state)
            }
            Ask::Create { pool, volume, size } => {
                let mut h = self.look(&pool)?;
                if h.volume(&volume).is_ok() {
                    return Err(Fault::new(Why::Refused, format!("volume {volume} already exists")));
                }
                if h.state.volumes.len() >= MAX_VOLUMES {
                    return Err(Fault::new(Why::Refused, format!("pool {pool} has too many volumes")));
                }
                match h.pool.kind {
                    Kind::Lvm => lvm::create(h.pool, &mut h.turn, &volume, size)?,
                    Kind::Zfs => zfs::create(h.pool, &mut h.turn, &volume, size)?,
                }
                println!("Created {pool}/{volume}, {} MiB", size / MIB);
                drop(h);
                value(self.open(&pool, &volume)?)
            }
            Ask::Open { pool, volume } => value(self.open(&pool, &volume)?),
            Ask::Grow { pool, volume, size } => {
                let mut h = self.look(&pool)?;
                let now = h.volume(&volume)?.size;
                if size > now {
                    match h.pool.kind {
                        Kind::Lvm => lvm::grow(h.pool, &mut h.turn, &volume, size)?,
                        Kind::Zfs => zfs::grow(h.pool, &mut h.turn, &volume, size)?,
                    }
                    println!("Grew {pool}/{volume} from {} to {} MiB", now / MIB, size / MIB);
                }
                value(())
            }
            Ask::Delete { pool, volume } => {
                let mut h = self.look(&pool)?;
                h.volume(&volume)?;
                match h.pool.kind {
                    Kind::Lvm => lvm::delete(h.pool, &mut h.turn, &volume)?,
                    Kind::Zfs => zfs::delete(h.pool, &mut h.turn, &volume)?,
                }
                drop(h);
                if self.look(&pool)?.volume(&volume).is_ok() {
                    return Err(failed(format!("volume {volume} is still there after deleting it")));
                }
                let _ = std::fs::remove_file(self.dir.join("disks").join(&pool).join(&volume));
                println!("Deleted {pool}/{volume}");
                value(())
            }
        }
    }

    /// Gives the device to the VM manager. The node is the one that the kernel creates and
    /// removes with the volume: one of our own could end up leading to somebody else's.
    fn open(&self, pool: &str, volume: &str) -> Result<PathBuf> {
        let mut h = self.look(pool)?;
        h.volume(volume)?;
        let device = match h.pool.kind {
            Kind::Lvm => {
                lvm::activate(h.pool, &mut h.turn, volume)?;
                lvm::device(h.pool, volume)
            }
            Kind::Zfs => zfs::device(h.pool, volume),
        };
        // The system creates the link a moment after the device.
        let real = (0..250).find_map(|_| {
            let found = std::fs::canonicalize(&device).ok();
            if found.is_none() { std::thread::sleep(Duration::from_millis(20)) }
            found
        });
        let real = real.ok_or_else(|| failed(format!("the device of volume {volume} does not appear")))?;
        let io = |e: std::io::Error| failed(format!("could not open the device of volume {volume}: {e}"));
        // While it is open here, its number cannot become that of another.
        let flags = (rustix::fs::OFlags::NONBLOCK | rustix::fs::OFlags::NOFOLLOW).bits() as i32;
        let file = File::options().read(true).custom_flags(flags).open(&real).map_err(io)?;
        let meta = file.metadata().map_err(io)?;
        let is_it = match h.pool.kind {
            _ if !meta.file_type().is_block_device() => false,
            Kind::Lvm => {
                let (major, minor) = (rustix::fs::major(meta.rdev()), rustix::fs::minor(meta.rdev()));
                let uuid = std::fs::read_to_string(format!("/sys/dev/block/{major}:{minor}/dm/uuid")).unwrap_or_default();
                h.uuids.get(volume).is_some_and(|u| u == uuid.trim())
            }
            Kind::Zfs => zfs::name_of(&real.to_string_lossy(), &mut h.turn)? == format!("{}/{volume}", h.pool.of),
        };
        if !is_it {
            return Err(failed(format!("{} is not the device of volume {volume}", device.display())));
        }
        if meta.uid() != self.config.uid {
            std::os::unix::fs::fchown(&file, Some(self.config.uid), None).map_err(io)?;
        }
        self.link(&device, h.pool, volume).map_err(|e| failed(format!("could not link volume {volume}: {e}")))
    }

    fn link(&self, device: &Path, pool: &Pool, volume: &str) -> std::io::Result<PathBuf> {
        let folder = self.folder(pool);
        make_dir(&self.dir.join("disks"))?;
        make_dir(&folder)?;
        let link = folder.join(volume);
        if std::fs::read_link(&link).ok().as_deref() != Some(device) {
            let new = folder.join(".new");
            let _ = std::fs::remove_file(&new);
            std::os::unix::fs::symlink(device, &new)?;
            std::fs::rename(new, &link)?;
        }
        Ok(link)
    }

    fn lock_file(&self, pool: &str, server: &str) -> std::io::Result<PathBuf> {
        let folder = self.dir.join("locks");
        make_dir(&folder)?;
        let path = folder.join(format!("{pool}-{server}"));
        if !path.exists() {
            if std::fs::read_dir(&folder)?.count() >= MAX_LOCKS {
                return Err(std::io::Error::other("too many servers"));
            }
            let f = File::options().write(true).create(true).truncate(false).mode(0o400).open(&path)?;
            std::os::unix::fs::fchown(&f, Some(self.config.uid), None)?;
        }
        Ok(path)
    }

    fn attend(&self, s: UnixStream) -> std::io::Result<()> {
        let peer = rustix::net::sockopt::socket_peercred(&s)?.uid.as_raw();
        if peer != self.config.uid {
            eprintln!("Refused: user {peer} is not the one of the VM manager");
            return Ok(());
        }
        s.set_read_timeout(Some(Duration::from_secs(5)))?;
        s.set_write_timeout(Some(Duration::from_secs(5)))?;
        let mut line = vec![];
        BufReader::new((&s).take(MAX_QUESTION)).read_until(b'\n', &mut line)?;
        let ask = if line.ends_with(b"\n") { serde_json::from_slice(&line).ok() } else { None };
        let answer = ask.ok_or_else(|| Fault::new(Why::Refused, "the question is not understood")).and_then(|a| self.answer(a));
        if let Err(e) = &answer
            && e.why == Why::Failed
        {
            eprintln!("Failed: {e}");
        }
        (&s).write_all(&serde_json::to_vec(&answer)?)
    }

    pub fn serve(self) -> anyhow::Result<()> {
        make_dir(&self.dir)?;
        let path = self.dir.join("vm.sock");
        // Left by a previous run. Anything else is not ours to delete.
        if std::fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_socket()) {
            std::fs::remove_file(&path)?;
        }
        let listener = UnixListener::bind(&path)?;
        // Who may ask is decided for each connection: this is only to be found.
        std::fs::set_permissions(&path, Permissions::from_mode(0o666))?;
        println!("Serving {} pools at {}", self.config.pools.len(), path.display());
        let (this, talks) = (Arc::new(self), Arc::new(AtomicUsize::new(0)));
        for s in listener.incoming() {
            let Ok(s) = s else {
                std::thread::sleep(Duration::from_millis(100));
                continue;
            };
            let place = Place::take(&talks);
            // It is told by closing: only a broken manager asks so much at once.
            let Some(place) = place else { continue };
            let this = this.clone();
            std::thread::spawn(move || {
                let _place = place;
                let _ = this.attend(s);
            });
        }
        Ok(())
    }

    /// For the administrator: what is allowed and how it is.
    pub fn check(&self) -> bool {
        let size = |b: u64| if b < 1 << 30 { format!("{} MiB", b >> 20) } else { format!("{} GiB", b >> 30) };
        let mut good = true;
        println!("Served to user {}", self.config.uid);
        for p in &self.config.pools {
            match self.look(&p.name) {
                Ok(h) => {
                    println!("{} ({}): {} free of {}, {} volumes", p.name, p.of, size(h.state.free), size(h.state.total), h.state.volumes.len());
                    h.state.warnings.iter().for_each(|w| println!("  {w}"));
                }
                Err(e) => {
                    good = false;
                    println!("{} ({}): {e}", p.name, p.of);
                }
            }
        }
        good
    }
}

struct Place(Arc<AtomicUsize>);

impl Place {
    fn take(all: &Arc<AtomicUsize>) -> Option<Self> {
        let place = Self(all.clone());
        (all.fetch_add(1, Ordering::SeqCst) < MAX_TALKS).then_some(place)
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

fn make_dir(path: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(path)?;
    std::fs::set_permissions(path, Permissions::from_mode(0o755))
}
