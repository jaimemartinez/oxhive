// Own
//! Starts a Linux kernel without firmware, with a serial port joined to this terminal, and nothing else: the smallest machine of the engine.
//!
//!     start KERNEL [--disk FILE] [--line TEXT] [--memory MIB] [--cpus N] [--orders SOCKET]
//!     start --from FILE [--orders SOCKET]
//!     and with a drive by VirtIO: [--drive IMAGE [--format NAME] [--cache MODE] [--with OPTION=VALUE,...]]
//!
//! By the socket, a line for each order: `stop`, `go`, `save FILE` (stopped), `exits`, `end`, and for the drive `late MS`, `never`, `bad`, `well`. Each one is answered with a line that begins with `ok` or with `no`. What goes on is said in the standard error, with the
//! time of CLOCK_MONOTONIC in ns.
#[cfg(not(target_arch = "x86_64"))]
fn main() {}

#[cfg(target_arch = "x86_64")]
fn main() -> std::process::ExitCode {
    match small::run() {
        Ok(code) => code,
        Err(e) => {
            eprintln!("{e}");
            1.into()
        }
    }
}

/// The few tables of ACPI that say which processors and chips of interrupts there are. They are only for this trial: those of a real machine are made by its board.
#[cfg(target_arch = "x86_64")]
mod tables {
    use acpi_tables::{Aml, aml, fadt::{FADTBuilder, Flags}, rsdp::Rsdp, sdt::Sdt, xsdt::XSDT};
    use oxhive_engine_base::{Memory, Refused};
    use oxhive_engine_boot::linux::TABLES;

    const WHO: [u8; 6] = *b"OXHIVE";
    const WHAT: [u8; 8] = *b"SMALL   ";

    /// Where the device of VirtIO is, and its line.
    pub const DRIVE: u64 = 0xfeb0_0000;
    pub const LINE: u16 = 20;

    pub fn write(memory: &Memory, processors: u8, drive: bool) -> Result<u64, Refused> {
        let mut out = vec![0; 64];
        let mut add = |t: &dyn Aml| {
            out.resize(out.len().next_multiple_of(16), 0);
            let at = TABLES + out.len() as u64;
            t.to_aml_bytes(&mut out);
            at
        };
        let mut d = Sdt::new(*b"DSDT", 36, 2, WHO, WHAT, 1);
        if drive {
            let mut code = Vec::new();
            let (place, line) = (aml::Memory32Fixed::new(true, DRIVE as u32, 0x200), aml::Interrupt::new(true, false, false, false, LINE.into()));
            let what = aml::ResourceTemplate::new(vec![&place, &line]);
            let (id, one, coherent, uses) = (aml::Name::new("_HID".into(), &"LNRO0005"), aml::Name::new("_UID".into(), &0u8), aml::Name::new("_CCA".into(), &1u8), aml::Name::new("_CRS".into(), &what));
            aml::Scope::new("\\_SB_".into(), vec![&aml::Device::new("VR00".into(), vec![&id, &one, &coherent, &uses])]).to_aml_bytes(&mut code);
            d.append_slice(&code);
        }
        let dsdt = add(&d);

        let mut f = FADTBuilder::new(WHO, WHAT, 1).dsdt_32(dsdt as u32).dsdt_64(dsdt).flag(Flags::Wbinvd).flag(Flags::ProcC1).flag(Flags::PwrButton).flag(Flags::SlpButton);
        // Nobody is at these ports, and ones are read: that ACPI is on.
        (f.sci_int, f.pm1a_evt_blk, f.pm1a_cnt_blk, f.pm1_evt_len, f.pm1_cnt_len) = (9.into(), 0x600.into(), 0x604.into(), 4, 2);
        (f.p_lvl2_lat, f.p_lvl3_lat) = (0xffff.into(), 0xffff.into());
        // Neither VGA nor a clock with a battery, and by silence no controller of the keyboard: nobody waits for what does not answer.
        f.iapc_boot_arch = 0x24.into();
        let fadt = add(&f.finalize());

        // The crate has no table for the lines of a PC yet. The local APICs, and that there are 8259 too.
        let mut m = Sdt::new(*b"APIC", 36, 4, WHO, WHAT, 1);
        m.append_slice(&[0xfee0_0000u32.to_le_bytes(), 1u32.to_le_bytes()].concat());
        for id in 0..processors {
            m.append_slice(&[0, 8, id, id, 1, 0, 0, 0]);
        }
        // The I/O APIC, from line 0 on.
        m.append_slice(&[1, 12, 0, 0, 0, 0, 0xc0, 0xfe, 0, 0, 0, 0]);
        // Line 0 goes to pin 2, line 9 is of level and high, and an NMI comes by LINT1 of all.
        m.append_slice(&[2, 10, 0, 0, 2, 0, 0, 0, 0, 0]);
        m.append_slice(&[2, 10, 0, 9, 9, 0, 0, 0, 0x0d, 0]);
        m.append_slice(&[4, 6, 0xff, 0, 0, 1]);
        let madt = add(&m);

        let mut all = XSDT::new(WHO, WHAT, 1);
        all.add_entry(fadt);
        all.add_entry(madt);
        let all = add(&all);
        let mut first = Vec::new();
        Rsdp::new(WHO, all).to_aml_bytes(&mut first);
        out[..first.len()].copy_from_slice(&first);
        memory.write(TABLES, &out).map_err(|_| Refused::new("there is no memory for the tables of ACPI"))?;
        Ok(TABLES)
    }
}

#[cfg(target_arch = "x86_64")]
mod small {
    use oxhive_engine_base::*;
    use super::tables;
    use oxhive_engine_boot::linux;
    use oxhive_engine_kvm::{Bell, Bells, Event, TAKEN, Vm};
    use std::fs::File;
    use std::io::{BufRead, BufReader, BufWriter, Read, Write};
    use std::process::ExitCode;
    use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
    use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
    use std::time::Duration;
    use oxhive_blocks::file::{Access, Cache};
    use oxhive_blocks::node::{Node, Preallocation, Status, Zeros};
    use oxhive_blocks::open::Want;
    use oxhive_engine_disk::Disk;

    type Any<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

    struct Asked {
        kernel: Option<String>,
        disk: Option<String>,
        line: String,
        memory: u64,
        cpus: u32,
        orders: Option<String>,
        from: Option<String>,
        drive: Option<String>,
        format: Option<String>,
        cache: String,
        with: Options,
    }

    fn asked() -> Any<Asked> {
        let mut a = Asked { kernel: None, disk: None, line: "console=ttyS0 reboot=t panic=1".into(), memory: 256, cpus: 1, orders: None, from: None, drive: None, format: None, cache: "none".into(), with: Options::default() };
        let mut words = std::env::args().skip(1);
        while let Some(w) = words.next() {
            if !w.starts_with("--") {
                a.kernel = Some(w);
                continue;
            }
            let v = words.next().ok_or_else(|| format!("{w}: what?"))?;
            match w.as_str() {
                "--disk" => a.disk = Some(v),
                "--line" => a.line = v,
                "--memory" => a.memory = v.parse()?,
                "--cpus" => a.cpus = v.parse()?,
                "--orders" => a.orders = Some(v),
                "--from" => a.from = Some(v),
                "--drive" => a.drive = Some(v),
                "--format" => a.format = Some(v),
                "--cache" => a.cache = v,
                "--with" => a.with = Options(v.split(',').filter_map(|o| o.split_once('=')).map(|(n, v)| (n.into(), v.into())).collect()),
                _ => return Err(format!("{w}: that is not known").into()),
            }
        }
        Ok(a)
    }

    fn say(what: &str) {
        let t = rustix::time::clock_gettime(rustix::time::ClockId::Monotonic);
        eprintln!("[{}] {what}", t.tv_sec * 1_000_000_000 + t.tv_nsec);
    }

    /// The terminal at the other end of the serial port.
    #[derive(Clone, Default)]
    struct Terminal(Arc<(Mutex<Wanted>, Condvar)>);
    /// Who listens, and how many letters it takes.
    type Wanted = Option<(Token, u16)>;

    impl Outside for Terminal {
        fn ask(&mut self, token: Token, what: Request) -> Option<Answer> {
            match what {
                // It may wait if nobody reads this terminal: an engine with more than this puts a queue in between.
                Request::Send(letters) => {
                    let mut out = std::io::stdout().lock();
                    let gone = out.write_all(letters.as_slice()).and_then(|()| out.flush()).is_err();
                    Some(if gone { Answer::Failed } else { Answer::Done })
                }
                Request::Listen { most } => {
                    *self.0.0.lock().unwrap() = Some((token, most));
                    self.0.1.notify_one();
                    None
                }
                Request::Signals { .. } => None,
                _ => Some(Answer::Failed),
            }
        }
        fn forget(&mut self, token: Token) {
            self.0.0.lock().unwrap().take_if(|(t, _)| *t == token);
        }
    }
    impl Terminal {
        fn listen(&self, back: &Back) {
            let mut letters = [0; 16];
            while let Ok(n @ 1..) = std::io::stdin().read(&mut letters) {
                let mut left = &letters[..n];
                while !left.is_empty() {
                    let mut w = self.0.0.lock().unwrap();
                    let (token, most) = loop {
                        match w.take() {
                            Some(asked) => break asked,
                            None => w = self.0.1.wait(w).unwrap(),
                        }
                    };
                    drop(w);
                    let (now, rest) = left.split_at(left.len().min(usize::from(most).max(1)));
                    back.answer(token, Answer::Letters(Letters::of(now)));
                    left = rest;
                }
            }
        }
    }

    const HOLE: u64 = 3 << 30;
    const PAGE: usize = 4096;

    /// An image that does what is told in place of what it should.
    struct Odd {
        node: Arc<dyn Node>,
        /// How many ms late each request is; the last two numbers are never, and badly.
        late: AtomicU64,
    }
    const NEVER: u64 = u64::MAX;
    const BAD: u64 = u64::MAX - 1;
    impl Odd {
        fn wait(&self) -> oxhive_blocks::Result<&dyn Node> {
            match self.late.load(Relaxed) {
                0 => {}
                BAD => return Err(oxhive_blocks::Error::code(oxhive_blocks::error::code::EIO)),
                NEVER => while self.late.load(Relaxed) == NEVER {
                    std::thread::sleep(Duration::from_millis(1));
                },
                ms => std::thread::sleep(Duration::from_millis(ms)),
            }
            Ok(&*self.node)
        }
    }
    impl Node for Odd {
        fn file(&self) -> &Arc<dyn oxhive_blocks::bytes::Bytes> {
            self.node.file()
        }
        fn format(&self) -> &'static str {
            self.node.format()
        }
        fn len(&self) -> u64 {
            self.node.len()
        }
        fn writable(&self) -> bool {
            self.node.writable()
        }
        fn read(&self, at: u64, into: &mut [u8]) -> oxhive_blocks::Result<()> {
            self.wait()?.read(at, into)
        }
        fn write(&self, at: u64, from: &[u8]) -> oxhive_blocks::Result<()> {
            self.wait()?.write(at, from)
        }
        fn write_through(&self, at: u64, from: &[u8]) -> oxhive_blocks::Result<()> {
            self.wait()?.write_through(at, from)
        }
        fn zero(&self, at: u64, len: u64, how: Zeros) -> oxhive_blocks::Result<()> {
            self.wait()?.zero(at, len, how)
        }
        fn discard(&self, at: u64, len: u64) -> oxhive_blocks::Result<()> {
            self.wait()?.discard(at, len)
        }
        fn flush(&self) -> oxhive_blocks::Result<()> {
            self.wait()?.flush()
        }
        fn close(&self) -> oxhive_blocks::Result<()> {
            self.node.close()
        }
        fn resize(&self, len: u64, how: Preallocation) -> oxhive_blocks::Result<()> {
            self.node.resize(len, how)
        }
        fn status(&self, at: u64, len: u64) -> oxhive_blocks::Result<Status> {
            self.node.status(at, len)
        }
        // While nothing odd is wanted of it.
        fn plain(&self) -> Option<oxhive_blocks::node::Plain> {
            self.node.plain().filter(|_| self.late.load(Relaxed) == 0)
        }
    }

    struct Drive {
        disk: Disk,
        image: Arc<Odd>,
        slot: Arc<Slot>,
        /// None once it was taken out.
        bells: Mutex<Option<Bells>>,
    }
    impl Drive {
        fn new(machine: &Arc<Machine>, vm: &Vm, a: &Asked, name: &str) -> Any<Drive> {
            let access = Access { write: true, cache: Cache::parse(&a.cache).ok_or("that cache is not known")?, unmap: true, ..Access::default() };
            let node = oxhive_blocks::open::open(name, &Want { format: a.format.clone(), access, backing: true, data: true, ..Want::default() })?;
            let image = Arc::new(Odd { node, late: AtomicU64::new(0) });
            let made = oxhive_engine_virtio::blk::KIND.make(&a.with)?;
            let slot = machine.add("virtio0", made)?;
            machine.place(&slot, 0, Some((Space::MEMORY, tables::DRIVE)));
            machine.join_sink(&slot, 0, vm.lines()?, tables::LINE);
            let disk = Disk::new(Some(image.clone()), oxhive_engine_disk::Setup::default(), Box::new(|t| say(&format!("the drive: {t:?}"))))?;
            // Until the processors go.
            disk.hold(Duration::ZERO);
            disk.join(machine, &slot);
            let all = oxhive_engine_virtio::bells(slot.shape()).into_iter().map(|(area, at, value, line)| Bell { area, at, value, line }).collect();
            let bells = Mutex::new(Some(Bells::new(vm, machine, &slot, all, disk.hear())?));
            Ok(Drive { disk, image, slot, bells })
        }
        fn bells(&self) -> MutexGuard<'_, Option<Bells>> {
            self.bells.lock().unwrap_or_else(PoisonError::into_inner)
        }
        fn go(&self) {
            self.disk.go();
            self.bells().iter().for_each(Bells::go);
        }
    }

    struct Whole {
        drive: Option<Drive>,
        machine: Arc<Machine>,
        vm: Vm,
        below: u64,
        above: u64,
    }

    pub fn run() -> Any<ExitCode> {
        say("begins");
        let a = asked()?;
        let mut kept = a.from.as_ref().map(|f| Kept::open(f)).transpose()?;
        let (memory, cpus) = kept.as_ref().map_or((a.memory << 20, a.cpus), |k| (k.memory, k.cpus));
        let (below, above) = (memory.min(HOLE), memory.saturating_sub(HOLE));
        let part = |start, len| Part { start, len, file: None, read_only: false };
        let mut parts = vec![part(0, below)];
        parts.extend((above > 0).then(|| part(1 << 32, above)));
        let machine = Machine::new(Setup { memory: Memory::new(parts)?, held: false, nobody_in_ports: 0xff, nobody: 0 });
        let (to, events) = std::sync::mpsc::channel();
        let mut vm = Vm::new(&machine, &oxhive_engine_kvm::Setup { port_61: true, most: cpus, ..Default::default() }, move |e| drop(to.send(e)))?;
        let kind = oxhive_engine_chips::KINDS.iter().find(|k| k.name == "serial").ok_or("there is no serial port")?;
        let serial = machine.add("com1", kind.make(&Options::default())?)?;
        machine.place(&serial, 0, Some((Space::PORTS, 0x3f8)));
        machine.join_sink(&serial, 0, vm.lines()?, 4);
        let terminal = Terminal::default();
        let its = terminal.clone();
        let mut back = None;
        machine.set_outside(&serial, |b| {
            back = Some(b);
            Box::new(its)
        });
        let drive = a.drive.as_ref().map(|name| Drive::new(&machine, &vm, &a, name)).transpose()?;
        machine.reset_all(Reset::On);
        for id in 0..cpus {
            let leaves = vm.leaves(id)?;
            vm.add_cpu(id, &leaves)?;
        }
        let whole = Arc::new(Whole { drive, machine, vm, below, above });
        match &mut kept {
            Some(k) => k.put(&whole)?,
            None => whole.linux(&a)?,
        }
        let back = back.ok_or("the serial port has no way back")?;
        std::thread::spawn(move || terminal.listen(&back));
        let m = whole.machine.clone();
        std::thread::spawn(move || m.serve());
        if let Some(path) = a.orders {
            let _ = std::fs::remove_file(&path);
            let door = std::os::unix::net::UnixListener::bind(&path)?;
            let w = whole.clone();
            std::thread::spawn(move || {
                for who in door.incoming().flatten() {
                    let _ = w.orders(who);
                }
            });
        }
        say("the processors go");
        whole.go()?;
        let event = events.recv()?;
        match &event {
            Event::Broken { why, .. } | Event::TripleFault { why, .. } => say(why),
            other => say(&format!("{other:?}")),
        }
        Ok(if matches!(event, Event::Broken { .. }) { 1 } else { 0 }.into())
    }

    impl Whole {
        fn go(&self) -> Any<()> {
            self.vm.go()?;
            if let Some(d) = &self.drive {
                d.go();
            }
            Ok(())
        }
        /// Says so if the drive did not end what it had under way.
        fn stop(&self) -> Any<String> {
            self.vm.stop()?;
            // What rang before goes with the rest.
            self.drive.iter().for_each(|d| d.bells().iter().for_each(Bells::hold));
            Ok(match &self.drive {
                Some(d) if !d.disk.hold(Duration::from_secs(1)) => format!("{} under way", d.disk.under_way()),
                _ => String::new(),
            })
        }
        fn odd(&self, ms: u64) -> Any<String> {
            let drive = self.drive.as_ref().ok_or("there is no drive")?;
            drive.image.late.store(ms, Relaxed);
            // It asks again which way there is to the file.
            drive.disk.resized();
            Ok(String::new())
        }
        /// The guest finds nobody there from now on, whatever it was doing.
        fn out(&self) -> Any<String> {
            let drive = self.drive.as_ref().ok_or("there is no drive")?;
            drop(drive.bells().take());
            self.machine.remove(&drive.slot);
            Ok(format!("{} under way", drive.disk.under_way()))
        }
        fn linux(&self, a: &Asked) -> Any<()> {
            let memory = self.machine.memory();
            let tables = tables::write(&memory, u8::try_from(self.vm.cpus().len())?, self.drive.is_some())?;
            let kernel = File::open(a.kernel.as_ref().ok_or("which kernel?")?)?;
            let disk = a.disk.as_ref().map(File::open).transpose()?;
            let map = linux::map(self.below, self.above, &[TAKEN]);
            let s = linux::load(&memory, &map, &kernel, disk.as_ref(), &a.line, Some(tables))?;
            self.vm.cpus()[0].registers(move |r, x| {
                (r.rip, r.rsi, r.rflags) = (s.rip, s.rsi, 2);
                (x.cs.base, x.cs.limit, x.cs.selector, x.cs.type_, x.cs.present, x.cs.dpl, x.cs.db, x.cs.s, x.cs.l, x.cs.g) = (0, u32::MAX, 0x10, 11, 1, 0, 0, 1, 1, 1);
                let mut data = x.cs;
                (data.selector, data.type_, data.db, data.l) = (0x18, 3, 1, 0);
                (x.ds, x.es, x.fs, x.gs, x.ss) = (data, data, data, data, data);
                (x.gdt.base, x.gdt.limit) = s.gdt;
                // Protection and pages on, with addresses of 36 bits or more, in 64 bits.
                (x.cr0, x.cr3, x.cr4, x.efer) = (0x8000_0011, s.cr3, 0x20, 0x500);
            })?;
            Ok(())
        }

        fn orders(&self, who: std::os::unix::net::UnixStream) -> Any<()> {
            let mut to = who.try_clone()?;
            for line in BufReader::new(who).lines() {
                let line = line?;
                let (order, with) = line.split_once(' ').unwrap_or((&line, ""));
                let done: Any<String> = match order {
                    "stop" => self.stop(),
                    "go" => self.go().map(|()| String::new()),
                    "late" => with.parse().map_err(Into::into).and_then(|ms| self.odd(ms)),
                    "never" => self.odd(NEVER),
                    "bad" => self.odd(BAD),
                    "well" => self.odd(0),
                    "out" => self.out(),
                    "spent" => Ok(self.drive.as_ref().map(|d| format!("{:?} {:?}", d.disk.ways(), d.slot.spent())).unwrap_or_default()),
                    "save" => self.save(with).map(|()| String::new()),
                    "exits" => Ok(self.vm.cpus().iter().map(|c| format!("{:?}", c.exits())).collect::<Vec<_>>().join(" ")),
                    "end" => {
                        writeln!(to, "ok")?;
                        std::process::exit(0);
                    }
                    _ => Err("that order is not known".into()),
                };
                match done {
                    Ok(said) => writeln!(to, "ok {said}")?,
                    Err(e) => writeln!(to, "no {e}")?,
                }
            }
            Ok(())
        }

        fn save(&self, path: &str) -> Any<()> {
            // Whoever goes on with it opens the image again: what is only in this process has to be there. It does not go by what the trial does to the drive.
            if let Some(d) = &self.drive {
                d.image.node.flush()?;
            }
            let mut out = BufWriter::with_capacity(1 << 20, File::create(path)?);
            let mut number = |n: u64| out.write_all(&n.to_le_bytes());
            number(self.below + self.above)?;
            number(self.vm.cpus().len() as u64)?;
            number(self.machine.clock.now().0)?;
            let (devices, kernel) = (self.machine.take(), self.vm.take()?);
            for part in [devices, kernel] {
                out.write_all(&(part.len() as u64).to_le_bytes())?;
                for (name, state) in part {
                    for bytes in [name.as_bytes(), &state] {
                        out.write_all(&(bytes.len() as u64).to_le_bytes())?;
                        out.write_all(bytes)?;
                    }
                }
            }
            let memory = self.machine.memory();
            let mut page = [0; PAGE];
            for (start, len) in [(0, self.below), (1 << 32, self.above)] {
                for at in (start..start + len).step_by(PAGE) {
                    memory.read(at, &mut page).map_err(|_| "a page is missing")?;
                    // The pages that are all zeros are those that are not here.
                    if page != [0; PAGE] {
                        out.write_all(&at.to_le_bytes())?;
                        out.write_all(&page)?;
                    }
                }
            }
            out.write_all(&u64::MAX.to_le_bytes())?;
            out.flush()?;
            Ok(())
        }
    }

    type States = Vec<(String, Vec<u8>)>;

    /// A machine in a file.
    struct Kept {
        from: BufReader<File>,
        memory: u64,
        cpus: u32,
        clock: Ns,
        states: [States; 2],
    }

    impl Kept {
        fn open(path: &str) -> Any<Kept> {
            let mut from = BufReader::with_capacity(1 << 20, File::open(path)?);
            fn number(from: &mut impl Read) -> Any<u64> {
                let mut b = [0; 8];
                from.read_exact(&mut b)?;
                Ok(u64::from_le_bytes(b))
            }
            fn bytes(from: &mut impl Read) -> Any<Vec<u8>> {
                let n = number(from)?;
                let mut b = Vec::new();
                from.take(n).read_to_end(&mut b)?;
                if b.len() as u64 == n { Ok(b) } else { Err("the file is cut".into()) }
            }
            let (memory, cpus, clock) = (number(&mut from)?, number(&mut from)?.try_into()?, Ns(number(&mut from)?));
            let mut states = [States::new(), States::new()];
            for part in &mut states {
                for _ in 0..number(&mut from)? {
                    part.push((String::from_utf8(bytes(&mut from)?)?, bytes(&mut from)?));
                }
            }
            Ok(Kept { from, memory, cpus, clock, states })
        }
        fn put(&mut self, to: &Whole) -> Any<()> {
            let memory = to.machine.memory();
            let (mut at, mut page) = ([0; 8], [0; PAGE]);
            loop {
                self.from.read_exact(&mut at)?;
                if at == [0xff; 8] {
                    break;
                }
                self.from.read_exact(&mut page)?;
                memory.write(u64::from_le_bytes(at), &page).map_err(|_| "a page has no place")?;
            }
            to.machine.clock.set(self.clock)?;
            to.machine.put(&self.states[0])?;
            to.vm.put(&self.states[1])?;
            Ok(())
        }
    }
}
