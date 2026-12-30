// Own
//! The processors of the machine, with KVM, and what is heard from them and from the devices.
use crate::boards::{Board, Joined, Made, Wanted};
use oxhive_engine_base::{Machine, Memory, Refused, Sink, Slot, Space};
use oxhive_engine_boot::linux::Start;
pub use oxhive_engine_kvm::few_heaps;
use oxhive_engine_kvm::cpuid::Leaf;
pub use oxhive_engine_kvm::give_back;
use oxhive_engine_kvm::{Bell, Bells, Event, Hyper, Pages, Setup, Smis, TAKEN, Vm, Whom};
use oxhive_engine_net::socket::Address;
use oxhive_engine_pci::lpc;
use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};
use std::sync::atomic::{AtomicU64, Ordering::SeqCst};
use std::sync::mpsc::Sender;
use std::time::Duration;

/// What the guest asks for, or what happened to it.
#[derive(Debug)]
pub enum What {
    Restart,
    PowerOff,
    /// The guest did not say in time that it goes on.
    Watchdog,
    /// It starts again too, but hardly any guest does it on purpose. With the registers.
    TripleFault(String),
    /// With what it left written, as in Hyper-V.
    Crashed(Option<[u64; 5]>),
    /// It cannot go on, and why.
    Broken(String),
    /// The same, and of no processor: a restart does not mend it.
    NoMemory(String),
    /// An error of a drive: which one, whether it was writing, whether it has no room left and what the system said. It waits for somebody to say what to do.
    Drive(Trouble),
    /// Somebody came to a net, or nobody is there any more: which net, and who.
    Net(String, Option<Address>),
}

#[derive(Debug)]
pub struct Trouble {
    pub drive: String,
    pub writing: bool,
    pub full: bool,
    pub text: String,
}

/// The way to whoever does what is asked for.
#[derive(Clone)]
pub struct Heard {
    to: Sender<(u64, What)>,
    /// How many times the machine has started again. Each thing goes with the one that it was said in.
    pub at: Arc<AtomicU64>,
    /// How many of them nobody has finished with.
    left: Arc<AtomicU64>,
}

impl Heard {
    pub fn new(to: Sender<(u64, What)>) -> Heard {
        Heard { to, at: Arc::default(), left: Arc::default() }
    }
    /// It never waits: it is called by the processors, and with the locks of the devices held.
    pub fn say(&self, what: What) {
        self.left.fetch_add(1, SeqCst);
        let _ = self.to.send((self.at.load(SeqCst), what));
    }
    /// Something was said and is not done yet. If the machine is stopped nothing more comes from its processors.
    pub fn waits(&self) -> bool {
        self.left.load(SeqCst) != 0
    }
    /// One of them is done with when this goes away.
    pub fn one(&self) -> One {
        One(self.left.clone())
    }
}

pub struct One(Arc<AtomicU64>);
impl Drop for One {
    fn drop(&mut self) {
        self.0.fetch_sub(1, SeqCst);
    }
}

/// How they were asked for.
pub struct Kvm {
    device: PathBuf,
    model: Option<String>,
    hyperv: Hyper,
}

impl Kvm {
    /// `Err` if this node cannot.
    pub fn find(device: Option<&str>, model: Option<String>) -> Result<Kvm, String> {
        let device = PathBuf::from(device.unwrap_or("/dev/kvm"));
        std::fs::File::options().read(true).write(true).open(&device).map_err(|e| {
            // The words of the system, without its number.
            let e = e.to_string();
            format!("Could not access KVM kernel module: {}", e.split(" (os error").next().unwrap_or(&e))
        })?;
        let mut hyperv = Hyper::default();
        let model = match &model {
            None => None,
            Some(m) => {
                let (name, with) = m.split_once(',').unwrap_or((m, ""));
                if name != "host" {
                    return Err("only the model host is there yet".into());
                }
                for o in with.split(',').filter(|o| !o.is_empty()) {
                    let (name, value) = o.split_once('=').unwrap_or((o, "on"));
                    if !hyperv.set(name, value).map_err(|e| e.to_string())? {
                        return Err(format!("Property 'host-x86_64-cpu.{name}' not found"));
                    }
                }
                Some(name.to_string())
            }
        };
        Ok(Kvm { device, model, hyperv })
    }
}

/// What the chip that has the power asks of the processors.
struct Orders(Smis);
impl Sink for Orders {
    fn line(&self, _line: u16, _high: bool) {}
    fn message(&self, line: u16, at: u64, _data: u64) -> bool {
        if line == 0 {
            self.0.send(match at {
                lpc::SMI_WRITER => Whom::Writer,
                lpc::SMI_ALL => Whom::All,
                _ => Whom::First,
            });
        }
        line == 0
    }
}

/// The addresses under 1 TiB that a processor of AMD keeps for its own bus, if its addresses go that far: no device can copy to them, so nothing is put there.
fn apart(leaves: &[Leaf]) -> Option<(u64, u64)> {
    let of = |n: u32| leaves.iter().find(|l| l.function == n);
    let amd = of(0).is_some_and(|l| [l.ebx, l.edx, l.ecx].map(u32::to_le_bytes).as_flattened() == b"AuthenticAMD");
    (amd && of(0x8000_0008).is_some_and(|l| l.eax & 0xff >= 40)).then_some((0xfd_0000_0000, 0x3_0000_0000))
}

/// Whether the kernel hears the bells of the devices by itself. With them many requests at once go faster, but one at a time takes longer than coming out: until that is put right the processors come out.
const BELLS: bool = false;

/// With the bells of the devices that the kernel hears by itself. They end before the rest.
pub struct Processors(Mutex<Vec<Bells>>, Vm);

impl Processors {
    /// The machine of a board, with its processors if it asks for them: one without any place for them has none.
    pub fn make(board: &Board, wanted: &Wanted, kvm: &Kvm, heard: &Heard) -> Result<(Made, Option<Processors>), Refused> {
        let made = RefCell::new(None);
        let kernel = |machine: &Arc<Machine>, smm: Option<Space>| {
            if kvm.model.is_none() {
                return Err(Refused::new("-cpu host has to be asked for: the other models are not there yet"));
            }
            let heard = heard.clone();
            let setup = Setup { device: kvm.device.clone(), most: wanted.cpus, port_61: true, smm, hyperv: kvm.hyperv.clone(), ..Setup::default() };
            let vm = Vm::new(machine, &setup, move |event| {
                heard.say(match event {
                    Event::Restart { .. } => What::Restart,
                    Event::TripleFault { why, .. } => What::TripleFault(why),
                    Event::PowerOff => What::PowerOff,
                    // Nobody asks for it yet.
                    Event::Debug { cpu, why } => What::Broken(format!("the processor {cpu} stopped for a debugger, and there is none: {why:?}")),
                    Event::Crashed { told, .. } => What::Crashed(told),
                    Event::Broken { cpu: Some(_), why } => What::Broken(why),
                    Event::Broken { cpu: None, why } => What::NoMemory(why),
                });
            })?;
            let taken = [TAKEN].into_iter().chain(apart(&vm.leaves(0)?)).collect();
            let joined = Joined { lines: vm.lines()?, orders: Arc::new(Orders(vm.smis())), quiet: vm.quiet(), taken };
            *made.borrow_mut() = Some(vm);
            Ok(joined)
        };
        let whole = (board.make)(wanted, Some(&kernel))?;
        let Some(mut vm) = made.into_inner() else { return Ok((whole, None)) };
        for id in 0..wanted.cpus {
            let leaves = vm.leaves(id)?;
            vm.add_cpu(id, &leaves)?;
        }
        Ok((whole, Some(Processors(Mutex::default(), vm))))
    }
    fn bells(&self) -> MutexGuard<'_, Vec<Bells>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
    /// Its bells are heard from the next `go` on without the processors coming out, if it has any.
    pub fn hear(&self, machine: &Arc<Machine>, slot: &Arc<Slot>) -> Result<(), Refused> {
        let all: Vec<Bell> = oxhive_engine_virtio::bells(slot.shape()).into_iter().map(|(area, at, value, line)| Bell { area, at, value, line }).collect();
        if BELLS && !all.is_empty() {
            self.bells().push(Bells::new(&self.1, machine, slot, all)?);
        }
        Ok(())
    }
    /// What the kernel takes for itself of the addresses of the guest.
    pub fn taken(&self) -> (u64, u64) {
        TAKEN
    }
    /// EAX and EDX of the leaf 1 of the first one.
    pub fn says(&self) -> Result<[u32; 2], Refused> {
        Ok(self.1.leaves(0)?.iter().find(|l| l.function == 1).map_or([0; 2], |l| [l.eax, l.edx]))
    }
    /// The first one begins here, in 64 bits, when it goes. The others wait for it to call them. They have to be stopped.
    pub fn begin(&self, s: Start) -> Result<(), Refused> {
        let first = self.1.cpus().first().ok_or_else(|| Refused::new("there is no processor"))?;
        first.registers(move |r, x| {
            (r.rip, r.rsi, r.rflags) = (s.rip, s.rsi, 2);
            (x.cs.base, x.cs.limit, x.cs.selector, x.cs.type_, x.cs.present, x.cs.dpl, x.cs.db, x.cs.s, x.cs.l, x.cs.g) = (0, u32::MAX, 0x10, 11, 1, 0, 0, 1, 1, 1);
            let mut data = x.cs;
            (data.selector, data.type_, data.db, data.l) = (0x18, 3, 1, 0);
            (x.ds, x.es, x.fs, x.gs, x.ss) = (data, data, data, data, data);
            (x.gdt.base, x.gdt.limit) = s.gdt;
            // Protection and pages on, with addresses of 36 bits or more, in 64 bits.
            (x.cr0, x.cr3, x.cr4, x.efer) = (0x8000_0011, s.cr3, 0x20, 0x500);
        })
    }
    pub fn go(&self) -> Result<(), Refused> {
        self.bells().iter().for_each(Bells::go);
        self.1.go()
    }
    pub fn stop(&self) -> Result<(), Refused> {
        self.1.stop()?;
        // What rang before goes with the rest.
        self.bells().iter().for_each(Bells::hold);
        Ok(())
    }
    /// Their states, and those of what the kernel has; and back. They have to be stopped.
    pub fn take(&self) -> Result<Vec<(String, Vec<u8>)>, Refused> {
        self.1.take()
    }
    pub fn put(&self, all: &[(String, Vec<u8>)]) -> Result<(), Refused> {
        self.1.put(all)
    }
    /// They have to be stopped.
    pub fn reset(&self) -> Result<(), Refused> {
        self.1.reset()
    }
    // For a machine that moves.
    /// What another computer has to give the same to have them go on there. How fast they count goes with the state of each one.
    pub fn about(&self) -> Result<Vec<(String, String)>, Refused> {
        let mut all = vec![("how many processors".to_string(), self.1.cpus().len().to_string())];
        let Some(first) = self.1.cpus().first() else { return Ok(all) };
        let mut leaves = self.1.leaves(first.id)?;
        leaves.retain(|l| !matches!(l.function, 0x15 | 0x16));
        leaves.sort_by_key(|l| (l.function, l.index));
        all.extend(leaves.iter().map(|l| (format!("the leaf {:#x}.{} of CPUID", l.function, l.index), format!("{:08x} {:08x} {:08x} {:08x}", l.eax, l.ebx, l.ecx, l.edx))));
        Ok(all)
    }
    pub fn log(&self, of: &[&Memory], on: bool) -> Result<(), Refused> {
        self.1.log_all(of, on)
    }
    pub fn changed(&self, of: &[&Memory]) -> Result<Vec<Vec<Pages>>, Refused> {
        self.1.changed_in(of)
    }
    pub fn forget(&self, of: &Memory, pages: &Pages) -> Result<(), Refused> {
        self.1.forget(of, pages)
    }
    /// All of them do nothing for that time, or until they are stopped.
    pub fn rest(&self, time: Duration) {
        self.1.rest(time);
    }
    /// The number of the thread of each one.
    pub fn list(&self) -> Vec<u32> {
        self.1.cpus().iter().map(|c| c.thread().unsigned_abs()).collect()
    }
}
