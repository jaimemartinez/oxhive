// Spec: docs/engine-specs/virtio-9p.md
//! Files that are only in memory. They are for tests: nothing can be made, moved nor taken away.
use crate::tree::{Change, Done, Entry, File, Files, Folder, New, Place, Space, Stat, Wanted, code, kind};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Does {
    Nothing,
    /// It takes all that is written.
    Takes,
    /// A write does not end until nobody wants it, unless its first byte is 0.
    Waits,
    /// How many extended attributes are open.
    Counts,
}
enum Node {
    File(Does),
    /// By their number and their name.
    Folder(Vec<(Vec<u8>, usize)>),
}

pub struct Synth {
    /// The number of each one is its place here. The root is the first.
    all: Vec<Node>,
    alive: Arc<AtomicU64>,
}

impl Synth {
    /// Empty, or with what the tests look for. `alive` is that of its server.
    pub fn new(alive: Arc<AtomicU64>, for_tests: bool) -> Synth {
        let mut s = Synth { all: vec![Node::Folder(Vec::new())], alive };
        if for_tests {
            let mut at = 0;
            for n in 0..16 {
                at = s.add(at, &format!("WALK{n}"), Node::Folder(Vec::new()));
            }
            s.add(0, "LOPEN", Node::File(Does::Nothing));
            s.add(0, "WRITE", Node::File(Does::Takes));
            s.add(0, "FLUSH", Node::File(Does::Waits));
            let folder = s.add(0, "ReadDirDir", Node::Folder(Vec::new()));
            for n in 0..100 {
                s.add(folder, &format!("ReadDirFile{n}"), Node::File(Does::Nothing));
            }
            let stat = s.add(0, "stat", Node::Folder(Vec::new()));
            s.add(stat, "xattr_count", Node::File(Does::Counts));
        }
        s
    }
    fn add(&mut self, into: usize, name: &str, node: Node) -> usize {
        let n = self.all.len();
        self.all.push(node);
        if let Some(Node::Folder(all)) = self.all.get_mut(into) {
            all.push((name.into(), n));
        }
        n
    }
    fn find(&self, at: &Place) -> Done<usize> {
        at.names().into_iter().try_fold(0, |n, name| match &self.all[n] {
            Node::Folder(all) => all.iter().find(|(own, _)| own == name).map(|(_, n)| *n).ok_or(code::ENOENT),
            Node::File(_) => Err(code::ENOTDIR),
        })
    }
    fn stat_of(&self, n: usize) -> Stat {
        let mode = match &self.all[n] {
            Node::Folder(_) if n == 0 => kind::FOLDER | 0o555,
            Node::Folder(_) => kind::FOLDER | 0o700,
            Node::File(_) => kind::FILE | 0o600,
        };
        Stat { id: n as u64, mode, links: 1, block: 512, ..Stat::default() }
    }
}

struct Open {
    stat: Stat,
    does: Does,
    alive: Arc<AtomicU64>,
}
impl File for Open {
    fn read(&self, at: u64, to: &mut [u8]) -> Done<usize> {
        if self.does != Does::Counts {
            return Err(code::EPERM);
        }
        let bytes = self.alive.load(Ordering::Relaxed).to_le_bytes();
        let from = &bytes[usize::try_from(at).unwrap_or(usize::MAX).min(bytes.len())..];
        let n = from.len().min(to.len());
        to[..n].copy_from_slice(&from[..n]);
        Ok(n)
    }
    fn write(&self, _: u64, from: &[u8], wanted: &Wanted) -> Done<usize> {
        match self.does {
            Does::Waits if from.first().is_some_and(|b| *b != 0) => {
                while wanted.wait(Duration::from_secs(60)) {}
                Err(code::EINTR)
            }
            Does::Takes | Does::Waits => Ok(from.len()),
            Does::Nothing | Does::Counts => Err(code::EPERM),
        }
    }
    fn sync(&self, _: bool) -> Done<()> {
        Ok(())
    }
    fn stat(&self) -> Done<Stat> {
        Ok(self.stat)
    }
    fn change(&self, _: &Change) -> Done<()> {
        Err(code::EPERM)
    }
}
struct OpenFolder(Vec<(Vec<u8>, usize, u8)>);
impl Folder for OpenFolder {
    fn list(&self, from: u64, give: &mut dyn FnMut(&Entry<'_>) -> bool) -> Done<()> {
        let from = usize::try_from(from).unwrap_or(usize::MAX);
        for (n, (name, id, kind)) in self.0.iter().enumerate().skip(from) {
            if !give(&Entry { id: *id as u64, kind: *kind, at: n as u64 + 1, name }) {
                break;
            }
        }
        Ok(())
    }
    fn sync(&self, _: bool) -> Done<()> {
        Ok(())
    }
}

impl Files for Synth {
    fn stat(&self, at: &Place) -> Done<Stat> {
        self.find(at).map(|n| self.stat_of(n))
    }
    fn open(&self, at: &Place, _: u32) -> Done<Box<dyn File>> {
        let n = self.find(at)?;
        match &self.all[n] {
            Node::File(does) => Ok(Box::new(Open { stat: self.stat_of(n), does: *does, alive: self.alive.clone() })),
            Node::Folder(_) => Err(code::EISDIR),
        }
    }
    fn open_folder(&self, at: &Place) -> Done<Box<dyn Folder>> {
        let n = self.find(at)?;
        let Node::Folder(all) = &self.all[n] else { return Err(code::ENOTDIR) };
        let mut list = vec![(b".".to_vec(), n, 4), (b"..".to_vec(), self.find(&at.up())?, 4)];
        list.extend(all.iter().map(|(name, n)| (name.clone(), *n, if matches!(self.all[*n], Node::Folder(_)) { 4 } else { 8 })));
        Ok(Box::new(OpenFolder(list)))
    }
    fn make_file(&self, _: &Place, _: u32, _: &New) -> Done<Box<dyn File>> {
        Err(code::EPERM)
    }
    fn make_folder(&self, _: &Place, _: &New) -> Done<()> {
        Err(code::EPERM)
    }
    fn make_node(&self, _: &Place, _: (u32, u32), _: &New) -> Done<()> {
        Err(code::EPERM)
    }
    fn make_link(&self, _: &Place, _: &[u8], _: &New) -> Done<()> {
        Err(code::EPERM)
    }
    fn name_too(&self, _: &Place, _: &Place) -> Done<()> {
        Err(code::EPERM)
    }
    fn rename(&self, _: &Place, _: &Place) -> Done<()> {
        Err(code::EPERM)
    }
    fn remove(&self, _: &Place, _: bool) -> Done<()> {
        Err(code::EPERM)
    }
    fn target(&self, _: &Place) -> Done<Vec<u8>> {
        Err(code::EINVAL)
    }
    fn change(&self, _: &Place, _: &Change) -> Done<()> {
        Err(code::EPERM)
    }
    fn space(&self, _: &Place) -> Done<Space> {
        Ok(Space { kind: 0xabcd, block: 512, longest: 255, ..Space::default() })
    }
    fn attributes(&self, _: &Place) -> Done<Vec<u8>> {
        Err(code::EOPNOTSUPP)
    }
    fn attribute(&self, _: &Place, _: &[u8]) -> Done<Vec<u8>> {
        Err(code::EOPNOTSUPP)
    }
    fn set_attribute(&self, _: &Place, _: &[u8], _: &[u8], _: u32) -> Done<()> {
        Ok(())
    }
    fn remove_attribute(&self, _: &Place, _: &[u8]) -> Done<()> {
        Ok(())
    }
}
