//! A machine from a file with its backup, made by Proxmox VE. See docs/BRING.md.
//!
//! It is opened while it arrives, so it is never here twice: what comes out is a folder with its disks,
//! that become those of the new machine. Whoever understands the file is another process
//! (`oxhive_files::vma`), which has nothing but its input and its output; here, what it says is checked again.

use super::new_image::NewImage;
use super::*;
use anyhow::{bail, ensure};
use axum::body::Bytes;
use futures_util::{Stream, StreamExt};
use oxhive_files::vma::Head;
use oxhive_files::wire::MOST;
use std::io::{BufReader, Read, Write};
use std::process::{Child, ChildStdin, ChildStdout, Stdio};
use tokio::sync::mpsc;

const ENDS: [&str; 3] = [".vma", ".vma.gz", ".vma.zst"];
/// The memory of a firmware is of half a MiB, in a disk of up to 4.
const MOST_VARS: u64 = 8 << 20;
const FILE: &str = "backup.json";
const VARS: &str = "firmware.bin";

/// What was in it, besides its disks.
#[derive(Clone, Serialize, Deserialize)]
pub(in crate::manager) struct Kept {
    pub facts: Facts,
    /// What does not come, and what will be different.
    pub left: Vec<String>,
    pub changes: Vec<String>,
    /// Whether what was around it had a sum of the data, which was right.
    pub checked: bool,
}

pub fn is_backup_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    is_safe_name(name, 128) && ENDS.iter().any(|e| lower.ends_with(e) && lower.len() > e.len())
}

impl Kept {
    pub fn open(dir: &Path) -> anyhow::Result<Self> {
        Ok(serde_json::from_slice(&std::fs::read(dir.join(FILE))?)?)
    }

    pub fn disk(dir: &Path, n: usize) -> PathBuf {
        dir.join(format!("disk-{n}.qcow2"))
    }

    pub fn vars(dir: &Path) -> Option<Vec<u8>> {
        std::fs::read(dir.join(VARS)).ok()
    }
}

/// What each disk of the backup is for: one of the machine, or the memory of its firmware.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Use {
    Disk(usize),
    Vars,
    Nothing,
}

/// What a machine will be, from the definition that it brings.
fn understand(head: &Head) -> anyhow::Result<(Kept, Vec<Use>)> {
    // Until the first snapshot, which repeats it as it was then.
    let lines = head.config.lines().take_while(|l| !l.starts_with('[')).filter(|l| !l.starts_with('#'));
    let all: serde_json::Map<String, Value> = lines.filter_map(|l| l.split_once(':')).map(|(k, v)| (k.trim().to_string(), v.trim().into())).collect();
    let name = all.get("name").and_then(Value::as_str).unwrap_or("imported").to_string();
    let mut d = proxmox::detail(&Value::Object(all)).context("its definition cannot be read")?;
    if let Some(why) = d.why_not.take() {
        bail!("{why}");
    }
    let (mut uses, mut sizes) = (vec![Use::Nothing; head.disks.len()], vec![]);
    let mut disks = vec![];
    for disk in std::mem::take(&mut d.disks) {
        let Some(at) = head.disks.iter().position(|h| h.name.strip_prefix("drive-") == Some(&disk.name)) else {
            d.left.push(format!("Its disk {}, which is not in the backup", tidy(&disk.name, 20)));
            continue;
        };
        uses[at] = Use::Disk(disks.len());
        sizes.push(Some(head.disks[at].size));
        disks.push(disk);
    }
    ensure!(!disks.is_empty(), "it has no disks");
    ensure!(disks.len() <= crate::model::MAX_DISKS, "it has more disks than a machine can have here");
    d.disks = disks;
    for (h, u) in head.disks.iter().zip(&mut uses).filter(|(_, u)| **u == Use::Nothing) {
        match h.name.as_str() {
            "drive-efidisk0" if h.size <= MOST_VARS => *u = Use::Vars,
            n if n.starts_with("drive-efidisk0") || n.starts_with("drive-tpmstate0") => {}
            n => bail!("it has a disk that its definition does not say what it is for: {}", tidy(n, 40)),
        }
    }
    if head.memory {
        d.left.push("The memory that it had when the backup was made: it starts from its disks, as after a power cut".into());
    }
    let mut changes = d.changes();
    if !d.cards.is_empty() {
        changes.push("It gets one network card, with NAT and another address (MAC). Its other networks are chosen here, in its settings, before starting it".into());
    }
    if d.uefi && uses.contains(&Use::Vars) {
        changes.retain(|c| !c.starts_with("The memory of its firmware"));
        changes.push("Of the memory of its firmware (UEFI) only what it starts from comes. Its keys are those of this node".into());
    }
    let facts = Facts {
        name,
        cores: d.cores,
        memory_mib: d.memory_mib,
        uefi: d.uefi,
        secure_boot: d.secure_boot,
        tpm: d.tpm,
        windows: d.windows,
        bus: if d.disks.iter().all(|d| d.bus == Bus::Virtio) { Bus::Virtio } else { Bus::Sata },
        card: d.card(),
        os: d.os.clone(),
        uuid: d.uuid,
        sizes,
    };
    Ok((Kept { facts, left: d.left, changes, checked: false }, uses))
}

/// While it is not whole.
struct Opening(PathBuf);

impl Drop for Opening {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Ends with whoever asked for it.
struct Reader(Child);

impl Drop for Reader {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn begin() -> anyhow::Result<(Reader, ChildStdin, ChildStdout)> {
    let mut cmd = std::process::Command::new(files::own_program()?);
    cmd.arg("read-backup").env_clear().stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
    #[cfg(windows)]
    if let Some(root) = std::env::var_os("SystemRoot") {
        cmd.env("SystemRoot", root);
    }
    let mut child = cmd.spawn().context("could not run the reader of backups")?;
    let (input, output) = (child.stdin.take().context("no input")?, child.stdout.take().context("no output")?);
    Ok((Reader(child), input, output))
}

/// One thing that the reader says: its letter, and the rest in `body`.
fn next(from: &mut impl Read, body: &mut Vec<u8>) -> anyhow::Result<u8> {
    let mut head = [0; 5];
    from.read_exact(&mut head).context("the reader of backups stopped before the end")?;
    let len = u32::from_le_bytes(head[1..].try_into()?) as usize;
    ensure!(len <= MOST, "the reader of backups said something too long");
    body.resize(len, 0);
    from.read_exact(body)?;
    Ok(head[0])
}

/// Whether it can come, from what its head says.
fn fits(m: &Manager, head: &Head) -> anyhow::Result<(Kept, Vec<Use>)> {
    let (kept, uses) = understand(head)?;
    kept.facts.settings(m, &NewImport::default()).map_err(|e| anyhow::anyhow!(e.message))?;
    for (d, _) in head.disks.iter().zip(&uses).filter(|(_, u)| matches!(u, Use::Disk(_))) {
        ensure!(d.size.div_ceil(1 << 30) <= crate::model::MAX_DISK_GIB, "its disk {} is larger than one can be here", tidy(&d.name, 40));
    }
    Ok((kept, uses))
}

/// Writes what the reader says until it ends.
fn write_down(m: &Manager, from: impl Read, dir: &Path) -> anyhow::Result<()> {
    let mut from = BufReader::with_capacity(1 << 20, from);
    let mut found: Option<(Kept, Vec<Use>)> = None;
    let (mut disks, mut vars, mut checked) = (vec![], vec![], None);
    let (mut unseen, mut body) = (u64::MAX, vec![]);
    loop {
        match (next(&mut from, &mut body)?, &found) {
            (b'J', None) => {
                let head: Head = serde_json::from_slice(&body)?;
                let (kept, uses) = fits(m, &head)?;
                for (d, u) in head.disks.iter().zip(&uses) {
                    match u {
                        Use::Disk(n) => disks.push(Some(NewImage::create(&Kept::disk(dir, *n), d.size)?)),
                        Use::Vars => {
                            vars = vec![0; d.size as usize];
                            disks.push(None);
                        }
                        Use::Nothing => disks.push(None),
                    }
                }
                found = Some((kept, uses));
            }
            (b'J', Some(_)) => checked = Some(serde_json::from_slice(&body)?),
            (b'D', Some((_, uses))) => {
                ensure!(body.len() >= 12, "the reader of backups said something odd");
                let (n, at, data) = (u32::from_le_bytes(body[..4].try_into()?) as usize, u64::from_le_bytes(body[4..12].try_into()?), &body[12..]);
                match uses.get(n).context("the reader of backups said something odd")? {
                    Use::Disk(_) => disks[n].as_mut().context("the reader of backups said something odd")?.put(at, data)?,
                    Use::Vars => {
                        let place = usize::try_from(at).ok().and_then(|at| vars.get_mut(at..at.checked_add(data.len())?));
                        place.context("the reader of backups said something odd")?.copy_from_slice(data);
                    }
                    Use::Nothing => {}
                }
                unseen = unseen.saturating_add(data.len() as u64);
                if unseen > 64 << 20 {
                    unseen = 0;
                    ensure!(free_space(dir)? >= KEEP_FREE, "there is no room on this node for what its disks have");
                }
            }
            (b'E', _) => bail!("{}", String::from_utf8_lossy(&body).chars().take(400).collect::<String>()),
            (b'Z', Some(_)) => break,
            _ => bail!("the reader of backups said something odd"),
        }
    }
    let (Some((mut kept, _)), Some(checked)) = (found, checked) else { bail!("the reader of backups said something odd") };
    disks.into_iter().flatten().try_for_each(NewImage::finish)?;
    if !vars.is_empty() {
        write_atomic(&dir.join(VARS), &vars)?;
    }
    kept.checked = checked;
    write_atomic(&dir.join(FILE), &serde_json::to_vec_pretty(&kept)?)?;
    sync_folder(&dir.join(FILE))?;
    Ok(())
}

/// What there is in a backup and the room that it may need, known from its beginning, before the rest is uploaded.
#[derive(Debug, Serialize)]
pub struct BackupLook {
    pub name: String,
    /// The length of each disk that comes. What they have written may be much less, and never more.
    pub disks: Vec<u64>,
    /// What can be used in this node: 1 GiB is always left.
    pub free: u64,
}

impl Manager {
    pub async fn look_at_backup(self: &Arc<Self>, start: Bytes) -> Result<BackupLook> {
        let _turn = self.readers.clone().try_acquire_owned().map_err(|_| Error::conflict("Too many backups are being read at the same time: wait for one to end"))?;
        let m = self.clone();
        let look = tokio::task::spawn_blocking(move || {
            let (_reader, mut input, mut output) = begin()?;
            // It says its head before it wants the rest, so nobody waits for the other.
            std::thread::spawn(move || drop(input.write_all(&start)));
            let mut body = vec![];
            match next(&mut output, &mut body)? {
                b'J' => {}
                b'E' => bail!("{}", String::from_utf8_lossy(&body).chars().take(400).collect::<String>()),
                _ => bail!("the reader of backups said something odd"),
            }
            let (kept, _) = fits(&m, &serde_json::from_slice(&body)?)?;
            anyhow::Ok(BackupLook { name: tidy(&kept.facts.name, 80), disks: kept.facts.sizes.into_iter().flatten().collect(), free: free_space(&m.import_dir())?.saturating_sub(KEEP_FREE) })
        });
        let look = look.await.context("the reader of backups broke")?;
        look.map_err(|e| Error::bad(format!("Cannot open that backup: {e:#}")))
    }

    /// Opens a backup while it arrives. If it is not whole, nothing stays.
    pub async fn receive_backup<E: std::fmt::Display>(self: &Arc<Self>, name: &str, body: impl Stream<Item = std::result::Result<Bytes, E>>) -> Result<()> {
        if !is_backup_name(name) {
            return Err(Error::bad(format!("A backup of Proxmox VE has a name with letters, digits, '.', '-' or '_', and ends in {}", ENDS.join(", "))));
        }
        let _turn = self.readers.clone().try_acquire_owned().map_err(|_| Error::conflict("Too many backups are being read at the same time: wait for one to end"))?;
        let dest = self.import_dir().join(name);
        if dest.exists() {
            return Err(Error::conflict("A file with that name already exists"));
        }
        let part = self.import_dir().join(format!("{name}.part"));
        std::fs::create_dir(&part).map_err(|_| Error::conflict("An upload with that name is already in progress"))?;
        let part = Opening(part);

        let (reader, mut input, output) = begin()?;
        let (tx, mut rx) = mpsc::channel::<Bytes>(8);
        // It ends when there is no more, or when the reader does not want more.
        std::thread::spawn(move || {
            while let Some(b) = rx.blocking_recv() {
                if input.write_all(&b).is_err() {
                    break;
                }
            }
        });
        let m = self.clone();
        let mut writing = tokio::task::spawn_blocking(move || {
            write_down(&m, output, &part.0)?;
            std::fs::rename(&part.0, &dest)?;
            // It has another name now.
            std::mem::forget(part);
            sync_folder(&dest)?;
            anyhow::Ok(())
        });
        let mut body = std::pin::pin!(body);
        let mut cut = None;
        while let Some(chunk) = body.next().await {
            match chunk {
                Ok(b) => {
                    // The reader left: it says why below.
                    if tx.send(b).await.is_err() {
                        break;
                    }
                }
                Err(e) => {
                    cut = Some(e.to_string());
                    break;
                }
            }
        }
        if cut.is_some() {
            // Nor is what came up to here taken for a whole one.
            drop(reader);
            let _ = (&mut writing).await;
            return Err(Error::bad("The upload was interrupted"));
        }
        drop(tx);
        let end = (&mut writing).await.context("the reader of backups broke")?;
        end.map_err(|e| Error::bad(format!("Cannot open that backup: {e:#}")))
    }

    /// How one that is already here is shown.
    pub(in crate::manager) fn backup_view(dir: &Path) -> Option<Value> {
        let k = Kept::open(dir).ok()?;
        let f = &k.facts;
        Some(json!({
            "name": tidy(&f.name, 80), "cores": f.cores, "memory_mib": f.memory_mib, "uefi": f.uefi, "disks": f.sizes,
            "left": k.left, "changes": k.changes, "checked": k.checked,
        }))
    }
}

#[cfg(test)]
#[path = "../../../../oxhive-files/tests/make/mod.rs"]
mod make;

#[cfg(test)]
mod tests {
    use super::super::super::backup::tests::Lab;
    use super::make::vma;
    use super::*;

    const CONF: &str = "#a note\nboot: order=scsi0\ncores: 3\nmemory: 512\nname: old shop\nnet0: virtio=BC:24:11:00:00:01,bridge=vmbr0\nostype: l26\nscsi0: local-lvm:vm-100-disk-0,size=40M\nscsi1: local-lvm:vm-100-disk-1,size=1G\nsockets: 1\n";

    fn disks() -> (Vec<u8>, Vec<u8>) {
        let mut a = vec![0; 40 << 20];
        a[..5000].fill(1);
        a[3 << 20..5 << 20].fill(7);
        a[(40 << 20) - 1] = 9;
        let mut b = vec![0; 1 << 30];
        b[(600 << 20) + 65536..(600 << 20) + 70000].fill(5);
        (a, b)
    }

    async fn send(m: &Arc<Manager>, name: &str, bytes: &[u8]) -> Result<()> {
        let parts: Vec<_> = bytes.chunks(777_777).map(|c| Ok::<_, std::io::Error>(Bytes::copy_from_slice(c))).collect();
        m.receive_backup(name, futures_util::stream::iter(parts)).await
    }

    async fn same(m: &Manager, data: &Path, id: u32, n: usize, want: &[u8]) {
        let (raw, disk) = (data.join(format!("want-{n}.raw")), m.disk_file(&m.entry(id).unwrap().vm(), n).unwrap());
        std::fs::write(&raw, want).unwrap();
        qemu::img(&m.tools, ["check".as_ref(), "-f".as_ref(), "qcow2".as_ref(), disk.as_os_str()]).await.unwrap();
        qemu::img(&m.tools, ["compare".as_ref(), "-f".as_ref(), "raw".as_ref(), "-F".as_ref(), "qcow2".as_ref(), raw.as_os_str(), disk.as_os_str()]).await.unwrap();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_machine_comes_out_of_its_backup() {
        let lab = Lab::new().await;
        let m = &lab.0;
        let (a, b) = disks();
        let v = vma(CONF, &[("drive-scsi1", &b), ("drive-scsi0", &a)]);
        // Its beginning is enough to say how much it may need.
        let look = m.look_at_backup(Bytes::copy_from_slice(&v[..1 << 20])).await.unwrap();
        assert!(look.name == "old shop" && look.disks == [40 << 20, 1 << 30] && look.free > 0, "{look:?}");
        send(m, "old.vma", &v).await.unwrap();
        assert!(send(m, "old.vma", &v).await.unwrap_err().message.contains("already exists"));
        let seen = m.images().await.unwrap()[0].clone();
        assert_eq!((&seen["name"], &seen["backup"]["name"], &seen["backup"]["cores"], &seen["backup"]["checked"]), (&json!("old.vma"), &json!("old shop"), &json!(3), &json!(false)));
        assert_eq!(seen["backup"]["disks"], json!([40u64 << 20, 1u64 << 30]), "the one that it starts from goes first");
        // What the disks have, and not what they measure.
        assert!(seen["size"].as_u64().unwrap() < 8 << 20, "{seen}");

        let id = m.import_image("old.vma".into(), NewImport::default()).await.unwrap();
        let vm = m.entry(id).unwrap().vm();
        assert_eq!((vm.settings.name.as_str(), vm.settings.cores, vm.settings.memory_mib, vm.settings.firmware), ("old-shop", 3, 512, Firmware::Bios));
        assert_eq!(vm.disks.iter().map(|d| (d.size_gib, d.bus)).collect::<Vec<_>>(), [(1, Bus::Sata); 2]);
        same(m, &lab.1, id, 0, &a).await;
        same(m, &lab.1, id, 1, &b).await;
        assert_eq!(std::fs::read_dir(m.import_dir()).unwrap().count(), 0, "nothing is left");
        m.start(id).await.unwrap();
        m.stop(id).await.unwrap();

        // To another location it is copied, and what was wrong before does not lose it.
        let far = lab.1.with_extension("far");
        std::fs::create_dir(&far).unwrap();
        m.add_location("far", far.to_str().unwrap()).await.unwrap();
        send(m, "again.vma", &v).await.unwrap();
        let ask = |v: Value| serde_json::from_value::<NewImport>(v).unwrap();
        assert!(m.import_image("again.vma".into(), ask(json!({ "id": id }))).await.is_err());
        assert!(m.import_image("again.vma".into(), ask(json!({ "locations": ["nowhere"] }))).await.is_err());
        // One of its disks is cut where it waits.
        let kept = Kept::disk(&m.import_dir().join("again.vma"), 1);
        let whole = std::fs::read(&kept).unwrap();
        std::fs::write(&kept, &whole[..whole.len() / 2]).unwrap();
        let e = m.import_image("again.vma".into(), ask(json!({}))).await.unwrap_err().message;
        assert!(e.contains("probably cut"), "{e}");
        std::fs::write(&kept, &whole).unwrap();
        let id = m.import_image("again.vma".into(), ask(json!({ "name": "far", "locations": ["far", null] }))).await.unwrap();
        let vm = m.entry(id).unwrap().vm();
        assert!(vm.disks[0].place.is_some() && vm.disks[1].place.is_none() && vm.settings.name == "far");
        same(m, &lab.1, id, 0, &a).await;
        same(m, &lab.1, id, 1, &b).await;
        lab.end().await;
        std::fs::remove_dir_all(far).unwrap();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn what_is_not_whole_leaves_nothing() {
        let lab = Lab::new().await;
        let m = &lab.0;
        let (a, _) = disks();
        let conf = "name: x\nscsi0: x,size=40M\n";
        let good = vma(conf, &[("drive-scsi0", &a)]);
        // Its header is of 12800 bytes, and then comes the one of the first piece, before its data.
        let changed = |at: usize| { let mut b = good.clone(); b[at] ^= 1; b };
        let other = |conf: &str, name: &str| vma(conf, &[(name, &a[..70_000])]);
        for (name, bytes, why) in [
            ("a.vma", good[..good.len() - 5000].to_vec(), "incomplete"),
            ("a.vma", changed(5000), "damaged"),
            ("a.vma", changed(12_900), "damaged"),
            ("a.vma", vec![], "empty"),
            ("a.vma.zst", b"\x89LZO\0\r\n\x1a\n".to_vec(), "ZSTD"),
            ("a.vma", other("name: x\n", "drive-scsi0"), "no disks"),
            ("a.vma", other("scsi0: a\nscsi1: b\n", "drive-scsi2"), "no disks"),
            ("a.vma", vma(conf, &[("drive-scsi0", &a[..4096]), ("drive-odd", &a[..4096])]), "what it is for"),
            ("a.vma", other("scsi0: a\narch: aarch64\n", "drive-scsi0"), "another kind of processor"),
            ("a.vma", other("scsi0: a\ncores: 4000\n", "drive-scsi0"), "Cores"),
            ("a.iso", good.clone(), "ends in"),
            ("../a.vma", good.clone(), "ends in"),
        ] {
            let e = send(m, name, &bytes).await.unwrap_err().message;
            assert!(e.contains(why), "{why}: {e}");
            assert_eq!(std::fs::read_dir(m.import_dir()).unwrap().count(), 0, "{why} left something");
        }
        for (start, why) in [(&b"\x89LZO\0\r\n\x1a\n"[..], "ZSTD"), (&good[..5000], "incomplete"), (b"", "empty")] {
            let e = m.look_at_backup(Bytes::copy_from_slice(start)).await.unwrap_err().message;
            assert!(e.contains(why), "{why}: {e}");
        }
        // A byte of a disk is the only thing that the format does not notice. It is not said to be checked.
        send(m, "a.vma", &changed(14_000)).await.unwrap();
        assert_eq!(m.images().await.unwrap()[0]["backup"]["checked"], json!(false));
        m.delete_image("a.vma").unwrap();
        // Compressed, it is noticed.
        let zipped = |b: &[u8]| { let mut z = flate2::write::GzEncoder::new(vec![], flate2::Compression::none()); z.write_all(b).unwrap(); z.finish().unwrap() };
        let mut z = zipped(&good);
        let n = z.len() / 2;
        z[n] ^= 1;
        assert!(send(m, "a.vma.gz", &z).await.unwrap_err().message.contains("damaged"));
        assert_eq!(std::fs::read_dir(m.import_dir()).unwrap().count(), 0);
        // Whoever sends it goes away in the middle, even where everything that came was good.
        let parts = vec![Ok(Bytes::copy_from_slice(&good)), Err(std::io::Error::other("gone"))];
        assert!(m.receive_backup("a.vma", futures_util::stream::iter(parts)).await.unwrap_err().message.contains("interrupted"));
        assert_eq!(std::fs::read_dir(m.import_dir()).unwrap().count(), 0);
        assert!(m.import_image("a.vma".into(), NewImport::default()).await.unwrap_err().message.contains("does not exist"));

        // One from before a power cut, and one that nobody wants any more.
        std::fs::create_dir(m.import_dir().join("b.vma.part")).unwrap();
        send(m, "c.vma", &good).await.unwrap();
        let m = Lab::open(&lab.1);
        assert!(!m.import_dir().join("b.vma.part").exists() && m.import_dir().join("c.vma").is_dir());
        m.delete_image("c.vma").unwrap();
        assert_eq!(m.images().await.unwrap().len(), 0);
        lab.end().await;
    }

    #[test]
    fn says_what_does_not_come() {
        let head = |config: &str, disks: &[(&str, u64)]| Head {
            config: config.into(),
            disks: disks.iter().map(|(n, s)| oxhive_files::vma::Disk { name: n.to_string(), size: *s }).collect(),
            memory: true,
        };
        let conf = "bios: ovmf\nefidisk0: x,efitype=4m,pre-enrolled-keys=1\ntpmstate0: y\nscsi0: a,size=4G\nvirtio1: b,backup=0\nname: <b>\n[before]\nscsi3: c\nbios: seabios\n";
        let (k, uses) = understand(&head(conf, &[("drive-efidisk0", 540_672), ("drive-tpmstate0-backup", 4 << 20), ("drive-scsi0", 4 << 30)])).unwrap();
        assert_eq!(uses, [Use::Vars, Use::Nothing, Use::Disk(0)]);
        assert!(k.facts.uefi && k.facts.secure_boot && k.facts.tpm && k.facts.sizes == [Some(4 << 30)]);
        assert!(k.left.iter().any(|l| l.contains("virtio1")) && k.left.iter().any(|l| l.contains("memory")), "{:?}", k.left);
        assert!(k.changes.iter().any(|c| c.contains("only what it starts from")) && !k.changes.iter().any(|c| c.contains("does not come")), "{:?}", k.changes);
        // Without its disk it is said as before.
        let (k, _) = understand(&head(conf, &[("drive-scsi0", 4 << 30)])).unwrap();
        assert!(k.changes.iter().any(|c| c.contains("(UEFI) does not come")));
        assert!(is_backup_name("vzdump-qemu-100-2026_12_25-10_00_00.vma.zst") && !is_backup_name(".vma") && !is_backup_name("a b.vma") && !is_backup_name("a.vma.lzo"));
    }
}
