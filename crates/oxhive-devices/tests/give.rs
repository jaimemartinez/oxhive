//! With a node made of files: what is told of each device, what is refused, and what is left behind
//! when something ends halfway. The real kernel is in packaging/trial/devices.
#![cfg(unix)]

use oxhive_devices::client;
use oxhive_devices::give::Giver;
use oxhive_devices::proto::{Device, Fault, Id};
use oxhive_devices::serve::{attend_all, serve};
use oxhive_devices::usb::Places;
use rustix::fs::{FlockOperation, flock};
use std::fs;
use std::io::Write;
use std::os::unix::fs::symlink;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

const LIMIT: Duration = Duration::from_secs(5);

struct Node(PathBuf);

impl Node {
    fn new() -> Self {
        static N: AtomicU32 = AtomicU32::new(0);
        let n = Self(std::env::temp_dir().join(format!("oxhive-devices-{}-{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst))));
        let _ = fs::remove_dir_all(&n.0);
        for d in ["sys/bus/usb/devices", "proc/1", "dev/bus/usb/001", "udev", "run"] {
            fs::create_dir_all(n.0.join(d)).unwrap();
        }
        for root in ["usb1", "usb2"] {
            n.put(&format!("{}/{root}/bDeviceClass", Self::PCI), "09");
        }
        n.put("sys/bus/usb/drivers_probe", "");
        n
    }
    const PCI: &str = "sys/devices/pci0000:00/0000:00:14.0";

    fn put(&self, file: &str, text: &str) {
        let f = self.0.join(file);
        fs::create_dir_all(f.parent().unwrap()).unwrap();
        fs::write(f, format!("{text}\n")).unwrap();
    }

    fn read(&self, file: &str) -> String {
        fs::read_to_string(self.0.join(file)).unwrap().trim().into()
    }

    /// `parts`: class, subclass, protocol and driver of each one.
    fn plug(&self, name: &str, dev: u32, words: [&str; 3], parts: &[(&str, &str)]) -> String {
        let dir = format!("{}/usb1/{name}", Self::PCI);
        let [maker, product, serial] = words;
        for (f, v) in [("bDeviceClass", "00"), ("idVendor", "0951"), ("idProduct", "1666"), ("busnum", "1"), ("devnum", &dev.to_string()), ("manufacturer", maker), ("product", product), ("serial", serial)] {
            if !v.is_empty() {
                self.put(&format!("{dir}/{f}"), v);
            }
        }
        for (i, (class, driver)) in parts.iter().enumerate() {
            let part = format!("{dir}/{name}:1.{i}");
            let c: Vec<_> = class.split(' ').collect();
            for (f, v) in [("bInterfaceClass", c[0]), ("bInterfaceSubClass", c[1]), ("bInterfaceProtocol", c[2])] {
                self.put(&format!("{part}/{f}"), v);
            }
            if !driver.is_empty() {
                self.put(&format!("sys/bus/usb/drivers/{driver}/unbind"), "");
                symlink(self.0.join(format!("sys/bus/usb/drivers/{driver}")), self.0.join(format!("{part}/driver"))).unwrap();
            }
        }
        let link = self.0.join(format!("sys/bus/usb/devices/{name}"));
        let _ = fs::remove_file(&link);
        symlink(self.0.join(&dir), link).unwrap();
        self.put(&format!("dev/bus/usb/001/{dev:03}"), "");
        dir
    }

    fn stick(&self, name: &str, dev: u32, serial: &str) -> String {
        let dir = self.plug(name, dev, ["Kingston", "DataTraveler 3.0", serial], &[("08 06 50", "usb-storage")]);
        self.put(&format!("{dir}/{name}:1.0/host6/target6:0:0/6:0:0:0/block/sdb/dev"), "8:16");
        self.put(&format!("{dir}/{name}:1.0/host6/target6:0:0/6:0:0:0/block/sdb/sdb1/dev"), "8:17");
        self.put(&format!("{dir}/{name}:1.0/host6/target6:0:0/6:0:0:0/block/sdb/sdb1/partition"), "1");
        dir
    }

    fn unplug(&self, name: &str) {
        fs::remove_file(self.0.join(format!("sys/bus/usb/devices/{name}"))).unwrap();
        fs::remove_dir_all(self.0.join(format!("{}/usb1/{name}", Self::PCI))).unwrap();
    }

    fn giver(&self) -> Giver {
        let at = |d: &str| self.0.join(d);
        Giver::new(Places { sys: at("sys"), proc: at("proc"), dev: at("dev"), udev: at("udev") }, &at("run"), rustix::process::getgid().as_raw()).unwrap()
    }

    fn only(&self) -> Device {
        let mut l = self.giver().list().unwrap();
        assert_eq!(l.len(), 1, "{l:?}");
        l.remove(0)
    }
}

impl Drop for Node {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn id(t: &str) -> Id {
    t.parse().unwrap()
}

const STICK: &str = "usb:0951:1666:serial:60A44C";

#[test]
fn each_device_says_what_it_is_and_where() {
    let n = Node::new();
    n.stick("1-3.2", 7, "60A44C");
    let d = n.only();
    assert_eq!((d.name.as_str(), d.what.as_str(), d.number.as_str()), ("Kingston DataTraveler 3.0", "Drive", "1:7"));
    assert_eq!((d.serial, d.port), (Some(id(STICK)), id("usb:0951:1666:port:0000:00:14.0/0/3.2")));
    assert_eq!((d.why, d.place.as_str(), d.given), (None, "Port 3.2 of bus 1 through a hub", false));
    // Without words of its own, those of the list of makers. The ones that it writes may be anything.
    n.unplug("1-3.2");
    let dir = n.plug("1-1", 4, ["", "", "0000"], &[("03 01 01", "usbhid"), ("03 00 00", "usbhid")]);
    n.put(&format!("{dir}/1-1:1.0/0003:0951:1666.0001/input/input5/name"), "x");
    n.put("udev/c189:3", "E:ID_VENDOR_FROM_DATABASE=Logitech, Inc.\nE:ID_MODEL_FROM_DATABASE=Keyboard K120");
    n.put(&format!("{}/usb1/1-0:1.0/usb1-port1/physical_location/panel", Node::PCI), "front");
    let d = n.only();
    assert_eq!((d.name.as_str(), d.what.as_str(), d.place.as_str(), &d.serial), ("Logitech, Inc. Keyboard K120", "Keyboard", "Port 1, front of the node", &None));
    assert!(d.why.is_none() && d.notes[0].contains("sits at the node"), "{d:?}");
    n.put(&format!("{dir}/product"), "Evil\u{202e}\u{1b}[31m   <b>key</b>");
    n.put(&format!("{dir}/serial"), "with spaces");
    let d = n.only();
    assert_eq!((d.name.as_str(), d.serial), ("Logitech, Inc. Evil [31m <b>key</b>", None));
    fs::write(n.0.join(format!("{dir}/1-1:1.1/0003:0951:1666.0001")), "").unwrap_or(());
    fs::create_dir_all(n.0.join(format!("{dir}/1-1:1.1/0003:0951:1666.0002"))).unwrap();
    fs::write(n.0.join(format!("{dir}/1-1:1.1/0003:0951:1666.0002/report_descriptor")), [0x06, 0xd0, 0xf1, 0x09]).unwrap();
    assert_eq!(n.only().what, "Security key");
}

#[test]
fn hubs_and_nodes_without_usb() {
    let n = Node::new();
    let dir = n.plug("1-3", 2, ["", "", ""], &[("09 00 00", "hub")]);
    n.put(&format!("{dir}/bDeviceClass"), "09");
    assert_eq!(n.giver().list().unwrap(), []);
    fs::remove_dir_all(n.0.join("sys/bus")).unwrap();
    assert_eq!(n.giver().list().unwrap(), []);
}

#[test]
fn what_the_node_uses_is_refused() {
    let refused = |n: &Node, says: &str| {
        let d = n.only();
        assert!(d.why.as_ref().is_some_and(|w| w.contains(says)), "{says}: {d:?}");
        assert_eq!(n.giver().give(&d.port).unwrap_err(), Fault::Refused(d.why.unwrap()));
        assert_eq!(fs::read_dir(n.0.join("run/taken")).unwrap().count(), 0);
    };
    let n = Node::new();
    let dir = n.stick("1-3", 7, "60A44C");
    n.put("proc/1/mountinfo", "30 1 0:5 / / rw - ext4 /dev/root rw\n90 30 8:17 / /mnt/copies\\0402 rw - ext4 /dev/sdb1 rw");
    refused(&n, "in the folder /mnt/copies 2.");
    n.put("proc/1/mountinfo", "30 1 0:5 / / rw - ext4 /dev/root rw");
    let holder = format!("{dir}/1-3:1.0/host6/target6:0:0/6:0:0:0/block/sdb/sdb1/holders/dm-0/x");
    n.put(&holder, "");
    refused(&n, "as part of another disk (sdb)");
    fs::remove_dir_all(n.0.join(&holder).parent().unwrap()).unwrap();
    assert_eq!(n.only().why, None);

    let n = Node::new();
    let dir = n.plug("1-3", 7, ["Realtek", "USB 10/100/1000 LAN", "01"], &[("ff ff 00", "r8152")]);
    n.put(&format!("{dir}/1-3:1.0/net/enx1/flags"), "0x1003");
    assert_eq!(n.only().what, "Network card");
    refused(&n, "for the network (enx1)");
    n.put(&format!("{dir}/1-3:1.0/net/enx1/flags"), "0x1002");
    assert_eq!(n.only().why, None);
    n.put(&format!("{dir}/1-3:1.0/net/enx1/master/x"), "");
    refused(&n, "for the network (enx1)");

    let n = Node::new();
    let dir = n.plug("1-3", 7, ["FTDI", "Serial", "01"], &[("ff ff ff", "ftdi_sio")]);
    n.put(&format!("{dir}/1-3:1.0/ttyUSB0/tty/ttyUSB0/dev"), "1:3");
    assert_eq!(n.only().what, "Serial port");
    n.put("proc/consoles", "ttyUSB0              -W- (EC p a)  188:0");
    refused(&n, "console of the node (ttyUSB0)");
    n.put("proc/consoles", "tty0                 -WU (EC p  )    4:7");
    // Its numbers are those of /dev/null, which anybody can open.
    fs::create_dir_all(n.0.join("proc/77/fd")).unwrap();
    n.put("proc/77/comm", "zwave");
    symlink("/dev/null", n.0.join("proc/77/fd/5")).unwrap();
    refused(&n, "The program zwave of the node is using it (ttyUSB0)");
    // One that udev runs only looks at it. Whoever is above udev is not udev.
    n.put("proc/77/status", "Name:\tzwave\nPPid:\t76\n");
    n.put("proc/76/comm", "sh");
    n.put("proc/76/status", "Name:\tsh\nPPid:\t1\n");
    refused(&n, "The program zwave");
    n.put("proc/76/status", "Name:\tsh\nPPid:\t75\n");
    n.put("proc/75/comm", "(udev-worker)");
    assert_eq!(n.only().why, None);
    // Neither one with a name like that, nor one that it started and stays by itself.
    n.put("proc/75/comm", "udev-watcher");
    refused(&n, "The program zwave");
    n.put("proc/75/comm", "(udev-worker)");
    n.put("proc/77/status", "Name:\tzwave\nPPid:\t1\n");
    refused(&n, "The program zwave");

    let n = Node::new();
    n.plug("1-3", 7, ["APC", "Back-UPS", "01"], &[("03 00 00", "usbfs")]);
    refused(&n, "A program of the node is using it");
}

#[test]
fn two_with_the_same_serial_number_are_told_apart_by_their_port() {
    let n = Node::new();
    n.stick("1-3", 7, "60A44C");
    n.stick("1-4", 8, "60A44C");
    let l = n.giver().list().unwrap();
    assert!(l.len() == 2 && l.iter().all(|d| d.twins), "{l:?}");
    let e = n.giver().give(&id(STICK)).unwrap_err();
    assert!(matches!(&e, Fault::Refused(m) if m.contains("two with the same")), "{e:?}");
    assert_eq!(n.giver().give(&l[1].port).unwrap().0.number, "1:8");
    assert_eq!(n.giver().find(&[id(STICK), l[0].port.clone(), id("usb:0951:1666:port:0000:00:14.0/0/9")]).unwrap(), [None, Some("1:7".into()), None]);
}

/// As the kernel does when it is told.
fn let_go(n: &Node, dir: &str) {
    assert_eq!(n.read("sys/bus/usb/drivers/usb-storage/unbind"), "1-3:1.0");
    fs::remove_file(n.0.join(format!("{dir}/1-3:1.0/driver"))).unwrap();
}

#[test]
fn it_is_of_one_at_a_time_and_goes_back_to_the_node() {
    let n = Node::new();
    let dir = n.stick("1-3", 7, "60A44C");
    let g = n.giver();
    let (given, open) = g.give(&id(STICK)).unwrap();
    assert_eq!((given.name.as_str(), given.number.as_str()), ("Kingston DataTraveler 3.0", "1:7"));
    let_go(&n, &dir);
    assert_eq!(g.give(&id(STICK)).unwrap_err(), Fault::Refused("A machine has it".into()));
    // QEMU has a copy, and whoever gave it to QEMU goes away. So does the helper.
    let copy = open.try_clone().unwrap();
    drop((open, g));
    let g = n.giver();
    g.sweep();
    let d = &g.list().unwrap()[0];
    assert!(d.given && d.why.as_deref() == Some("A machine has it"), "{d:?}");
    assert_eq!(n.read("sys/bus/usb/drivers_probe"), "");
    drop(copy);
    g.sweep();
    assert_eq!(n.read("sys/bus/usb/drivers_probe"), "1-3:1.0");
    assert!(!g.list().unwrap()[0].given);
    // Unplugged while a machine has it: there is nothing to give back, nor to the next one there.
    n.put("sys/bus/usb/drivers_probe", "");
    let (_, open) = g.give(&id(STICK)).unwrap();
    n.unplug("1-3");
    n.stick("1-3", 9, "60A44C");
    g.sweep();
    drop(open);
    g.sweep();
    assert_eq!((n.read("sys/bus/usb/drivers_probe").as_str(), g.list().unwrap()[0].given), ("", false));
}

#[test]
fn what_the_node_looks_at_when_it_comes_back_is_waited_for() {
    let n = Node::new();
    let dir = n.stick("1-3", 7, "60A44C");
    // Its numbers are those of /dev/null.
    n.put(&format!("{dir}/1-3:1.0/ttyUSB0/tty/ttyUSB0/dev"), "1:3");
    fs::create_dir_all(n.0.join("proc/77/fd")).unwrap();
    n.put("proc/77/comm", "multipath");
    let fd = n.0.join("proc/77/fd/5");
    let g = n.giver();
    drop(g.give(&id(STICK)).unwrap());
    let_go(&n, &dir);
    g.sweep();
    symlink("/dev/null", &fd).unwrap();
    std::thread::scope(|s| {
        s.spawn(|| {
            std::thread::sleep(std::time::Duration::from_millis(400));
            fs::remove_file(&fd).unwrap();
        });
        assert_eq!(g.list().unwrap()[0].why, None);
    });
    // Whoever goes on having it is using it, and that is only waited for once.
    symlink("/dev/null", &fd).unwrap();
    assert!(matches!(g.give(&id(STICK)), Err(Fault::Refused(m)) if m.contains("multipath")));
    let began = std::time::Instant::now();
    assert!(g.list().unwrap()[0].why.is_some() && began.elapsed().as_secs() < 2);
}

#[test]
fn what_fails_halfway_leaves_it_as_it_was() {
    let n = Node::new();
    let dir = n.stick("1-3", 7, "60A44C");
    // The driver does not let go.
    let unbind = n.0.join("sys/bus/usb/drivers/usb-storage/unbind");
    fs::remove_file(&unbind).unwrap();
    fs::create_dir(&unbind).unwrap();
    let e = n.giver().give(&id(STICK)).unwrap_err();
    assert!(matches!(&e, Fault::Failed(m) if m.contains("does not let it go")), "{e:?}");
    assert_eq!(fs::read_dir(n.0.join("run/taken")).unwrap().count(), 0);
    let node = fs::File::open(n.0.join("dev/bus/usb/001/007")).unwrap();
    flock(&node, FlockOperation::NonBlockingLockExclusive).expect("it is still taken");
    drop(node);
    // The helper dies after taking it and before anybody has it: the next one gives it back.
    fs::remove_dir(&unbind).unwrap();
    fs::write(&unbind, "").unwrap();
    drop(n.giver().give(&id(STICK)).unwrap());
    let_go(&n, &dir);
    n.giver().sweep();
    assert_eq!(n.read("sys/bus/usb/drivers_probe"), "1-3:1.0");
    // What it cannot read among its notes does not stop it.
    n.put("run/taken/1-9", "{");
    assert_eq!(n.giver().list().unwrap().len(), 1);
}

#[test]
fn it_is_sent_open_and_only_to_the_manager() {
    let n = Node::new();
    n.stick("1-3", 7, "60A44C");
    let me = rustix::process::getuid().as_raw();
    let run = n.0.join("run");
    let socket = run.join("vm.sock");
    assert!(matches!(client::list(&socket, LIMIT), Err(Fault::Absent(m)) if m.contains("not running")));
    let start = |uid| {
        let (g, r) = (n.giver(), run.clone());
        let _ = fs::remove_file(r.join("vm.sock"));
        std::thread::spawn(move || serve(g, uid, &r));
        let end = Instant::now() + LIMIT;
        while UnixStream::connect(&socket).is_err() {
            assert!(Instant::now() < end);
            std::thread::sleep(Duration::from_millis(10));
        }
    };
    start(me + 1);
    assert!(matches!(client::give(&socket, id(STICK), LIMIT), Err(Fault::Absent(_))));
    assert_eq!(n.read("sys/bus/usb/drivers/usb-storage/unbind"), "");
    start(me);
    let d = &client::list(&socket, LIMIT).unwrap()[0];
    assert_eq!(d.serial, Some(id(STICK)));
    let (given, open) = client::give(&socket, id(STICK), LIMIT).unwrap();
    assert_eq!(given.number, "1:7");
    fs::File::from(open.try_clone().unwrap()).write_all(b"mine").unwrap();
    assert_eq!(n.read("dev/bus/usb/001/007"), "mine");
    assert!(matches!(client::give(&socket, id(STICK), LIMIT), Err(Fault::Refused(_))));
    drop(open);
    client::give(&socket, id(STICK), LIMIT).unwrap();
    assert!(matches!(client::give(&socket, id("usb:0951:1666:serial:other"), LIMIT), Err(Fault::Missing(_))));
    assert_eq!(client::find(&socket, vec![id(STICK), id("usb:0951:1666:serial:other")], LIMIT).unwrap(), [Some("1:7".into()), None]);
    for bad in ["{}\n".to_string(), "x\n".into(), "{\"op\":\"give\",\"id\":\"../../sda\"}\n".into(), "a".repeat(9000)] {
        let mut s = UnixStream::connect(&socket).unwrap();
        let _ = s.write_all(bad.as_bytes());
        let _ = s.shutdown(std::net::Shutdown::Write);
        let mut out = String::new();
        let _ = std::io::Read::read_to_string(&mut s, &mut out);
        assert!(out.is_empty() || out.contains("not understood"), "{out}");
    }
}

/// As systemd starts it: the socket is somebody else's, and outlives it.
#[test]
fn it_ends_when_nothing_is_given_and_not_before() {
    let n = Node::new();
    n.stick("1-3", 7, "60A44C");
    let me = rustix::process::getuid().as_raw();
    let socket = n.0.join("run/vm.sock");
    let listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
    let start = || {
        let (g, l) = (n.giver(), listener.try_clone().unwrap());
        std::thread::spawn(move || attend_all(g, me, l, Some(Duration::from_millis(100))))
    };
    let ended = |t: &std::thread::JoinHandle<_>| {
        let end = Instant::now() + LIMIT;
        while !t.is_finished() && Instant::now() < end { std::thread::sleep(Duration::from_millis(10)) }
        t.is_finished()
    };
    // Asked before it starts, as whoever wakes it.
    let asks = { let s = socket.clone(); std::thread::spawn(move || client::list(&s, LIMIT)) };
    let t = start();
    assert_eq!(asks.join().unwrap().unwrap().len(), 1);
    assert!(ended(&t));
    t.join().unwrap().unwrap();
    let t = start();
    let (_, open) = client::give(&socket, id(STICK), LIMIT).unwrap();
    std::thread::sleep(Duration::from_millis(500));
    assert!(!t.is_finished(), "it ended, and nobody would give the device back");
    drop(open);
    assert!(ended(&t));
    assert!(!n.only().given);
}

const GROUPS: &str = "sys/kernel/iommu_groups";

impl Node {
    /// `at` from the first bus. Without a group if the IOMMU is off.
    fn card(&self, at: &str, class: &str, ids: &str, group: Option<u32>, driver: &str) -> String {
        let dir = format!("sys/devices/pci0000:00/{at}");
        let address = at.rsplit('/').next().unwrap();
        let (vendor, device) = ids.split_once(':').unwrap();
        for (f, v) in [("class", class), ("vendor", vendor), ("device", device)] {
            self.put(&format!("{dir}/{f}"), &format!("0x{v}"));
        }
        for (f, v) in [("reset", ""), ("reset_method", "flr bus"), ("driver_override", "(null)")] {
            self.put(&format!("{dir}/{f}"), v);
        }
        if let Some(g) = group {
            fs::create_dir_all(self.0.join(format!("{GROUPS}/{g}"))).unwrap();
            symlink(self.0.join(format!("{GROUPS}/{g}")), self.0.join(format!("{dir}/iommu_group"))).unwrap();
            self.put(&format!("dev/vfio/{g}"), "");
        }
        if !driver.is_empty() {
            self.put(&format!("sys/bus/pci/drivers/{driver}/unbind"), "");
            symlink(self.0.join(format!("sys/bus/pci/drivers/{driver}")), self.0.join(format!("{dir}/driver"))).unwrap();
        }
        fs::create_dir_all(self.0.join("sys/bus/pci/devices")).unwrap();
        fs::create_dir_all(self.0.join("sys/bus/pci/drivers/vfio-pci")).unwrap();
        self.put("sys/bus/pci/drivers_probe", "");
        symlink(self.0.join(&dir), self.0.join(format!("sys/bus/pci/devices/{address}"))).unwrap();
        dir
    }
}

const CARD: &str = "pci:10de:2684:port:0000:00/01.0/00.0";

#[test]
fn a_card_is_known_by_its_slot_and_goes_whole() {
    let n = Node::new();
    n.card("0000:00:01.0", "060400", "8086:1901", Some(1), "pcieport");
    n.card("0000:00:01.0/0000:01:00.0", "030000", "10de:2684", Some(1), "vfio-pci");
    n.card("0000:00:01.0/0000:01:00.1", "040300", "10de:22ba", Some(1), "vfio-pci");
    n.card("0000:00:1f.0", "060100", "8086:7a04", Some(2), "");
    n.put("udev/+pci:0000:01:00.0", "E:ID_VENDOR_FROM_DATABASE=NVIDIA Corporation\nE:ID_MODEL_FROM_DATABASE=AD102 [GeForce RTX 4090]");
    n.put("sys/bus/pci/slots/3/address", "0000:01:00");
    let d = n.only();
    assert_eq!((d.name.as_str(), d.what.as_str(), d.place.as_str(), &d.port, d.why.as_deref()), ("NVIDIA Corporation AD102 [GeForce RTX 4090]", "Graphics card", "Slot 3 of the node", &id(CARD), None));
    assert!(d.notes.iter().any(|t| t.contains("With it goes: Unnamed (10de:22ba)")) && d.notes.iter().any(|t| t.contains("UEFI")), "{:?}", d.notes);
    let g = n.giver();
    let (given, held) = g.give(&id(CARD)).unwrap();
    assert_eq!((given.parts, given.group), (vec!["0000:01:00.0".to_string(), "0000:01:00.1".into()], Some(1)));
    assert!(n.only().given && matches!(g.give(&id(CARD)), Err(Fault::Refused(_))));
    g.sweep();
    assert!(n.only().given, "it was taken back before QEMU had it");
    drop(held);
    g.sweep();
    assert_eq!((n.only().given, n.only().why), (false, None));
    assert_eq!(g.find(&[id(CARD), id("pci:10de:2684:port:0000:00/02.0/00.0")]).unwrap(), [Some("0000:01:00.0".into()), None]);
}

#[test]
fn what_the_node_needs_of_its_cards_is_refused() {
    let why = |f: &dyn Fn(&Node)| { let n = Node::new(); f(&n); n.only().why.unwrap_or_default() };
    let net = |n: &Node, g| n.card("0000:00:03.0", "020000", "8086:10d3", g, "e1000e");
    assert!(why(&|n| { net(n, None); }).contains("turn on the IOMMU"));
    assert_eq!(why(&|n| { net(n, Some(3)); }), "");
    assert!(why(&|n| { let d = net(n, Some(3)); n.put(&format!("{d}/net/eth0/flags"), "0x1003"); }).contains("network (eth0)"));
    assert!(why(&|n| { let d = net(n, Some(3)); n.put(&format!("{d}/sriov_numvfs"), "4"); }).contains("SR-IOV"));
    // With what the node is made of.
    let w = why(&|n| { net(n, Some(3)); n.card("0000:00:1f.3", "0c0500", "8086:7a23", Some(3), ""); });
    assert!(w.contains("cannot keep it apart from: Unnamed (8086:7a23) (0000:00:1f.3)"), "{w}");
    assert!(why(&|n| { let d = n.card("0000:00:02.0", "030000", "8086:a780", Some(0), "i915"); n.put(&format!("{d}/boot_vga"), "1"); }).contains("screen of the node"));
    let nvme = |n: &Node| {
        let d = n.card("0000:00:04.0", "010802", "144d:a80a", Some(4), "nvme");
        // Its disk has its name apart from the way to it.
        n.put(&format!("{d}/nvme/nvme1/nvme0c1n1/hidden"), "1");
        n.put("sys/devices/virtual/nvme-subsystem/nvme-subsys0/nvme0n1/dev", "259:0");
        n.put("dev/nvme0n1", "");
        fs::create_dir_all(n.0.join("sys/class/block")).unwrap();
        symlink(n.0.join("sys/devices/virtual/nvme-subsystem/nvme-subsys0/nvme0n1"), n.0.join("sys/class/block/nvme0n1")).unwrap();
    };
    assert_eq!(why(&nvme), "");
    let w = why(&|n| { nvme(n); n.put("proc/1/mountinfo", "22 1 259:0 / / rw - ext4 /dev/nvme0n1 rw"); });
    assert!(w.contains("in use, in the folder /"), "{w}");
    // What LVM, md or multipath keep has another disk on it, whoever has it open. Also if it is on a partition.
    let disk = "sys/devices/virtual/nvme-subsystem/nvme-subsys0/nvme0n1";
    for on in ["holders/dm-0/x", "nvme0n1p1/holders/md0/x"] {
        let w = why(&|n| { nvme(n); n.put(&format!("{disk}/nvme0n1p1/partition"), "1"); n.put(&format!("{disk}/{on}"), ""); });
        assert!(w.contains("as part of another disk (nvme0n1)"), "{w}");
    }
    // One that a program has open, with the numbers of /dev/null.
    let w = why(&|n| {
        nvme(n);
        n.put(&format!("{disk}/nvme0n1p1/partition"), "1");
        n.put(&format!("{disk}/nvme0n1p1/dev"), "1:3");
        n.put("proc/77/comm", "multipath");
        fs::create_dir_all(n.0.join("proc/77/fd")).unwrap();
        symlink("/dev/null", n.0.join("proc/77/fd/5")).unwrap();
    });
    assert!(w.contains("The program multipath"), "{w}");
}

/// No driver changes here, as if vfio-pci did not want the card.
#[test]
fn a_card_that_cannot_be_taken_stays_as_it_was() {
    let n = Node::new();
    let d = n.card("0000:00:03.0", "020000", "8086:10d3", Some(3), "e1000e");
    let e = n.giver().give(&id("pci:8086:10d3:port:0000:00/03.0")).unwrap_err();
    assert!(matches!(&e, Fault::Failed(t) if t.contains("vfio-pci does not want 0000:00:03.0")), "{e:?}");
    assert_eq!((n.read(&format!("{d}/driver_override")).as_str(), n.only().given), ("", false));
    assert_eq!(fs::read_dir(n.0.join("run/taken")).unwrap().count(), 0);
}
