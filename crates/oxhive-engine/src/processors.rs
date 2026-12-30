// Own
//! The processors of the machine, with KVM.
use crate::boards::{Board, Joined, Made, Wanted};
use crate::cpu;
use crate::heard::{Heard, What};
use oxhive_engine_base::{Machine, Memory, Refused, Sink, Slot, Space};
use oxhive_engine_boot::linux::Start;
pub use oxhive_engine_kvm::few_heaps;
pub use oxhive_engine_kvm::cpuid::own;
use oxhive_engine_kvm::cpuid::{self, Leaf};
pub use oxhive_engine_kvm::give_back;
use oxhive_engine_kvm::{Also, Bell, Bells, Event, Hyper, Model, Pages, Setup, Smis, TAKEN, Vm, Whom};
use oxhive_engine_models::{self as models, Processor};
use oxhive_engine_pci::lpc;
use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

/// The device of the kernel.
pub struct Kvm(PathBuf);

impl Kvm {
    /// `Err` if this node cannot.
    pub fn find(device: Option<&str>) -> Result<Kvm, String> {
        let device = PathBuf::from(device.unwrap_or("/dev/kvm"));
        std::fs::File::options().read(true).write(true).open(&device).map_err(|e| {
            // The words of the system, without its number.
            let e = e.to_string();
            format!("Could not access KVM kernel module: {}", e.split(" (os error").next().unwrap_or(&e))
        })?;
        Ok(Kvm(device))
    }
}

/// How each processor is asked of the kernel.
fn asked(p: &Processor, id: u32, checks: Option<u64>) -> Model {
    let leaves = p.entries(id).into_iter().map(|e| {
        let [eax, ebx, ecx, edx] = e.leaf.regs;
        cpuid::leaf([e.leaf.leaf, e.leaf.sub, eax, ebx, ecx, edx], e.indexed)
    });
    Model { leaves: leaves.collect(), registers: p.registers(), khz: p.tsc.map(|hz| (hz / 1000) as u32), checks }
}
/// What the kernel can do of the machine check that a model asks for.
fn checks(wanted: Option<u64>, can: u64) -> Result<Option<u64>, Refused> {
    const FOR_ONE: u64 = 1 << 27;
    let Some(wanted) = wanted else { return Ok(None) };
    let lacks = wanted & !can & !0xff;
    if lacks & FOR_ONE != 0 {
        return Err(Refused::new("kvm: LMCE not supported"));
    }
    if lacks != 0 {
        eprintln!("warning: Unsupported MCG_CAP bits: 0x{lacks:x}");
    }
    Ok(Some(wanted & !lacks))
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

/// With the bells of the devices that the kernel hears by itself. They end before the rest.
pub struct Processors(Mutex<Vec<Bells>>, Vm, Processor, models::Node);

const _: () = assert!(oxhive_engine_kvm::NEAR == oxhive_engine_virtio::NEAR);

impl Processors {
    /// The machine of a board, with its processors if it asks for them: one without any place for them has none.
    pub fn make(board: &Board, wanted: &Wanted, kvm: &Kvm, heard: &Heard) -> Result<(Made, Option<Processors>), Refused> {
        let made = RefCell::new(None);
        let kernel = |machine: &Arc<Machine>, smm: Option<Space>| {
            let (text, its) = (wanted.cpu.as_deref().unwrap_or(cpu::by_itself()), cpu::machine(wanted.shape.places, board.is_small()));
            let own: Vec<_> = cpuid::own().into_iter().map(|[leaf, sub, a, b, c, d]| models::Leaf { leaf, sub, regs: [a, b, c, d] }).collect();
            let early = models::early(text, &its, &own).map_err(Refused::new)?;
            let mut hyperv = Hyper::default();
            for (name, value) in early.others.iter().filter_map(|o| o.split_once('=')) {
                if !hyperv.set(name, value)? {
                    return Err(Refused::new(format!("-cpu: '{name}' is not there yet")));
                }
            }
            let heard = heard.clone();
            let setup = Setup { device: kvm.0.clone(), most: wanted.most(), port_61: true, smm, hyperv, ..Setup::default() };
            let mut vm = Vm::new(machine, &setup, move |event| {
                heard.say(match event {
                    Event::Restart { .. } => What::Restart,
                    Event::TripleFault { why, .. } => What::TripleFault(why),
                    Event::PowerOff => What::PowerOff,
                    Event::Crashed { told, .. } => What::Crashed(told),
                    Event::Broken { cpu: Some(_), why } => What::Broken(why),
                    Event::Broken { cpu: None, why } => What::NoMemory(why),
                });
            })?;
            let offer = vm.offer(early.tiles)?;
            let kernel = models::Kernel {
                offered: offer.leaves.iter().map(|l| models::Leaf { leaf: l.function, sub: l.index, regs: [l.eax, l.ebx, l.ecx, l.edx] }).collect(),
                own,
                msrs: offer.registers,
                deadline: offer.deadline,
                waits: false,
                tsc_khz: vm.khz()?,
                lmce: offer.checks & 1 << 27 != 0,
            };
            let node = models::Node::kvm(kernel, its.chip);
            let model = models::processor(text, &its, &node).map_err(Refused::new)?;
            model.warnings.iter().for_each(|w| eprintln!("warning: {w}"));
            let checks = checks(model.checks(), offer.checks)?;
            let taken = [TAKEN].into_iter().chain(apart(&asked(&model, 0, None).leaves)).collect();
            let joined = Joined { lines: vm.lines()?, orders: Arc::new(Orders(vm.smis())), quiet: vm.quiet(), taken };
            *made.borrow_mut() = Some((vm, model, node, checks));
            Ok(joined)
        };
        let whole = (board.make)(wanted, Some(&kernel))?;
        let Some((mut vm, model, node, checks)) = made.into_inner() else { return Ok((whole, None)) };
        for id in wanted.shape.ids(wanted.cpus).map_err(Refused::new)? {
            let mut one = asked(&model, id, checks);
            vm.leaves_for_windows(&mut one.leaves)?;
            vm.add_model(id, &one)?;
        }
        Ok((whole, Some(Processors(Mutex::default(), vm, model, node))))
    }
    fn bells(&self) -> MutexGuard<'_, Vec<Bells>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
    /// Its bells are heard from the next `go` on without the processors coming out, if it has any; or from now on, if the machine `runs`. `also` is heard by the same thread, and is only asked for if there is one.
    pub fn hear(&self, machine: &Arc<Machine>, slot: &Arc<Slot>, also: impl FnOnce() -> Option<Also>, runs: bool) -> Result<(), Refused> {
        let all: Vec<Bell> = oxhive_engine_virtio::bells(slot.shape()).into_iter().map(|(area, at, value, line)| Bell { area, at, value, line }).collect();
        if !all.is_empty() {
            let bells = Bells::new(&self.1, machine, slot, all, also())?;
            if runs {
                bells.go();
            }
            self.bells().push(bells);
        }
        Ok(())
    }
    /// The device is not in the machine any more.
    pub fn without(&self, slot: &Arc<Slot>) {
        // They end without the lock.
        let gone: Vec<Bells> = self.bells().extract_if(.., |b| b.are_of(slot)).collect();
        drop(gone);
    }
    /// What the kernel takes for itself of the addresses of the guest.
    pub fn taken(&self) -> (u64, u64) {
        TAKEN
    }
    pub fn model(&self) -> &Processor {
        &self.2
    }
    /// What this computer gives to them.
    pub fn node(&self) -> &models::Node {
        &self.3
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
