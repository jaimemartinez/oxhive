// From: monitor/fds.c
//
// QEMU monitor file descriptor passing
//
// Copyright (c) 2003-2004 Fabrice Bellard
//
// Permission is hereby granted, free of charge, to any person obtaining a copy
// of this software and associated documentation files (the "Software"), to deal
// in the Software without restriction, including without limitation the rights
// to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
// copies of the Software, and to permit persons to whom the Software is
// furnished to do so, subject to the following conditions:
//
// The above copyright notice and this permission notice shall be included in
// all copies or substantial portions of the Software.
//
// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
// IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
// FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL
// THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
// LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
// OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN
// THE SOFTWARE.
//! Files that somebody opened for this program, which has no permission to open them itself. They are kept in sets with a number, and `/dev/fdset/NUMBER` is one of a set: the one that was opened for what
//! is wanted of it. The sets are of the whole program, as the names of files are.
use crate::error::code::{EACCES, EINVAL, ENOENT};
use crate::{Error, Result};
use rustix::fs::{OFlags, fcntl_getfl};
use std::collections::BTreeMap;
use std::fs::File;
use std::os::fd::AsRawFd;
use std::sync::{Arc, Mutex, MutexGuard, Weak};

/// Whoever uses one of a set has this, and the set is there meanwhile.
pub struct Used(());

#[derive(Default)]
struct Set {
    files: Vec<Held>,
    used: Vec<Weak<Used>>,
}
struct Held {
    file: File,
    note: Option<String>,
}

/// What a set has: the number and the note of each one.
pub type Told = Vec<(i32, Option<String>)>;

static ALL: Mutex<BTreeMap<u32, Set>> = Mutex::new(BTreeMap::new());

fn all() -> MutexGuard<'static, BTreeMap<u32, Set>> {
    let mut all = ALL.lock().unwrap_or_else(|e| e.into_inner());
    all.retain(|_, s| {
        s.used.retain(|u| u.strong_count() > 0);
        !(s.files.is_empty() && s.used.is_empty())
    });
    all
}

/// Puts one in a set, or in the first number that is free. The number of the set, and that of the file.
pub fn add(file: File, set: Option<i64>, note: Option<String>) -> std::result::Result<(u32, i32), String> {
    let mut all = all();
    let set = match set {
        Some(n) => u32::try_from(n).ok().filter(|n| *n <= i32::MAX as u32).ok_or("Parameter 'fdset-id' expects a non-negative value")?,
        None => (0..).find(|n| !all.contains_key(n)).ok_or("there are too many sets")?,
    };
    let fd = file.as_raw_fd();
    all.entry(set).or_default().files.push(Held { file, note });
    Ok((set, fd))
}

/// Closes one of a set, or all. Whoever uses one goes on with it.
pub fn remove(set: i64, fd: Option<i64>) -> std::result::Result<(), String> {
    let mut all = all();
    let found = u32::try_from(set).ok().and_then(|n| all.get_mut(&n)).is_some_and(|s| {
        let before = s.files.len();
        s.files.retain(|h| fd.is_some_and(|fd| i64::from(h.file.as_raw_fd()) != fd));
        fd.is_none() || s.files.len() < before
    });
    match (found, fd) {
        (true, _) => Ok(()),
        (_, Some(fd)) => Err(format!("File descriptor named 'fdset-id:{set}, fd:{fd}' not found")),
        _ => Err(format!("File descriptor named 'fdset-id:{set}' not found")),
    }
}

pub fn told() -> Vec<(u32, Told)> {
    all().iter().map(|(n, s)| (*n, s.files.iter().map(|h| (h.file.as_raw_fd(), h.note.clone())).collect())).collect()
}

/// If the path is of a set: the file that was opened to read, or to read and write, and past the memory of the system or not, as it is wanted now. `look`: one to write will do to read.
pub fn open(path: &str, write: bool, direct: bool, look: bool) -> Option<Result<(File, Arc<Used>)>> {
    let number = path.strip_prefix("/dev/fdset/")?;
    let flags = if write { OFlags::RDWR } else { OFlags::RDONLY } | if direct { OFlags::DIRECT } else { OFlags::empty() };
    let mask = OFlags::RWMODE | OFlags::DIRECT;
    Some((|| {
        let bytes = number.as_bytes();
        let number = bytes.iter().all(u8::is_ascii_digit).then(|| number.parse::<u32>().ok()).flatten().ok_or_else(|| Error::new(EINVAL, format!("Could not parse fdset {path}")))?;
        let mut all = all();
        let set = all.get_mut(&number).ok_or_else(|| Error::new(ENOENT, format!("Failed to find fdset /dev/fdset/{number}")))?;
        let with = |flags| set.files.iter().find(|h| fcntl_getfl(&h.file).is_ok_and(|f| f & mask == flags));
        let one = with(flags).or_else(|| with(flags | OFlags::RDWR).filter(|_| look));
        let one = one.ok_or_else(|| Error::new(EACCES, format!("Failed to find file descriptor with matching flags=0x{:x}", flags.bits())))?;
        let file = one.file.try_clone().map_err(|e| Error::from(e).at("Failed to dup() given file descriptor"))?;
        let used = Arc::new(Used(()));
        set.used.push(Arc::downgrade(&used));
        Ok((file, used))
    })())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_is_found_by_what_it_was_opened_for() {
        let path = std::env::temp_dir().join(format!("oxhive-sets-{}", std::process::id()));
        std::fs::write(&path, "a").unwrap();
        let read = || File::open(&path).unwrap();
        // Numbers that no other test has.
        assert_eq!(add(read(), Some(-1), None).unwrap_err(), "Parameter 'fdset-id' expects a non-negative value");
        let (set, first) = add(read(), Some(7001), Some("x".into())).unwrap();
        let name = "/dev/fdset/7001";
        assert_eq!(open(name, true, false, false).unwrap().err().unwrap().code, EACCES);
        let (_, second) = add(File::options().read(true).write(true).open(&path).unwrap(), Some(set.into()), None).unwrap();
        let mine = |set: u32| told().into_iter().find(|(n, _)| *n == set).map(|(_, t)| t);
        assert_eq!(mine(set), Some(vec![(first, Some("x".into())), (second, None)]));
        let (_file, used) = open(name, true, false, false).unwrap().unwrap();
        assert!(open(name, false, false, false).unwrap().is_ok());
        remove(7001, Some(first.into())).unwrap();
        assert!(open(name, false, false, false).unwrap().is_err() && open(name, false, false, true).unwrap().is_ok());
        assert!(remove(7001, Some(first.into())).is_err());
        remove(7001, None).unwrap();
        // Somebody has one, so the number is not free yet.
        assert_eq!(mine(set), Some(vec![]));
        drop(used);
        assert_eq!(mine(set), None);
        assert_eq!(remove(7001, None).unwrap_err(), "File descriptor named 'fdset-id:7001' not found");
        assert!(open("/dev/other", false, false, false).is_none());
        for bad in ["/dev/fdset/", "/dev/fdset/+1", "/dev/fdset/7001"] {
            assert!(open(bad, false, false, false).unwrap().is_err(), "{bad}");
        }
        std::fs::remove_file(path).unwrap();
    }
}
