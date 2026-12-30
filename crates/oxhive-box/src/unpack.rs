//! Unpacks an image in the disk of a container, in a process that is already as confined as the
//! container will be: its root is nobody in the node, it sees no other folder nor any network, and
//! the size of the disk is the most it can write. Whoever made the image chose everything that is
//! read here.

use crate::proto::{Kind, Result, failed, refused};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt, fchown, lchown, symlink};
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

/// Entries of all the layers. The disk limits the files, but not how many times they are replaced.
const MAX_ENTRIES: u64 = 4_000_000;
/// Compressed data this many times larger than the disk is not an image.
const MAX_TIMES: u64 = 8;
const MEMORY: u64 = 1 << 30;
/// How far back a piece of zstd may look, which is what is kept of it in memory: what the program `zstd` admits if nothing is said.
const WINDOW: u64 = 128 << 20;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Pack {
    Plain,
    Gzip,
    Zstd,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Layer {
    pub pack: Pack,
    /// How many bytes of the input are its own. Without it, up to the end.
    pub size: Option<u64>,
    /// Of its contents once open.
    pub plain: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Job {
    pub at: PathBuf,
    pub kind: Kind,
    pub layers: Vec<Layer>,
    pub disk: u64,
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Unpacked {
    pub entries: u64,
    /// Devices, which no container has.
    pub left_out: u64,
    /// For a system, the signal that switches it off.
    pub stop: Option<i32>,
}

fn os(r: libc::c_int) -> std::io::Result<()> {
    if r == 0 { Ok(()) } else { Err(std::io::Error::last_os_error()) }
}

fn limit(what: libc::__rlimit_resource_t, most: u64) -> std::io::Result<()> {
    let l = libc::rlimit { rlim_cur: most, rlim_max: most };
    // SAFETY: it only reads the structure.
    os(unsafe { libc::setrlimit(what, &l) })
}

/// Users of its own, with nobody in them until somebody outside decides it. For the process `hold`
/// it is all there is.
pub fn separate(flags: libc::c_int) -> std::io::Result<()> {
    // SAFETY: these programs have a single thread when they call it.
    os(unsafe { libc::unshare(libc::CLONE_NEWUSER | flags) })?;
    let mut out = std::io::stdout();
    out.write_all(b"r")?;
    out.flush()
}

/// The whole process `oxhive-box unpack`.
pub fn main() -> Result<Unpacked> {
    separate(libc::CLONE_NEWNS | libc::CLONE_NEWNET | libc::CLONE_NEWIPC | libc::CLONE_NEWUTS)?;
    let mut input = BufReader::with_capacity(1 << 20, std::io::stdin());
    let mut line = String::new();
    input.by_ref().take(1 << 20).read_line(&mut line)?;
    let job: Job = serde_json::from_str(&line)?;
    // SAFETY: plain calls with numbers.
    unsafe {
        os(libc::setgroups(0, std::ptr::null()))?;
        os(libc::setresgid(0, 0, 0))?;
        os(libc::setresuid(0, 0, 0))?;
        os(libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0))?;
        // Without whoever feeds it, it would only keep the disk busy for the next one. After the changes
        // of user, which forget it.
        os(libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL, 0, 0, 0))?;
        libc::umask(0);
    }
    // From here on, no link leads anywhere else.
    std::os::unix::fs::chroot(&job.at)?;
    std::env::set_current_dir("/")?;
    limit(libc::RLIMIT_AS, MEMORY)?;
    limit(libc::RLIMIT_NOFILE, 64)?;
    limit(libc::RLIMIT_CORE, 0)?;
    let mut u = unpack(&job, &mut input)?;
    let _ = std::fs::remove_dir("/lost+found");
    if job.kind == Kind::System {
        u.stop = Some(adapt()?);
    }
    rustix::fs::syncfs(File::open("/")?).map_err(std::io::Error::from)?;
    Ok(u)
}

/// Counts and adds up what goes by.
struct Gauge<R> {
    from: R,
    sum: Sha256,
    left: u64,
}

impl<R: Read> Read for Gauge<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.from.read(buf)?;
        self.left = self.left.checked_sub(n as u64).ok_or_else(|| std::io::Error::other("the image opens to much more than fits in the disk"))?;
        self.sum.update(&buf[..n]);
        Ok(n)
    }
}

/// zstd allows several pieces in a row, and some that are not data.
struct Zstd<R> {
    from: R,
    d: ruzstd::decoding::FrameDecoder,
    open: bool,
}

impl<R> Zstd<R> {
    fn new(from: R) -> Self {
        let mut d = ruzstd::decoding::FrameDecoder::new();
        d.set_max_window_size(WINDOW);
        Self { from, d, open: false }
    }
}

impl<R: BufRead> Read for Zstd<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        use ruzstd::decoding::{BlockDecodingStrategy, errors::{FrameDecoderError, ReadFrameHeaderError}};
        let other = |e: FrameDecoderError| std::io::Error::other(e.to_string());
        loop {
            while self.open && self.d.can_collect() < buf.len() && !self.d.is_finished() {
                let more = buf.len() - self.d.can_collect();
                self.d.decode_blocks(&mut self.from, BlockDecodingStrategy::UptoBytes(more)).map_err(other)?;
            }
            if self.open && self.d.can_collect() > 0 || buf.is_empty() {
                return self.d.read(buf);
            }
            self.open = false;
            if self.from.fill_buf()?.is_empty() {
                return Ok(0);
            }
            match self.d.reset(&mut self.from) {
                Ok(()) => self.open = true,
                Err(FrameDecoderError::ReadFrameHeaderError(ReadFrameHeaderError::SkipFrame { length, .. })) => {
                    std::io::copy(&mut self.from.by_ref().take(length.into()), &mut std::io::sink())?;
                }
                Err(e) => return Err(other(e)),
            }
        }
    }
}

/// The checksum of what was in it, and what may still come out of the others.
fn part(pack: Pack, own: &mut impl BufRead, left: u64, u: &mut Unpacked) -> std::io::Result<(String, u64)> {
    let from: Box<dyn Read + '_> = match pack {
        Pack::Plain => Box::new(own),
        Pack::Gzip => Box::new(flate2::bufread::MultiGzDecoder::new(own)),
        Pack::Zstd => Box::new(Zstd::new(own)),
    };
    let mut g = Gauge { from, sum: Sha256::new(), left };
    layer(&mut g, u)?;
    // What is left after the end is part of the sum.
    std::io::copy(&mut g, &mut std::io::sink())?;
    Ok((hex(&g.sum.finalize()), g.left))
}

fn unpack(job: &Job, input: &mut impl BufRead) -> Result<Unpacked> {
    let mut u = Unpacked::default();
    let mut left = job.disk.saturating_mul(MAX_TIMES);
    for (i, l) in job.layers.iter().enumerate() {
        let mut own = input.by_ref().take(l.size.unwrap_or(u64::MAX));
        let (sum, rest) = part(l.pack, &mut own, left, &mut u).map_err(|e| why(i, e))?;
        std::io::copy(&mut own, &mut std::io::sink())?;
        left = rest;
        if l.plain.as_ref().is_some_and(|p| *p != format!("sha256:{sum}")) {
            return Err(refused(format!("part {} of the image does not have the contents that the image declares", i + 1)));
        }
    }
    Ok(u)
}

fn why(i: usize, e: std::io::Error) -> crate::proto::Fault {
    match e.raw_os_error() {
        Some(libc::ENOSPC) => refused("the image does not fit in the disk of the container. Give it a larger one"),
        _ => failed(format!("part {} of the image cannot be unpacked: {e}", i + 1)),
    }
}

pub fn hex(b: &[u8]) -> String {
    b.iter().map(|b| format!("{b:02x}")).collect()
}

/// The place of an entry, without anything that goes up. Links of the image itself are followed
/// for its folders, as every other program does; outside there is nothing they could lead to.
fn place(raw: &Path) -> Option<PathBuf> {
    let mut out = PathBuf::from("/");
    for c in raw.components() {
        match c {
            Component::Normal(n) => out.push(n),
            Component::CurDir | Component::RootDir => {}
            _ => return None,
        }
    }
    (raw.as_os_str().len() < 4096).then_some(out)
}

fn remove(p: &Path) -> std::io::Result<()> {
    match std::fs::symlink_metadata(p) {
        Ok(m) if m.is_dir() => std::fs::remove_dir_all(p),
        Ok(_) => std::fs::remove_file(p),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

fn layer(from: &mut dyn Read, u: &mut Unpacked) -> std::io::Result<()> {
    let bad = |m: &str| std::io::Error::other(m.to_string());
    let mut archive = tar::Archive::new(from);
    // Folders get their date at the end, because writing in them changes it.
    let mut dates: Vec<(PathBuf, u64)> = vec![];
    // Of this layer: a mark that empties a folder is about the layers below.
    let mut fresh: HashSet<PathBuf> = HashSet::new();
    for e in archive.entries()? {
        let mut e = e?;
        u.entries += 1;
        if u.entries > MAX_ENTRIES {
            return Err(bad("the image has too many files"));
        }
        let path = place(&e.path()?).ok_or_else(|| bad("a file of the image has a path that goes out of it"))?;
        let Some(name) = path.file_name().map(|n| n.as_bytes().to_vec()) else {
            meta(&mut e, Path::new("/"), true)?;
            continue;
        };
        let dir = path.parent().unwrap_or(Path::new("/")).to_path_buf();
        if name == b".wh..wh..opq" {
            for x in std::fs::read_dir(&dir).into_iter().flatten().flatten().filter(|x| !fresh.contains(&x.path())) {
                remove(&x.path())?;
            }
            continue;
        }
        if let Some(gone) = name.strip_prefix(b".wh.") {
            if !matches!(gone, b"" | b"." | b"..") {
                remove(&dir.join(std::ffi::OsStr::from_bytes(gone)))?;
            }
            continue;
        }
        if !dir.is_dir() {
            std::fs::create_dir_all(&dir)?;
        }
        fresh.insert(path.clone());
        let kind = e.header().entry_type();
        if kind.is_dir() {
            if !std::fs::symlink_metadata(&path).is_ok_and(|m| m.is_dir()) {
                // A folder over a link to a folder keeps the link: it is how /bin becomes /usr/bin.
                if !path.is_dir() {
                    remove(&path)?;
                    std::fs::create_dir(&path)?;
                }
            }
            meta(&mut e, &path, true)?;
            dates.push((path, e.header().mtime().unwrap_or(0)));
            continue;
        }
        if kind.is_file() || kind.is_contiguous() || kind.is_gnu_sparse() {
            remove(&path)?;
            let mut f = OpenOptions::new().write(true).create_new(true).mode(0o600).custom_flags(libc::O_NOFOLLOW).open(&path)?;
            std::io::copy(&mut e, &mut f)?;
            drop(f);
            meta(&mut e, &path, false)?;
            date(&path, e.header().mtime().unwrap_or(0));
        } else if kind.is_symlink() {
            let to = e.link_name()?.ok_or_else(|| bad("a link of the image leads nowhere"))?.into_owned();
            remove(&path)?;
            symlink(&to, &path)?;
            lchown(&path, Some(id(e.header().uid()?)?), Some(id(e.header().gid()?)?))?;
        } else if kind.is_hard_link() {
            let to = e.link_name()?.and_then(|l| place(&l)).ok_or_else(|| bad("a link of the image leads out of it"))?;
            if to != path {
                remove(&path)?;
                std::fs::hard_link(&to, &path)?;
            }
        } else if kind.is_fifo() {
            remove(&path)?;
            rustix::fs::mknodat(rustix::fs::CWD, &path, rustix::fs::FileType::Fifo, rustix::fs::Mode::from_raw_mode(0o600), 0)?;
            meta(&mut e, &path, false)?;
        } else {
            u.left_out += 1;
        }
    }
    for (p, t) in dates.iter().rev() {
        date(p, *t);
    }
    Ok(())
}

fn id(n: u64) -> std::io::Result<u32> {
    u32::try_from(n).ok().filter(|n| *n < crate::config::RANGE).ok_or_else(|| std::io::Error::other(format!("a file of the image belongs to user {n}, and a container only has {}", crate::config::RANGE)))
}

/// Owner, attributes and permissions, in that order: changing the owner takes the others away.
fn meta<R: Read>(e: &mut tar::Entry<R>, path: &Path, dir: bool) -> std::io::Result<()> {
    let (uid, gid, mode) = (id(e.header().uid()?)?, id(e.header().gid()?)?, e.header().mode()? & 0o7777);
    let mut extra = vec![];
    for x in e.pax_extensions()?.into_iter().flatten().flatten() {
        if let Some(k) = x.key().ok().and_then(|k| k.strip_prefix("SCHILY.xattr.")).filter(|k| *k == "security.capability" || k.starts_with("user.")) {
            extra.push((k.to_string(), x.value_bytes().to_vec()));
        }
    }
    let f = OpenOptions::new().read(true).custom_flags((libc::O_NOFOLLOW * i32::from(!dir)) | libc::O_NONBLOCK).open(path)?;
    fchown(&f, Some(uid), Some(gid))?;
    for (k, v) in extra {
        // Without them a program loses a permission that it may not even need.
        let _ = rustix::fs::fsetxattr(&f, k, &v, rustix::fs::XattrFlags::empty());
    }
    f.set_permissions(std::fs::Permissions::from_mode(mode))
}

fn date(path: &Path, secs: u64) {
    let t = std::time::UNIX_EPOCH + Duration::from_secs(secs.min(1 << 40));
    if let Ok(f) = OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(path) {
        let _ = f.set_times(std::fs::FileTimes::new().set_modified(t).set_accessed(t));
    }
}

/// Makes a system at home in a container: its address is given from outside, because in there nobody
/// may touch the network cards. Returns the signal that switches it off.
fn adapt() -> Result<i32> {
    let init = std::fs::canonicalize("/sbin/init").map_err(|_| refused("that image has no system to start: it has no /sbin/init"))?;
    let _ = remove(Path::new("/etc/resolv.conf"));
    File::create("/etc/resolv.conf")?.set_permissions(std::fs::Permissions::from_mode(0o644))?;
    if init.as_os_str().as_bytes().windows(7).any(|w| w == b"systemd") {
        // Empty, it makes one of its own. Without the file it is the first time of a computer, and it stops
        // to ask for the language and the password in a screen that nobody looks at.
        let _ = remove(Path::new("/etc/machine-id"));
        File::create("/etc/machine-id")?.set_permissions(std::fs::Permissions::from_mode(0o444))?;
        let units = "/etc/systemd/system";
        std::fs::create_dir_all(units)?;
        for unit in ["systemd-networkd.service", "systemd-networkd.socket", "systemd-networkd-wait-online.service", "systemd-resolved.service", "networking.service", "console-getty.service", "systemd-firstboot.service"] {
            let at = Path::new(units).join(unit);
            remove(&at)?;
            symlink("/dev/null", at)?;
        }
        return Ok(libc::SIGRTMIN() + 3);
    }
    for level in ["boot", "default"] {
        let _ = remove(&Path::new("/etc/runlevels").join(level).join("networking"));
    }
    Ok(libc::SIGUSR2)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_never_goes_up() {
        assert_eq!(place(Path::new("./a/./b")), Some("/a/b".into()));
        assert_eq!(place(Path::new("/etc/x")), Some("/etc/x".into()));
        for bad in ["../x", "a/../../x", "/.."] {
            assert_eq!(place(Path::new(bad)), None, "{bad}");
        }
    }

    #[test]
    fn zstd_in_several_pieces() {
        // Two frames of "ab\n" with something that is not data between them.
        let one = [0x28, 0xb5, 0x2f, 0xfd, 0x20, 0x03, 0x19, 0x00, 0x00, b'a', b'b', b'\n'];
        let mut all = one.to_vec();
        all.extend([0x50, 0x2a, 0x4d, 0x18, 2, 0, 0, 0, 9, 9]);
        all.extend(one);
        let mut out = String::new();
        Zstd::new(&all[..]).read_to_string(&mut out).unwrap();
        assert_eq!(out, "ab\nab\n");
    }

    /// A block of zstd has at most 128 KiB inside, whatever it says.
    #[test]
    fn a_block_of_zstd_opens_to_no_more_than_it_may() {
        let open = |times: u8, extra: u16| {
            // So many times one letter and then that letter again, `extra` more than 65539 times.
            let mut block = vec![1 | times << 3, b'a', times, 0x54, 1, 0, 52];
            (0..times).for_each(|_| block.extend(extra.to_le_bytes()));
            block.push(1);
            let mut all = vec![0x28, 0xb5, 0x2f, 0xfd, 0, 0x50, 5 | (block.len() as u8) << 3, 0, 0];
            all.extend(block);
            let mut out = vec![];
            Zstd::new(&all[..]).read_to_end(&mut out).map(|_| out)
        };
        assert_eq!(open(1, 0).unwrap(), vec![b'a'; 65540]);
        assert!(open(4, u16::MAX).is_err());
    }

    #[test]
    fn zstd_does_not_look_further_back_than_it_may() {
        // Three bytes, in a piece that says how much has to be kept: 128 and 256 MiB.
        let open = |window: u8| {
            let all = [0x28, 0xb5, 0x2f, 0xfd, 0, window, 0x19, 0, 0, b'a', b'b', b'\n'];
            let mut out = vec![];
            Zstd::new(&all[..]).read_to_end(&mut out).map(|_| out)
        };
        assert_eq!(open(17 << 3).unwrap(), b"ab\n");
        assert!(open(18 << 3).is_err());
    }

    #[test]
    fn stops_when_it_opens_to_too_much() {
        let mut g = Gauge { from: std::io::repeat(0), sum: Sha256::new(), left: 1 << 20 };
        assert!(std::io::copy(&mut g, &mut std::io::sink()).is_err());
    }
}
