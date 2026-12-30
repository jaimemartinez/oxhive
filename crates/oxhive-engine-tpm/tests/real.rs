// Own
//! With the real `swtpm`, by both sets of registers: its measures are the same after a move to another one. Without it these are left out, unless OXHIVE_SWTPM_MUST says that it has to be there.
use oxhive_engine_base::*;
use oxhive_engine_tpm::{Version, Worker, crb, emulator, tis};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

struct Program(Child);
impl Drop for Program {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
fn program(at: &Path, two: bool) -> Option<(Program, UnixStream)> {
    std::fs::create_dir_all(at).unwrap();
    let socket = at.join("control");
    let mut order = Command::new("swtpm");
    order.args(["socket", "--tpmstate", &format!("dir={}", at.display()), "--ctrl", &format!("type=unixio,path={}", socket.display())]);
    if two {
        order.arg("--tpm2");
    }
    match order.stdin(Stdio::null()).spawn() {
        Ok(p) => {
            let p = Program(p);
            let end = Instant::now() + Duration::from_secs(20);
            loop {
                match UnixStream::connect(&socket) {
                    Ok(s) => return Some((p, s)),
                    Err(e) => assert!(Instant::now() < end, "swtpm does not listen: {e}"),
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        }
        Err(e) => {
            assert!(std::env::var_os("OXHIVE_SWTPM_MUST").is_none(), "swtpm: {e}");
            eprintln!("left out: swtpm: {e}");
            None
        }
    }
}

struct Side {
    machine: Arc<Machine>,
    worker: Worker,
    is_crb: bool,
    _program: Program,
}
fn side(at: &Path, is_crb: bool, two: bool, incoming: bool) -> Option<Side> {
    let (program, control) = program(at, two)?;
    let (worker, version) = emulator(control, None, incoming).unwrap();
    assert_eq!(version, if two { Version::Two } else { Version::Old });
    let machine = Machine::new(Setup { memory: Memory::default(), held: true, nobody_in_ports: 0xff, nobody: 0xff });
    let made = if is_crb { Made::of::<crb::Crb>(()) } else { Made::of::<tis::Tis>(tis::Setup { version, irq: 5 }) };
    let slot = machine.add("tpm", made.unwrap()).unwrap();
    machine.place(&slot, 0, Some((Space::MEMORY, crb::AT)));
    if is_crb {
        machine.place(&slot, 1, Some((Space::MEMORY, crb::AT + crb::BUFFER_AT)));
    }
    machine.set_outside(&slot, |back| worker.outside(back));
    machine.reset_all(Reset::On);
    Some(Side { machine, worker, is_crb, _program: program })
}

impl Side {
    fn get(&self, at: u64) -> u32 {
        let mut b = [0; 4];
        self.machine.door().read(Space::MEMORY, crb::AT + at, &mut b);
        u32::from_le_bytes(b)
    }
    fn set(&self, at: u64, bytes: &[u8]) {
        self.machine.door().write(Space::MEMORY, crb::AT + at, bytes);
    }
    fn until(&self, what: impl Fn(&Side) -> bool) {
        let end = Instant::now() + Duration::from_secs(60);
        while !what(self) {
            assert!(Instant::now() < end, "it does not end");
            std::thread::sleep(Duration::from_millis(1));
        }
    }
    fn order(&self, bytes: &[u8]) -> Vec<u8> {
        if self.is_crb {
            self.set(8, &1u32.to_le_bytes());
            self.set(0x80, bytes);
            self.set(0x4c, &1u32.to_le_bytes());
            self.until(|s| s.get(0x4c) == 0);
            let mut head = [0; 10];
            self.machine.door().read(Space::MEMORY, crb::AT + 0x80, &mut head);
            let mut all = vec![0; u32::from_be_bytes(head[2..6].try_into().unwrap()) as usize];
            self.machine.door().read(Space::MEMORY, crb::AT + 0x80, &mut all);
            all
        } else {
            self.set(0, &[2]);
            self.set(0x18, &[0x40]);
            bytes.iter().for_each(|b| self.set(0x24, &[*b]));
            self.set(0x18, &[0x20]);
            self.until(|s| s.get(0x18) & 0x90 == 0x90);
            let mut all = Vec::new();
            while self.get(0x18) & 0x10 != 0 {
                let mut b = [0];
                self.machine.door().read(Space::MEMORY, crb::AT + 0x24, &mut b);
                all.push(b[0]);
            }
            all
        }
    }
    fn good(&self, bytes: &[u8]) -> Vec<u8> {
        let answer = self.order(bytes);
        assert_eq!(answer[6..10], [0; 4], "{bytes:02x?}: {answer:02x?}");
        answer
    }
}

/// Of version 2: start, add to the register 10 by SHA-256, and read it.
const START: [u8; 12] = [0x80, 1, 0, 0, 0, 12, 0, 0, 1, 0x44, 0, 0];
const READ: [u8; 20] = [0x80, 1, 0, 0, 0, 20, 0, 0, 1, 0x7e, 0, 0, 0, 1, 0, 0x0b, 3, 0, 4, 0];
fn extend() -> Vec<u8> {
    let mut all = vec![0x80, 2, 0, 0, 0, 0x41, 0, 0, 1, 0x82, 0, 0, 0, 10, 0, 0, 0, 9, 0x40, 0, 0, 9, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0x0b];
    all.extend([0x61; 32]);
    all
}

#[test]
fn a_tpm_of_version_2_is_the_same_after_a_move() {
    let at = tempfile::tempdir().unwrap();
    for is_crb in [true, false] {
        let of = |n: &str| at.path().join(format!("{n}{is_crb}"));
        let Some(a) = side(&of("a"), is_crb, true, false) else { return };
        a.good(&START);
        let before = a.good(&READ);
        a.good(&extend());
        let after = a.good(&READ);
        assert_ne!(before[30..], after[30..]);
        // Taken with an order just sent: its answer is in the state of the device.
        let state = a.worker.take().unwrap();
        let device = a.machine.take();
        let b = side(&of("b"), is_crb, true, true).unwrap();
        b.machine.put(&device).unwrap();
        b.worker.put(state.as_slice()).unwrap();
        // It is not started again: it goes on.
        assert_eq!(b.good(&READ), after);
        b.good(&extend());
        assert_ne!(b.good(&READ), after);
        // Whoever goes on at the source has the same.
        a.worker.goes_on().unwrap();
        assert_eq!(a.good(&READ), after);
        // And one that starts again has them empty.
        a.machine.reset_all(Reset::Machine);
        a.good(&START);
        assert_eq!(a.good(&READ)[30..], before[30..]);
    }
}

#[test]
fn a_tpm_of_version_1_2_by_tis() {
    let at = tempfile::tempdir().unwrap();
    let Some(a) = side(at.path(), false, false, false) else { return };
    // TPM_Startup(ST_CLEAR), and TPM_PCRRead of the register 0.
    a.good(&[0, 0xc1, 0, 0, 0, 12, 0, 0, 0, 0x99, 0, 1]);
    assert_eq!(a.good(&[0, 0xc1, 0, 0, 0, 14, 0, 0, 0, 0x15, 0, 0, 0, 0]), [&[0, 0xc4, 0, 0, 0, 30, 0, 0, 0, 0][..], &[0; 20]].concat());
}

#[test]
fn a_swtpm_that_is_killed() {
    let at = tempfile::tempdir().unwrap();
    let Some(mut a) = side(at.path(), true, true, false) else { return };
    a.good(&START);
    let _ = a._program.0.kill();
    let _ = a._program.0.wait();
    for _ in 0..3 {
        assert_eq!(a.order(&READ), [0, 0xc4, 0, 0, 0, 10, 0, 0, 0, 9]);
    }
    assert_eq!(a.get(0x44) & 1, 1);
}
