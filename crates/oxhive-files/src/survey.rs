//! Looks at a whole file system for what ransomware leaves: files that are not what their name
//! says, names with something added, and notes that ask for money.
//!
//! It proves nothing by itself. It counts, says what it did not look at, and somebody decides.

use crate::fs::{Fs, Kind};
use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use std::ops::ControlFlow;

const MOST_NAMES: u64 = 2_000_000;
/// Files whose beginning is read. The rest are only counted.
const HEADS: u64 = 4000;
const DEEPEST: usize = 64;

/// How files of each kind begin.
const BEGIN: &[(&[&str], usize, &[u8])] = &[
    (&["pdf"], 0, b"%PDF"),
    (&["docx", "xlsx", "pptx", "odt", "ods", "odp", "zip", "jar", "epub"], 0, b"PK"),
    (&["doc", "xls", "ppt", "msi"], 0, &[0xD0, 0xCF, 0x11, 0xE0]),
    (&["png"], 0, b"\x89PNG"),
    (&["jpg", "jpeg"], 0, &[0xFF, 0xD8, 0xFF]),
    (&["gif"], 0, b"GIF8"),
    (&["gz", "tgz"], 0, &[0x1F, 0x8B]),
    (&["xz"], 0, b"\xFD7zXZ"),
    (&["zst"], 0, &[0x28, 0xB5, 0x2F, 0xFD]),
    (&["7z"], 0, b"7z\xBC\xAF"),
    (&["rar"], 0, b"Rar!"),
    (&["exe", "dll"], 0, b"MZ"),
    (&["mp4", "m4a"], 4, b"ftyp"),
    (&["psd"], 0, b"8BPS"),
    (&["vmdk"], 0, b"KDMV"),
    (&["qcow2"], 0, b"QFI\xFB"),
];

/// Parts of the names of known notes. Only those that nobody would give to anything else.
const NOTES: &[&str] = &[
    "how_to_decrypt", "how to decrypt", "how-to-decrypt", "how_to_recover_files", "how_to_recover_your_files", "how_to_restore_files", "how_to_back_files",
    "decrypt_instruction", "decryption_instruction", "decrypt-instruction", "decrypt_your_files", "decrypt_my_files", "decrypt-files",
    "restore-my-files", "restore_my_files", "restore_your_files", "recover-your-files", "recover_your_files", "recover-files.txt",
    "your_files_are_encrypted", "your files are encrypted", "files_encrypted", "@please_read_me@", "read_me_to_decrypt", "readme_to_decrypt", "akira_readme", "ransom_note", "ransomnote", "!readme_for_decrypt",
];

/// What is often added to a name without anybody attacking.
const USUAL: &[&str] = &[
    "bak", "old", "orig", "tmp", "part", "partial", "crdownload", "download", "gz", "xz", "bz2", "zst", "zip", "7z", "br", "lz4", "sig", "asc", "gpg", "minisig", "md5", "sha1", "sha256", "sha512", "txt", "json", "xml", "js", "map",
    "html", "htm", "php", "lnk", "url", "config", "manifest", "mui", "meta", "license", "d", "h", "c", "rs", "py", "pyc", "db", "log", "lock", "swp", "save", "dpkg-old", "dpkg-new", "dpkg-dist", "torrent", "aria2", "bin", "dat",
];

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Survey {
    pub files: u64,
    /// Of kinds whose beginning is known.
    pub known: u64,
    /// Of those, the ones that were read, and the ones that do not begin as they should.
    pub read: u64,
    pub wrong: u64,
    /// Some of them, to be looked at.
    pub examples: Vec<String>,
    /// Endings added to names of known kinds, with how many files have each one.
    pub added: BTreeMap<String, u64>,
    /// Names of notes, with how many folders have each one.
    pub notes: BTreeMap<String, u64>,
    /// Folders and files that could not be read.
    pub unread: u64,
    /// There was more, and it was not looked at.
    pub cut: bool,
}

fn begin_of(ext: &str) -> Option<(usize, &'static [u8])> {
    BEGIN.iter().find(|b| b.0.contains(&ext)).map(|b| (b.1, b.2))
}

impl Survey {
    fn name(&mut self, lower: &str) {
        if NOTES.iter().any(|n| lower.contains(n)) && self.notes.len() < 20 {
            *self.notes.entry(lower.chars().take(100).collect()).or_default() += 1;
        }
        let mut parts = lower.rsplit('.');
        if let (Some(last), Some(before), Some(_)) = (parts.next(), parts.next(), parts.next())
            && begin_of(before).is_some()
            && begin_of(last).is_none()
            && !USUAL.contains(&last)
            && (1..=40).contains(&last.len())
            // Versions and numbered pieces.
            && !last.bytes().all(|b| b.is_ascii_digit())
            && (self.added.contains_key(last) || self.added.len() < 200)
        {
            *self.added.entry(last.into()).or_default() += 1;
        }
    }

    pub fn of(fs: &dyn Fs) -> Result<Self> {
        let mut s = Self::default();
        let mut seen = HashSet::from([fs.root()]);
        let mut todo = vec![(fs.root(), String::new(), 0)];
        let mut names = 0;
        while let Some((folder, path, depth)) = todo.pop() {
            let mut inside = vec![];
            if fs.list(folder, &mut |n| {
                names += 1;
                if names > MOST_NAMES {
                    bail!("enough");
                }
                inside.push(n);
                Ok(())
            }).is_err() {
                if names > MOST_NAMES {
                    s.cut = true;
                } else {
                    s.unread += 1;
                }
            }
            for n in inside {
                let Ok(stat) = fs.stat(n.node) else {
                    s.unread += 1;
                    continue;
                };
                match stat.kind {
                    Kind::Folder if depth >= DEEPEST => s.cut = true,
                    // Its own number, so that a folder inside itself has an end.
                    Kind::Folder if !s.cut && seen.insert(n.node) => todo.push((n.node, format!("{path}/{}", n.name), depth + 1)),
                    Kind::File => {
                        s.files += 1;
                        let lower = n.name.to_lowercase();
                        s.name(&lower);
                        let begin = lower.rsplit_once('.').and_then(|(_, e)| begin_of(e));
                        // Notes of who has a document open, and what macOS leaves beside each file.
                        let Some((at, wanted)) = begin.filter(|_| stat.size >= 16 && !lower.starts_with("~$") && !lower.starts_with("._")) else { continue };
                        s.known += 1;
                        // Spread over all of them once there are many: one of each so many.
                        if stat.refused.is_some() || s.read >= HEADS || s.known > HEADS / 2 && s.known % 16 != 0 {
                            continue;
                        }
                        match head(fs, n.node, at + wanted.len()) {
                            Some(h) => {
                                s.read += 1;
                                if h[at..] != *wanted {
                                    s.wrong += 1;
                                    if s.examples.len() < 8 {
                                        s.examples.push(format!("{path}/{}", n.name).chars().take(300).collect());
                                    }
                                }
                            }
                            None => s.unread += 1,
                        }
                    }
                    _ => {}
                }
            }
        }
        // One or two are of some program; an attack leaves many.
        s.added.retain(|_, n| *n >= 5);
        Ok(s)
    }
}

fn head(fs: &dyn Fs, node: u64, len: usize) -> Option<Vec<u8>> {
    let mut got = vec![];
    let mut full = ControlFlow::Continue(());
    let r = fs.read(node, &mut |p| {
        got.extend(&p[..p.len().min(len - got.len())]);
        if got.len() == len {
            full = ControlFlow::Break(());
            bail!("enough");
        }
        Ok(())
    });
    (full.is_break() || r.is_ok() && got.len() == len).then_some(got)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fs::{Each, Name, Out, Stat};

    /// A folder with everything, whose node is 0, and that also contains itself.
    struct Fake(Vec<(String, Vec<u8>)>);

    impl Fs for Fake {
        fn root(&self) -> u64 {
            0
        }
        fn stat(&self, node: u64) -> Result<Stat> {
            let kind = if node == 0 { Kind::Folder } else { Kind::File };
            Ok(Stat { kind, size: if node == 0 { 0 } else { self.0[node as usize - 1].1.len() as u64 }, modified: 0, mode: None, refused: None })
        }
        fn list(&self, _: u64, each: Each) -> Result<()> {
            each(Name { name: "again".into(), node: 0 })?;
            self.0.iter().enumerate().try_for_each(|(i, f)| each(Name { name: f.0.clone(), node: i as u64 + 1 }))
        }
        fn read(&self, file: u64, out: Out) -> Result<()> {
            out(&self.0[file as usize - 1].1)
        }
        fn target(&self, _: u64) -> Result<String> {
            bail!("no")
        }
    }

    #[test]
    fn tells_ordinary_files_from_encrypted_ones() {
        let good = |n: &str, b: &[u8]| (n.to_string(), [b, &[7; 32]].concat());
        let mut files: Vec<_> = (0..30).flat_map(|i| [good(&format!("a{i}.pdf"), b"%PDF-1.7"), good(&format!("b{i}.DOCX"), b"PK\x03\x04"), good(&format!("c{i}.pdf.bak"), b"x")]).collect();
        files.push(good("~$b1.docx", b"user"));
        files.push(good("README.txt", b"hello"));
        let s = Survey::of(&Fake(files.clone())).unwrap();
        assert_eq!((s.files, s.known, s.read, s.wrong, s.unread, s.cut), (92, 60, 60, 0, 0, false));
        assert!(s.added.is_empty() && s.notes.is_empty());

        for f in files.iter_mut().take(60) {
            (f.0, f.1) = (format!("{}.locked9", f.0), vec![0x5A; 40]);
        }
        files.push(good("photo.jpg", b"\x01\x02\x03\x04"));
        files.push(good("HOW_TO_DECRYPT.txt", b"pay"));
        let s = Survey::of(&Fake(files)).unwrap();
        assert_eq!((s.wrong, s.examples.as_slice(), s.added["locked9"]), (1, &["/photo.jpg".to_string()][..], 40));
        assert_eq!(s.notes["how_to_decrypt.txt"], 1);
    }
}
