// Spec: docs/engine-specs/virtio-9p.md
// Public: Plan 9 File Protocol, 9P2000.u, E. Van Hensbergen; 9P2000, section 5 of the manual of Plan 9
//! What is only of `9P2000.u`: a file is opened and made with a mode of one byte, and all that is known of it is told and changed in one message.
use super::{Agreed, Answer, Fid, Listing, Server, What, identifier, moved_name, new_name};
use crate::tree::{Change, Done, Errno, New, Place, Stat, When, code, flag, kind};
use crate::wire::{Broken, Saying, Taking};

/// The bits of a mode of this protocol, besides the nine permissions.
mod bit {
    pub const FOLDER: u32 = 0x8000_0000;
    pub const LINK: u32 = 0x0200_0000;
    /// Another name for a file. Only to make one.
    pub const NAME: u32 = 0x0100_0000;
    pub const DEVICE: u32 = 0x0080_0000;
    pub const PIPE: u32 = 0x0020_0000;
    pub const SOCKET: u32 = 0x0010_0000;
    /// Those of what a file is.
    pub const KINDS: u32 = FOLDER | LINK | DEVICE | PIPE | SOCKET;
}
/// Set-uid, set-gid and sticky: here, and in the host.
const SPECIAL: [(u32, u32); 3] = [(0x80000, 0o4000), (0x40000, 0o2000), (0x10000, 0o1000)];
/// The kinds of the host that there are no names for in the rest.
const PIPE: u32 = 0o010000;
const LETTERS: u32 = 0o020000;
const BLOCKS: u32 = 0o060000;
const SOCKET: u32 = 0o140000;
const NOT_TOUCHED: u32 = u32::MAX;

fn flags(mode: u8) -> u32 {
    // To run it is to read it.
    let how = if mode & 3 == 3 { 0 } else { u32::from(mode & 3) };
    [(0x04, flag::ONLY_NEW), (0x10, flag::EMPTY), (0x80, flag::APPEND)].into_iter().filter(|(bit, _)| mode & bit != 0).fold(how, |all, (_, f)| all | f)
}
fn to_host(mode: u32) -> u32 {
    SPECIAL.into_iter().filter(|(ours, _)| mode & ours != 0).fold(mode & 0o777, |all, (_, host)| all | host)
}
fn from_host(mode: u32) -> u32 {
    let kind = match mode & kind::ALL {
        kind::FOLDER => bit::FOLDER,
        kind::LINK => bit::LINK,
        LETTERS | BLOCKS => bit::DEVICE,
        PIPE => bit::PIPE,
        SOCKET => bit::SOCKET,
        _ => 0,
    };
    SPECIAL.into_iter().filter(|(_, host)| mode & host != 0).fold(mode & 0o777 | kind, |all, (ours, _)| all | ours)
}
/// A device by its numbers, as Linux puts them together.
fn parts(rdev: u64) -> (u64, u64) {
    (rdev >> 8 & 0xfff | rdev >> 32 & !0xfff, rdev & 0xff | rdev >> 12 & 0xffff_ff00)
}
fn device(text: &[u8]) -> Done<(u32, (u32, u32))> {
    let text = std::str::from_utf8(text).map_err(|_| code::EINVAL)?;
    let mut words = text.split(' ').filter(|w| !w.is_empty());
    let (kind, mut number) = (words.next(), || words.next().and_then(|w| w.parse().ok()).ok_or(code::EINVAL));
    let numbers = (number()?, number()?);
    match kind {
        Some("c") => Ok((LETTERS, numbers)),
        Some("b") => Ok((BLOCKS, numbers)),
        _ => Err(code::EIO),
    }
}

/// What a guest sends of a file, to be changed.
struct Sent<'a> {
    mode: u32,
    accessed: u32,
    modified: u32,
    size: u64,
    name: &'a [u8],
    uid: u32,
    gid: u32,
    /// Nothing of it is to be touched.
    empty: bool,
}
impl<'a> Sent<'a> {
    fn read(m: &mut Taking<'a>) -> Result<Sent<'a>, Broken> {
        m.u16()?;
        let (of, dev, identifier) = (m.u16()?, m.u32()?, m.bytes(13)?);
        let (mode, accessed, modified, size) = (m.u32()?, m.u32()?, m.u32()?, m.u64()?);
        let [name, user, group, who, extension] = [m.text()?, m.text()?, m.text()?, m.text()?, m.text()?];
        let (uid, gid, last) = (m.u32()?, m.u32()?, m.u32()?);
        let empty = of == u16::MAX
            && identifier.iter().all(|b| *b == 0xff)
            && size == u64::MAX
            && [dev, mode, accessed, modified, uid, gid, last].iter().all(|n| *n == NOT_TOUCHED)
            && [name, user, group, who, extension].iter().all(|t| t.is_empty());
        Ok(Sent { mode, accessed, modified, size, name, uid, gid, empty })
    }
}

impl Server {
    pub(super) fn open_one(&self, mut m: Taking<'_>, agreed: Agreed) -> Answer {
        let (n, mode) = (m.u32()?, m.u8()?);
        self.open_as(n, flags(mode) & !flag::ONLY_NEW, agreed)
    }

    pub(super) fn create_one(&self, mut m: Taking<'_>, agreed: Agreed) -> Answer {
        let (n, name, perm, mode, extension) = (m.u32()?, m.text()?, m.u32()?, m.u8()?, m.text()?);
        let _still = self.still();
        let fid = self.fid(n, code::EINVAL)?;
        if !fid.is_closed() {
            return Err(code::EINVAL.into());
        }
        let place = new_name(&fid.place, name)?;
        // The group is not said, so it is the one that the host gives.
        let new = New { mode: to_host(perm), uid: fid.uid, gid: u32::MAX };
        let is = |bit| perm & bit != 0;
        let what = if is(bit::FOLDER) {
            self.files.make_folder(&place, &new)?;
            What::Folder(Listing::new(self.files.open_folder(&place)?))
        } else if is(bit::LINK) {
            self.files.make_link(&place, extension, &new)?;
            What::Closed
        } else if is(bit::NAME) {
            let old = std::str::from_utf8(extension).ok().and_then(|t| t.parse().ok()).ok_or(code::EINVAL)?;
            self.files.name_too(&self.fid(old, code::EINVAL)?.place, &place)?;
            What::Closed
        } else if is(bit::DEVICE | bit::PIPE | bit::SOCKET) {
            let (kind, numbers) = if is(bit::DEVICE) { device(extension)? } else { (if is(bit::PIPE) { PIPE } else { SOCKET }, (0, 0)) };
            self.files.make_node(&place, numbers, &New { mode: new.mode | kind, ..new })?;
            What::Closed
        } else {
            What::File(self.files.make_file(&place, flags(mode), &new)?.into())
        };
        let stat = self.files.stat(&place)?;
        self.turn(n, |old| Fid { place, uid: old.uid, what })?;
        Ok(identifier(Saying::default(), &stat).u32(Self::unit(&stat, agreed)))
    }

    /// All that is told of a file, with its length before.
    fn entry(&self, place: &Place, name: &[u8], s: &Stat) -> Done<Vec<u8>> {
        let extension = match s.mode & kind::ALL {
            kind::LINK => self.files.target(place)?,
            kind::FILE | kind::FOLDER => format!("HARDLINKCOUNT {}", s.links).into(),
            of @ (LETTERS | BLOCKS) => {
                let (major, minor) = parts(s.rdev);
                format!("{} {major} {minor}", if of == LETTERS { 'c' } else { 'b' }).into()
            }
            _ => Vec::new(),
        };
        let say = identifier(Saying::default().u16(0).u16(0).u32(0), s).u32(from_host(s.mode)).u32(s.accessed.0 as u32).u32(s.modified.0 as u32).u64(s.size);
        let mut all = say.text(name).text(b"").text(b"").text(b"").text(&extension).u32(s.uid).u32(s.gid).u32(0).0;
        let len = u16::try_from(all.len() - 2).map_err(|_| code::ENAMETOOLONG)?;
        all[..2].copy_from_slice(&len.to_le_bytes());
        Ok(all)
    }
    pub(super) fn stat_one(&self, mut m: Taking<'_>) -> Answer {
        let n = m.u32()?;
        let _still = self.still();
        let fid = self.fid(n, code::ENOENT)?;
        let s = if let What::File(f) = &fid.what { f.stat()? } else { self.files.stat(&fid.place)? };
        let name = if fid.place.is_root() { b"." } else { fid.place.name() };
        let entry = self.entry(&fid.place, name, &s)?;
        Ok(Saying::default().u16(entry.len() as u16).bytes(&entry))
    }
    /// Whole entries, from where the last answer ended, as many as fit.
    pub(super) fn read_folder(&self, fid: &Fid, folder: &Listing, at: u64, most: usize) -> Done<Vec<u8>> {
        let _still = self.still();
        let mut next = folder.next();
        if at == 0 {
            *next = 0;
        }
        let (mut all, mut alone) = (Vec::new(), Ok(()));
        folder.folder.list(*next, &mut |e| {
            let place = match e.name {
                b"." => Ok(fid.place.clone()),
                b".." => Ok(fid.place.up()),
                name => fid.place.with(name),
            };
            // One that is gone meanwhile is passed over, and the others are told.
            let one = place.and_then(|p| self.entry(&p, e.name, &self.files.stat(&p)?)).unwrap_or_default();
            if all.len() + one.len() > most {
                if all.is_empty() {
                    // Without anything it would be the end of the folder.
                    alone = Err(code::EINVAL);
                }
                return false;
            }
            all.extend(one);
            *next = e.at;
            true
        })?;
        alone.map(|()| all)
    }

    pub(super) fn change_one(&self, mut m: Taking<'_>) -> Answer {
        let (n, _) = (m.u32()?, m.u16()?);
        let sent = Sent::read(&mut m)?;
        {
            let _still = self.still();
            let fid = self.fid(n, code::EINVAL)?;
            if sent.empty {
                match &fid.what {
                    What::File(f) => f.sync(false)?,
                    What::Folder(f) => f.folder.sync(false)?,
                    _ => return Err(code::EBADF.into()),
                }
                return Ok(Saying::default());
            }
            let mode = if sent.mode == NOT_TOUCHED {
                None
            } else {
                let s = if let What::File(f) = &fid.what { f.stat()? } else { self.files.stat(&fid.place)? };
                if (sent.mode ^ from_host(s.mode)) & bit::KINDS != 0 {
                    return Err(code::EIO.into());
                }
                Some(to_host(sent.mode))
            };
            let when = |t: u32| (t != NOT_TOUCHED).then_some(When::At((t.into(), 0)));
            let number = |n: u32| (n != NOT_TOUCHED).then_some(n);
            self.set(&fid, &Change { mode, accessed: when(sent.accessed), modified: when(sent.modified), uid: number(sent.uid), gid: number(sent.gid), ..Change::default() })?;
        }
        if !sent.name.is_empty() {
            self.moves(|| {
                // It may have been moved by another one meanwhile.
                let from = self.fid(n, code::EINVAL)?.place.clone();
                let to = moved_name(&from.up(), sent.name)?;
                Ok((from, to))
            })?;
        }
        if sent.size != u64::MAX {
            let _still = self.still();
            let fid = self.fid(n, code::EINVAL)?;
            self.set(&fid, &Change { size: Some(sent.size), ..Change::default() })?;
        }
        Ok(Saying::default())
    }
    fn set(&self, fid: &Fid, what: &Change) -> Result<(), Errno> {
        if *what == Change::default() {
            return Ok(());
        }
        if let What::File(f) = &fid.what { f.change(what) } else { self.files.change(&fid.place, what) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modes_go_and_come() {
        assert_eq!([0u8, 1, 2, 3, 0x13, 0x81, 0x60, 0x04].map(flags), [0, 1, 2, 0, flag::EMPTY, 1 | flag::APPEND, 0, flag::ONLY_NEW]);
        for (host, ours) in [(0o100644, 0o644), (0o041777, 0x8001_0000 | 0o777), (0o106755, 0xc0000 | 0o755), (0o120777, 0x0200_0000 | 0o777), (0o020600, 0x0080_0000 | 0o600), (0o060600, 0x0080_0000 | 0o600), (0o010600, 0x0020_0000 | 0o600), (0o140600, 0x0010_0000 | 0o600)] {
            assert_eq!(from_host(host), ours, "{host:o}");
            assert_eq!(to_host(ours), host & 0o7777, "{host:o}");
        }
        // No other bit becomes a permission.
        assert_eq!(to_host(0o7000 | 0o600), 0o600);
    }
    #[test]
    fn devices_by_their_text() {
        assert_eq!((device(b"c 5 1"), device(b"b 8 0")), (Ok((LETTERS, (5, 1))), Ok((BLOCKS, (8, 0)))));
        assert_eq!((device(b"x 1 1"), device(b"c 1"), device(b""), device(b"b -1 0"), device(&[0xff])), (Err(code::EIO), Err(code::EINVAL), Err(code::EINVAL), Err(code::EINVAL), Err(code::EINVAL)));
        assert_eq!((parts(0x0501), parts(0x1234_5678_9abc)), ((5, 1), (0x189a, 0x2345_67bc)));
    }
}
