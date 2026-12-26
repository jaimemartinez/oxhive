//! The devices of the node that a machine has. They are plugged in before its guest begins, and
//! watched while it runs: one that is unplugged is taken from the guest, and comes back by itself.
//!
//! QEMU gets each one open, with a text that says which one it is, so that another server that
//! finds the machine running knows what it has. The cards of the node are the exception: they are
//! there from the start until the machine is switched off, and QEMU opens them by their name.

use super::*;
use oxhive_devices::client;
use std::sync::atomic::AtomicU64;
use oxhive_devices::proto::{Bus, By, Device, Fault, Given, Id};

const LIMIT: Duration = Duration::from_secs(15);
const EVERY: Duration = Duration::from_secs(2);
/// After one that could not be given.
const AGAIN: Duration = Duration::from_secs(10);
/// The controller has four ports. The keyboard and the mouse of the machine take the first ones.
const LAST: u8 = 4;
/// The cards.
const CARDS: std::ops::RangeInclusive<u8> = 11..=14;
const MARK: &str = "oxhive-device";

type Bad = (&'static str, String);

#[derive(Clone, Default)]
struct Now {
    /// The number of the one that QEMU has. The same device has another each time it is plugged in.
    has: Option<String>,
    /// Why it does not have it.
    bad: Option<Bad>,
    /// It is plugged in.
    here: bool,
    again: Option<Instant>,
    /// The number of the one that this QEMU could not take. It is not tried again with it.
    failed: Option<String>,
}

#[derive(Default)]
pub(super) struct Mine {
    now: Mutex<BTreeMap<u8, Now>>,
    /// The next start goes on without those that are missing.
    without: AtomicBool,
    /// Whether `now` says what QEMU has, or it was started by another server.
    known: AtomicBool,
    /// How much memory its QEMU is setting aside for its cards before it answers, in MiB. 0 if it is not.
    aside: AtomicU64,
    /// It was switched off meanwhile.
    end: AtomicBool,
}

/// How much memory of a program stays in its place, in KiB.
fn kept(pid: u32) -> u64 {
    let said = std::fs::read_to_string(format!("/proc/{pid}/status")).unwrap_or_default();
    said.lines().find_map(|l| l.strip_prefix("VmLck:")?.split_whitespace().next()?.parse().ok()).unwrap_or(0)
}

/// A QEMU with cards does not answer until all its memory is set aside, and how long that takes depends on the
/// node. This is while it does.
pub(super) struct Aside<'a> {
    mine: &'a Mine,
    pid: u32,
    so_far: u64,
}

impl Aside<'_> {
    /// Whether there is more than the last time: then it is not stuck.
    pub(super) fn goes_on(&mut self) -> bool {
        let now = if self.mine.aside.load(Ordering::SeqCst) == 0 { 0 } else { kept(self.pid) };
        let more = now > self.so_far;
        self.so_far = now.max(self.so_far);
        more
    }

    /// Once somebody switches the machine off.
    pub(super) async fn is_over(&self) {
        while !self.mine.end.load(Ordering::SeqCst) {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }
}

impl Drop for Aside<'_> {
    fn drop(&mut self) {
        self.mine.aside.store(0, Ordering::SeqCst);
        self.mine.end.store(false, Ordering::SeqCst);
    }
}

impl Mine {
    pub(super) fn set_aside(&self, cards: &Cards, pid: u32, memory_mib: u64) -> Aside<'_> {
        self.end.store(false, Ordering::SeqCst);
        self.aside.store(if cards.list.is_empty() { 0 } else { memory_mib }, Ordering::SeqCst);
        Aside { mine: self, pid, so_far: 0 }
    }

    /// Ends a start that is still setting memory aside, without waiting for its turn. False if there is none.
    pub(super) fn end_start(&self) -> bool {
        let there = self.aside.load(Ordering::SeqCst) > 0;
        if there {
            self.end.store(true, Ordering::SeqCst);
        }
        there
    }

    /// A QEMU that has just started has none.
    pub(super) fn begin(&self) {
        self.now.lock().unwrap().values_mut().for_each(|n| (n.has, n.failed) = (None, None));
        self.known.store(true, Ordering::SeqCst);
    }

    fn set(&self, slot: u8, f: impl FnOnce(&mut Now)) {
        f(self.now.lock().unwrap().entry(slot).or_default());
    }

    fn get(&self, slot: u8) -> Now {
        self.now.lock().unwrap().get(&slot).cloned().unwrap_or_default()
    }
}

fn bad(f: Fault) -> Bad {
    match f {
        Fault::Missing(m) => ("missing", m),
        Fault::Refused(m) => ("refused", m),
        Fault::Absent(m) | Fault::Failed(m) => ("unknown", m),
    }
}

fn gone(id: &Id) -> Bad {
    ("missing", if id.bus == Bus::Usb { "It is not plugged in" } else { "It is not in the node, or not in the same slot" }.into())
}

fn first_slot(vm: &Vm) -> u8 {
    if vm.settings.arch() == Arch::X86_64 { 2 } else { 3 }
}

/// How it is on the list, and why it cannot be given if it cannot.
fn look<'a>(all: &'a [Device], id: &Id) -> std::result::Result<&'a Device, Bad> {
    let d = all.iter().find(|d| d.port == *id || d.serial.as_ref() == Some(id)).ok_or_else(|| gone(id))?;
    if d.twins && matches!(id.by, By::Serial(_)) {
        return Err(("refused", "There are two with the same serial number: choose it by its port".into()));
    }
    match &d.why {
        Some(why) => Err(("refused", why.clone())),
        None => Ok(d),
    }
}

/// The cards that a QEMU is going to have, taken from the node while this is not dropped: afterwards
/// they are its own for as long as it has them open.
#[derive(Default)]
pub(super) struct Cards {
    list: Vec<(u8, Given)>,
    /// The ports of those that may hold a system.
    start: Vec<u8>,
    #[cfg(target_os = "linux")]
    open: Vec<std::os::fd::OwnedFd>,
}

impl Cards {
    pub(super) fn groups(&self) -> Vec<u32> {
        self.list.iter().filter_map(|(_, g)| g.group).collect()
    }

    /// Each one behind a port of its own, as in a real computer: Windows does not start the drivers of some
    /// cards otherwise, and SeaBIOS may not start from an NVMe drive (`packaging/trial/first-nvme.py`).
    /// The ports share the place of the chipset, so that nothing else of the machine moves.
    pub(super) fn args(&self) -> Vec<String> {
        let mut out = vec![];
        let mut device = |t: String| out.extend(["-device".to_string(), t]);
        for (slot, g) in &self.list {
            device(format!("pcie-root-port,id=cards{slot},bus=pcie.0,addr=0x1f.{1},chassis={0},slot={0}", slot + 100, slot - CARDS.start() + 4));
            for (i, address) in g.parts.iter().enumerate() {
                let (id, several) = if i == 0 { (String::new(), if g.parts.len() > 1 { ",multifunction=on" } else { "" }) } else { (format!("-{i}"), "") };
                device(format!("vfio-pci,host={address},id=given{slot}{id},bus=cards{slot},addr=0x0.{i}{several},bootindex={}", qemu::given_order(self.start.contains(slot), *slot, i)));
            }
        }
        out
    }
}

impl Entry {
    /// QEMU has started with them.
    pub(super) fn has_cards(&self, cards: &Cards) {
        for (slot, g) in &cards.list {
            self.devices.set(*slot, |n| *n = Now { has: Some(g.number.clone()), here: true, ..Default::default() });
        }
    }

    /// Its memory stays where it is while it has one, so the node would get nothing of what its system gave back.
    pub(super) fn has_card(&self) -> bool {
        self.vm().devices.iter().any(|d| CARDS.contains(&d.slot))
    }

    /// Bytes done and total of the memory that it is setting aside for its cards.
    pub(super) fn aside(&self) -> Option<(u64, u64)> {
        let all = self.devices.aside.load(Ordering::SeqCst) << 20;
        (all > 0).then(|| (self.runtime().map_or(0, |r| kept(r.pid) << 10).min(all), all))
    }

    pub(super) fn device_states(&self, vm: &Vm) -> Vec<Value> {
        let running = self.runtime().is_some();
        vm.devices.iter().map(|h| {
            let n = self.devices.get(h.slot);
            let (state, why) = match n {
                Now { has: Some(_), .. } if running => ("attached", None),
                Now { bad: Some((state, why)), .. } => (state, Some(why)),
                Now { here: true, .. } => ("ready", None),
                _ => ("unknown", None),
            };
            json!({ "slot": h.slot, "state": state, "why": why })
        }).collect()
    }

    /// What this QEMU has, as it says itself.
    async fn recall_devices(&self) -> Result<()> {
        if self.devices.known.load(Ordering::SeqCst) {
            return Ok(());
        }
        let sets = self.qmp("query-fdsets", None).await?;
        let all = self.devices().await?;
        let there: Vec<u8> = (0..=LAST).chain(CARDS).filter(|slot| all.contains(&format!("given{slot}"))).collect();
        let mut now = self.devices.now.lock().unwrap();
        for slot in there.iter().filter(|s| CARDS.contains(s)) {
            now.entry(*slot).or_default().has = Some(String::new());
        }
        for f in sets.as_array().into_iter().flatten().flat_map(|s| s["fds"].as_array().into_iter().flatten()) {
            let mut parts = f["opaque"].as_str().unwrap_or_default().splitn(3, ' ');
            if let (Some(MARK), Some(Ok(slot)), Some(number)) = (parts.next(), parts.next().map(str::parse::<u8>), parts.next())
                && there.contains(&slot)
            {
                now.entry(slot).or_default().has = Some(number.into());
            }
        }
        self.devices.known.store(true, Ordering::SeqCst);
        Ok(())
    }

    async fn plugged(&self, slot: u8) -> Result<bool> {
        Ok(self.devices().await?.contains(&format!("given{slot}")))
    }

    /// Whether it is there or not: what matters is that it is not afterwards.
    async fn take_out(&self, slot: u8) -> Result<()> {
        if let Err(e) = self.qmp("device_del", Some(json!({ "id": format!("given{slot}") }))).await
            && self.plugged(slot).await?
        {
            return Err(e);
        }
        // QEMU answers a moment before it is gone, and until then there is no room for another.
        for i in 0.. {
            if !self.plugged(slot).await? { break }
            if i == 50 {
                return Err(Error::conflict("QEMU does not let it go"));
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        self.devices.set(slot, |n| n.has = None);
        self.close_device(slot).await
    }

    /// QEMU keeps what it was given until it is told, and the node does not have it back.
    async fn close_device(&self, slot: u8) -> Result<()> {
        self.take_files(&format!("{MARK} {slot} ")).await
    }
}

impl Manager {
    /// What a machine that is starting does, if it takes long.
    pub fn starting_note(&self, id: u32) -> Option<String> {
        let (done, all) = self.entry(id).ok()?.aside()?;
        Some(format!("Setting {} of memory aside for its card, {} %", if all < 1 << 30 { format!("{} MiB", all >> 20) } else { format!("{} GiB", (all as f64 / (1u64 << 30) as f64 * 10.0).round() / 10.0) }, done * 100 / all))
    }

    fn devices_socket(&self) -> PathBuf {
        self.devices.0.read().unwrap().clone()
    }

    pub(crate) async fn all_devices(&self) -> std::result::Result<Vec<Device>, Fault> {
        let socket = self.devices_socket();
        tokio::task::spawn_blocking(move || client::list(&socket, LIMIT)).await.unwrap_or_else(|e| Err(Fault::Failed(e.to_string())))
    }

    /// The machines and what each one has.
    pub(crate) fn holders(&self) -> Vec<(u32, Id)> {
        self.entries().iter().flat_map(|e| { let v = e.vm(); v.devices.into_iter().map(move |h| (v.id, h.device)) }).collect()
    }

    pub(crate) fn device_of(&self, id: u32, slot: u8) -> Result<Held> {
        self.entry(id)?.vm().devices.into_iter().find(|h| h.slot == slot).ok_or_else(|| Error::not_found("The machine does not have that device"))
    }

    /// Before starting. If the machine needs one that cannot be given, it does not start in silence without it.
    pub(super) async fn check_devices(&self, e: &Entry, vm: &Vm, protected: bool) -> Result<()> {
        if vm.devices.is_empty() {
            return Ok(());
        }
        let all = self.all_devices().await;
        let mut missing = vec![];
        for h in &vm.devices {
            let r = all.as_ref().map_err(|f| bad(f.clone())).and_then(|l| look(l, &h.device));
            e.devices.set(h.slot, |n| (n.here, n.bad) = (r.is_ok(), r.as_ref().err().cloned()));
            if let Err((_, why)) = r && !h.optional {
                missing.push(format!("{}: {why}", h.said()));
            }
        }
        if missing.is_empty() || protected || e.devices.without.load(Ordering::SeqCst) {
            return Ok(());
        }
        Err(Error::conflict(format!("The machine does not start without its devices. {}", missing.join(". "))))
    }

    /// While its guest waits, which goes on afterwards.
    pub(super) async fn plug_devices(&self, e: &Entry, vm: &Vm) -> Result<()> {
        for h in vm.devices.iter().filter(|h| h.device.bus == Bus::Usb) {
            let r = if e.devices.get(h.slot).here { self.plug_device(e, h).await } else { Ok(()) };
            if let Err((_, why)) = r && !h.optional && !e.devices.without.load(Ordering::SeqCst) {
                return Err(Error::conflict(format!("The machine does not start without its devices. {}: {why}", h.said())));
            }
        }
        // QEMU tells the firmware the order of start when it resets, and it did before they were there.
        if vm.devices.iter().any(|h| h.device.bus == Bus::Usb) {
            e.qmp("system_reset", None).await?;
        }
        e.qmp("cont", None).await.map(drop)
    }

    /// Takes from the node the cards that the machine has, before its QEMU starts.
    #[cfg(target_os = "linux")]
    pub(super) async fn take_cards(&self, e: &Entry, vm: &Vm) -> Result<Cards> {
        let mut out = Cards::default();
        let wanted: Vec<_> = vm.devices.iter().filter(|h| h.device.bus == Bus::Pci && e.devices.get(h.slot).here).collect();
        if wanted.is_empty() {
            return Ok(out);
        }
        self.require_cards_work(vm)?;
        for h in wanted {
            let (socket, id) = (self.devices_socket(), h.device.clone());
            let r = tokio::task::spawn_blocking(move || client::give(&socket, id, LIMIT)).await.unwrap_or_else(|e| Err(Fault::Failed(e.to_string())));
            match r {
                Ok((given, open)) => {
                    out.list.push((h.slot, given));
                    out.start.extend(h.may_start().then_some(h.slot));
                    out.open.push(open);
                }
                Err(f) => {
                    let (state, why) = bad(f);
                    e.devices.set(h.slot, |n| *n = Now { bad: Some((state, why.clone())), ..Default::default() });
                    if !h.optional && !e.devices.without.load(Ordering::SeqCst) {
                        return Err(Error::conflict(format!("The machine does not start without its devices. {}: {why}", h.said())));
                    }
                }
            }
        }
        Ok(out)
    }

    #[cfg(not(target_os = "linux"))]
    pub(super) async fn take_cards(&self, _: &Entry, _: &Vm) -> Result<Cards> {
        Ok(Cards::default())
    }

    /// What a card needs of the machine and of this server.
    fn require_cards_work(&self, vm: &Vm) -> Result<()> {
        if vm.settings.arch() != Arch::X86_64 {
            return Err(Error::conflict("Only machines with an x86 processor can have cards of the node"));
        }
        if self.accel_of(&vm.settings).first().is_none_or(|a| !a.starts_with("kvm")) {
            return Err(Error::conflict("A machine without KVM cannot have cards of the node"));
        }
        #[cfg(target_os = "linux")]
        {
            // The firmware and the screen of the machine also count.
            let need = (vm.settings.memory_mib + vm.shape.map_or(0, |s| s.more_mib) + 1024) << 20;
            if rustix::process::getrlimit(rustix::process::Resource::Memlock).maximum.is_some_and(|m| m < need) {
                return Err(Error::conflict("A machine with a card of the node keeps all its memory in its place, and the service of Oxhive is not allowed to do it: it needs LimitMEMLOCK=infinity, which the package sets"));
            }
        }
        Ok(())
    }

    async fn plug_device(&self, e: &Entry, h: &Held) -> std::result::Result<(), Bad> {
        let r = self.hand_device(e, h).await;
        e.devices.set(h.slot, |n| match &r {
            Ok(number) => *n = Now { has: Some(number.clone()), here: true, ..Default::default() },
            Err(b) => *n = Now { bad: Some(b.clone()), again: Some(Instant::now() + AGAIN), failed: n.failed.take(), ..Default::default() },
        });
        r.map(drop)
    }

    #[cfg(target_os = "linux")]
    async fn hand_device(&self, e: &Entry, h: &Held) -> std::result::Result<String, Bad> {
        let failed = |e: String| ("refused", e);
        let rt = e.runtime().ok_or_else(|| failed("The machine is not running".into()))?;
        let (socket, id) = (self.devices_socket(), h.device.clone());
        let (given, open) = tokio::task::spawn_blocking(move || client::give(&socket, id, LIMIT)).await.map_err(|e| failed(e.to_string()))?.map_err(bad)?;
        let mark = format!("{MARK} {} {}", h.slot, given.number);
        let set = e.qmp.lock().await.hand(&rt.qmp, &mark, &open).await.map_err(|e| failed(format!("{e:#}")))?;
        drop(open);
        let device = json!({ "driver": "usb-host", "id": format!("given{}", h.slot), "port": h.slot.to_string(), "hostdevice": format!("/dev/fdset/{set}"), "bootindex": qemu::given_order(h.may_start(), h.slot, 0) });
        if let Err(err) = e.qmp("device_add", Some(device)).await {
            // Or the node would not have it back. QEMU forgets to close one that it opened and does not work.
            let _ = e.close_device(h.slot).await;
            e.devices.set(h.slot, |n| n.failed = Some(given.number.clone()));
            let kept = self.all_devices().await.is_ok_and(|l| l.iter().any(|d| d.bus == Bus::Usb && d.number == given.number && d.given));
            let until = if kept { ". Nobody else can use it until the machine is switched off or it is unplugged" } else { "" };
            return Err(failed(format!("QEMU could not take it: {}{until}", err.message)));
        }
        Ok(given.number)
    }

    #[cfg(not(target_os = "linux"))]
    async fn hand_device(&self, _: &Entry, _: &Held) -> std::result::Result<String, Bad> {
        Err(("refused", "Only a node with Linux can give its devices".into()))
    }

    pub async fn start_without_devices(self: &Arc<Self>, id: u32) -> Result<()> {
        let e = self.entry(id)?;
        e.devices.without.store(true, Ordering::SeqCst);
        let r = self.start(id).await;
        e.devices.without.store(false, Ordering::SeqCst);
        r
    }

    /// At once if the machine is running.
    pub async fn give_device(&self, id: u32, device: Id, optional: bool) -> Result<()> {
        let e = self.entry(id)?;
        let _op = self.turn_of(&e).await?;
        e.require_not_handed()?;
        self.require_free(&e)?;
        e.require_awake()?;
        if e.ha.is_marked() {
            return Err(Error::conflict("This machine is protected by high availability, and the other nodes do not have this device: remove its protection first"));
        }
        let mut vm = e.vm();
        let card = device.bus == Bus::Pci;
        if card {
            if e.runtime().is_some() {
                return Err(Error::conflict("A card of the node can only be given while the machine is switched off"));
            }
            self.require_cards_work(&vm)?;
        }
        let slot = if card { CARDS } else { first_slot(&vm)..=LAST }.find(|s| vm.devices.iter().all(|h| h.slot != *s));
        let slot = slot.ok_or_else(|| Error::conflict(format!("The machine already has {} of them, and there is no room for more", vm.devices.iter().filter(|h| h.device.bus == device.bus).count())))?;
        let all = self.all_devices().await.map_err(|f| Error::conflict(f.to_string()))?;
        let is = |id: &Id| all.iter().find(|d| d.port == *id || d.serial.as_ref() == Some(id));
        // It may be known there in the other way.
        if let Some(d) = is(&device)
            && let Some((other, _)) = self.holders().into_iter().find(|(_, h)| *h == d.port || Some(h) == d.serial.as_ref())
        {
            return Err(Error::conflict(if other == id { "The machine already has it".into() } else { format!("It is of machine {other}: take it away from there first") }));
        }
        let d = look(&all, &device).map_err(|(_, why)| Error::conflict(why))?;
        let held = Held { slot, device, name: d.name.clone(), what: d.what.clone(), optional };
        e.devices.set(slot, |n| *n = Now { here: true, ..Default::default() });
        let running = e.runtime().is_some();
        if running {
            e.recall_devices().await?;
            self.plug_device(&e, &held).await.map_err(|(_, why)| Error::conflict(why))?;
        }
        vm.devices.push(held);
        let saved = self.save(&e, vm);
        if saved.is_err() && running {
            let _ = e.take_out(slot).await;
        }
        saved
    }

    pub async fn change_device(&self, id: u32, slot: u8, optional: bool) -> Result<()> {
        let e = self.entry(id)?;
        let _op = self.turn_of(&e).await?;
        e.require_not_handed()?;
        let mut vm = e.vm();
        let h = vm.devices.iter_mut().find(|h| h.slot == slot).ok_or_else(|| Error::not_found("The machine does not have that device"))?;
        h.optional = optional;
        self.save(&e, vm)
    }

    pub async fn take_device(&self, id: u32, slot: u8) -> Result<()> {
        let e = self.entry(id)?;
        let _op = self.turn_of(&e).await?;
        e.require_not_handed()?;
        let h = self.device_of(id, slot)?;
        if h.device.bus == Bus::Pci && e.runtime().is_some() {
            return Err(Error::conflict("Switch the machine off to take a card of the node away from it"));
        }
        if let Some(rt) = e.runtime() {
            // It would answer that it is done, and keep it open.
            if rt.status == "paused" && e.devices.get(slot).has.is_some() {
                return Err(Error::conflict("The machine is paused, and QEMU does not let go of a device until it goes on: resume it first"));
            }
            e.take_out(slot).await?;
        }
        let mut vm = e.vm();
        vm.devices.retain(|h| h.slot != slot);
        self.save(&e, vm)?;
        e.devices.now.lock().unwrap().remove(&slot);
        Ok(())
    }

    /// Takes from each machine what was unplugged, and gives it back when it returns.
    pub async fn follow_devices(self: Arc<Self>) {
        loop {
            tokio::time::sleep(EVERY).await;
            self.look_at_devices().await;
        }
    }

    pub(super) async fn look_at_devices(&self) {
        let list: Vec<_> = self.entries().into_iter().filter(|e| !e.vm().devices.is_empty()).collect();
        let ids: Vec<Id> = list.iter().flat_map(|e| e.vm().devices).map(|h| h.device).collect();
        if ids.is_empty() {
            return;
        }
        let (socket, asked) = (self.devices_socket(), ids.clone());
        let found = tokio::task::spawn_blocking(move || client::find(&socket, asked, LIMIT)).await.unwrap_or_else(|e| Err(Fault::Failed(e.to_string())));
        let found: std::result::Result<BTreeMap<Id, Option<String>>, _> = found.map(|f| ids.into_iter().zip(f).collect());
        join_all(list.iter().map(|e| self.settle_devices(e, &found))).await;
    }

    async fn settle_devices(&self, e: &Entry, found: &std::result::Result<BTreeMap<Id, Option<String>>, Fault>) {
        // Whoever is doing something with it leaves it settled, or it is for the next time.
        let Ok(_op) = e.op.try_lock() else { return };
        let vm = e.vm();
        let rt = e.runtime();
        if e.require_here().is_err() || rt.as_ref().is_some_and(|r| r.status == unknown()) {
            return;
        }
        if rt.is_some() && let Err(err) = e.recall_devices().await {
            return eprintln!("Warning: it is not known which devices machine {} has: {}", vm.id, err.message);
        }
        for h in &vm.devices {
            // A card stays until the machine is switched off.
            if rt.is_some() && h.device.bus == Bus::Pci { continue }
            let now = e.devices.get(h.slot);
            let there = match found {
                Ok(f) => match f.get(&h.device) { Some(n) => n, None => continue },
                // What it has is still its own.
                Err(f) => {
                    e.devices.set(h.slot, |n| (n.here, n.bad) = (false, n.has.is_none().then(|| bad(f.clone()))));
                    continue;
                }
            };
            if rt.is_none() {
                e.devices.set(h.slot, |n| *n = Now { here: there.is_some(), bad: there.is_none().then(|| gone(&h.device)), ..Default::default() });
                continue;
            }
            if now.has.is_some() && now.has != *there {
                if let Err(err) = e.take_out(h.slot).await {
                    eprintln!("Warning: {} could not be taken from machine {}: {}", h.said(), vm.id, err.message);
                    continue;
                }
                println!("{} was unplugged from machine {}", h.said(), vm.id);
            }
            if there.is_none() {
                e.devices.set(h.slot, |n| *n = Now { bad: Some(gone(&h.device)), ..Default::default() });
            } else if e.devices.get(h.slot).has.is_none() && (now.failed.is_none() || now.failed != *there) && now.again.is_none_or(|t| Instant::now() >= t) {
                match self.plug_device(e, h).await {
                    Ok(()) => println!("{} was plugged in machine {}", h.said(), vm.id),
                    Err((_, why)) if now.bad.as_ref().is_none_or(|(_, w)| *w != why) => eprintln!("Warning: {} could not be given to machine {}: {why}", h.said(), vm.id),
                    Err(_) => {}
                }
            }
        }
    }
}

/// With a node made of files, so QEMU never takes what it is given: what works is tried with a real
/// kernel in packaging/trial/devices.
#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::super::backup::tests::Lab;
    use super::*;
    use oxhive_devices::give::Giver;
    use oxhive_devices::usb::Places;
    use std::os::unix::fs::symlink;

    const STICK: &str = "usb:0951:1666:serial:60A44C";

    struct Node(PathBuf);

    impl Node {
        fn new(lab: &Lab) -> Self {
            let n = Self(lab.1.with_extension("node"));
            for d in ["sys/bus/usb/devices", "sys/bus/usb/drivers/usb-storage", "proc/1", "dev/bus/usb/001", "udev", "run"] {
                std::fs::create_dir_all(n.0.join(d)).unwrap();
            }
            let at = |d: &str| n.0.join(d);
            let giver = Giver::new(Places { sys: at("sys"), proc: at("proc"), dev: at("dev"), udev: at("udev") }, &at("run"), rustix::process::getgid().as_raw()).unwrap();
            let (uid, run) = (rustix::process::getuid().as_raw(), at("run"));
            std::thread::spawn(move || oxhive_devices::serve::serve(giver, uid, &run));
            lab.0.use_devices_service(at("run/vm.sock"));
            n
        }

        fn stick(&self) -> PathBuf {
            self.0.join("sys/devices/pci0/0000:00:14.0/usb1/1-3")
        }

        fn plug(&self) {
            let part = self.stick().join("1-3:1.0");
            std::fs::create_dir_all(&part).unwrap();
            for (f, v) in [("bDeviceClass", "00"), ("idVendor", "0951"), ("idProduct", "1666"), ("busnum", "1"), ("devnum", "7"), ("product", "DataTraveler"), ("serial", "60A44C")] {
                std::fs::write(self.stick().join(f), v).unwrap();
            }
            std::fs::write(part.join("bInterfaceClass"), "08").unwrap();
            symlink(self.0.join("sys/bus/usb/drivers/usb-storage"), part.join("driver")).unwrap();
            symlink(self.stick(), self.0.join("sys/bus/usb/devices/1-3")).unwrap();
            std::fs::write(self.0.join("dev/bus/usb/001/007"), "").unwrap();
        }

        fn unplug(&self) {
            std::fs::remove_file(self.0.join("sys/bus/usb/devices/1-3")).unwrap();
            std::fs::remove_dir_all(self.stick()).unwrap();
        }
    }

    impl Drop for Node {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn state(m: &Manager) -> Value {
        json!(m.view(100).unwrap())["device_states"][0].clone()
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_machine_does_not_start_in_silence_without_its_device() {
        let lab = Lab::new().await;
        let m = &lab.0;
        let id = || STICK.parse::<Id>().unwrap();
        m.use_devices_service(lab.1.join("nobody"));
        assert_eq!(m.node_devices().await["state"], "absent");
        assert!(m.give_device(100, id(), false).await.unwrap_err().message.contains("not running"));
        let node = Node::new(&lab);
        for _ in 0..500 {
            if m.node_devices().await["state"] == "ok" { break }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(m.give_device(100, id(), false).await.unwrap_err().message, "It is not plugged in");
        node.plug();
        m.give_device(100, id(), false).await.unwrap();
        let v = m.node_devices().await;
        assert_eq!((&v["data"][0]["vm"], &v["data"][0]["what"], &v["data"][0]["serial"]), (&json!(100), &json!("Drive"), &json!(STICK)));
        // Also if it is asked for in the other way.
        let port = v["data"][0]["port"].as_str().unwrap().parse::<Id>().unwrap();
        assert!(m.give_device(100, port.clone(), false).await.unwrap_err().message.contains("already has it"));
        let other = m.create(None, Settings { name: "other".into(), ..m.entry(100).unwrap().vm().settings }, vec![]).await.unwrap();
        assert!(m.give_device(other, port, false).await.unwrap_err().message.contains("It is of machine 100"));
        m.look_at_devices().await;
        assert_eq!(state(m), json!({ "slot": 2, "state": "ready", "why": null }));

        node.unplug();
        m.look_at_devices().await;
        assert_eq!(state(m)["state"], "missing");
        let e = m.start(100).await.unwrap_err();
        assert_eq!((e.status.as_u16(), e.message.as_str()), (409, "The machine does not start without its devices. DataTraveler (drive): It is not plugged in"));
        assert!(!m.view(100).unwrap().is_running());
        m.start_without_devices(100).await.unwrap();
        assert_eq!((m.entry(100).unwrap().qmp("query-status", None).await.unwrap()["status"].clone(), state(m)["state"].clone()), (json!("running"), json!("missing")));
        m.stop(100).await.unwrap();
        // That was only for once.
        assert!(m.start(100).await.is_err());
        m.change_device(100, 2, true).await.unwrap();
        m.start(100).await.unwrap();
        // It is back, but QEMU does not want it: it is said, and the node has it again.
        node.plug();
        m.look_at_devices().await;
        let why = || state(m)["why"].as_str().unwrap_or_default().to_string();
        assert!(state(m)["state"] == "refused" && why().contains("QEMU could not take it") && why().contains("until the machine is switched off"), "{}", state(m));
        // It still has it open, which is why nobody else may have it. It is not tried again in vain.
        let free = || {
            let file = std::fs::File::open(node.0.join("dev/bus/usb/001/007")).unwrap();
            rustix::fs::flock(&file, rustix::fs::FlockOperation::NonBlockingLockExclusive).is_ok()
        };
        assert!(!free());
        m.entry(100).unwrap().devices.set(2, |n| n.again = None);
        m.look_at_devices().await;
        assert!(why().contains("QEMU could not take it"), "{}", state(m));
        m.take_device(100, 2).await.unwrap();
        assert!(m.entry(100).unwrap().vm().devices.is_empty() && m.take_device(100, 2).await.unwrap_err().status == 404);
        assert!(m.give_device(other, id(), false).await.unwrap_err().message.contains("A machine has it"));
        assert!(m.entry(other).unwrap().vm().devices.is_empty(), "nothing is kept of one that could not be given");
        m.stop(100).await.unwrap();
        for i in 0.. {
            if m.node_devices().await["data"][0]["why"].is_null() { break }
            assert!(i < 100, "it does not come back when QEMU ends");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(free());
        // One that is there and does not work does not let it start either, and leaves nothing running.
        m.give_device(100, id(), false).await.unwrap();
        assert!(m.start(100).await.unwrap_err().message.contains("QEMU could not take it"));
        assert!(!m.view(100).unwrap().is_running());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn devices_stay_in_their_node_and_in_their_machine() {
        let lab = Lab::new().await;
        let m = &lab.0;
        let node = Node::new(&lab);
        node.plug();
        for _ in 0..500 {
            if m.node_devices().await["state"] == "ok" { break }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let kept = || std::fs::read_to_string(m.vm_dir(100).join("config.json")).unwrap();
        assert!(!kept().contains("devices"), "an older version reads it as always");
        let first = |m: &Manager| Settings { boot: Boot::Device, ..m.entry(100).unwrap().vm().settings };
        assert!(m.update(100, first(m), false).await.unwrap_err().message.contains("none that holds a system"));
        m.give_device(100, STICK.parse().unwrap(), true).await.unwrap();
        assert!(kept().contains(STICK));
        // A network card is one of those that do not count.
        let what = |w: &str| m.entry(100).unwrap().vm.write().unwrap().devices[0].what = w.into();
        what("Network card");
        assert!(m.update(100, first(m), false).await.unwrap_err().message.contains("none that holds a system"));
        what("Drive");
        m.update(100, first(m), false).await.unwrap();
        let file: Value = serde_json::from_str(&kept()).unwrap();
        assert_eq!((&file["settings"]["boot"], &file["later"]["now"]["given_first"]), (&json!("disk"), &json!(true)));
        assert_eq!((m.entry(100).unwrap().vm().settings.boot, json!(m.view(100).unwrap())["settings"]["boot"].clone()), (Boot::Device, json!("device")));
        let copy = m.clone_vm(100, serde_json::from_value(json!({ "name": "copy" })).unwrap()).await.unwrap();
        assert!(m.entry(copy).unwrap().vm().devices.is_empty());
        assert!(m.set_template(100, true).await.unwrap_err().message.contains("Take them away"));
        m.backup(100, false).await.unwrap();
        let all = m.backups().await.unwrap();
        let back = m.restore_backup(all["items"][0]["id"].as_str().unwrap().into(), None, true, vec![]).await.unwrap();
        assert!(m.entry(back).unwrap().vm().devices.is_empty());
        assert_eq!(m.entry(100).unwrap().vm().devices.len(), 1);
    }

    #[test]
    fn each_card_goes_behind_its_own_port() {
        let given = |number: &str, parts: &[&str], group| Given { name: "card".into(), number: number.into(), parts: parts.iter().map(|p| p.to_string()).collect(), group: Some(group) };
        let mut cards = Cards::default();
        assert!(cards.args().is_empty() && cards.groups().is_empty());
        cards.list = vec![(11, given("0000:01:00.0", &["0000:01:00.0", "0000:01:00.1"], 7)), (14, given("0000:02:00.0", &["0000:02:00.0"], 9))];
        cards.start = vec![14];
        assert_eq!(cards.args().iter().filter(|a| *a != "-device").collect::<Vec<_>>(), [
            "pcie-root-port,id=cards11,bus=pcie.0,addr=0x1f.4,chassis=111,slot=111",
            "vfio-pci,host=0000:01:00.0,id=given11,bus=cards11,addr=0x0.0,multifunction=on,bootindex=3088",
            "vfio-pci,host=0000:01:00.1,id=given11-1,bus=cards11,addr=0x0.1,bootindex=3089",
            "pcie-root-port,id=cards14,bus=pcie.0,addr=0x1f.7,chassis=114,slot=114",
            "vfio-pci,host=0000:02:00.0,id=given14,bus=cards14,addr=0x0.0,bootindex=312",
        ]);
        assert_eq!(cards.groups(), [7, 9]);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_card_only_changes_while_the_machine_is_off() {
        let lab = Lab::new().await;
        let m = &lab.0;
        m.use_devices_service(lab.1.join("nobody"));
        let card = || "pci:8086:10d3:port:0000:00/03.0/00.0".parse::<Id>().unwrap();
        m.start(100).await.unwrap();
        assert!(m.give_device(100, card(), false).await.unwrap_err().message.contains("while the machine is switched off"));
        let e = m.entry(100).unwrap();
        let mut vm = e.vm();
        vm.settings.arch = Some(Arch::Aarch64);
        assert!(m.require_cards_work(&vm).unwrap_err().message.contains("x86"));
        // As if it had started with it.
        let mut vm = e.vm();
        vm.devices.push(Held { slot: 11, device: card(), name: "82574L".into(), what: "Network card".into(), optional: false });
        m.save(&e, vm).unwrap();
        assert!(m.take_device(100, 11).await.unwrap_err().message.contains("Switch the machine off"));
        m.stop(100).await.unwrap();
        let why = m.start(100).await.unwrap_err().message;
        assert!(why.contains("82574L (network card)") && why.contains("not running"), "{why}");
        m.take_device(100, 11).await.unwrap();
        assert!(e.vm().devices.is_empty());
        m.start(100).await.unwrap();
        m.stop(100).await.unwrap();
    }

    #[tokio::test]
    async fn a_start_that_sets_memory_aside_says_it_and_can_be_ended() {
        let lab = Lab::new().await;
        let e = lab.0.entry(100).unwrap();
        let mut cards = Cards::default();
        {
            // Without cards it is as always.
            let mut aside = e.devices.set_aside(&cards, std::process::id(), 512);
            assert!(!aside.goes_on() && !e.devices.end_start() && lab.0.starting_note(100).is_none());
        }
        cards.list = vec![(11, Given { name: "card".into(), number: "x".into(), parts: vec![], group: Some(1) })];
        let mut aside = e.devices.set_aside(&cards, std::process::id(), 1536);
        assert_eq!(lab.0.starting_note(100).unwrap(), "Setting 1.5 GiB of memory aside for its card, 0 %");
        assert_eq!(json!(lab.0.view(100).unwrap())["aside"], json!({ "done": 0, "total": 1536u64 << 20 }));
        aside.so_far = u64::MAX;
        assert!(!aside.goes_on());
        assert!(tokio::time::timeout(Duration::from_millis(200), aside.is_over()).await.is_err());
        assert!(e.devices.end_start());
        tokio::time::timeout(Duration::from_secs(5), aside.is_over()).await.unwrap();
        drop(aside);
        assert!(!e.devices.end_start() && lab.0.starting_note(100).is_none());
        // Nothing of it is left for the next start.
        lab.0.start(100).await.unwrap();
        lab.0.stop(100).await.unwrap();
    }
}
