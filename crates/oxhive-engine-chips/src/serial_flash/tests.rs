// Own
use super::*;

struct One {
    flash: Flash,
    s: FlashState,
    drive: Drive,
}
impl One {
    fn new(name: &str) -> One {
        let mut setup = Setup::empty(Model::called(name).unwrap()).unwrap();
        setup.lasts = true;
        let flash = Flash::new(setup).unwrap();
        One { s: flash.new_state(), flash, drive: Drive::new() }
    }
    fn say(&mut self, bytes: &[u8], reads: usize) -> Vec<u8> {
        self.flash.choose(&mut self.s, true);
        for b in bytes {
            assert_eq!(self.flash.transfer(&mut self.s, *b, &mut self.drive), 0);
        }
        let all = (0..reads).map(|_| self.flash.transfer(&mut self.s, 0, &mut self.drive)).collect();
        self.flash.choose(&mut self.s, false);
        assert!(self.flash.check(&self.s) && self.drive.check(&self.flash.setup));
        all
    }
    fn put(&mut self, at: u32, bytes: &[u8]) {
        self.flash.setup.contents.write(at.into(), bytes).unwrap();
    }
}

#[test]
fn each_model_says_who_it_is() {
    for m in models::MODELS {
        let mut c = One::new_small(m);
        let mut id = m.id.to_vec();
        id.resize(8, 0);
        assert_eq!(c.say(&[0x9f], 8), id, "{}", m.name);
        assert!(m.size.is_power_of_two() && (m.sector == 0 || m.size.is_multiple_of(m.sector)));
        assert_eq!(c.say(&[0x5a, 0, 0, 0, 0], 4), if m.table.is_some() { b"SFDP".to_vec() } else { vec![0; 4] }, "{}", m.name);
    }
}
impl One {
    /// Without filling it, that takes long in the big ones.
    fn new_small(model: &'static Model) -> One {
        let contents = Memory::new(vec![Part { start: 0, len: model.size.into(), file: None, read_only: false }]).unwrap();
        let flash = Flash::new(Setup { model, kept: Kept::default(), contents, writable: true, lasts: false }).unwrap();
        One { s: flash.new_state(), flash, drive: Drive::new() }
    }
}

#[test]
fn it_is_read_programmed_and_erased() {
    let mut c = One::new("w25q256");
    c.put(0x1234, &[1, 2, 3, 4]);
    assert_eq!(c.say(&[3, 0, 0x12, 0x34], 3), [1, 2, 3]);
    assert_eq!(c.say(&[0x0c, 0, 0, 0x12, 0x35, 0, 0, 0, 0, 0, 0, 0, 0], 2), [2, 3]);
    // Without opening it, nothing changes. A bit never goes back to 1.
    c.say(&[2, 0, 0x12, 0x34, 0xf0, 0xf0], 0);
    assert_eq!(c.say(&[3, 0, 0x12, 0x34], 2), [1, 2]);
    c.say(&[6], 0);
    assert_eq!(c.say(&[5], 3), [2; 3]);
    c.say(&[2, 0, 0x12, 0x34, 0xf1, 0xf0], 0);
    assert_eq!(c.say(&[3, 0, 0x12, 0x34], 3), [1, 0, 3]);
    // The sector where the address is, and no other one.
    c.put(0xffff, &[7]);
    c.put(0x2_0000, &[8]);
    c.put(0x1_0000, &[9]);
    c.say(&[0xd8, 1, 0x80, 0], 0);
    assert_eq!([0xffff, 0x1_0000, 0x2_0000].map(|at| c.flash.at(at)), [7, 0xff, 8]);
    c.say(&[0x20, 0, 0x1f, 0xff], 0);
    assert_eq!([0x1234, 0xffff].map(|at| c.flash.at(at)), [0xff, 7]);
    // It has none of 32 KiB, and the end is the beginning.
    c.say(&[0x52, 0, 0x80, 0], 0);
    assert_eq!(c.flash.at(0xffff), 7);
    c.put(0x1ff_ffff, &[5]);
    c.put(0, &[6]);
    c.say(&[0xb7], 0);
    assert_eq!(c.say(&[3, 1, 0xff, 0xff, 0xff], 2), [5, 6]);
    // The high byte of an address of three.
    c.say(&[0xe9], 0);
    c.say(&[0xc5, 1], 0);
    assert_eq!((c.say(&[3, 0xff, 0xff, 0xff], 1), c.say(&[0xc8], 2)), (vec![5], vec![1, 0]));
    c.say(&[0xc7], 0);
    assert_eq!([0, 0xffff, 0x1ff_ffff].map(|at| c.flash.at(at)), [0xff; 3]);
    c.say(&[4], 0);
    assert_eq!(c.say(&[5], 1), [0]);
}

#[test]
fn what_is_protected_stays() {
    let mut c = One::new("n25q256a");
    let last = 0x1ff_0000;
    for at in [0, last - 1, last] {
        c.put(at, &[1]);
    }
    let try_all = |c: &mut One| {
        [0, last - 1, last].map(|at| {
            c.put(at, &[1]);
            let [_, a, b, d] = at.to_be_bytes();
            c.say(&[0xc5, (at >> 24) as u8], 0);
            c.say(&[6], 0);
            c.say(&[0xd8, a, b, d], 0);
            c.flash.at(at)
        })
    };
    assert_eq!(try_all(&mut c), [0xff; 3]);
    for (status, stays) in [(1 << 2, [false, false, true]), (2 << 2, [false, true, true]), (1 << 2 | 0x20, [true, false, false]), (7 << 2 | 0x40, [true; 3])] {
        c.say(&[6], 0);
        c.say(&[1, status], 0);
        assert_eq!(c.say(&[5], 1), [status]);
        assert_eq!(try_all(&mut c).map(|b| b == 1), stays, "{status:#x}");
        // Neither is the whole of it.
        c.say(&[0xc7], 0);
        assert_eq!(c.flash.at(if stays[2] { last } else { 0 }), 1);
    }
    // Closed by its line.
    c.say(&[1, 0x80], 0);
    c.flash.protect(&mut c.s, false);
    c.say(&[6], 0);
    c.say(&[1, 0], 0);
    assert_eq!(c.say(&[5], 1), [0x82]);
    c.flash.protect(&mut c.s, true);
    c.say(&[1, 0], 0);
    assert_eq!(c.say(&[5], 1), [0]);
}

#[test]
fn each_maker_has_its_own_ways() {
    // Micron: ten bytes in between with four wires, that it takes from what it has now.
    let mut c = One::new("n25q256a");
    c.put(0, &[0x77]);
    assert_eq!((c.say(&[0xb5], 2), c.say(&[0x85], 1), c.say(&[0x65], 1), c.say(&[0x70], 2)), (vec![0xff, 0x8f], vec![0x8b], vec![0xdf], vec![0x80; 2]));
    assert_eq!(c.say(&[&[0xeb][..], &[0; 11]].concat(), 1), [0x77]);
    c.say(&[6], 0);
    c.say(&[0x81, 0xfb], 0);
    c.say(&[0x61, 0x5f], 0);
    assert_eq!((c.say(&[&[0xeb][..], &[0; 13]].concat(), 1), c.say(&[0x9f], 2)), (vec![0x77], vec![0, 0]));
    c.say(&[0x99], 0);
    assert_eq!(c.say(&[0x65], 1), [0x5f]);
    c.say(&[0x66], 0);
    c.say(&[0x99], 0);
    assert_eq!(c.say(&[0x65], 1), [0xdf]);
    // Macronix and Winbond: four wires by the state.
    let mut c = One::new("mx25l25635e");
    c.say(&[6], 0);
    c.say(&[1, 0x40, 0x27], 0);
    assert_eq!((c.say(&[5], 1), c.say(&[0x15], 1)), (vec![0x40], vec![0x27]));
    c.say(&[0xf5], 0);
    assert_eq!(c.say(&[5], 1), [0]);
    let mut c = One::new("w25q256");
    c.say(&[6], 0);
    c.say(&[1, 0, 2], 0);
    assert_eq!(c.say(&[0x35], 2), [2, 0]);
    // SST: byte by byte, until it is closed.
    let mut c = One::new("sst25vf040b");
    c.say(&[6], 0);
    c.say(&[0xad, 0, 0, 1, 1, 2], 0);
    assert_eq!(c.say(&[3, 0, 0, 1], 1), [0]);
    c.say(&[0xad, 3, 4], 0);
    c.say(&[4], 0);
    assert_eq!((c.say(&[3, 0, 0, 0], 5), c.say(&[0x90, 0, 0, 1], 3)), (vec![0xff, 1, 2, 3, 4], vec![0x8d, 0xbf, 0x8d]));
    // A memory of two bytes of address and no erase.
    let mut c = One::new("at25128a-nonjedec");
    c.say(&[6], 0);
    c.say(&[2, 1, 0, 5], 0);
    c.say(&[2, 1, 0, 0xfa], 0);
    c.say(&[0xd8, 1, 0], 0);
    assert_eq!(c.say(&[3, 1, 0], 2), [0xfa, 0xff]);
}

#[test]
fn what_goes_to_its_drive_goes_in_its_order() {
    let mut c = One::new("w25q80");
    let program = |c: &mut One, at: u8, bytes: &[u8]| {
        c.say(&[6], 0);
        c.say(&[&[2, 0, at, 0][..], bytes].concat(), 0);
    };
    let waits = |c: &One| c.drive.waiting.iter().map(|w| (w.at, w.len, w.bytes.clone())).collect::<Vec<_>>();
    program(&mut c, 1, &[1, 2]);
    program(&mut c, 2, &[0x33]);
    // Over the last one it goes with it, and one of before keeps what it had.
    program(&mut c, 2, &[0x11, 4]);
    assert_eq!(waits(&c), [(0x100, 2, vec![]), (0x200, 2, vec![])]);
    program(&mut c, 1, &[0]);
    assert_eq!(waits(&c), [(0x100, 2, vec![1, 2]), (0x200, 2, vec![]), (0x100, 1, vec![])]);
    // The first one is on its way, and is answered.
    let mut next = Ask(0);
    c.drive.going = Some(next.take());
    assert!(!c.drive.answered(Ask(9), &Answer::Done) && c.drive.answered(Ask(0), &Answer::Done));
    assert_eq!(waits(&c).len(), 2);
    // One that fails stays, and is tried again with the next one.
    c.drive.going = Some(Ask(1));
    assert!(c.drive.answered(Ask(1), &Answer::Failed) && c.drive.failed);
    program(&mut c, 9, &[9]);
    assert!(!c.drive.failed && waits(&c).len() == 3);
    // A whole erase is one write, and goes by pieces.
    c.say(&[0xc7], 0);
    c.drive.waiting.drain(..3);
    assert_eq!(waits(&c), [(0, 1 << 20, vec![])]);
    c.drive.going = Some(Ask(2));
    c.drive.answered(Ask(2), &Answer::Done);
    assert_eq!(waits(&c), [(PIECE, (1 << 20) - PIECE, vec![])]);
    // Too many: all of it, once.
    for n in 0..300_u32 {
        c.say(&[6], 0);
        let [_, a, b, d] = (0x100 * (2 * n + 1)).to_be_bytes();
        c.say(&[2, a, b, d, 0], 0);
    }
    assert!(waits(&c).len() <= WAITS && waits(&c).contains(&(0, 1 << 20, vec![])));
}
