// Public: Power State Coordination Interface (DEN 0022); Arm PrimeCell UART PL011 Technical Reference Manual (DDI 0183), only its register of data
//! The least machine with ARM64, to try the processor without a board: `bare FILE`. The file goes to 0x40080000, there are 64 MiB of memory from 0x40000000, what is written in 0x09000000 goes out, the virtual timer of each processor is its IRQ (number 27 of a controller that says nothing else), and PSCI starts the others and ends.
#[cfg(not(all(target_arch = "x86_64", target_os = "linux")))]
fn main() {}

#[cfg(all(target_arch = "x86_64", target_os = "linux"))]
fn main() {
    std::process::exit(there::main())
}

#[cfg(all(target_arch = "x86_64", target_os = "linux"))]
mod there {
    use oxhive_engine_cpu_arm64::system::{Asked, OFF, Outside, System, model, number};
    use oxhive_engine_translate::machine::{Core, Group, Host, Line, Physical, Refused, signals};
    use oxhive_engine_translate::{Engine, Limits};
    use std::io::Write;
    use std::sync::{Arc, Mutex, OnceLock};
    use std::time::{Duration, Instant};

    const MEMORY: u64 = 0x4000_0000;
    const SIZE: u64 = 64 << 20;
    const SERIAL: u64 = 0x0900_0000;
    /// Where the board has its controller of interrupts: here it only says that the one that came is the timer.
    const CONTROLLER: std::ops::Range<u64> = 0x0800_0000..0x0802_0000;
    const ACKNOWLEDGE: u64 = 0x0801_000c;
    const PROCESSORS: usize = 4;
    const CONTROL: u32 = number(3, 3, 14, 3, 1);
    const COMPARE: u32 = number(3, 3, 14, 3, 2);
    const END: u32 = 100;

    struct Ram(u64);

    // SAFETY: the memory is mapped once and never given back.
    unsafe impl Physical for Ram {
        fn page(&self, physical: u64) -> Option<Host> {
            (MEMORY..MEMORY + SIZE).contains(&physical).then(|| Host { at: self.0 + (physical - MEMORY), write: true })
        }
        fn read(&self, physical: u64, _: u8) -> Result<u64, Refused> {
            match physical {
                ACKNOWLEDGE => Ok(27),
                _ if physical & !4095 == SERIAL || CONTROLLER.contains(&physical) => Ok(0),
                _ => Err(Refused),
            }
        }
        fn write(&self, physical: u64, _: u8, value: u64) -> Result<(), Refused> {
            if physical & !4095 != SERIAL && !CONTROLLER.contains(&physical) {
                return Err(Refused);
            }
            if physical == SERIAL {
                let _ = std::io::stdout().write_all(&[value as u8]);
            }
            Ok(())
        }
    }

    #[derive(Default)]
    struct One {
        line: Option<Arc<Line>>,
        control: u64,
        compare: u64,
        on: bool,
    }

    /// Starts a processor: which one, where, and with what.
    type Start = Box<dyn Fn(usize, u64, u64) + Send + Sync>;

    struct Machine {
        began: Instant,
        all: Mutex<[One; PROCESSORS]>,
        start: OnceLock<Start>,
    }

    impl Machine {
        fn tick(&self) {
            let now = self.count();
            for p in self.all.lock().unwrap().iter() {
                if let Some(l) = &p.line {
                    l.set(0, p.control & 3 == 1 && now >= p.compare);
                }
            }
        }
    }

    impl Outside for Machine {
        fn count(&self) -> u64 {
            self.began.elapsed().as_nanos() as u64 / 16
        }
        fn frequency(&self) -> u64 {
            62_500_000
        }
        fn read(&self, processor: usize, number: u32) -> Option<u64> {
            let all = self.all.lock().unwrap();
            let p = &all[processor];
            match number {
                CONTROL => Some(p.control & 3 | ((p.control & 1 != 0 && self.count() >= p.compare) as u64) << 2),
                COMPARE => Some(p.compare),
                _ => None,
            }
        }
        fn write(&self, processor: usize, number: u32, value: u64) -> bool {
            {
                let p = &mut self.all.lock().unwrap()[processor];
                match number {
                    CONTROL => p.control = value & 3,
                    COMPARE => p.compare = value,
                    _ => return false,
                }
            }
            self.tick();
            true
        }
        fn call(&self, _: usize, smc: bool, args: [u64; 4]) -> Option<Asked> {
            if smc {
                return None;
            }
            Some(match args[0] as u32 {
                0x8400_0000 => Asked::Value(0x1_0001),
                0x8400_0002 => Asked::Off,
                0x8400_0008 => Asked::Out(END),
                0xc400_0003 => {
                    let n = args[1] as usize;
                    let Some(p) = self.all.lock().unwrap().get_mut(n).map(|p| std::mem::replace(&mut p.on, true)) else { return Some(Asked::Value(-2i64 as u64)) };
                    if p {
                        return Some(Asked::Value(-4i64 as u64));
                    }
                    self.start.get().unwrap()(n, args[2], args[3]);
                    Asked::Value(0)
                }
                _ => Asked::Value(-1i64 as u64),
            })
        }
    }

    pub fn main() -> i32 {
        let file = std::env::args().nth(1).expect("bare FILE");
        let code = std::fs::read(file).unwrap();
        assert!(code.len() < 32 << 20);
        signals(libc::SIGUSR1).unwrap();
        // SAFETY: a new place, and the file fits in it.
        let at = unsafe {
            let at = libc::mmap(std::ptr::null_mut(), SIZE as usize, libc::PROT_READ | libc::PROT_WRITE, libc::MAP_PRIVATE | libc::MAP_ANONYMOUS, -1, 0);
            assert!(at != libc::MAP_FAILED);
            std::ptr::copy_nonoverlapping(code.as_ptr(), at.cast::<u8>().add(0x8_0000), code.len());
            at as u64
        };
        let machine = Arc::new(Machine { began: Instant::now(), all: Mutex::default(), start: OnceLock::new() });
        let engine = Arc::new(Engine::machine(System::new(model("cortex-a57").unwrap(), machine.clone()), Limits::default()).unwrap());
        let (group, ram) = (Arc::new(Group::default()), Arc::new(Ram(at)));
        let run = {
            let (machine, engine) = (machine.clone(), engine.clone());
            move |n: usize, pc: u64, x: u64| {
                let mut core = Core::new(engine.clone(), ram.clone(), group.clone()).unwrap();
                engine.guest().reset(core.state(), n, n as u64, pc, [x, 0, 0, 0]);
                machine.all.lock().unwrap()[n].line = Some(core.line());
                let r = core.run();
                machine.all.lock().unwrap()[n].on = false;
                r
            }
        };
        let others = run.clone();
        let _ = machine.start.set(Box::new(move |n, pc, x| {
            let run = others.clone();
            std::thread::spawn(move || {
                let r = run(n, pc, x);
                if r != Some(OFF) {
                    std::process::exit(if r == Some(END) { 0 } else { 1 });
                }
            });
        }));
        machine.all.lock().unwrap()[0].on = true;
        let clock = machine.clone();
        std::thread::spawn(move || {
            loop {
                clock.tick();
                std::thread::sleep(Duration::from_micros(100));
            }
        });
        let r = run(0, MEMORY + 0x8_0000, 0);
        let c = engine.counts();
        eprintln!("translated: {} regions, {} instructions, {} bytes, {} us", c.regions, c.instructions, c.bytes, c.time.as_micros());
        if r == Some(END) { 0 } else { 1 }
    }
}
