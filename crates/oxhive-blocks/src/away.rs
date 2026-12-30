// Own
//! The disks of a machine that goes to another computer, and comes back if it could not.
//!
//! To let go of them closes them whole, and to take them opens them again whole, so that nothing of what an image keeps in memory has to be remembered as old. All of a machine go
//! together: with one that cannot, none is let go of or taken.
//!
//! Whoever asks has seen to it that nothing is under way in any of them. What comes late does not reach the image: it is an error.

use crate::error::code::ESTALE;
use crate::file::Access;
use crate::node::Node;
use crate::open::{Names, Want, from_options, open};
use crate::options::Flat;
use crate::{Error, Result};
use std::collections::HashMap;
use std::sync::Arc;

/// What opens a disk.
#[derive(Clone, Debug)]
pub enum How {
    Name(String),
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
}

/// Disks that another computer may have now.
pub struct Away(Vec<One>);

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
fn file_of(node: &dyn Node) -> Option<File> {
    use rustix::fs::{FileType, fstat};
    let s = fstat(node.file().descriptor()?.0).ok()?;
    let own = FileType::from_raw_mode(s.st_mode) == FileType::RegularFile;
    Some(if own { (s.st_dev as _, s.st_ino as _) } else { (u64::MAX, s.st_rdev as _) })
}
#[cfg(not(target_os = "linux"))]
fn file_of(_: &dyn Node) -> Option<File> {
    None
}

fn let_all_go(disks: &Disks) -> Result<()> {
    // First those that are over others. All of them, also after one that could not.
    let mut done = Ok(());
    for (_, n) in disks.iter().rev() {
        done = done.and(n.let_go());
    }
    done
}

fn open_all<'a>(all: impl Iterator<Item = &'a Asked>, with: impl Fn(Access) -> Access) -> Result<Disks> {
    let mut disks = Disks::new();
    for a in all {
        let names = Arc::new(Names(disks.iter().cloned().collect::<HashMap<_, _>>()));
        let want = Want { access: with(a.want.access), names, ..a.want.clone() };
        let node = match &a.how {
            How::Name(name) => open(name, &want),
            How::Options(o) => from_options(o.clone(), &want),
        };
        match node {
            Ok(node) => disks.push((a.id.clone(), node)),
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

    fn of(asked: Vec<Asked>, disks: &Disks) -> Self {
        Self(asked.into_iter().zip(disks).map(|(asked, (_, n))| One { asked, len: n.len(), file: file_of(&**n) }).collect())
    }

    /// All that was written is on the drives, the images say that they were left well, and nobody here has them locked.
    pub fn let_go(disks: Vec<(Asked, Arc<dyn Node>)>) -> std::result::Result<Self, Refused> {
        let (asked, nodes): (Vec<_>, Vec<_>) = disks.into_iter().unzip();
        let disks: Disks = asked.iter().map(|a| a.id.clone()).zip(nodes).collect();
        // One that was closed goes on as before if it is written again.
        for (id, n) in disks.iter().rev().filter(|(_, n)| n.writable()) {
            if let Err(e) = n.close() {
                return Err(Refused::Here(e.before(format!("'{id}': ")), disks));
            }
        }
        let away = Self::of(asked, &disks);
        let Err(why) = let_all_go(&disks) else { return Ok(away) };
        drop(disks);
        Err(match away.take() {
            Ok(disks) => Refused::Here(why, disks),
            Err(_) => Refused::Lost(why, away),
        })
    }

    /// Locked first, and then read from the drive. After an error none is locked, and it can be asked again.
    pub fn take(&self) -> Result<Disks> {
        let disks = open_all(self.0.iter().map(|o| &o.asked), |a| Access { fresh: true, ..a })?;
        for (o, (id, n)) in self.0.iter().zip(&disks) {
            let why = if o.file.is_some() && file_of(&**n) != o.file {
                "There is another file with that name"
            } else if n.len() != o.len {
                "The disk has another size"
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
