// Own
//! The disks of a machine that goes to another computer, and comes back if it could not.
//!
//! To let go of them closes them whole, and to take them opens them again whole, so that nothing of what an image keeps in memory has to be remembered as old. All of a machine go
//! together: with one that cannot, none is let go of or taken.
//!
//! Whoever asks has seen to it that nothing is under way in any of them. What comes late does not reach the image: it is an error.

use crate::bytes::{Bytes, Zeros};
use crate::door::Leave;
use crate::error::code::{EPERM, ESTALE};
use crate::file::Access;
use crate::jobs::Noted;
use crate::node::{Node, Preallocation, Status};
use crate::open::{Names, Want, from_options, open, open_with};
use crate::options::Flat;
use crate::{Error, Result};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// For what has no work to wait for but that of the drive.
const SOON: Duration = Duration::from_secs(30);

/// What opens a disk.
#[derive(Clone, Debug)]
pub enum How {
    Name(String),
    /// A name, with more options for what is there.
    With(String, Flat),
    Options(Flat),
}

/// A disk, as it was asked for. Those that are over others by their names (`id`) come after them. `want.names` is not looked at.
#[derive(Clone, Debug)]
pub struct Asked {
    pub id: String,
    pub how: How,
    pub want: Want,
}

/// Each one with its `id`, in the order in which they were asked for.
pub type Disks = Vec<(String, Arc<dyn Node>)>;

/// Its device and its number, or those of the drive that it is.
type File = (u64, u64);

struct One {
    asked: Asked,
    len: u64,
    file: Option<File>,
    /// All the files that it is in: that one, and the one that says where its data are, if it is another.
    files: Vec<File>,
    reach: Option<bool>,
    /// The files behind it, if it was open here.
    behind: Option<Vec<Option<File>>>,
}

impl One {
    fn of(asked: Asked, n: &dyn Node) -> Self {
        let files = [Some(n.file()), n.other_file()].into_iter().flatten().filter_map(|f| number_of(&**f)).collect();
        Self { asked, len: n.len(), file: file_of(n), files, reach: reach(n), behind: None }
    }
}

/// Disks that another computer may have now.
#[derive(Default)]
pub struct Away(Vec<One>);

/// What a disk is, of one that another computer has: it says no to everything else.
struct Shown {
    format: &'static str,
    len: u64,
    writable: bool,
    file: Arc<dyn Bytes>,
}
const NOT_HERE: &str = "Another computer has the disk";
fn no<T>() -> Result<T> {
    Err(Error::new(EPERM, NOT_HERE))
}
impl Node for Shown {
    fn format(&self) -> &'static str {
        self.format
    }
    fn len(&self) -> u64 {
        self.len
    }
    /// As it will be when it is here.
    fn writable(&self) -> bool {
        self.writable
    }
    fn read(&self, _: u64, _: &mut [u8]) -> Result<()> {
        no()
    }
    fn write(&self, _: u64, _: &[u8]) -> Result<()> {
        no()
    }
    fn zero(&self, _: u64, _: u64, _: Zeros) -> Result<()> {
        no()
    }
    fn discard(&self, _: u64, _: u64) -> Result<()> {
        no()
    }
    fn flush(&self) -> Result<()> {
        no()
    }
    fn resize(&self, _: u64, _: Preallocation) -> Result<()> {
        no()
    }
    fn status(&self, _: u64, _: u64) -> Result<Status> {
        no()
    }
    fn file(&self) -> &Arc<dyn Bytes> {
        &self.file
    }
}

/// Why none was let go of.
pub enum Refused {
    /// They are here, as open as before. They may not be the same nodes that were given.
    Here(Error, Disks),
    /// One could not give up its locks, and then one could not be taken again. Nothing that was written is lost, and `take` can be asked once more.
    Lost(Error, Away),
}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (Self::Here(e, _) | Self::Lost(e, _)) = self;
        e.fmt(f)
    }
}
impl std::fmt::Debug for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let what = if matches!(self, Self::Here(..)) { "Here" } else { "Lost" };
        write!(f, "{what}({self})")
    }
}

#[cfg(target_os = "linux")]
fn number_of(file: &dyn Bytes) -> Option<File> {
    use rustix::fs::{FileType, fstat};
    let s = fstat(file.descriptor()?.0).ok()?;
    let own = FileType::from_raw_mode(s.st_mode) == FileType::RegularFile;
    Some(if own { (s.st_dev as _, s.st_ino as _) } else { (u64::MAX, s.st_rdev as _) })
}
#[cfg(not(target_os = "linux"))]
fn number_of(_: &dyn Bytes) -> Option<File> {
    None
}
fn file_of(node: &dyn Node) -> Option<File> {
    number_of(&**node.file())
}

/// Of one that is over several or has several files, that of the one that keeps out the least.
fn reach(node: &dyn Node) -> Option<bool> {
    let several = node.several();
    let all: Vec<_> = if several.is_empty() {
        [Some(node.file()), node.other_file()].into_iter().flatten().map(|f| f.locks_reach()).collect()
    } else {
        several.iter().map(|(_, n)| reach(&**n)).collect()
    };
    if all.contains(&Some(false)) { Some(false) } else { all.into_iter().collect::<Option<Vec<_>>>().map(|_| true) }
}

/// One step for all, first those that are over others. All of them, also after one that could not.
fn each(disks: &Disks, how: Leave) -> Result<()> {
    let mut done = Ok(());
    for (id, n) in disks.iter().rev() {
        done = done.and(n.let_go(how).map_err(|e| e.before(format!("'{id}': "))));
    }
    done
}

/// Of some that were just opened here, and that nobody uses.
fn let_all_go(disks: &Disks) -> Result<()> {
    let done = each(disks, Leave::Wait(Instant::now() + SOON));
    each(disks, Leave::Go).and(done)
}

fn files_behind(node: &Arc<dyn Node>) -> Vec<Option<File>> {
    std::iter::successors(node.backing(), |n| n.backing()).map(|n| file_of(&*n)).collect()
}

fn open_all<'a>(all: impl Iterator<Item = &'a Asked>, with: impl Fn(Access) -> Access) -> Result<Disks> {
    let mut disks = Disks::new();
    for a in all {
        let names = Arc::new(Names(disks.iter().cloned().collect::<HashMap<_, _>>()));
        let want = Want { access: with(a.want.access), names, ..a.want.clone() };
        let node = match &a.how {
            How::Name(name) => open(name, &want),
            How::With(name, more) => open_with(name, more.clone(), &want),
            How::Options(o) => from_options(o.clone(), &want),
        };
        match node {
            // With its notes, also for those that are over it: it is the same one for all.
            Ok(node) => disks.push((a.id.clone(), Noted::over(node))),
            Err(e) => {
                _ = let_all_go(&disks);
                return Err(e.before(format!("'{}': ", a.id)));
            }
        }
    }
    Ok(disks)
}

impl Away {
    /// For a machine that comes from another computer, which has them still. They are looked at, to know that they can be opened and what they are, without a lock and without writing.
    /// What is told is for that alone: the nodes say no to everything.
    pub fn waiting(asked: Vec<Asked>) -> Result<(Self, Disks)> {
        let disks = open_all(asked.iter(), |a| Access { write: false, resize: false, still: false, share: true, look: true, ..a })?;
        let away = Self::of(asked, &disks);
        let_all_go(&disks)?;
        Ok((away, disks))
    }

    /// One more for a machine that comes, over those that are here already with the names `over`, and what it is. The others are left as they are.
    pub fn add(&mut self, asked: Asked, over: &[String]) -> Result<Arc<dyn Node>> {
        let below = self.0.iter().map(|o| &o.asked).filter(|a| over.contains(&a.id));
        let disks = open_all(below.chain([&asked]), |a| Access { write: false, resize: false, still: false, share: true, look: true, ..a })?;
        let mut one = None;
        if let Some((_, n)) = disks.last() {
            let shown = Shown { format: n.format(), len: n.len(), writable: asked.want.access.write, file: n.file().clone() };
            one = Some((One::of(asked, &**n), shown));
        }
        let_all_go(&disks)?;
        let (one, shown) = one.ok_or_else(|| Error::new(EPERM, NOT_HERE))?;
        self.0.push(one);
        Ok(Arc::new(shown))
    }
    /// It is not of the machine any more.
    pub fn remove(&mut self, id: &str) {
        self.0.retain(|o| o.asked.id != id);
    }
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    fn of(asked: Vec<Asked>, disks: &Disks) -> Self {
        Self(asked.into_iter().zip(disks).map(|(asked, (_, n))| One::of(asked, &**n)).collect())
    }

    /// It is one that an image after it is in, which makes it longer as it needs.
    fn grows(&self, i: usize) -> bool {
        let one = self.0.get(i).and_then(|o| o.file);
        one.is_some_and(|f| self.0.iter().skip(i + 1).any(|o| o.files.contains(&f)))
    }

    /// All that was written is on the drives, the images say that they were left well, and nobody here has them locked. Nobody new can use them from the first
    /// moment on, and those that are using them end first. If one does not in that time, or something cannot be written, all goes on as before: who came
    /// meanwhile waited, and is served. What the drive itself takes to write it all is not cut short. Who goes straight to the file counts only if it says it,
    /// with `Plain::begin`.
    pub fn let_go(disks: Vec<(Asked, Arc<dyn Node>)>, limit: Duration) -> std::result::Result<Self, Refused> {
        let (asked, nodes): (Vec<_>, Vec<_>) = disks.into_iter().unzip();
        let disks: Disks = asked.iter().map(|a| a.id.clone()).zip(nodes).collect();
        let mut away = Self::of(asked, &disks);
        for (o, (_, n)) in away.0.iter_mut().zip(&disks) {
            o.behind = Some(files_behind(n));
        }
        let until = Instant::now() + limit;
        // Several may be over the same one, so all are shut before anything that is below.
        if let Err(e) = each(&disks, Leave::Shut(until)).and_then(|()| each(&disks, Leave::Wait(until))) {
            _ = each(&disks, Leave::Back);
            return Err(Refused::Here(e, disks));
        }
        let Err(why) = each(&disks, Leave::Go) else { return Ok(away) };
        drop(disks);
        Err(match away.take() {
            Ok(disks) => Refused::Here(why, disks),
            Err(_) => Refused::Lost(why, away),
        })
    }

    /// Disks that this machine cannot use any more ([`Node::lost`] of one of them): nothing of them is written, not even what was in memory, and whoever still has them gets an error. To
    /// take them again is to open them as they are now. A machine that was using them has to begin anew, because another one may have written in them.
    pub fn lost(disks: Vec<(Asked, Arc<dyn Node>)>) -> Self {
        let (asked, nodes): (Vec<_>, Vec<_>) = disks.into_iter().unzip();
        let disks: Disks = asked.iter().map(|a| a.id.clone()).zip(nodes).collect();
        let mut away = Self::of(asked, &disks);
        for (o, (_, n)) in away.0.iter_mut().zip(&disks) {
            o.behind = Some(files_behind(n));
        }
        // The locks that are still there are given up. Of the others it is an error, and there is nothing to do.
        _ = each(&disks, Leave::Go);
        away
    }

    /// For each disk, whether its lock also keeps the other computer out, so that two machines cannot write in it at once. No: only who moves the machine sees to
    /// it. None: it cannot be told, and it is to be taken for a no.
    pub fn locks_reach(&self) -> impl Iterator<Item = (&str, Option<bool>)> {
        self.0.iter().map(|o| (o.asked.id.as_str(), o.reach))
    }

    /// Locked first, and then read from the drive. After an error none is locked, and it can be asked again.
    pub fn take(&self) -> Result<Disks> {
        let disks = open_all(self.0.iter().map(|o| &o.asked), |a| Access { fresh: true, ..a })?;
        for (i, (o, (id, n))) in self.0.iter().zip(&disks).enumerate() {
            let why = if o.file.is_some() && file_of(&**n) != o.file {
                "There is another file with that name"
            } else if n.len() != o.len && !self.grows(i) {
                "The disk has another size"
            } else if o.behind.as_ref().is_some_and(|b| *b != files_behind(n)) {
                "What is behind it is another disk"
            } else {
                continue;
            };
            _ = let_all_go(&disks);
            return Err(Error::new(ESTALE, format!("'{id}': {why}")));
        }
        Ok(disks)
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests;
