// Own
//! The program as a test of QEMU starts it.
use oxhive_blocks::options::Value;
use oxhive_blocks::options::json::parse;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::process::{Child, Command, Stdio};

const PROGRAM: &str = env!("CARGO_BIN_EXE_oxhive-engine");

/// The order of the members of an answer means nothing.
#[track_caller]
fn is(got: &str, wanted: &str) {
    assert_eq!(parse(got.as_bytes()).unwrap(), parse(wanted.as_bytes()).unwrap());
}
#[track_caller]
fn event(line: &str, name: &str) -> Value {
    let line = parse(line.as_bytes()).unwrap();
    assert_eq!(line.get("event").and_then(Value::text), Some(name));
    line
}

struct Line(BufReader<UnixStream>);

impl Line {
    fn get(&mut self) -> String {
        let mut line = String::new();
        self.0.read_line(&mut line).unwrap();
        line.trim_end().to_string()
    }
    fn ask(&mut self, text: &str) -> String {
        self.0.get_mut().write_all(text.as_bytes()).unwrap();
        self.get()
    }
}

struct Ran {
    child: Child,
    qtest: Line,
    qmp: Line,
    _at: tempfile::TempDir,
}

impl Drop for Ran {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn start(more: &[&str]) -> Ran {
    agree(more, "{'execute': 'qmp_capabilities'}")
}
fn agree(more: &[&str], how: &str) -> Ran {
    let at = tempfile::tempdir().unwrap();
    let [q, m] = ["q", "m"].map(|n| at.path().join(n));
    let [hq, hm] = [&q, &m].map(|p| UnixListener::bind(p).unwrap());
    let mut child = Command::new(PROGRAM)
        .args(["-qtest", &format!("unix:{}", q.display()), "-qtest-log", "/dev/null", "-chardev", &format!("socket,path={},id=char0", m.display())])
        .args(["-mon", "chardev=char0,mode=control", "-display", "none", "-audio", "none", "-machine", "none"])
        .args(more)
        .args(["-accel", "qtest"])
        .stdin(Stdio::null())
        .spawn()
        .unwrap();
    let [qtest, qmp] = [hq, hm].map(|h| {
        // One that ends at once never comes.
        h.set_nonblocking(true).unwrap();
        let s = loop {
            match h.accept() {
                Ok((s, _)) => break s,
                Err(_) => assert_eq!(child.try_wait().unwrap(), None, "{more:?}"),
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        };
        s.set_nonblocking(false).unwrap();
        s.set_read_timeout(Some(std::time::Duration::from_secs(30))).unwrap();
        Line(BufReader::new(s))
    });
    let mut ran = Ran { child, qtest, qmp, _at: at };
    let hello = parse(ran.qmp.get().as_bytes()).unwrap();
    assert!(hello.get("QMP").unwrap().get("version").unwrap().get("qemu").unwrap().get("major").is_some());
    is(&ran.qmp.ask(how), r#"{"return": {}}"#);
    ran
}

/// One that waits for somebody outside does not stop those that go out of their turn.
#[test]
fn out_of_their_turn() {
    use rustix::fs::{CWD, FileType, Mode, mknodat};
    let at = tempfile::tempdir().unwrap();
    let rules = [1, 2].map(|n| at.path().join(format!("rules{n}")));
    let mut r = agree(&[], "{'execute': 'qmp_capabilities', 'arguments': {'enable': ['oob']}}");
    for (n, path) in rules.iter().enumerate() {
        mknodat(CWD, path, FileType::Fifo, Mode::from_raw_mode(0o600), 0).unwrap();
        let path = path.display();
        let order = format!("{{'execute': 'blockdev-add', 'id': {n}, 'arguments': {{'driver': 'blkdebug', 'node-name': 'n{n}', 'config': '{path}', 'image': {{'driver': 'null-co'}}}}}}");
        r.qmp.0.get_mut().write_all(order.as_bytes()).unwrap();
    }
    r.qmp.0.get_mut().write_all(b"{'execute': 'nothing', 'id': 'bad'}").unwrap();
    for n in 0..3 {
        assert_eq!(parse(r.qmp.ask(&format!("{{'exec-oob': 'migrate-pause', 'id': 'now{n}'}}")).as_bytes()).unwrap().get("id").and_then(Value::text), Some(&*format!("now{n}")));
    }
    for (n, path) in rules.iter().enumerate() {
        drop(std::fs::File::options().write(true).open(path).unwrap());
        is(&r.qmp.get(), &format!(r#"{{"return": {{}}, "id": {n}}}"#));
    }
    assert!(r.qmp.get().contains("CommandNotFound"));
}

#[test]
fn an_empty_machine_with_qtest_and_qmp() {
    let mut r = start(&["-nodefaults", "-m", "1", "-name", "one"]);
    assert_eq!(r.qtest.ask("endianness\n"), "OK little");
    assert_eq!(r.qtest.ask("writel 0xffffc 0x01020304\n"), "OK");
    assert_eq!(r.qtest.ask("readq 0xffffc\n"), "OK 0x0000000001020304");
    assert_eq!(r.qtest.ask("inw 0x3f8\n"), "OK 0xffff");
    assert_eq!(r.qtest.ask("clock_step 5\n"), "OK 5");
    is(&r.qmp.ask("{'execute': 'query-name'}"), r#"{"return": {"name": "one"}}"#);
    is(&r.qmp.ask("{'execute': 'query-status'}"), r#"{"return": {"running": true, "status": "running"}}"#);
    // Its memory in a file, and none if a part is not there.
    let [whole, none] = ["whole", "none"].map(|n| r._at.path().join(n));
    let save = |path: &std::path::Path, size: u32| format!("{{'execute': 'pmemsave', 'arguments': {{'val': 1048572, 'size': {size}, 'filename': '{}'}}}}", path.display());
    is(&r.qmp.ask(&save(&whole, 4)), r#"{"return": {}}"#);
    assert_eq!(std::fs::read(whole).unwrap(), [4, 3, 2, 1]);
    assert!(r.qmp.ask(&save(&none, 5)).contains("GenericError") && !none.exists());
    // Rules 7 and 8 of what ours must not do.
    for (val, size) in [(0, u64::MAX), (u64::MAX, 1), (u64::MAX, u64::MAX), (1 << 63, 1 << 63), (1 << 20, 1)] {
        let order = format!("{{'execute': 'pmemsave', 'arguments': {{'val': {val}, 'size': {size}, 'filename': '{}'}}}}", none.display());
        assert!(r.qmp.ask(&order).contains("GenericError") && !none.exists(), "{val} {size}");
    }
    // The event comes before the answer, as the order was done before.
    event(&r.qmp.ask("{'execute': 'stop'}"), "STOP");
    is(&r.qmp.get(), r#"{"return": {}}"#);
    is(&r.qmp.ask("{'execute': 'quit'}"), r#"{"return": {}}"#);
    let end = event(&r.qmp.get(), "SHUTDOWN");
    assert_eq!(end.get("data"), Some(&parse(br#"{"guest": false, "reason": "host-qmp-quit"}"#).unwrap()));
    assert_eq!(r.child.wait().unwrap().code(), Some(0));
}

#[test]
fn its_last_word_is_heard() {
    for _ in 0..40 {
        let mut r = start(&[]);
        is(&r.qmp.ask("{'execute': 'quit'}"), r#"{"return": {}}"#);
        event(&r.qmp.get(), "SHUTDOWN");
    }
}

#[test]
fn what_it_has_is_a_tree() {
    let mut r = start(&[]);
    is(&r.qmp.ask("{'execute': 'qom-get', 'arguments': {'path': '/machine', 'property': 'type'}}"), r#"{"return": "none-machine"}"#);
    let list = r.qmp.ask("{'execute': 'qom-list', 'arguments': {'path': 'machine'}}");
    let one = parse(br#"{"name": "peripheral", "type": "child<container>"}"#).unwrap();
    assert!(parse(list.as_bytes()).unwrap().get("return").and_then(Value::list).unwrap().contains(&one), "{list}");
    let no = r.qmp.ask("{'execute': 'qom-get', 'arguments': {'path': '/machine', 'property': 'x'}}");
    is(&no, r#"{"error": {"class": "GenericError", "desc": "Property 'none-machine.x' not found"}}"#);
    assert!(r.qmp.ask("{'execute': 'qom-list', 'arguments': {'path': '/no'}}").contains(r#""class": "DeviceNotFound""#));
}

#[test]
fn before_the_machine_is_made() {
    let mut r = start(&["--preconfig"]);
    assert_eq!(r.qtest.ask("endianness\n"), "OK little");
    is(&r.qmp.ask("{'execute': 'query-status'}"), r#"{"return": {"running": false, "status": "prelaunch"}}"#);
    assert!(r.qmp.ask("{'execute': 'query-cpus-fast'}").contains("is permitted only after machine initialization has completed"));
    event(&r.qmp.ask("{'execute': 'x-exit-preconfig'}"), "RESUME");
    is(&r.qmp.get(), r#"{"return": {}}"#);
    assert!(r.qmp.ask("{'execute': 'x-exit-preconfig'}").contains("GenericError"));
    assert_eq!(r.qtest.ask("endianness\n"), "OK little");
}

#[test]
fn a_signal_ends_it_well() {
    let mut r = start(&[]);
    let id = r.child.id().to_string();
    assert!(Command::new("kill").arg(&id).status().unwrap().success());
    assert_eq!(r.child.wait().unwrap().code(), Some(0));
    let mut rest = String::new();
    r.qmp.0.read_to_string(&mut rest).unwrap();
    assert!(rest.contains(r#""reason": "host-signal""#), "{rest}");
}

#[test]
fn what_is_not_there_is_refused() {
    for (words, text) in [
        (&["-machine", "none"][..], "need -accel kvm"),
        (&["-accel", "qtest"], "No machine specified"),
        (&["-accel", "qtest", "-machine", "x"], "-machine x: unsupported machine type"),
        (&["-device", "x"], "-device x: 'x' is not a valid device model name"),
        (&["-readconfig", "/nowhere"], "-readconfig /nowhere: No such file or directory"),
        (&["-object", "x,id=a"], "Parameter 'qom-type' does not accept value 'x'"),
        (&["-object", "memory-backend-ram,id=a,size=1M,sized=2"], "Invalid parameter 'sized'"),
        (&["-object", "memory-backend-ram,id=a"], "Parameter 'size' is missing"),
        (&["-device", "virtio-blk,x=1", "-accel", "qtest", "-machine", "none"], "No 'PCI' bus found for device"),
        (&["-m", "64,slots=2"], "slots specified but no max-size"),
        (&["-m", "64,maxmem=32M"], "(0x2000000) must be at least the initial memory size (0x4000000)"),
        (&["-m", "64,slots=2,maxmem=1G"], "is not there yet"),
        (&["-uuid", "1"], "-uuid 1: failed to parse UUID"),
        (&["-global", "virtio-blk-pci.x=1"], "Property 'virtio-blk-pci.x' not found"),
        (&["-nothing"], "-nothing: there is no such option"),
        (&["-m", "x"], "-m x: Parameter 'size' expects size"),
        (&["-accel", "qtest", "-machine", "none", "-smp", "2"], "The max CPUs supported by machine 'none' is 1"),
        (&["-accel", "kvm,kernel-irqchip=split"], "only kernel-irqchip=on is there yet"),
        (&["-accel", "tcg", "-machine", "none"], "-accel tcg: that is not there yet"),
        (&["-accel", "kvm,device=/nowhere", "-machine", "none"], "-accel kvm: Could not access KVM kernel module: No such file or directory"),
        (&["-cpu", "qemu64"], "only the model host is there yet"),
        (&["-action", "panic=x"], "Parameter 'panic' does not accept value 'x'"),
        (&["-mon", "chardev=a,mode=control"], "chardev \"a\" not found"),
    ] {
        let out = Command::new(PROGRAM).args(words).stdin(Stdio::null()).output().unwrap();
        let said = String::from_utf8(out.stderr).unwrap();
        assert!(said.starts_with(PROGRAM) && said.contains(text) && out.status.code() == Some(1), "{words:?}, {}: {said}", out.status);
    }
}

#[test]
fn its_character_devices() {
    let at = tempfile::tempdir().unwrap();
    let path = at.path().join("s");
    let server = format!("unix:{},server=on,wait=off", path.display());
    let mut r = start(&["-chardev", "ringbuf,id=r,size=4", "-chardev", "null,id=n", "-qmp", &server]);
    is(&r.qmp.ask("{'execute': 'ringbuf-write', 'arguments': {'device': 'r', 'data': 'YWJjZGVm', 'format': 'base64'}}"), r#"{"return": {}}"#);
    let read = |device: &str, size: i32| format!("{{'execute': 'ringbuf-read', 'arguments': {{'device': '{device}', 'size': {size}}}}}");
    for (order, wanted) in [
        (read("r", 9), "cdef"),
        (read("r", 9), ""),
        (read("r", 0), "size must be greater than zero"),
        (read("n", 1), "n is not a ringbuf device"),
        (read("x", 1), "Device 'x' not found"),
        ("{'execute': 'chardev-remove', 'arguments': {'id': 'char0'}}".into(), "Chardev 'char0' is busy"),
        ("{'execute': 'chardev-remove', 'arguments': {'id': 'n'}}".into(), "{}"),
        ("{'execute': 'chardev-remove', 'arguments': {'id': 'n'}}".into(), "Chardev 'n' not found"),
    ] {
        let said = r.qmp.ask(&order);
        assert!(said.contains(wanted), "{order}: {said}");
    }
    let more = at.path().join("t");
    let add = |id: &str, more: &str| format!("{{'execute': 'chardev-add', 'arguments': {{'id': '{id}', 'backend': {{{more}}}}}}}");
    let socket = |server: bool| format!("'type': 'socket', 'data': {{'server': {server}, 'addr': {{'type': 'unix', 'data': {{'path': '{}'}}}}}}", more.display());
    for (order, wanted) in [
        (add("m", "'type': 'null', 'data': {}"), "{}"),
        (add("m", "'type': 'null', 'data': {}"), "Chardev with id 'm' already exists"),
        (add("1", "'type': 'null', 'data': {}"), "expects an identifier"),
        (add("x", "'type': 'x', 'data': {}"), "Parameter 'type' does not accept value 'x'"),
        (add("x", "'type': 'mux', 'data': {'chardev': 'm'}"), "not there yet"),
        (add("b", "'type': 'ringbuf', 'data': {'size': 3}"), "size of ringbuf chardev must be power of two"),
        // Neither of them waits.
        (add("s", &socket(true)), "{}"),
        (add("c", &socket(false)), "{}"),
    ] {
        let said = r.qmp.ask(&order);
        assert!(said.contains(wanted), "{order}: {said}");
    }
    // Whoever gives orders goes away, and another one comes.
    for _ in 0..3 {
        let s = UnixStream::connect(&path).unwrap();
        s.set_read_timeout(Some(std::time::Duration::from_secs(30))).unwrap();
        let mut l = Line(BufReader::new(s));
        assert!(l.get().contains("QMP"));
        is(&l.ask("{'execute': 'qmp_capabilities'}"), r#"{"return": {}}"#);
        let all = parse(l.ask("{'execute': 'query-chardev'}").as_bytes()).unwrap();
        let name = format!("unix:{},server=on", path.display());
        let open = |c: &Value| c.get("filename").and_then(Value::text) == Some(&name) && c.get("frontend-open") == Some(&Value::Bool(true));
        assert!(all.get("return").and_then(Value::list).unwrap().iter().any(open), "{all:?}");
    }
}

/// By itself a disk of PCI has a queue for each processor, and otherwise those that were asked for.
#[test]
fn a_disk_has_a_queue_for_each_processor() {
    let at = tempfile::tempdir().unwrap();
    let disk = at.path().join("disk");
    std::fs::write(&disk, [7; 4096]).unwrap();
    let drive = format!("if=none,id=a,format=raw,file={}", disk.display());
    for (device, wanted) in [("virtio-blk-pci,drive=a,addr=5", 3), ("virtio-blk-pci,drive=a,addr=5,num-queues=2", 2)] {
        let mut r = start(&["-machine", "q35", "-nodefaults", "-smp", "3", "-drive", &drive, "-device", device]);
        for (register, value) in [(0x20, 0xe000_0000u32), (0x24, 0), (4, 6)] {
            assert_eq!(r.qtest.ask(&format!("outl 0xcf8 {:#x}\n", 0x8000_2800u32 | register)), "OK");
            assert_eq!(r.qtest.ask(&format!("outl 0xcfc {value:#x}\n")), "OK");
        }
        let said = r.qtest.ask("readw 0xe0000012\n");
        assert_eq!(u64::from_str_radix(said.trim_start_matches("OK 0x"), 16), Ok(wanted), "{device}: {said}");
    }
}

#[test]
fn disks_with_a_name() {
    let at = tempfile::tempdir().unwrap();
    let (disk, rules) = (at.path().join("disk"), at.path().join("rules"));
    std::fs::write(&disk, [7; 4096]).unwrap();
    assert!(Command::new("mkfifo").arg(&rules).status().unwrap().success());
    let first = format!("driver=file,node-name=f,filename={}", disk.display());
    let mut r = start(&["-blockdev", &first]);
    let add = |more: &str| format!("{{'execute': 'blockdev-add', 'arguments': {{{more}}}}}");
    for (order, wanted) in [
        (add("'driver': 'raw', 'node-name': 'r', 'file': 'f'"), "{}"),
        (add("'driver': 'raw', 'node-name': 'r', 'file': 'f'"), "Duplicate nodes with node-name='r'"),
        (add("'driver': 'raw', 'node-name': 's', 'file': 'f'"), "'r' is over it"),
        (add("'driver': 'raw', 'node-name': 's', 'file': 'x'"), "Cannot find device='x' nor node-name='x'"),
        (add("'driver': 'null-co'"), "'node-name' must be specified for the root node"),
        (add("'driver': 'null-co', 'node-name': 'n', 'x': 1"), "Parameter 'x' is unexpected"),
        ("{'execute': 'query-named-block-nodes'}".into(), r#""node-name": "r""#),
        ("{'execute': 'query-block'}".into(), "[]"),
        ("{'execute': 'blockdev-del', 'arguments': {'node-name': 'f'}}".into(), "Node f is in use"),
        ("{'execute': 'blockdev-del', 'arguments': {'node-name': 'r'}}".into(), "{}"),
        ("{'execute': 'blockdev-del', 'arguments': {'node-name': 'f'}}".into(), "{}"),
        ("{'execute': 'blockdev-del', 'arguments': {'node-name': 'f'}}".into(), "Failed to find node with node-name='f'"),
    ] {
        let said = r.qmp.ask(&order);
        assert!(said.contains(wanted), "{order}: {said}");
    }
    // One that waits for its rules keeps those after it waiting, but not one out of its turn.
    let path = at.path().join("m");
    let server = format!("unix:{},server=on,wait=off", path.display());
    let _r = start(&["-qmp", &server]);
    let s = UnixStream::connect(&path).unwrap();
    s.set_read_timeout(Some(std::time::Duration::from_secs(30))).unwrap();
    let mut l = Line(BufReader::new(s));
    l.get();
    is(&l.ask("{'execute': 'qmp_capabilities', 'arguments': {'enable': ['oob']}}"), r#"{"return": {}}"#);
    let waits = add(&format!("'driver': 'blkdebug', 'node-name': 'b', 'config': '{}', 'image': {{'driver': 'null-co'}}", rules.display()));
    let said = l.ask(&format!("{waits}{{'execute': 'query-name', 'id': 2}}{{'exec-oob': 'migrate-pause', 'id': 3}}"));
    assert_eq!(parse(said.as_bytes()).unwrap().get("id"), Some(&3.into()), "{said}");
    std::fs::write(&rules, "").unwrap();
    is(&l.get(), r#"{"return": {}}"#);
    is(&l.get(), r#"{"return": {}, "id": 2}"#);
}

#[test]
fn objects_and_the_file_of_its_number() {
    let at = tempfile::tempdir().unwrap();
    let (file, pid) = (at.path().join("c"), at.path().join("pid"));
    std::fs::write(&file, "[memory]\nsize = \"200\"\n[object \"b\"]\nqom-type = \"memory-backend-ram\"\nsize = \"4M\"\n").unwrap();
    let mut r = start(&["-uuid", "00112233-4455-6677-8899-aabbccddeeff", "-object", "memory-backend-ram,id=a,size=1M", "-pidfile", pid.to_str().unwrap(), "-readconfig", file.to_str().unwrap()]);
    let all = parse(r.qmp.ask("{'execute': 'query-memdev'}").as_bytes()).unwrap();
    let mut all: Vec<_> = all.get("return").and_then(Value::list).unwrap().iter().map(|m| (m.get("id").and_then(Value::text).unwrap().to_string(), m.get("size").cloned())).collect();
    all.sort_by(|a, b| a.0.cmp(&b.0));
    let size = |mib: u64| Some(Value::from(mib << 20));
    assert_eq!(all, [("a".to_string(), size(1)), ("b".into(), size(4)), ("ram".into(), size(200))]);
    assert!(r.qmp.ask("{'execute': 'query-uuid'}").contains("00112233-4455-6677-8899-aabbccddeeff"));
    assert_eq!(std::fs::read_to_string(&pid).unwrap().trim(), r.child.id().to_string());
    r.qmp.ask("{'execute': 'quit'}");
    assert_eq!(r.child.wait().unwrap().code(), Some(0));
    assert!(!pid.exists());
}

/// As whoever has the permission to open the disks does it for a program that has not.
#[test]
fn files_come_beside_the_orders() {
    use rustix::net::{SendAncillaryBuffer, SendAncillaryMessage, SendFlags, sendmsg};
    use std::os::fd::AsFd;
    let at = tempfile::tempdir().unwrap();
    let path = at.path().join("d");
    std::fs::write(&path, [7; 4096]).unwrap();
    let mut r = start(&[]);
    let with = |r: &mut Ran, order: &str, file: &std::fs::File| {
        let mut space = [std::mem::MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(1))];
        let mut beside = SendAncillaryBuffer::new(&mut space);
        let all = [file.as_fd()];
        assert!(beside.push(SendAncillaryMessage::ScmRights(&all)));
        sendmsg(r.qmp.0.get_ref(), &[std::io::IoSlice::new(order.as_bytes())], &mut beside, SendFlags::empty()).unwrap();
        r.qmp.get()
    };
    let none = "No file descriptor supplied via SCM_RIGHTS";
    assert!(r.qmp.ask("{'execute': 'add-fd'}").contains(none));
    let read = std::fs::File::open(&path).unwrap();
    let write = std::fs::File::options().read(true).write(true).open(&path).unwrap();
    // One that comes with an order that does not want it is not of the next.
    is(&with(&mut r, "{'execute': 'query-fdsets'}", &read), r#"{"return": []}"#);
    assert!(r.qmp.ask("{'execute': 'add-fd'}").contains(none));
    assert!(with(&mut r, "{'execute': 'add-fd', 'arguments': {'fdset-id': 3, 'opaque': 'mine'}}", &write).contains("\"fdset-id\": 3"));
    let add = "{'execute': 'blockdev-add', 'arguments': {'driver': 'raw', 'node-name': 'd', 'file': {'driver': 'file', 'filename': '/dev/fdset/3'}}}";
    is(&r.qmp.ask(add), r#"{"return": {}}"#);
    is(&r.qmp.ask("{'execute': 'remove-fd', 'arguments': {'fdset-id': 3}}"), r#"{"return": {}}"#);
    is(&r.qmp.ask("{'execute': 'query-fdsets'}"), r#"{"return": [{"fdset-id": 3, "fds": []}]}"#);
    is(&r.qmp.ask("{'execute': 'blockdev-del', 'arguments': {'node-name': 'd'}}"), r#"{"return": {}}"#);
    is(&r.qmp.ask("{'execute': 'query-fdsets'}"), r#"{"return": []}"#);
    // By a name: a cable that is already open.
    let (ours, theirs) = std::os::unix::net::UnixStream::pair().unwrap();
    is(&with(&mut r, "{'execute': 'getfd', 'arguments': {'fdname': 'cable'}}", &std::os::fd::OwnedFd::from(theirs).into()), r#"{"return": {}}"#);
    let chardev = "{'execute': 'chardev-add', 'arguments': {'id': 'c', 'backend': {'type': 'socket', 'data': {'server': false, 'addr': {'type': 'fd', 'data': {'str': 'cable'}}}}}}";
    is(&r.qmp.ask(chardev), r#"{"return": {}}"#);
    assert!(r.qmp.ask(&chardev.replace("'c'", "'e'")).contains("cable"));
    assert!(r.qmp.ask("{'execute': 'closefd', 'arguments': {'fdname': 'cable'}}").contains("'cable' not found"));
    drop(ours);
}

#[test]
fn people_order_too() {
    let path = format!("oxhive-people-{}", std::process::id());
    let mut r = start(&["-m", "1", "-monitor", "null", "-netdev", &format!("stream,id=st0,server=on,addr.type=unix,addr.path={path},addr.abstract=on")]);
    let mut say = |line: &str| {
        let answer = r.qmp.ask(&format!("{{'execute': 'human-monitor-command', 'arguments': {{'command-line': '{line}'}}}}"));
        parse(answer.as_bytes()).unwrap().get("return").and_then(Value::text).unwrap_or_else(|| panic!("{line}: {answer}")).to_string()
    };
    assert_eq!(say("info status"), "running: true\r\nstatus: running\r\n");
    assert_eq!(say("p 2*3"), "0x0000000000000006\r\n");
    assert_eq!(say("info network"), "st0: index=0,type=stream,listening\r\n");
    assert!(say("info version").contains("major: 10\r\n"));
    assert_eq!(say("object_add memory-backend-ram,id=a,size=1M"), "");
    assert!(say("info memdev").contains("id: a\r\n") && say("info qom-tree").contains("/objects/a (memory-backend-ram)\r\n"));
    assert_eq!((say("object_del a"), say("object_del a")), (String::new(), "Error: object 'a' not found\r\n".into()));
    assert!(say("cpu 7").starts_with("Error: ") && say("info registers").contains("not there yet"));
    assert!(say("help").lines().count() > 100);
    let no = r.qmp.ask("{'execute': 'human-monitor-command', 'arguments': {'command-line': 'info status', 'cpu-index': 5}}");
    assert!(no.contains("GenericError"), "{no}");
}
