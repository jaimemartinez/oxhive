// Spec: docs/engine-specs/flash.md
// Spec: docs/engine-specs/pc-machines.md
//! The firmware of a PC: `-bios`, or one or two flashes that end at 4 GiB, the program and under it its variables. The other boards put their flashes where they have them, and here is only what is in each one and where it is kept.
//!
//! Each machine has a copy, so nothing happens to it if the file is written over or cut while it runs. Only one that nobody can change any more, sealed, is mapped as it is: the machines of a node that are given the same one share it.
use oxhive_blocks::file::Access;
use oxhive_blocks::node::Node;
use oxhive_blocks::open::{Want, open};
use oxhive_engine_base::{Answer, Back, Machine, Made, Memory, Outside, Part, Refused, Request, Slot, Space, Token, Window};
use oxhive_engine_boards::Pc;
use oxhive_engine_boards::board::{self, Contents};
use oxhive_engine_boot::flash::{BLOCK, Chips, Flash, Seen, Setup};
use oxhive_engine_pci::{Bus, host};
use rustix::fs::SealFlags;
use std::os::fd::BorrowedFd;
use std::sync::{Arc, Mutex, PoisonError, Weak};
use std::sync::mpsc::{Sender, channel};
use std::time::{Duration, Instant};

const TOP: u64 = 1 << 32;
/// Those of a machine where each one keeps what it has. From 16 on they are of the buses, and the board has from 8 to 15.
const CONTENTS: [Space; 2] = [Space(6), Space(7)];
/// After those of the board.
const WINDOWS: u16 = 16;
/// All the flashes together, and what `-bios` may have.
const MOST: u64 = 8 << 20;
const MOST_ROM: u64 = 16 << 20;
/// One of a board that is no PC: no chip of this kind has more.
const MOST_CHIP: u64 = 256 << 20;

#[derive(Clone)]
struct Chip {
    contents: Memory,
    len: u32,
    /// Its drive. `None`: it is only a program, and takes no orders.
    drive: Option<(String, Arc<dyn Node>)>,
    /// Its device, once it is in a machine.
    slot: Arc<Mutex<Weak<Slot>>>,
}
impl Chip {
    fn new(node: &Arc<dyn Node>, id: Option<&str>) -> Result<Chip, String> {
        let len = u32::try_from(node.len()).map_err(|_| "it is too large for a flash")?;
        Ok(Chip { contents: contents(node)?, len, drive: id.map(|id| (id.into(), node.clone())), slot: Arc::default() })
    }
    /// What this device writes goes to the drive.
    fn join(&self, machine: &Machine, slot: &Arc<Slot>) {
        let Some((id, node)) = &self.drive else { return };
        machine.set_outside(slot, |back| Box::new(Store { id: id.clone(), node: node.clone(), back: Arc::new(back), to: None }));
        *self.slot.lock().unwrap_or_else(PoisonError::into_inner) = Arc::downgrade(slot);
    }
}

#[derive(Clone, Default)]
pub struct Firmware {
    chips: Vec<Chip>,
    /// Only a processor in SMM can give orders to a flash.
    pub secure: bool,
}

/// What the file of a firmware has to be sealed against: that nobody writes in it, cuts it or makes it longer, nor takes that back. Whoever starts the engines makes one for all those of a computer.
const SEALS: SealFlags = SealFlags::WRITE.union(SealFlags::SHRINK).union(SealFlags::GROW).union(SealFlags::SEAL);
/// The kernel says it, not whoever gives the file. Only one in memory can be so.
fn is_sealed(fd: BorrowedFd<'_>) -> bool {
    rustix::fs::fcntl_get_seals(fd).is_ok_and(|s| s.contains(SEALS))
}

/// What a drive has, as memory: the file itself if nobody can change it.
fn contents(node: &Arc<dyn Node>) -> Result<Memory, String> {
    let len = node.len();
    let part = |file, read_only| Memory::new(vec![Part { start: 0, len, file, read_only }]).map_err(|e| e.to_string());
    if !node.writable()
        && let Some(plain) = node.plain().filter(|p| p.at.is_multiple_of(4096) && p.len == len)
        && let Some(fd) = plain.fd().filter(|f| is_sealed(*f)).and_then(|f| f.try_clone_to_owned().ok())
        && let Ok(mapped) = part(Some((fd, plain.at)), true)
    {
        return Ok(mapped);
    }
    let memory = part(None, false)?;
    let mut piece = vec![0; 64 << 10];
    for at in (0..len).step_by(64 << 10) {
        let piece = &mut piece[..(len - at).min(64 << 10) as usize];
        node.read(at, piece).map_err(|e| e.to_string())?;
        // Where there is nothing it takes no memory.
        for (at, page) in (at..).step_by(4096).zip(piece.chunks(4096)).filter(|(_, p)| p.iter().any(|b| *b != 0)) {
            memory.write(at, page).map_err(|_| "it does not fit in its memory")?;
        }
    }
    Ok(if node.writable() { memory } else { memory.read_only() })
}

impl Firmware {
    pub fn is_empty(&self) -> bool {
        self.chips.is_empty()
    }
    pub fn len(&self) -> u64 {
        self.chips.iter().map(|c| u64::from(c.len)).sum()
    }
    /// It is in flashes, that a guest can write.
    pub fn has_flash(&self) -> bool {
        self.chips.iter().any(|c| c.drive.is_some())
    }
    /// The last 128 KiB of the program, or all of it if it is shorter.
    pub fn low(&self) -> Result<Arc<[u8]>, Refused> {
        let Some(chip) = self.chips.first() else { return Ok(Arc::default()) };
        let mut low = vec![0; chip.len.min(0x20000) as usize];
        chip.contents.read(u64::from(chip.len) - low.len() as u64, &mut low).map_err(|_| Refused::new("the firmware cannot be read"))?;
        Ok(low.into())
    }
    /// `-bios`.
    pub fn rom(&mut self, file: &str) -> Result<(), String> {
        let want = Want { format: Some("raw".into()), access: Access { write: false, ..Access::default() }, backing: true, data: true, ..Want::default() };
        let node = open(file, &want).map_err(|e| e.to_string())?;
        let len = node.len();
        if len == 0 || !len.is_multiple_of(0x10000) || len > MOST_ROM {
            return Err(format!("a firmware of {len} bytes: it has to be a multiple of 64 KiB, up to 16 MiB"));
        }
        self.chips = vec![Chip::new(&node, None)?];
        Ok(())
    }
    /// The next flash.
    pub fn flash(&mut self, id: &str, node: Arc<dyn Node>) -> Result<(), String> {
        if self.chips.iter().any(|c| c.drive.is_none()) {
            return Err("-bios and a flash are two firmwares: give one of them".into());
        }
        let len = node.len();
        if len == 0 || !len.is_multiple_of(BLOCK.into()) {
            return Err(format!("system firmware block device {id} has invalid size {len}: its size must be a non-zero multiple of {BLOCK:#x}"));
        }
        if self.len().saturating_add(len) > MOST {
            return Err(format!("combined size of system firmware exceeds {MOST} bytes"));
        }
        self.chips.push(Chip::new(&node, Some(id))?);
        Ok(())
    }
    /// The next flash of a board that is no PC, that says itself how long its flashes are.
    pub fn chip(&mut self, id: &str, node: &Arc<dyn Node>) -> Result<(), String> {
        if node.len() > MOST_CHIP {
            return Err(format!("the drive {id} has {} bytes, and a flash has {MOST_CHIP} at most", node.len()));
        }
        self.chips.push(Chip::new(node, Some(id))?);
        Ok(())
    }
    /// What each one begins with, for that board.
    pub fn all(&self) -> Vec<Option<Contents>> {
        let one = |c: &Chip| Contents { memory: c.contents.clone(), len: c.len.into(), writable: c.drive.as_ref().is_some_and(|d| d.1.writable()) };
        self.chips.iter().map(|c| Some(one(c))).collect()
    }
    /// They are in the machine: from now on what they write goes to their drives.
    pub fn join(&self, made: &board::Made) {
        self.chips.iter().zip(&made.flashes).for_each(|(chip, slot)| chip.join(&made.machine, slot));
    }

    /// Puts it in a machine that has just been made.
    pub fn put(&self, pc: &Pc, smm: bool) -> Result<(), Refused> {
        if self.secure && !smm {
            return Err(Refused::new("a flash with secure=on needs smm=on"));
        }
        let machine = &pc.machine;
        let mut top = TOP;
        for ((n, chip), space) in self.chips.iter().enumerate().zip(CONTENTS) {
            top -= u64::from(chip.len);
            machine.set_memory_of(space, chip.contents.clone());
            let window = |at, len, from| Window { space: Bus::ROOT.memory(), at, len, rank: host::OVER, shows: (space, from), read_only: true, written: None };
            if n == 0 {
                // Its last 128 KiB are also seen under 1 MiB.
                let low = u64::from(chip.len).min(0x20000);
                machine.window(WINDOWS, Some(window(0x100000 - low, low, u64::from(chip.len) - low)));
            }
            let Some((_, node)) = &chip.drive else {
                machine.window(WINDOWS + 1, Some(window(top, chip.len.into(), 0)));
                continue;
            };
            let all = Seen { space: Bus::ROOT.memory(), at: top, rank: host::OVER };
            // In SMM it is over what everybody sees.
            let (orders, reads) = if self.secure { (Seen { space: host::SMM, at: top, rank: 100 }, Some(all)) } else { (all, None) };
            let how = Setup { contents: chip.contents.clone(), space, len: chip.len, writable: node.writable(), chips: Chips::One, orders: Some(orders), reads };
            let slot = machine.add(&format!("system.flash{n}"), Made::of::<Flash>(how)?)?;
            chip.join(machine, &slot);
        }
        Ok(())
    }
    /// With the processors stopped: waits until what the guest wrote is in the drives.
    pub fn settle(&self) {
        let began = Instant::now();
        for chip in &self.chips {
            let slot = chip.slot.lock().unwrap_or_else(PoisonError::into_inner).upgrade();
            let (Some((id, _)), Some(slot)) = (&chip.drive, slot) else { continue };
            while !slot.under_way().is_empty() {
                if began.elapsed() > Duration::from_secs(30) {
                    eprintln!("the drive {id} does not end what it had under way");
                    return;
                }
                std::thread::sleep(Duration::from_millis(1));
            }
        }
    }
}

/// What is to be written, and where.
type Work = (Token, u64, Box<[u8]>);

/// Writes in the drive what a flash asks. Each write is safe before it is answered, and only then does the flash ask for the next one. The thread is there from the first write on: most machines never do any.
struct Store {
    id: String,
    node: Arc<dyn Node>,
    back: Arc<Back>,
    to: Option<Sender<Work>>,
}

impl Store {
    fn begin(&self) -> std::io::Result<Sender<Work>> {
        let (to, asked) = channel::<Work>();
        let (id, node, back) = (self.id.clone(), self.node.clone(), self.back.clone());
        std::thread::Builder::new().name("flash".into()).stack_size(256 << 10).spawn(move || {
            for (token, at, bytes) in asked {
                let done = node.write_through(at, &bytes);
                if let Err(e) = &done {
                    eprintln!("Could not update PFLASH: {id}: {e}");
                }
                back.answer(token, if done.is_ok() { Answer::Done } else { Answer::Failed });
            }
        })?;
        Ok(to)
    }
}

impl Outside for Store {
    fn ask(&mut self, token: Token, what: Request) -> Option<Answer> {
        let Request::Write { at, bytes } = what else { return Some(Answer::Failed) };
        if self.to.is_none() {
            self.to = self.begin().inspect_err(|e| eprintln!("{}: {e}", self.id)).ok();
        }
        match &self.to {
            Some(to) if to.send((token, at, bytes)).is_ok() => None,
            _ => Some(Answer::Failed),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use oxhive_blocks::raw::Raw;
    use oxhive_engine_base::{Machine, Reset};

    fn node(at: &std::path::Path, len: usize, write: bool) -> Arc<dyn Node> {
        let path = at.join(format!("{len}-{write}"));
        std::fs::write(&path, (0..len).map(|n| (n >> 8) as u8).collect::<Vec<_>>()).unwrap();
        let want = Want { format: Some("raw".into()), access: Access { write, ..Access::default() }, backing: true, data: true, ..Want::default() };
        open(path.to_str().unwrap(), &want).unwrap()
    }

    /// The firmware is where a processor begins, and under 1 MiB, in the two boards.
    #[test]
    fn it_is_seen_where_a_processor_begins() {
        let at = tempfile::tempdir().unwrap();
        for make in [oxhive_engine_boards::q35, oxhive_engine_boards::i440fx] {
            let mut f = Firmware::default();
            f.flash("a", node(at.path(), 0x40000, false)).unwrap();
            f.flash("b", node(at.path(), 0x20000, true)).unwrap();
            let pc = make(oxhive_engine_boards::Wanted { memory: vec![Part { start: 0, len: 16 << 20, file: None, read_only: false }], cpus: 1, ..Default::default() }).unwrap();
            f.put(&pc, true).unwrap();
            pc.machine.reset_all(Reset::On);
            let memory = pc.machine.memory();
            // Each 256 bytes have the number of the piece, in one byte.
            for (at, wanted) in [(TOP - 16, 0xffu8), (TOP - 0x40000 + 0x500, 5), (TOP - 0x60000 + 0x700, 7), (0xffff0, 0xff), (0xe0000 + 0x900, 9)] {
                assert_eq!(memory.load_u8(at), Ok(wanted), "{at:#x}");
            }
            assert!(memory.store_u8(TOP - 0x60000, 1).is_err() && !pc.machine.memory_of(Bus::ROOT.memory()).inside(0, 1, false));
        }
    }

    /// Whoever cuts the file, or writes over it, does nothing to a machine that has it.
    #[test]
    fn a_file_that_is_cut_stays_in_the_machine() {
        let at = tempfile::tempdir().unwrap();
        let mut f = Firmware::default();
        f.flash("a", node(at.path(), 0x40000, false)).unwrap();
        let path = at.path().join("rom");
        std::fs::write(&path, [7; 0x20000]).unwrap();
        let mut rom = Firmware::default();
        rom.rom(path.to_str().unwrap()).unwrap();
        for name in ["262144-false", "rom"] {
            let file = std::fs::File::options().write(true).open(at.path().join(name)).unwrap();
            file.set_len(0).unwrap();
            file.set_len(4096).unwrap();
        }
        let mut b = [0; 2];
        f.chips[0].contents.read(0x3fffe, &mut b).unwrap();
        assert_eq!(b, [0xff; 2]);
        rom.chips[0].contents.read(0x1fffe, &mut b).unwrap();
        assert_eq!(b, [7; 2]);
        assert!(!rom.chips[0].contents.inside(0, 1, true));
    }

    #[test]
    fn only_what_nobody_can_change_is_shared() {
        use std::os::fd::AsFd;
        let file = rustix::fs::memfd_create("firmware", rustix::fs::MemfdFlags::ALLOW_SEALING).unwrap();
        rustix::io::write(&file, &[7; 0x20000]).unwrap();
        // Each one of them is needed, and that nobody may add more goes last.
        for seal in [SealFlags::WRITE, SealFlags::SHRINK, SealFlags::GROW, SealFlags::SEAL] {
            assert!(!is_sealed(file.as_fd()));
            rustix::fs::fcntl_add_seals(&file, seal).unwrap();
        }
        assert!(is_sealed(file.as_fd()));
        let at = tempfile::tempdir().unwrap();
        assert!(!is_sealed(std::fs::File::create(at.path().join("a")).unwrap().as_fd()));
    }

    #[test]
    fn what_a_firmware_has_to_be() {
        let at = tempfile::tempdir().unwrap();
        let mut f = Firmware::default();
        assert!(f.is_empty() && f.flash("a", node(at.path(), 5632, false)).unwrap_err().contains("invalid size 5632"));
        f.flash("a", node(at.path(), 0x37c000, false)).unwrap();
        f.flash("b", node(at.path(), 0x84000, true)).unwrap();
        assert_eq!(f.len(), 0x400000);
        for (chip, writable) in f.chips.iter().zip([false, true]) {
            let mut b = [0; 2];
            chip.contents.read(0x12ff, &mut b).unwrap();
            assert_eq!((b, chip.contents.inside(0, 1, true)), ([0x12, 0x13], writable));
        }
        assert_eq!(f.flash("c", node(at.path(), 0x401000, false)).unwrap_err(), "combined size of system firmware exceeds 8388608 bytes");
        let small = at.path().join("small");
        std::fs::write(&small, [0; 512]).unwrap();
        assert!(Firmware::default().rom(small.to_str().unwrap()).unwrap_err().contains("multiple of 64 KiB"));
    }

    /// How many records are said to be good, and whether each one of those is whole and none is after one that is not.
    fn good(bytes: &[u8]) -> Result<usize, String> {
        let mut many = 0;
        for (n, r) in bytes.chunks(256).enumerate() {
            match r[0] {
                0xff => {}
                0x3f if many == n && r[1..].iter().all(|b| *b == n as u8) => many += 1,
                0x3f => return Err(format!("the record {n}, after {many} good ones: {r:x?}")),
                other => return Err(format!("the record {n} begins with {other:#x}")),
            }
        }
        Ok(many)
    }

    /// As a firmware writes a variable: what it has, and then the byte that says that it is good. The drive loses at any moment what it was not asked to keep.
    #[test]
    fn a_variable_is_old_or_new_after_a_power_cut() {
        const LEN: usize = 32 << 10;
        const AT: u64 = 0xffc0_0000;
        // The trial sees it if nobody asks the drive to keep anything.
        let careless = Arc::new(oxhive_blocks::memory::Memory::from_vec(&[0xff; LEN]));
        let raw = Raw::new(careless.clone(), true).unwrap();
        for n in 0..8u8 {
            raw.write(u64::from(n) * 256 + 1, &[n; 255]).unwrap();
            raw.write(u64::from(n) * 256, &[0x3f]).unwrap();
        }
        assert!((0..50).any(|seed| good(&careless.cut(seed).to_vec()).is_err()));

        let file = Arc::new(oxhive_blocks::memory::Memory::from_vec(&[0xff; LEN]));
        let node: Arc<dyn Node> = Arc::new(Raw::new(file.clone(), true).unwrap());
        let machine = Machine::new(oxhive_engine_base::Setup { memory: Memory::default(), held: true, nobody_in_ports: 0xff, nobody: 0 });
        let contents = contents(&node).unwrap();
        machine.set_memory_of(CONTENTS[0], contents.clone());
        let orders = Some(Seen { space: Space::MEMORY, at: AT, rank: 1 });
        let slot = machine.add("flash", Made::of::<Flash>(Setup { contents, space: CONTENTS[0], len: LEN as u32, writable: true, chips: Chips::One, orders, reads: None }).unwrap()).unwrap();
        machine.set_outside(&slot, |back| Box::new(Store { id: "x".into(), node, back: Arc::new(back), to: None }));
        machine.reset_all(Reset::On);
        let mut door = machine.door();
        let (mut seen, mut last) = (std::collections::BTreeSet::new(), 0);
        for n in 0..LEN / 256 {
            let at = AT + n as u64 * 256;
            for b in [0xe8, 254] {
                door.write(Space::MEMORY, at + 1, &[b]);
            }
            for i in 1..256 {
                door.write(Space::MEMORY, at + i, &[n as u8]);
            }
            for (at, b) in [(at + 1, 0xd0), (at, 0x40), (at, 0x3f), (at, 0xff)] {
                door.write(Space::MEMORY, at, &[b]);
            }
            for seed in 0..8 {
                let many = good(&file.cut(n as u64 * 8 + seed).to_vec()).unwrap_or_else(|e| panic!("with {} written: {e}", n + 1));
                // What one moment kept stays.
                assert!(many <= n + 1 && many + 1 >= last, "{many} after {last}");
                last = last.max(many);
                seen.insert(many);
            }
        }
        let began = Instant::now();
        while !slot.under_way().is_empty() {
            assert!(began.elapsed() < Duration::from_secs(20));
            std::thread::sleep(Duration::from_millis(1));
        }
        // All of it, whatever the drive loses.
        assert!((0..50).all(|seed| good(&file.cut(seed).to_vec()) == Ok(LEN / 256)));
        assert!(seen.len() > 3, "it was cut at {seen:?} only");
    }
}
