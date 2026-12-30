// Own
use super::*;
use std::sync::{Arc, Mutex};

#[test]
fn it_keeps_the_laws() {
    let setup = Flash::setup(&Options::default()).unwrap();
    trial::laws::<Flash>(&setup);
    trial::laws::<Flash>(&Setup { writable: false, ..setup.clone() });
    trial::laws::<Flash>(&Setup { chips: TWO, ..setup });
}

/// With a write on its way.
#[test]
fn states_of_before_are_read() {
    trial::old_states::<Flash>(&Flash::setup(&Options::default()).unwrap(), &[include_str!("states/1.hex")]);
}

const AT: u64 = 0xffc0_0000;
const FLASH: Space = Space(100);
const LEN: u32 = 8 * BLOCK;

/// Of the smallest that there is, so that there are several blocks.
const TWO: Chips = Chips::Two { block: 2 * BLOCK };

type Asked = (Token, u64, Vec<u8>);
/// What the drive was asked to write, and has not answered.
#[derive(Clone, Default)]
struct Drive(Arc<Mutex<Vec<Asked>>>);
impl Outside for Drive {
    fn ask(&mut self, token: Token, what: Request) -> Option<Answer> {
        let Request::Write { at, bytes } = what else { return Some(Answer::Failed) };
        self.0.lock().unwrap().push((token, at, bytes.into()));
        None
    }
    fn forget(&mut self, token: Token) {
        // It does it all the same, and nobody is told.
        self.0.lock().unwrap().retain(|a| a.0 != token);
    }
    fn tell(&mut self, _: Tell) {}
}

struct Rig {
    machine: Arc<Machine>,
    slot: Arc<Slot>,
    door: Door,
    drive: Drive,
    back: Back,
}

fn rig(contents: Memory, writable: bool, orders: Space, reads: Option<Space>) -> Rig {
    rig_of(contents, writable, orders, reads, Chips::One)
}
fn rig_of(contents: Memory, writable: bool, orders: Space, reads: Option<Space>, chips: Chips) -> Rig {
    let machine = Machine::new(oxhive_engine_base::Setup { memory: Memory::default(), held: true, nobody_in_ports: 0xff, nobody: 0 });
    machine.set_memory_of(FLASH, contents.clone());
    let seen = |space| Seen { space, at: AT, rank: 5 };
    let slot = machine.add("flash", Made::of::<Flash>(Setup { contents, space: FLASH, len: LEN, writable, chips, orders: Some(seen(orders)), reads: reads.map(seen) }).unwrap()).unwrap();
    let (drive, mut back) = (Drive::default(), None);
    machine.set_outside(&slot, |b| {
        back = Some(b);
        Box::new(drive.clone())
    });
    machine.reset(&slot, Reset::On);
    Rig { door: machine.door(), machine, slot, drive, back: back.unwrap() }
}
fn memory() -> Memory {
    let m = Memory::new(vec![Part { start: 0, len: LEN.into(), file: None, read_only: false }]).unwrap();
    m.write(0, &(0..LEN).map(|n| n as u8).collect::<Vec<_>>()).unwrap();
    m
}

impl Rig {
    fn slot_state(&self) -> FlashState {
        FlashState::from_bytes(&self.machine.take_one(&self.slot)).unwrap()
    }
    fn write(&mut self, at: u32, byte: u8) {
        self.door.write(Space::MEMORY, AT + u64::from(at), &[byte]);
    }
    fn read(&mut self, at: u32) -> u8 {
        let mut b = [0];
        self.door.read(Space::MEMORY, AT + u64::from(at), &mut b);
        b[0]
    }
    fn piece(&mut self, at: u32, bytes: &[u8]) {
        self.write(at, 0xe8);
        self.write(at, (bytes.len() - 1) as u8);
        (at..).zip(bytes).for_each(|(at, b)| self.write(at, *b));
        self.write(at, 0xd0);
        self.write(at, 0xff);
    }
    fn erase(&mut self, at: u32) {
        [0x20, 0xd0, 0xff].iter().for_each(|b| self.write(at, *b));
    }
    /// The drive does the next one. What it was.
    fn done(&mut self, how: Answer) -> Option<(u64, Vec<u8>)> {
        let mut all = self.drive.0.lock().unwrap();
        assert!(all.len() < 2, "one after another");
        let (token, at, bytes) = all.pop()?;
        drop(all);
        self.back.answer(token, how);
        Some((at, bytes))
    }
}

#[test]
fn it_is_memory_until_an_order() {
    let mut r = rig(memory(), true, Space::MEMORY, None);
    assert_eq!((r.read(5), r.machine.memory().load_u32(AT + 4)), (5, Ok(0x0706_0504)));
    r.write(5, 0x70);
    assert_eq!((r.read(5), r.machine.memory().load_u32(AT + 4).is_err()), (0x80, true));
    // Cleared, nothing is said: by that a firmware knows it.
    r.write(5, 0x50);
    r.write(5, 0x70);
    assert_eq!(r.read(5), 0);
    // It is ready again as soon as it has something to do, and not by being looked at.
    for (orders, state) in [(&[0x90, 0x98, 0xff][..], 0), (&[0x60], 0), (&[0x10], 0), (&[0x20], 0x80), (&[0xe8], 0x80), (&[0x60, 0xd0], 0x80), (&[0x60, 1], 0x80)] {
        r.machine.reset(&r.slot, Reset::Machine);
        r.write(5, 0x50);
        orders.iter().for_each(|o| r.write(5, *o));
        assert_eq!(r.slot_state().status, state, "{orders:x?}");
    }
    r.machine.reset(&r.slot, Reset::Machine);
    r.write(5, 0x70);
    r.write(5, 0x90);
    assert_eq!(r.read(0), 0);
    r.write(5, 0x98);
    assert_eq!([0x10, 0x11, 0x12, 0x27, 0x2a, 0x2d, 0x30, 0x31].map(|at| r.read(at)), [b'Q', b'R', b'Y', 15, 8, 7, 0, b'P']);
    r.write(5, 0x70);
    assert_eq!(r.read(0x10), b'Q', "only FF leaves it");
    r.write(5, 0xff);
    assert_eq!(r.read(5), 5);
    // One byte, and a piece.
    r.write(9, 0x40);
    r.write(9, 0x77);
    assert_eq!(r.read(9), 0x80);
    r.write(9, 0xff);
    r.piece(0x1010, b"variable");
    assert_eq!((r.read(9), r.read(0x100f), r.read(0x1010), r.read(0x1018)), (0x77, 0x0f, b'v', 0x18));
    // A block, only when it is confirmed.
    r.write(0x2004, 0x20);
    r.write(0x2004, 0xff);
    assert_eq!(r.read(0x2004), 4);
    r.erase(0x2004);
    assert_eq!((r.read(0x1fff), r.read(0x2000), r.read(0x2fff), r.read(0x3000)), (0xff, 0xff, 0xff, 0));
    // The drive gets the same, one after another.
    assert_eq!(r.done(Answer::Done), Some((9, vec![0x77])));
    let (at, bytes) = r.done(Answer::Done).unwrap();
    assert_eq!((at, bytes.len(), &bytes[0x10..0x18]), (0x1000, 256, &b"variable"[..]));
    assert_eq!(r.done(Answer::Done), Some((0x2000, vec![0xff; 4096])));
    assert_eq!(r.done(Answer::Done), None);
}

#[test]
fn what_does_not_fit_in_a_piece_is_an_error() {
    let mut r = rig(memory(), true, Space::MEMORY, None);
    for b in [0xe8, 1, 0xaa] {
        r.write(0x100, b);
    }
    r.write(0x200, 0xaa);
    r.write(0x100, 0xd0);
    r.write(0x100, 0x70);
    assert_eq!(r.read(0), 0x90);
    r.write(0, 0x50);
    assert_eq!((r.read(0x100), r.read(0x200)), (0, 0));
    r.piece(0x100, &[1, 2]);
    assert_eq!((r.read(0x100), r.read(0x101)), (1, 2));
}

#[test]
fn without_permission_nothing_changes() {
    let mut r = rig(memory(), false, Space::MEMORY, None);
    r.piece(0x100, &[1, 2]);
    r.erase(0x1000);
    assert_eq!((r.read(0x101), r.read(0x1001), r.done(Answer::Done)), (1, 1, None));
    r.write(0, 0x70);
    assert_eq!(r.read(0), 0xb0);
}

/// The others see it as it is, whatever the one that gives orders is doing.
#[test]
fn only_who_is_in_smm_gives_orders() {
    const SMM: Space = Space(9);
    let mut r = rig(memory(), true, SMM, Some(Space::MEMORY));
    r.piece(0x100, &[1, 2]);
    r.write(0x100, 0x70);
    assert_eq!((r.read(0x100), r.read(0x101), r.done(Answer::Done)), (0, 1, None));
    for (at, b) in [(0u64, 0x40), (0x101, 9)] {
        r.door.write(SMM, AT + at, &[b]);
    }
    let mut status = [0];
    r.door.read(SMM, AT + 0x101, &mut status);
    assert_eq!((status, r.read(0x101)), ([0x80], 9));
}

/// A guest that writes while its drive is slow or fails, and a machine that is reset or moves: in the drive there is always what the guest had at some moment, sector by sector.
#[test]
fn a_power_cut_leaves_what_there_was_at_some_moment() {
    let mut n = 7u64;
    let mut any = |most: u32| {
        n = n.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        (n >> 33) as u32 % most
    };
    let all = |m: &Memory| {
        let mut b = vec![0; LEN as usize];
        m.read(0, &mut b).unwrap();
        b
    };
    for round in 0..20 {
        let contents = memory();
        let mut r = rig(contents.clone(), true, Space::MEMORY, None);
        let mut disk = all(&contents);
        // What it had after each order, from the last one that the drive is known to have.
        let mut had = vec![disk.clone()];
        for step in 0..400 {
            match any(12) {
                0..4 => {
                    let at = any(LEN - 1);
                    [0x40, any(256) as u8, 0xff].iter().for_each(|b| r.write(at, *b));
                    had.push(all(&contents));
                }
                4..7 => {
                    let (at, len) = (any(LEN / PIECE) * PIECE, any(PIECE) + 1);
                    let bytes: Vec<u8> = (0..len).map(|_| any(256) as u8).collect();
                    r.piece(at, &bytes);
                    had.push(all(&contents));
                }
                7 => {
                    r.erase(any(LEN));
                    had.push(all(&contents));
                }
                8 => r.machine.reset(&r.slot, Reset::Machine),
                9 => {
                    let state = r.machine.take();
                    r = rig(contents.clone(), true, Space::MEMORY, None);
                    r.machine.put(&state).unwrap();
                }
                _ => {
                    if let Some((at, bytes)) = r.done(Answer::Done) {
                        disk[at as usize..][..bytes.len()].copy_from_slice(&bytes);
                        let now = had.iter().position(|h| *h == disk);
                        had.drain(..now.unwrap_or_else(|| panic!("round {round}, step {step}: it never had that")));
                    }
                }
            }
        }
        while let Some((at, bytes)) = r.done(Answer::Done) {
            disk[at as usize..][..bytes.len()].copy_from_slice(&bytes);
        }
        assert!(disk == all(&contents), "at the end the drive has it all");
    }
}

#[test]
fn what_failed_is_written_with_all_the_rest() {
    let contents = memory();
    let mut r = rig(contents.clone(), true, Space::MEMORY, None);
    r.piece(0x100, &[1, 2]);
    r.done(Answer::Failed);
    r.write(0, 0x70);
    assert_eq!((r.read(0), r.done(Answer::Done)), (0x90, None));
    r.write(0, 0xff);
    r.piece(0x300, &[3]);
    for n in 0..8 {
        let (at, bytes) = r.done(Answer::Done).unwrap();
        assert_eq!((at, bytes.len()), (n * 4096, 4096));
        assert!(n != 0 || (bytes[0x100], bytes[0x101], bytes[0x300]) == (1, 2, 3));
    }
    assert_eq!(r.done(Answer::Done), None);
}

/// A guest that never stops, with a drive that never ends, does not fill the memory of the node.
#[test]
fn what_waits_has_an_end() {
    let contents = memory();
    let mut r = rig(contents.clone(), true, Space::MEMORY, None);
    let mut disk = vec![0; LEN as usize];
    for n in 0..2000u32 {
        r.erase(n % 8 * BLOCK);
        r.piece(n % 8 * BLOCK, &n.to_le_bytes());
    }
    assert!(r.machine.take_one(&r.slot).len() < 400 << 10);
    let mut times = 0;
    while let Some((at, bytes)) = r.done(Answer::Done) {
        disk[at as usize..][..bytes.len()].copy_from_slice(&bytes);
        times += 1;
    }
    let mut had = vec![0; LEN as usize];
    contents.read(0, &mut had).unwrap();
    assert!(disk == had && times < 30, "{times}");
}

/// The machine starts again, or goes to another engine, while the drive has not answered: what the guest was told that is written gets to the drive, and an answer of before changes nothing.
#[test]
fn what_was_on_its_way_is_asked_again() {
    for how in [Some(Reset::Machine), Some(Reset::Bus), Some(Reset::On), None] {
        let contents = memory();
        let mut r = rig(contents.clone(), true, Space::MEMORY, None);
        let mut disk = vec![0; LEN as usize];
        contents.read(0, &mut disk).unwrap();
        r.piece(0x100, &[1, 2, 3]);
        r.piece(0x3000, &[4, 5]);
        let (late, _, _) = r.drive.0.lock().unwrap()[0].clone();
        match how {
            Some(why) => r.machine.reset(&r.slot, why),
            None => {
                let state = r.machine.take_one(&r.slot);
                r.machine.put_one(&r.slot, &state).unwrap();
            }
        }
        let again: Vec<_> = r.drive.0.lock().unwrap().iter().map(|a| a.0).collect();
        assert!(again.len() == 1 && again[0] != late, "{how:?}: it is asked again, as another one");
        r.back.answer(late, Answer::Failed);
        assert_eq!(r.read(0x100), 1, "and it shows what it has");
        let mut times = 0;
        while let Some((at, bytes)) = r.done(Answer::Done) {
            disk[at as usize..][..bytes.len()].copy_from_slice(&bytes);
            times += 1;
        }
        let mut has = vec![0; LEN as usize];
        contents.read(0, &mut has).unwrap();
        assert!(disk == has && times == 2, "{how:?}: {times}");
        r.write(0, 0x70);
        assert_eq!(r.read(0), 0x80, "{how:?}: the late one is of nobody");
    }
}

#[test]
fn two_chips_side_by_side() {
    let mut r = rig_of(memory(), true, Space::MEMORY, None, TWO);
    let read = |r: &mut Rig, at: u32| {
        let mut b = [0; 4];
        r.door.read(Space::MEMORY, AT + u64::from(at), &mut b);
        u32::from_le_bytes(b)
    };
    let write = |r: &mut Rig, at: u32, value: u32| r.door.write(Space::MEMORY, AT + u64::from(at), &value.to_le_bytes());
    let both = |byte: u32| byte | byte << 16;
    write(&mut r, 0, both(0x90));
    assert_eq!([read(&mut r, 0), read(&mut r, 4), read(&mut r, 8), r.read(5).into()], [both(0x89), both(0x18), 0, 0]);
    write(&mut r, 0, both(0xff));
    write(&mut r, 4 * 0x55, both(0x98));
    let table = |r: &mut Rig, n: u32| read(r, 4 * n);
    // What it is; 16 KiB in each one, that are four blocks of 4 KiB; and 2 KiB in one order.
    let said = [0x10, 0x11, 0x12, 0x27, 0x2a, 0x2d, 0x2e, 0x2f, 0x30].map(|n| table(&mut r, n));
    assert_eq!(said, [0x51, 0x52, 0x59, 14, 11, 3, 0, 0x10, 0].map(both));
    write(&mut r, 0, both(0xff));
    // A block of both.
    write(&mut r, 2 * BLOCK + 8, both(0x20));
    write(&mut r, 2 * BLOCK + 8, both(0xd0));
    assert_eq!(read(&mut r, 0), both(0x80));
    write(&mut r, 0, both(0xff));
    assert_eq!([read(&mut r, 2 * BLOCK - 4), read(&mut r, 2 * BLOCK), read(&mut r, 4 * BLOCK - 4), read(&mut r, 4 * BLOCK)], [0xfffe_fdfc, u32::MAX, u32::MAX, 0x0302_0100]);
    assert_eq!(r.done(Answer::Done).map(|(at, b)| (at, b.len())), Some((2 * u64::from(BLOCK), 2 * BLOCK as usize)));
    // The most that one order writes, by words.
    let words = PIECE_OF_TWO / 4;
    write(&mut r, 2 * BLOCK, both(0xe8));
    write(&mut r, 2 * BLOCK, both(words - 1));
    (0..words).for_each(|n| write(&mut r, 2 * BLOCK + 4 * n, n));
    write(&mut r, 2 * BLOCK, both(0xd0));
    assert_eq!(read(&mut r, 0), both(0x80));
    write(&mut r, 0, both(0xff));
    assert_eq!([read(&mut r, 2 * BLOCK + 4), read(&mut r, 2 * BLOCK + PIECE_OF_TWO - 4), read(&mut r, 2 * BLOCK + PIECE_OF_TWO)], [1, words - 1, u32::MAX]);
    // One that goes out of its piece is an error, in both.
    write(&mut r, 0, both(0xe8));
    write(&mut r, 0, both(1));
    write(&mut r, PIECE_OF_TWO - 4, 0);
    write(&mut r, PIECE_OF_TWO, 0);
    assert_eq!(read(&mut r, 0), both(0x90));
}

#[test]
fn one_chip_of_a_shop_says_who_it_is() {
    let mut r = rig_of(memory(), true, Space::MEMORY, None, Chips::Alone { block: 2 * BLOCK });
    r.write(0, 0x90);
    assert_eq!([r.read(0), r.read(1), r.read(2)], [0x89, 0x18, 0]);
    r.write(0, 0xff);
    r.write(0x55, 0x98);
    assert_eq!([0x10, 0x27, 0x2d, 0x2f].map(|n| r.read(n)), [0x51, 15, 3, 0x20]);
    r.write(0, 0xff);
    r.write(2 * BLOCK + 1, 0x20);
    r.write(2 * BLOCK + 1, 0xd0);
    r.write(0, 0xff);
    assert_eq!([r.read(2 * BLOCK), r.read(4 * BLOCK - 1)], [0xff; 2]);
}

#[test]
fn blocks_that_cannot_be() {
    let setup = Flash::setup(&Options::default()).unwrap();
    for block in [0, BLOCK / 2, BLOCK * 3, 2 << 20, 8 * BLOCK] {
        assert!(Flash::new(Setup { chips: Chips::Two { block }, ..setup.clone() }).is_err(), "{block}");
    }
}

/// It goes to another computer between any two of its writes, also with a piece half given: only the pages that are marked as changed go, and there it ends what it was doing.
#[test]
fn it_moves_halfway_through_a_piece() {
    let piece = |at: u32, len: u8| [(at, 0xe8), (at, len - 1)].into_iter().chain((0..len).map(move |n| (at + u32::from(n), 0xa0 ^ n))).chain([(at, 0xd0), (at, 0xff)]);
    let steps: Vec<(u32, u8)> = piece(0x2fe0, 32).chain([(0x3000, 0x10), (0x3000, 0), (0x3000, 0xff)]).chain([(0x4000, 0x20), (0x4000, 0xd0), (0x4000, 0xff)]).chain(piece(0x4000, 8)).collect();
    let whole = |m: &Memory| {
        let mut all = vec![0; LEN as usize];
        m.read(0, &mut all).unwrap();
        all
    };
    // What is in the drive, that both computers reach.
    let keep = |r: &mut Rig, drive: &mut Vec<u8>| {
        while let Some((at, bytes)) = r.done(Answer::Done) {
            drive[at as usize..][..bytes.len()].copy_from_slice(&bytes);
        }
    };
    let should = {
        let m = memory();
        let mut r = rig(m.clone(), true, Space::MEMORY, None);
        steps.iter().for_each(|(at, byte)| r.write(*at, *byte));
        whole(&m)
    };
    assert!(should[0x2fe0] == 0xa0 && should[0x2fff] == 0xa0 ^ 31 && should[0x3000] == 0 && should[0x4000] == 0xa0 && should[0x4008] == 0xff);
    for cut in 0..=steps.len() {
        // With the drive that answers at once, and with one that never did.
        for slow in [false, true] {
            let from = memory();
            let mut drive = whole(&from);
            let mut a = rig(from.clone(), true, Space::MEMORY, None);
            from.log(true).unwrap();
            let there = from.copied().unwrap();
            for (at, byte) in &steps[..cut] {
                a.write(*at, *byte);
                if !slow {
                    keep(&mut a, &mut drive);
                }
            }
            for (start, bits) in from.changed() {
                for page in (0..bits.len() as u64 * 64).filter(|p| bits[(p / 64) as usize] >> (p % 64) & 1 == 1) {
                    let mut bytes = [0; 4096];
                    from.read(start + page * 4096, &mut bytes).unwrap();
                    there.write(start + page * 4096, &bytes).unwrap();
                }
            }
            assert!(whole(&from) == whole(&there), "a page was not marked, cut at {cut}");
            let mut b = rig(there.clone(), true, Space::MEMORY, None);
            b.machine.put_one(&b.slot, &a.machine.take_one(&a.slot)).unwrap();
            steps[cut..].iter().for_each(|(at, byte)| b.write(*at, *byte));
            keep(&mut b, &mut drive);
            assert!(whole(&there) == should, "the memory, cut at {cut}");
            assert!(drive == should, "the drive, cut at {cut}");
            assert_eq!(b.machine.memory().load_u32(AT + 0x3000).unwrap().to_le_bytes(), should[0x3000..0x3004], "and it is seen as memory again");
        }
    }
}
