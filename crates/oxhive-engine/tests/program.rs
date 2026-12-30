// Own
//! The program as a test of QEMU starts it.
use oxhive_blocks::options::Value;
use oxhive_blocks::options::json::parse;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::process::{Child, Command, Output, Stdio};
use std::sync::{Mutex, MutexGuard};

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
    /// What was told before the answer to the last order of `does`: a short work may have ended by then.
    told: std::collections::VecDeque<String>,
    _at: tempfile::TempDir,
}

impl Drop for Ran {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Whoever has it opens images in this program, or starts another one: what is copied of this one when another starts has its locks too, for a moment.
fn alone() -> MutexGuard<'static, ()> {
    static ALONE: Mutex<()> = Mutex::new(());
    ALONE.lock().unwrap_or_else(|e| e.into_inner())
}
/// Runs another program to its end.
fn run(program: &str, words: &[&str]) -> Output {
    let mut one = Command::new(program);
    one.args(words).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let child = {
        let _alone = alone();
        one.spawn().unwrap()
    };
    child.wait_with_output().unwrap()
}
fn start(more: &[&str]) -> Ran {
    agree(more, "{'execute': 'qmp_capabilities'}")
}
fn agree(more: &[&str], how: &str) -> Ran {
    let at = tempfile::tempdir().unwrap();
    let [q, m] = ["q", "m"].map(|n| at.path().join(n));
    let [hq, hm] = [&q, &m].map(|p| UnixListener::bind(p).unwrap());
    let guard = alone();
    let mut child = Command::new(PROGRAM)
        .args(["-qtest", &format!("unix:{}", q.display()), "-qtest-log", "/dev/null", "-chardev", &format!("socket,path={},id=char0", m.display())])
        .args(["-mon", "chardev=char0,mode=control", "-display", "none", "-audio", "none", "-machine", "none"])
        .args(more)
        .args(["-accel", "qtest"])
        .stdin(Stdio::null())
        .spawn()
        .unwrap();
    drop(guard);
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
    let mut ran = Ran { child, qtest, qmp, told: Default::default(), _at: at };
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
/// Nor does it stop the other monitors, nor the end of the program.
#[test]
fn a_disk_that_does_not_open_stops_only_its_monitor() {
    let at = tempfile::tempdir().unwrap();
    let path = at.path().join("other");
    // It takes whoever comes and never says a word.
    let mute = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = mute.local_addr().unwrap().port();
    let mut r = start(&["-qmp", &format!("unix:{},server=on,wait=off", path.display())]);
    let order = format!("{{'execute': 'blockdev-add', 'arguments': {{'driver': 'nbd', 'node-name': 'n', 'server': {{'type': 'inet', 'host': '127.0.0.1', 'port': '{port}'}}}}}}");
    r.qmp.0.get_mut().write_all(order.as_bytes()).unwrap();
    let _held = mute.accept().unwrap();
    let s = UnixStream::connect(&path).unwrap();
    s.set_read_timeout(Some(std::time::Duration::from_secs(30))).unwrap();
    let mut other = Line(BufReader::new(s));
    assert!(other.get().contains("QMP"));
    is(&other.ask("{'execute': 'qmp_capabilities'}"), r#"{"return": {}}"#);
    is(&other.ask("{'execute': 'query-named-block-nodes'}"), r#"{"return": []}"#);
    is(&other.ask("{'execute': 'blockdev-add', 'arguments': {'driver': 'null-co', 'node-name': 'm'}}"), r#"{"return": {}}"#);
    is(&other.ask("{'execute': 'quit'}"), r#"{"return": {}}"#);
    let since = std::time::Instant::now();
    while r.child.try_wait().unwrap().is_none() {
        assert!(since.elapsed().as_secs() < 20, "it does not end");
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

#[test]
fn an_empty_machine_with_qtest_and_qmp() {
    let mut r = start(&["-nodefaults", "-m", "1", "-name", "one,process=our-machine,debug-threads=on"]);
    assert_eq!(r.qtest.ask("endianness\n"), "OK little");
    assert_eq!(std::fs::read_to_string(format!("/proc/{}/comm", r.child.id())).unwrap(), "our-machine\n");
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
fn it_works_inside_its_sandbox() {
    let mut r = start(&["-sandbox", "on,obsolete=deny,elevateprivileges=deny,spawn=deny,resourcecontrol=deny"]);
    for thread in std::fs::read_dir(format!("/proc/{}/task", r.child.id())).unwrap() {
        let is = std::fs::read_to_string(thread.unwrap().path().join("status")).unwrap();
        assert!(is.contains("NoNewPrivs:\t1\n") && is.contains("Seccomp:\t2\n"), "{is}");
    }
    r.does("object-add", "'qom-type': 'memory-backend-ram', 'id': 'a', 'size': 4096");
    assert!(r.qmp.ask("{'execute': 'query-status'}").contains("return"));
    r.quits();
}

/// No library is brought in once the sandbox is shut. What an object of the command line has brought is there for the others.
#[test]
fn nothing_is_loaded_inside_its_sandbox() {
    let anon = "'qom-type': 'tls-creds-anon', 'id': 'late', 'endpoint': 'client'";
    let mut r = start(&["-sandbox", "on"]);
    r.refuses("object-add", anon, "from the beginning");
    assert!(!r.answer("{'execute': 'qom-list', 'arguments': {'path': '/objects'}}").contains("late"));
    r.quits();
    let mut r = start(&["-sandbox", "on", "-object", "tls-creds-anon,id=early,endpoint=client"]);
    r.does("object-add", anon);
    r.quits();
    let mut r = start(&[]);
    r.does("object-add", anon);
    r.quits();
}

#[test]
fn its_faults_have_the_time_and_the_name() {
    let out = run(PROGRAM, &["-m", "x", "-name", "one", "-msg", "timestamp=on,guest-name=on"]);
    let said = String::from_utf8(out.stderr).unwrap();
    assert!(said.as_bytes()[10] == b'T' && said[27..].starts_with(&format!(" one {PROGRAM}: -m x: ")) && said.as_bytes()[26] == b'Z', "{said}");
}

#[test]
fn a_signal_ends_it_well() {
    let mut r = start(&[]);
    let id = r.child.id().to_string();
    assert!(run("kill", &[&id]).status.success());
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
        (&["-cpu", "qemu65"], "unable to find CPU model 'qemu65'"),
        (&["-accel", "qtest", "-machine", "pc,x-oem-id=ABCDEFG"], "User specified x-oem-id value is bigger than 6 bytes in size"),
        (&["-drive", "file=/nowhere,if=none,format=raw,nothing=1"], "nothing"),
        (&["-cpu", "nothing"], "-cpu nothing: unable to find CPU model 'nothing'"),
        (&["-cpu", "qemu64,nothing=1"], "nothing"),
        (&["-sandbox", "on,spawn=x"], "-sandbox on,spawn=x: invalid argument for spawn: x"),
        (&["-action", "panic=x"], "Parameter 'panic' does not accept value 'x'"),
        (&["-mon", "chardev=a,mode=control"], "chardev \"a\" not found"),
    ] {
        let out = run(PROGRAM, words);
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
        (add("x", "'type': 'mux', 'data': {'chardev': 'no'}"), "mux: base chardev no not found"),
        (add("x", "'type': 'mux', 'data': {'chardev': 'm'}"), "{}"),
        (add("y", "'type': 'mux', 'data': {'chardev': 'm'}"), "chardev 'm' is already in use"),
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

/// A disk and an empty CD in the cables of `pc`, by their ports: what is read is in the file, and what is written goes to it.
#[test]
fn a_disk_of_ide() {
    let at = tempfile::tempdir().unwrap();
    let path = at.path().join("d");
    let disk: Vec<u8> = (0..64 * 512).map(|n: usize| (n / 512 + n % 7) as u8).collect();
    std::fs::write(&path, &disk).unwrap();
    let mut r = start(&["-machine", "pc", "-nodefaults", "-drive", &format!("file={},format=raw", path.display()), "-device", "ide-cd,id=reader"]);
    let told = r.qmp.ask("{'execute': 'query-block'}");
    let all = parse(told.as_bytes()).unwrap();
    let [hd, cd] = all.get("return").and_then(Value::list).unwrap() else { panic!("{told}") };
    let name = |v: &Value, k: &str| v.get(k).and_then(Value::text).unwrap_or("nothing").to_string();
    assert_eq!((name(hd, "device"), name(cd, "device"), name(cd, "qdev")), ("ide0-hd0".into(), "".into(), "reader".into()));
    assert!(cd.get("tray_open").is_some() && cd.get("inserted").is_none() && hd.get("inserted").is_some());

    let q = &mut r.qtest;
    assert_eq!(q.ask("outl 0xcf8 0x80000904\n"), "OK");
    assert_eq!(q.ask("outw 0xcfc 5\n"), "OK");
    let ready = |q: &mut Line, wanted: u8| {
        for _ in 0..1000 {
            let got = q.ask("inb 0x3f6\n");
            let got = u8::from_str_radix(got.strip_prefix("OK 0x").unwrap(), 16).unwrap();
            if got & 0x80 == 0 {
                return assert_eq!(got, wanted);
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        panic!("it is still busy");
    };
    let give = |q: &mut Line, sector: u8, code: u8| {
        ready(q, 0x50);
        for (at, value) in [(0x1f2, 1), (0x1f3, sector), (0x1f4, 0), (0x1f5, 0), (0x1f6, 0xe0), (0x1f7, code)] {
            assert_eq!(q.ask(&format!("outb {at:#x} {value}\n")), "OK");
        }
        if code != 0xe7 {
            ready(q, 0x58);
        }
    };
    give(q, 9, 0x20);
    for pair in disk[9 * 512..10 * 512].chunks(2) {
        assert_eq!(q.ask("inw 0x1f0\n"), format!("OK {:#06x}", u16::from_le_bytes([pair[0], pair[1]])));
    }
    give(q, 11, 0x30);
    for n in 0..256 {
        assert_eq!(q.ask(&format!("outw 0x1f0 {n}\n")), "OK");
    }
    give(q, 0, 0xe7);
    ready(q, 0x50);
    let now = std::fs::read(&path).unwrap();
    let written: Vec<u8> = (0..256u16).flat_map(u16::to_le_bytes).collect();
    assert!(now[..11 * 512] == disk[..11 * 512] && now[11 * 512..12 * 512] == written && now[12 * 512..] == disk[12 * 512..]);
}

#[test]
fn disks_with_a_name() {
    let at = tempfile::tempdir().unwrap();
    let (disk, rules) = (at.path().join("disk"), at.path().join("rules"));
    std::fs::write(&disk, [7; 4096]).unwrap();
    assert!(run("mkfifo", &[rules.to_str().unwrap()]).status.success());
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

/// The cards of `-nic` come before the other devices, and the drives stay with their controller.
#[test]
fn a_card_and_its_net_in_one() {
    let mut r = start(&["-machine", "q35", "-nodefaults", "-drive", "if=none,id=d,driver=null-co", "-device", "ich9-ahci,id=a", "-device", "ide-hd,drive=d,bus=a.0", "-nic", "hubport,hubid=0,model=virtio,mac=52:54:00:12:34:56", "-nic", "hubport,hubid=0,id=second,model=e1000", "-nic", "none"]);
    let said = r.answer("{'execute': 'human-monitor-command', 'arguments': {'command-line': 'info network'}}");
    assert!(said.contains("52:54:00:12:34:56") && said.contains("model=e1000") && said.contains(" \\\\ second: index=0,type=hubport"), "{said}");
    // The first without a name is that of the drive.
    let said = r.answer("{'execute': 'query-block'}");
    assert!(said.contains("/machine/peripheral-anon/device[0]"), "{said}");
    r.quits();
}

/// `drive_add` and `drive_del`.
#[test]
fn drives_come_and_go() {
    let at = tempfile::tempdir().unwrap();
    let path = at.path().join("d");
    std::fs::write(&path, [0; 4096]).unwrap();
    let mut r = start(&["-drive", "if=none,id=first"]);
    let mut say = |line: &str| {
        let answer = r.qmp.ask(&format!("{{'execute': 'human-monitor-command', 'arguments': {{'command-line': '{line}'}}}}"));
        parse(answer.as_bytes()).unwrap().get("return").and_then(Value::text).unwrap_or_else(|| panic!("{line}: {answer}")).to_string()
    };
    let add = format!("drive_add 0 if=none,id=d,format=raw,file={}", path.display());
    assert_eq!(say(&add), "OK\r\n");
    assert!(say(&add).contains("Duplicate ID 'd'") && say("info block").contains(&path.display().to_string()));
    assert_eq!(say("drive_del d"), "");
    assert!(say("drive_del d").contains("Device 'd' not found"));
    // Its image was let go with it.
    img(&["resize", "-f", "raw", &path.display().to_string(), "8192"]);
    assert_eq!((say(&add), say("drive_del d"), say("drive_del first")), ("OK\r\n".into(), String::new(), String::new()));
    assert!(say("drive_add 0 if=virtio,file=x").contains("if=none") && say("drive_add -n 0 driver=null-co,node-name=n").contains("not there yet"));
    r.does("blockdev-add", "'driver': 'null-co', 'node-name': 'n'");
    let no = r.answer("{'execute': 'human-monitor-command', 'arguments': {'command-line': 'drive_del n'}}");
    assert!(no.contains("blockdev-del"), "{no}");
    r.quits();
}

#[test]
fn a_drive_goes_with_the_device_that_had_it() {
    // The ports let go at once what has no power.
    let mut r = start(&["-machine", "q35", "-global", "ICH9-LPC.acpi-pci-hotplug-with-bridge-support=off", "-nodefaults", "-drive", "if=none,id=line,driver=null-co", "-blockdev", "driver=null-co,node-name=node", "-device", "pcie-root-port,id=p1,chassis=1"]);
    let there = |r: &mut Ran, name: &str| r.qmp.ask("{'execute': 'query-block'}").contains(&format!("\"device\": \"{name}\""));
    is(&r.qmp.ask("{'execute': 'human-monitor-command', 'arguments': {'command-line': 'drive_add 0 if=none,id=later,driver=null-co'}}"), r#"{"return": "OK\r\n"}"#);
    for name in ["line", "later", "node", "node"] {
        // One that cannot be put in leaves it as it was.
        r.refuses("device_add", &format!("'driver': 'virtio-blk-pci', 'id': 'x', 'drive': '{name}', 'bus': 'p1', 'num-queues': 'many'"), "many");
        r.does("device_add", &format!("'driver': 'virtio-blk-pci', 'id': 'x', 'drive': '{name}', 'bus': 'p1'"));
        assert!(name == "node" || there(&mut r, name));
        let (told, _) = order(&mut r, "{'execute': 'device_del', 'arguments': {'id': 'x'}}");
        if told.iter().all(|t| !t.ends_with("/x")) {
            while !r.qmp.get().contains("\"/machine/peripheral/x\"") {}
        }
        assert!(!there(&mut r, name), "{name}");
    }
    // The node stayed, and nobody has it.
    r.does("blockdev-del", "'node-name': 'node'");
}

#[test]
fn the_firmware_knows_whether_there_is_a_screen() {
    for (more, wanted) in [(&["-nodefaults"][..], 0), (&["-nodefaults", "-display", "none"], 0), (&["-nodefaults", "-nographic"], 1), (&["-nodefaults", "-machine", "graphics=off"], 1), (&["-nodefaults", "-nographic", "-machine", "graphics=on"], 0)] {
        let mut r = start(&[&["-machine", "pc"][..], more].concat());
        assert_eq!(r.qtest.ask("outw 0x510 4\n"), "OK");
        assert_eq!(r.qtest.ask("inb 0x511\n"), format!("OK {wanted:#06x}"), "{more:?}");
    }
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

/// Runs what `qemu-img` does.
fn img(words: &[&str]) -> String {
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let words: Vec<_> = ["img"].iter().chain(words).map(std::ffi::OsString::from).collect();
    let _alone = alone();
    let code = oxhive_blocks::img::main(&words, &mut out, &mut err);
    assert_eq!(code, 0, "{words:?}: {}", String::from_utf8_lossy(&err));
    String::from_utf8(out).unwrap()
}
/// Images one over another: each has a letter of its own at a place of its own, and what the last one reads.
fn images(at: &std::path::Path, names: &[&str]) -> Vec<u8> {
    let of = |n: &str| at.join(n).display().to_string();
    let mut all = vec![0; 1 << 20];
    for (n, name) in names.iter().enumerate() {
        match n.checked_sub(1) {
            None => img(&["create", "-q", "-f", "qcow2", &of(name), "1M"]),
            Some(below) => img(&["create", "-q", "-f", "qcow2", "-F", "qcow2", "-b", &of(names[below]), &of(name)]),
        };
        all[n << 17..(n << 17) + 70000].fill(b'a' + n as u8);
        // Only what is new is written in it.
        let want = oxhive_blocks::open::Want { access: oxhive_blocks::file::Access { write: true, ..Default::default() }, backing: true, ..Default::default() };
        let _alone = alone();
        let node = oxhive_blocks::open::open(&of(name), &want).unwrap();
        node.write((n as u64) << 17, &all[n << 17..(n << 17) + 70000]).unwrap();
        node.close().unwrap();
    }
    all
}
fn read(path: &std::path::Path) -> Vec<u8> {
    let raw = path.with_extension("read");
    img(&["convert", "-O", "raw", &path.display().to_string(), &raw.display().to_string()]);
    std::fs::read(raw).unwrap()
}
impl Ran {
    /// The answer to one, whatever is told before it.
    fn answer(&mut self, order: &str) -> String {
        let mut line = self.qmp.ask(order);
        while line.contains("\"event\": ") {
            line = self.qmp.get();
        }
        line
    }
    /// Until an event that has that, and whatever else is said before.
    #[track_caller]
    fn until(&mut self, what: &str) -> Vec<String> {
        let mut all = Vec::new();
        while !all.last().is_some_and(|l: &String| l.contains(what)) {
            let line = self.told.pop_front().unwrap_or_else(|| self.qmp.get());
            assert!(!line.is_empty() && !line.contains("\"error\""), "{what}: {line} after {all:?}");
            all.push(line);
        }
        all
    }
    #[track_caller]
    fn does(&mut self, order: &str, more: &str) {
        self.qmp.0.get_mut().write_all(format!("{{'execute': '{order}', 'arguments': {{{more}}}, 'id': '{order}'}}").as_bytes()).unwrap();
        self.told.clear();
        let mut all = self.until(&format!("\"id\": \"{order}\""));
        all.pop();
        self.told = all.into();
    }
    #[track_caller]
    fn refuses(&mut self, order: &str, more: &str, why: &str) {
        let said = self.answer(&format!("{{'execute': '{order}', 'arguments': {{{more}}}}}"));
        assert!(said.contains("\"error\"") && said.contains(why), "{order} {more}: {said}");
    }
    /// The program ends, so all is in the images.
    fn quits(mut self) {
        self.qmp.0.get_mut().write_all(b"{'execute': 'quit'}").unwrap();
        self.until("SHUTDOWN");
        let since = std::time::Instant::now();
        while self.child.try_wait().unwrap().is_none() {
            assert!(since.elapsed().as_secs() < 30, "it does not end");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(self.child.wait().unwrap().code(), Some(0));
    }
}
fn blockdev(name: &str, path: &std::path::Path) -> String {
    format!("driver=qcow2,node-name={name},file.driver=file,file.filename={}", path.display())
}

#[test]
fn a_chain_becomes_shorter() {
    for how in ["stream", "part", "middle", "active", "cancel"] {
        let at = tempfile::tempdir().unwrap();
        let path = |n: &str| at.path().join(n);
        let names = ["a", "b", "c", "d"];
        let wanted = images(at.path(), &names);
        let base = path("b").display().to_string();
        let mut r = start(&["-blockdev", &blockdev("top", &path("d"))]);
        r.refuses("block-commit", "'device': 'x', 'job-id': 'j'", "DeviceNotFound");
        r.refuses("block-stream", "'device': 'top'", "An explicit job ID is required");
        r.refuses("block-stream", "'device': 'top', 'job-id': 'j', 'base': 'x'", "in the backing chain");
        r.refuses("block-job-cancel", "'device': 'j'", "DeviceNotActive");
        let backing = match how {
            "stream" => {
                r.does("block-stream", "'device': 'top', 'job-id': 'j'");
                None
            }
            "part" => {
                r.does("block-stream", &format!("'device': 'top', 'job-id': 'j', 'base': '{base}'"));
                Some("b")
            }
            "middle" => {
                r.does("block-commit", &format!("'device': 'top', 'job-id': 'j', 'base': '{base}', 'top': '{}'", path("c").display()));
                Some("b")
            }
            _ => {
                r.does("block-commit", &format!("'device': 'top', 'job-id': 'j', 'base': '{base}', 'auto-finalize': false, 'auto-dismiss': false"));
                // It may have come to be ready before the answer.
                loop {
                    let all = r.answer("{'execute': 'query-block-jobs'}");
                    if all.contains("\"ready\": true") {
                        break;
                    }
                    assert!(!all.contains("\"error\""), "{all}");
                }
                Some("c")
            }
        };
        if ["active", "cancel"].contains(&how) {
            r.refuses("blockdev-del", "'node-name': 'top'", "is in use");
            r.does(if how == "active" { "block-job-complete" } else { "block-job-cancel" }, "'device': 'j'");
            loop {
                let all = r.answer("{'execute': 'query-jobs'}");
                if all.contains("\"pending\"") {
                    break;
                }
            }
            r.does("job-finalize", "'id': 'j'");
            r.does("job-dismiss", "'id': 'j'");
        } else {
            while r.answer("{'execute': 'query-jobs'}") != r#"{"return": []}"# {}
        }
        is(&r.answer("{'execute': 'query-jobs'}"), r#"{"return": []}"#);
        r.quits();
        assert!(read(&path("d")) == wanted, "{how}");
        let said = img(&["info", &path("d").display().to_string()]);
        match backing {
            None => assert!(!said.contains("backing file"), "{how}: {said}"),
            Some(b) => assert!(said.contains(&format!("backing file: {}", path(b).display())), "{how}: {said}"),
        }
        if ["active", "cancel"].contains(&how) {
            // It has what those above it had.
            assert!(read(&path("b")) == wanted, "{how}");
        }
    }
}

#[test]
fn copies_of_a_disk() {
    for how in ["mirror", "backup"] {
        let at = tempfile::tempdir().unwrap();
        let path = |n: &str| at.path().join(n);
        let wanted = images(at.path(), &["a", "b"]);
        img(&["create", "-q", "-f", "qcow2", &path("t").display().to_string(), "1M"]);
        img(&["create", "-q", "-f", "qcow2", &path("small").display().to_string(), "64k"]);
        let drive = format!("file={},format=qcow2,if=none,id=disk", path("b").display());
        let mut r = start(&["-drive", &drive, "-blockdev", &blockdev("t", &path("t")), "-blockdev", &blockdev("small", &path("small"))]);
        let order = format!("blockdev-{how}");
        r.refuses(&order, "'device': 'disk', 'target': 'disk', 'sync': 'full'", "");
        r.refuses(&order, "'device': 'disk', 'target': 'x', 'sync': 'full'", "node-name='x'");
        r.refuses(&order, "'device': 'disk', 'target': 't', 'sync': 'full', 'filter-node-name': 'f'", "is not there yet");
        r.refuses(&order, "'device': 'disk', 'target': 't', 'sync': 'full', 'speed': -1", "'speed'");
        if how == "backup" {
            r.refuses(&order, "'device': 'disk', 'target': 'small', 'sync': 'full'", "Source and target image have different sizes");
        }
        r.refuses("block_set_io_throttle", "'device': 'disk', 'bps': -1, 'bps_rd': 0, 'bps_wr': 0, 'iops': 0, 'iops_rd': 0, 'iops_wr': 0", "must be within");
        // Without a name for the group, it is that with which the drive is named here, also if it was in another one.
        for (group, called) in [("", "disk"), (", 'group': 'other'", "other"), ("", "disk")] {
            r.does("block_set_io_throttle", &format!("'device': 'disk', 'bps': 0, 'bps_rd': 0, 'bps_wr': 0, 'iops': 1000000, 'iops_rd': 0, 'iops_wr': 0{group}"));
            assert!(r.answer("{'execute': 'query-block'}").contains(&format!("\"group\": \"{called}\"")), "{called}");
        }
        // It keeps the name of its drive.
        r.does(&order, "'device': 'disk', 'target': 't', 'sync': 'full'");
        if how == "mirror" {
            while !r.answer("{'execute': 'query-block-jobs'}").contains("\"ready\": true") {}
            r.refuses("block-stream", "'device': 'disk', 'job-id': 'other'", "in use by block job: mirror");
            r.does("block-job-complete", "'device': 'disk'");
        }
        loop {
            let all = r.answer("{'execute': 'query-jobs'}");
            assert!(!all.contains("\"error\""), "{all}");
            if all == r#"{"return": []}"# {
                break;
            }
        }
        let said = r.answer("{'execute': 'query-named-block-nodes'}");
        assert!(!said.contains("\"error\""), "{said}");
        // And how fast it may go.
        assert!(r.answer("{'execute': 'query-block'}").contains("\"iops\": 1000000"));
        r.quits();
        assert!(read(&path("t")) == wanted && read(&path("b")) == wanted, "{how}");
    }
}

#[test]
fn several_disks_at_the_same_instant() {
    let at = tempfile::tempdir().unwrap();
    let path = |n: &str| at.path().join(n);
    images(at.path(), &["a"]);
    images(at.path(), &["b"]);
    let wanted = read(&path("a"));
    std::fs::write(path("plain"), vec![0; 65536]).unwrap();
    img(&["create", "-q", "-f", "qcow2", &path("over").display().to_string(), "1M"]);
    let drive = |n: &str, format: &str| format!("file={},format={format},if=none,id={n}", path(n).display());
    let mut r = start(&["-drive", &drive("a", "qcow2"), "-drive", &drive("b", "qcow2"), "-drive", &drive("plain", "raw"), "-blockdev", &blockdev("over", &path("over"))]);
    let one = |device: &str, name: &str| format!("{{'type': 'blockdev-snapshot-internal-sync', 'data': {{'device': '{device}', 'name': '{name}'}}}}");
    let over = "{'type': 'blockdev-snapshot', 'data': {'node': 'a', 'overlay': 'over'}}";
    // If one cannot be made there is none.
    for bad in [one("plain", "s"), one("x", "s"), "{'type': 'abort', 'data': {}}".into(), one("b", "s")] {
        r.refuses("transaction", &format!("'actions': [{}, {}, {over}, {bad}]", one("a", "s"), one("b", "s")), "");
        assert!(!r.answer("{'execute': 'query-block'}").contains("\"snapshots\""), "{bad}");
    }
    r.refuses("transaction", &format!("'actions': [{}], 'properties': {{'completion-mode': 'grouped'}}", one("a", "s")), "grouped");
    r.does("transaction", &format!("'actions': [{}, {}]", one("a", "s"), one("b", "s")));
    r.refuses("blockdev-snapshot-internal-sync", "'device': 'a', 'name': 's'", "already has");
    r.refuses("blockdev-snapshot-delete-internal-sync", "'device': 'a', 'name': 'no'", "no such");
    let gone = r.answer("{'execute': 'blockdev-snapshot-delete-internal-sync', 'arguments': {'device': 'a', 'name': 's'}}");
    assert!(gone.contains("\"name\": \"s\"") && gone.contains("vm-state-size"), "{gone}");
    r.does("block_resize", "'device': 'plain', 'size': 131072");
    r.refuses("block_resize", "'size': 131072", "exactly one");
    r.does("blockdev-snapshot", "'node': 'a', 'overlay': 'over'");
    let told = r.answer("{'execute': 'query-block'}");
    assert!(told.contains("\"node-name\": \"over\""), "{told}");
    r.quits();
    assert_eq!(std::fs::metadata(path("plain")).unwrap().len(), 131072);
    assert!(img(&["snapshot", "-l", &path("b").display().to_string()]).contains(" s "));
    assert!(!img(&["snapshot", "-l", &path("a").display().to_string()]).contains(" s "));
    assert!(read(&path("a")) == wanted);
}

#[test]
fn a_disk_is_given_to_others() {
    let at = tempfile::tempdir().unwrap();
    let wanted = images(at.path(), &["a"]);
    let socket = at.path().join("s").display().to_string();
    let mut r = start(&["-blockdev", &blockdev("a", &at.path().join("a"))]);
    let export = |id: &str, more: &str| format!("'type': 'nbd', 'id': '{id}', 'node-name': 'a'{more}");
    r.refuses("block-export-add", &export("x", ""), "NBD server not running");
    r.refuses("nbd-server-stop", "", "NBD server not running");
    let server = format!("'addr': {{'type': 'unix', 'data': {{'path': '{socket}'}}}}");
    r.does("nbd-server-start", &server);
    r.refuses("nbd-server-start", &server, "NBD server already running");
    r.refuses("block-export-add", "'type': 'nbd', 'id': 'x', 'node-name': 'b'", "Cannot find device='' nor node-name='b'");
    r.refuses("block-export-add", &export("1", ""), "Invalid block export id");
    r.refuses("block-export-add", &export("x", ", 'iothread': 't'"), "'iothread' is not there yet");
    r.refuses("block-export-add", "'type': 'fuse', 'id': 'x', 'node-name': 'a', 'mountpoint': '/x'", "is not there yet");
    r.does("block-export-add", &export("x", ", 'name': 'one', 'writable': true"));
    r.does("block-export-add", &export("y", ""));
    r.refuses("block-export-add", &export("x", ""), "Block export id 'x' is already in use");
    r.refuses("block-export-add", &export("z", ", 'name': 'one'"), "NBD server already has export named 'one'");
    r.refuses("blockdev-del", "'node-name': 'a'", "Node a is in use");
    // Nobody can have a disk whole while somebody else writes in it.
    r.refuses("blockdev-snapshot-internal-sync", "'device': 'a', 'name': 's'", "an export writes in it");
    let all = r.answer("{'execute': 'query-block-exports'}");
    is(&all, r#"{"return": [{"id": "x", "type": "nbd", "node-name": "a", "shutting-down": false}, {"id": "y", "type": "nbd", "node-name": "a", "shutting-down": false}]}"#);
    let uri = |name: &str| format!("nbd+unix:///{name}?socket={socket}");
    for name in ["one", "a"] {
        let out = at.path().join("out");
        img(&["convert", "-f", "raw", "-O", "raw", &uri(name), &out.display().to_string()]);
        assert!(std::fs::read(out).unwrap() == wanted, "{name}");
    }
    let open = |write: bool, name: &str| {
        let want = oxhive_blocks::open::Want { format: Some("raw".into()), access: oxhive_blocks::file::Access { write, ..Default::default() }, ..Default::default() };
        oxhive_blocks::open::open(&uri(name), &want)
    };
    assert!(open(true, "a").is_err(), "it is only to be read");
    let node = open(true, "one").unwrap();
    node.write(0, &[7; 512]).unwrap();
    node.flush().unwrap();
    r.refuses("block-export-del", "'id': 'x'", "export 'x' still in use");
    r.refuses("block-export-del", "'id': 'w'", "Export 'w' is not found");
    r.qmp.0.get_mut().write_all(b"{'execute': 'block-export-del', 'arguments': {'id': 'x', 'mode': 'hard'}}").unwrap();
    r.until("BLOCK_EXPORT_DELETED");
    assert!(node.read(0, &mut [0; 512]).is_err());
    drop(node);
    // The event may come before the answer or behind it.
    r.does("blockdev-snapshot-internal-sync", "'device': 'a', 'name': 's'");
    r.does("nbd-server-stop", "");
    assert!(!at.path().join("s").exists());
    is(&r.answer("{'execute': 'query-block-exports'}"), r#"{"return": []}"#);
    // One that is there at the end goes with the program.
    r.does("nbd-server-start", &server);
    r.does("block-export-add", &export("x", ", 'writable': true"));
    r.quits();
    let mut wanted = wanted;
    wanted[..512].fill(7);
    assert!(read(&at.path().join("a")) == wanted);
}

#[test]
fn encrypted_disks() {
    let at = tempfile::tempdir().unwrap();
    let path = at.path().join("a").display().to_string();
    img(&["create", "-q", "--object", "secret,id=s0,data=rosebud", "-f", "luks", "-o", "key-secret=s0,iter-time=10", &path, "1M"]);
    let disk = |name: &str, secret: &str| format!("'driver': 'luks', 'node-name': '{name}', 'key-secret': '{secret}', 'read-only': true, 'file': {{'driver': 'file', 'filename': '{path}'}}");
    let mut r = start(&["-blockdev", &format!("driver=luks,node-name=a,key-secret=s0,read-only=on,file.driver=file,file.filename={path}"), "-object", "secret,id=s0,data=rosebud"]);
    r.refuses("blockdev-add", &disk("b", "s1"), "s1");
    r.does("object-add", "'qom-type': 'secret', 'id': 's1', 'data': 'another'");
    let no = r.answer(&format!("{{'execute': 'blockdev-add', 'arguments': {{{}}}}}", disk("b", "s1")));
    assert!(no.contains("\"error\"") && !no.contains("another"), "{no}");
    r.does("object-del", "'id': 's1'");
    r.does("object-add", "'qom-type': 'secret', 'id': 's1', 'data': 'cm9zZWJ1ZA==', 'format': 'base64'");
    r.does("blockdev-add", &disk("b", "s1"));
    let all = r.answer("{'execute': 'query-named-block-nodes'}");
    assert!(all.matches("\"encrypted\": true").count() >= 2 && !all.contains("rosebud"), "{all}");
    r.quits();
    // Nor when it is what is wrong.
    let out = run(PROGRAM, &["-object", "secret,id=1,data=rosebud"]);
    let said = String::from_utf8(out.stderr).unwrap();
    assert!(out.status.code() == Some(1) && said.contains("identifier") && !said.contains("rosebud"), "{said}");
}

/// The answers that say how the image of a drive is.
fn told_of(r: &mut Ran, what: &str) -> bool {
    r.answer("{'execute': 'query-block'}").contains(what)
}

#[test]
fn orders_that_make_their_image() {
    let at = tempfile::tempdir().unwrap();
    let path = |n: &str| at.path().join(n);
    let file = |n: &str| path(n).display().to_string();
    let wanted = images(at.path(), &["back", "a"]);
    let mut r = start(&["-drive", &format!("file={},format=qcow2,if=none,id=a", file("a"))]);

    // A snapshot in a file of its own. What was there is behind it.
    let snap = |name: &str, more: &str| format!("'device': 'a', 'snapshot-file': '{}'{more}", file(name));
    r.refuses("blockdev-snapshot-sync", &format!("'snapshot-file': '{}'", file("s1")), "exactly one");
    r.refuses("blockdev-snapshot-sync", &snap("s1", ", 'format': 'raw'"), "Backing file not supported");
    r.refuses("blockdev-snapshot-sync", &snap("s1", ", 'mode': 'existing'"), "No such file");
    assert!(!path("s1").exists());
    r.does("blockdev-snapshot-sync", &snap("s1", ", 'snapshot-node-name': 'one'"));
    r.refuses("blockdev-snapshot-sync", &snap("s2", ", 'snapshot-node-name': 'one'"), "Duplicate nodes with node-name='one'");
    assert!(!path("s2").exists(), "what is wrong is seen before anything is made");
    // Without a name, and in a transaction that fails: nothing is left but the file.
    let one = format!("{{'type': 'blockdev-snapshot-sync', 'data': {{{}}}}}", snap("s2", ""));
    r.refuses("transaction", &format!("'actions': [{one}, {{'type': 'abort', 'data': {{}}}}]"), "aborted");
    assert!(told_of(&mut r, "\"node-name\": \"one\""));
    r.does("transaction", &format!("'actions': [{one}]"));
    let nodes = r.answer("{'execute': 'query-named-block-nodes'}");
    assert!(nodes.contains("s2\""), "{nodes}");
    assert!(img(&["info", "-U", &file("s2")]).contains(&format!("backing file: {}", file("s1"))));

    // Only what a file says of what is behind it.
    r.refuses("change-backing-file", "'device': 'a', 'image-node-name': 'no', 'backing-file': 'x'", "image file not found");
    r.does("change-backing-file", "'device': 'a', 'image-node-name': 'one', 'backing-file': 'a'");
    assert!(img(&["info", "-U", &file("s1")]).contains("backing file: a"));

    // A copy of a moment, that goes when it ends.
    r.does("drive-backup", &format!("'device': 'a', 'job-id': 'b', 'sync': 'full', 'target': '{}', 'format': 'raw'", file("copy")));
    r.until("BLOCK_JOB_COMPLETED");
    r.until("null");
    assert!(std::fs::read(path("copy")).unwrap() == wanted);
    assert!(!r.answer("{'execute': 'query-named-block-nodes'}").contains("copy\""), "nobody has it");

    // And another disk, to which the machine passes.
    let mirror = |name: &str, more: &str| format!("'device': 'a', 'job-id': 'm', 'target': '{}'{more}", file(name));
    r.refuses("drive-mirror", &mirror("m", ", 'sync': 'incremental'"), "not supported");
    r.refuses("drive-mirror", &mirror("m", ", 'sync': 'full', 'replaces': 'one'"), "not there yet");
    assert!(!path("m").exists());
    r.does("drive-mirror", &mirror("m", ", 'sync': 'top', 'format': 'qcow2'"));
    r.until("BLOCK_JOB_READY");
    r.does("block-job-complete", "'device': 'm'");
    r.until("BLOCK_JOB_COMPLETED");
    r.until("null");
    assert!(told_of(&mut r, "m\""));
    assert!(!r.answer("{'execute': 'query-named-block-nodes'}").contains("s2\""), "the one that was left is nobody's");
    r.quits();
    assert!(read(&path("m")) == wanted);
}

#[test]
fn what_was_written_since_a_moment() {
    let at = tempfile::tempdir().unwrap();
    let file = |n: &str| at.path().join(n).display().to_string();
    images(at.path(), &["a"]);
    let socket = file("s");
    let mut r = start(&["-blockdev", &blockdev("a", &at.path().join("a"))]);
    let of = |name: &str, more: &str| format!("'node': 'a', 'name': '{name}'{more}");
    let told = |r: &mut Ran| {
        let all = r.answer("{'execute': 'query-named-block-nodes'}");
        let from = all.find("\"dirty-bitmaps\": ").map_or("", |n| &all[n..]);
        from[..from.find(']').unwrap_or(0)].to_string()
    };
    assert_eq!(told(&mut r), "");
    r.refuses("block-dirty-bitmap-add", &of("x", ", 'granularity': 1000"), "power of 2");
    r.refuses("block-dirty-bitmap-add", &of("x", ", 'persistent': true"), "not there yet");
    r.refuses("block-dirty-bitmap-clear", &of("x", ""), "Bitmap 'x' could not be found");
    r.does("block-dirty-bitmap-add", &of("x", ""));
    r.does("block-dirty-bitmap-add", &of("off", ", 'disabled': true, 'granularity': 4096"));
    r.refuses("block-dirty-bitmap-add", &of("x", ""), "already");

    // Somebody outside writes, and sees with NBD where.
    r.does("nbd-server-start", &format!("'addr': {{'type': 'unix', 'data': {{'path': '{socket}'}}}}"));
    r.refuses("block-export-add", "'type': 'nbd', 'id': 'e', 'node-name': 'a', 'bitmaps': ['no']", "could not be found");
    r.does("block-export-add", "'type': 'nbd', 'id': 'e', 'node-name': 'a', 'name': 'e', 'writable': true, 'bitmaps': ['x', {'node': 'a', 'name': 'off'}]");
    let want = oxhive_blocks::open::Want { format: Some("raw".into()), access: oxhive_blocks::file::Access { write: true, ..Default::default() }, ..Default::default() };
    let outside = oxhive_blocks::open::open(&format!("nbd+unix:///e?socket={socket}"), &want).unwrap();
    outside.write(300 << 10, &[9; 512]).unwrap();
    outside.flush().unwrap();
    drop(outside);
    let now = told(&mut r);
    assert!(now.contains("\"count\": 65536") && now.contains("\"count\": 0") && now.contains("\"busy\": true"), "{now}");
    r.refuses("block-dirty-bitmap-remove", &of("x", ""), "is in use");
    let map = img(&["map", "--output=json", "--image-opts", &format!("driver=nbd,server.type=unix,server.path={socket},export=e,x-dirty-bitmap=qemu:dirty-bitmap:x")]);
    assert!(map.contains("\"start\": 262144"), "{map}");
    r.qmp.0.get_mut().write_all(b"{'execute': 'block-export-del', 'arguments': {'id': 'e', 'mode': 'hard'}}").unwrap();
    r.until("BLOCK_EXPORT_DELETED");
    r.answer("{'execute': 'nbd-server-stop'}");

    // All or none.
    let act = |kind: &str, more: &str| format!("{{'type': 'block-dirty-bitmap-{kind}', 'data': {{'node': 'a', {more}}}}}");
    let four = [act("add", "'name': 'new'"), act("merge", "'target': 'new', 'bitmaps': ['x']"), act("clear", "'name': 'x'"), act("disable", "'name': 'x'"), act("remove", "'name': 'off'")].join(", ");
    let before = told(&mut r);
    r.refuses("transaction", &format!("'actions': [{four}, {{'type': 'abort', 'data': {{}}}}]"), "aborted");
    let same = |a: &str, b: &str| {
        let sorted = |t: &str| { let mut all: Vec<_> = t.split('{').map(|s| s.trim_end_matches([',', ' ', '}']).to_string()).collect(); all.sort(); all };
        assert_eq!(sorted(a), sorted(b));
    };
    same(&told(&mut r), &before);
    r.does("transaction", &format!("'actions': [{four}]"));
    let now = told(&mut r);
    assert!(now.contains("\"name\": \"new\"") && !now.contains("\"off\"") && now.contains("\"recording\": false"), "{now}");

    // Only that is copied, and then it begins again.
    let copy = |name: &str, more: &str| format!("'device': 'a', 'job-id': 'b', 'target': '{}', 'format': 'qcow2', 'bitmap': 'new'{more}", file(name));
    r.refuses("drive-backup", &copy("c", ", 'sync': 'none', 'bitmap-mode': 'always'"), "does not produce meaningful bitmap outputs");
    r.refuses("drive-backup", &copy("c", ", 'sync': 'incremental', 'bitmap-mode': 'never'"), "must be 'on-success'");
    assert!(!at.path().join("c").exists());
    r.does("drive-backup", &copy("c", ", 'sync': 'incremental'"));
    r.until("BLOCK_JOB_COMPLETED");
    r.until("null");
    let now = told(&mut r);
    assert!(!now.contains("65536, \"count\": 65536") && !now.contains("\"busy\": true"), "{now}");
    r.quits();
    let mut wanted = vec![0; 1 << 20];
    wanted[300 << 10..(300 << 10) + 512].fill(9);
    assert!(read(&at.path().join("c")) == wanted);
}

/// Without PCI: its drives are in two cables of the old bus, and only what goes in that bus can be put in it.
#[test]
fn a_machine_without_pci() {
    let at = tempfile::tempdir().unwrap();
    let disk = at.path().join("disk");
    std::fs::write(&disk, [0; 1 << 20]).unwrap();
    let drive = |more: &str| format!("file={},format=raw,read-only=on,media=cdrom,{more}", disk.display());
    let mut r = start(&["-machine", "isapc", "-m", "16", "-drive", &drive("index=3"), "-netdev", "hubport,id=net,hubid=0", "-device", "ne2k_isa,netdev=net"]);
    // The last place of all has the mark of a CD, and the first one has nothing.
    for (order, wanted) in [("outb 0x176 0xb0", "OK"), ("outb 0x177 0x08", "OK"), ("inb 0x174", "OK 0x0014"), ("inb 0x175", "OK 0x00eb"), ("inb 0x1f7", "OK 0x0000"), ("inl 0xcf8", "OK 0xffffffff"), ("readl 0xfec00000", "OK 0x0000000000000000")] {
        assert_eq!(r.qtest.ask(&format!("{order}\n")), wanted, "{order}");
    }
    let one = "{'execute': 'device_add', 'arguments': {'driver': 'virtio-rng-pci', 'id': 'x'}}";
    assert!(r.qmp.ask(one).contains("No 'PCI' bus found for device 'virtio-rng-pci'"));
    assert!(r.qmp.ask("{'execute': 'query-block'}").contains(disk.to_str().unwrap()));
    for (more, why) in [(["-device", "virtio-rng-pci"], "No 'PCI' bus found for device 'virtio-rng-pci'"), (["-smp", "2"], "The max CPUs supported by machine 'isapc' is 1")] {
        let ended = run(PROGRAM, &[&["-machine", "isapc", "-accel", "qtest", "-display", "none"][..], &more].concat());
        let said = String::from_utf8_lossy(&ended.stderr);
        assert!(!ended.status.success() && said.contains(why), "{said}");
    }
}

/// The path of the one that went, if this line says it.
fn gone_in(line: &str) -> Option<String> {
    let said = parse(line.as_bytes()).unwrap();
    let is = said.get("event").and_then(Value::text) == Some("DEVICE_DELETED");
    is.then(|| said.get("data").unwrap().get("path").and_then(Value::text).unwrap().to_string())
}

/// The paths of those that went, and the answer.
fn order(r: &mut Ran, text: &str) -> (Vec<String>, String) {
    let mut gone = Vec::new();
    let mut line = r.qmp.ask(text);
    while line.contains("\"event\"") {
        gone.extend(gone_in(&line));
        line = r.qmp.get();
    }
    (gone, line)
}

#[test]
fn somebody_presses_the_button() {
    let mut r = start(&["-machine", "q35", "-nodefaults"]);
    // Where the registers of the power are, that they are there, that the button interrupts, and that the clock was seen.
    for line in ["outl 0xcf8 0x8000f840", "outl 0xcfc 0x601", "outl 0xcf8 0x8000f844", "outb 0xcfc 0x80", "outw 0x602 0x100", "outw 0x600 1"] {
        assert_eq!(r.qtest.ask(&format!("{line}\n")), "OK");
    }
    let pressed = |r: &mut Ran| r.qtest.ask("inw 0x600\n");
    assert_eq!(pressed(&mut r), "OK 0x0000");
    event(&r.qmp.ask("{'execute': 'system_powerdown'}"), "POWERDOWN");
    is(&r.qmp.get(), r#"{"return": {}}"#);
    assert_eq!(pressed(&mut r), "OK 0x0100");
    // The guest has heard it, and it can be pressed again.
    assert_eq!(r.qtest.ask("outw 0x600 0x100\n"), "OK");
    assert_eq!(pressed(&mut r), "OK 0x0000");
    event(&r.qmp.ask("{'execute': 'system_powerdown'}"), "POWERDOWN");
    is(&r.qmp.get(), r#"{"return": {}}"#);
    assert_eq!(pressed(&mut r), "OK 0x0100");
    // One without a button says that it was asked, and nothing else.
    let mut r = start(&[]);
    event(&r.qmp.ask("{'execute': 'system_powerdown'}"), "POWERDOWN");
    is(&r.qmp.get(), r#"{"return": {}}"#);
}

/// The member of an object by its way: names, and the number in a list.
#[track_caller]
fn at<'a>(of: &'a Value, way: &[&str]) -> &'a Value {
    way.iter().fold(of, |v, w| match v {
        Value::List(all) => &all[w.parse::<usize>().unwrap()],
        other => other.get(w).unwrap_or_else(|| panic!("{w} in {other:?}")),
    })
}

#[test]
fn what_is_in_the_buses_is_told() {
    let mut r = start(&["-machine", "q35", "-nodefaults", "-blockdev", "driver=null-co,node-name=a", "-device", "pcie-root-port,id=p1,chassis=1,addr=4", "-device", "virtio-blk-pci,id=first,drive=a,bus=p1"]);
    let mut asks = |lines: &[(u32, &str)]| {
        for (place, more) in lines {
            assert_eq!(r.qtest.ask(&format!("outl 0xcf8 {place:#x}\n")), "OK");
            assert_eq!(r.qtest.ask(&format!("{more}\n")), "OK");
        }
        parse(r.qmp.ask("{'execute': 'query-pci'}").as_bytes()).unwrap()
    };
    let number = |v: &Value, way: &[&str], n: i64| assert_eq!(at(v, way), &Value::Int(n), "{way:?}");
    // The place in the list of the one that is in that slot.
    let find = |v: &Value, slot: i64| {
        let Value::List(all) = at(v, &["return", "0", "devices"]) else { panic!("{v:?}") };
        all.iter().position(|d| at(d, &["slot"]) == &Value::Int(slot)).unwrap().to_string()
    };
    // As it is turned on: nothing has a place, and nobody gets to what is behind the port.
    let v = asks(&[]);
    number(&v, &["return", "0", "bus"], 0);
    number(&v, &["return", "0", "devices", "0", "class_info", "class"], 0x600);
    assert_eq!(at(&v, &["return", "0", "devices", "0", "class_info", "desc"]).text(), Some("Host bridge"));
    assert_eq!(at(&v, &["return", "0", "devices", "0", "qdev_id"]).text(), Some(""));
    let port = find(&v, 4);
    let its = at(&v, &["return", "0", "devices", &port]);
    assert_eq!(at(its, &["qdev_id"]).text(), Some("p1"));
    assert!(its.get("id").unwrap().get("subsystem").is_none() && at(its, &["pci_bridge"]).get("devices").is_none());
    number(its, &["regions", "0", "address"], -1);
    // The guest gives numbers to the buses, opens the port, and puts one BAR of 64 bits.
    let v = asks(&[
        (0x8000_2018, "outl 0xcfc 0x00010100"),
        (0x8000_201c, "outw 0xcfc 0xd0c0"),
        (0x8000_2020, "outl 0xcfc 0xfeb0fea0"),
        (0x8001_0020, "outl 0xcfc 0xfe000000"),
        (0x8001_0024, "outl 0xcfc 1"),
        (0x8001_0004, "outw 0xcfc 2"),
    ]);
    let bridge = at(&v, &["return", "0", "devices", &port, "pci_bridge"]);
    for (way, n) in [("number", 0), ("secondary", 1), ("subordinate", 1)] {
        number(bridge, &["bus", way], n);
    }
    for (way, n) in [("base", 0xfea0_0000), ("limit", 0xfebf_ffff)] {
        number(bridge, &["bus", "memory_range", way], n);
    }
    number(bridge, &["bus", "io_range", "limit"], 0xdfff);
    let disk = at(bridge, &["devices", "0"]);
    assert_eq!((at(disk, &["qdev_id"]).text(), at(disk, &["class_info", "desc"]).text()), (Some("first"), Some("SCSI controller")));
    number(disk, &["bus"], 1);
    number(disk, &["id", "vendor"], 0x1af4);
    let Value::List(regions) = at(disk, &["regions"]) else { panic!("{disk:?}") };
    let four = regions.iter().find(|b| at(b, &["bar"]) == &Value::Int(4)).unwrap();
    number(four, &["address"], 0x1_fe00_0000);
    assert_eq!((at(four, &["prefetch"]), at(four, &["mem_type_64"])), (&Value::Bool(true), &Value::Bool(true)));
    // A machine without them has none.
    let mut r = start(&["-machine", "none"]);
    is(&r.qmp.ask("{'execute': 'query-pci'}"), r#"{"return": []}"#);
}

#[test]
fn devices_come_and_go_while_it_runs() {
    const DONE: &str = r#"{"return": {}}"#;
    let ports = ["pcie-root-port,id=p1,chassis=1", "pcie-root-port,id=p2,chassis=2", "virtio-blk-pci,id=first,drive=a,bus=p2"];
    // The ports do it, without the help of the tables.
    let mut r = start(&["-machine", "q35", "-global", "ICH9-LPC.acpi-pci-hotplug-with-bridge-support=off", "-nodefaults", "-blockdev", "driver=null-co,node-name=a", "-blockdev", "driver=null-co,node-name=b", "-netdev", "hubport,id=net,hubid=0", "-device", ports[0], "-device", ports[1], "-device", ports[2]]);
    let add = |what: &str| format!("{{'execute': 'device_add', 'arguments': {{{what}}}}}");
    let del = |id: &str| format!("{{'execute': 'device_del', 'arguments': {{'id': '{id}'}}}}");
    // What cannot be leaves nothing of it: neither its name, nor its drive, nor its place.
    for (what, why) in [
        ("'driver': 'virtio-blk-pci', 'id': 'x', 'drive': 'b', 'bus': 'no'", "Bus 'no' not found"),
        ("'driver': 'virtio-blk-pci', 'id': 'x', 'drive': 'b', 'bus': 'pcie.0'", "Bus 'pcie.0' does not support hotplugging"),
        ("'driver': 'virtio-blk-pci', 'id': 'x', 'drive': 'b', 'bus': 'p1', 'num-queues': 'many'", "many"),
        ("'driver': 'virtio-blk-pci', 'id': 'x', 'drive': 'a', 'bus': 'p1'", "in use"),
        ("'driver': 'virtio-net-pci', 'id': 'x', 'netdev': 'net', 'bus': 'p1', 'mac': 'none'", "mac"),
        ("'driver': 'virtio-blk-pci', 'id': 'first', 'drive': 'b', 'bus': 'p1'", "Duplicate device ID 'first'"),
        ("'driver': 'ne2k_isa', 'id': 'x'", "does not support hotplugging"),
    ] {
        let said = order(&mut r, &add(what)).1;
        assert!(said.contains(why), "{what}: {said}");
    }
    // The guest has not given power to that port: it is in and out at once, as many times as is wanted.
    let gone = |id: &str| vec![format!("/machine/peripheral/{id}/virtio-backend"), format!("/machine/peripheral/{id}")];
    for _ in 0..3 {
        for what in ["'driver': 'virtio-blk-pci', 'id': 'x', 'drive': 'b', 'bus': 'p1'", "'driver': 'virtio-net-pci', 'id': 'x', 'netdev': 'net', 'bus': 'p1', 'mac': '52:54:00:12:34:56'"] {
            is(&order(&mut r, &add(what)).1, DONE);
            assert!(order(&mut r, &add(what)).1.contains("GenericError"));
            let (mut paths, said) = order(&mut r, &del("x"));
            is(&said, DONE);
            // It is told when its drive has nothing under way, which may be after the answer.
            while paths.len() < 2 {
                paths.extend(gone_in(&r.qmp.get()));
            }
            assert_eq!(paths, gone("x"), "{what}");
            assert!(order(&mut r, &del("x")).1.contains("DeviceNotFound"));
        }
    }
    is(&order(&mut r, "{'execute': 'blockdev-del', 'arguments': {'node-name': 'b'}}").1, DONE);
    // This one has power: the guest is asked, and it has some seconds.
    assert_eq!(order(&mut r, &del("first")).0, [""; 0]);
    assert!(order(&mut r, &del("/machine/peripheral/first")).1.contains("already in the process of unplug"));
    assert!(order(&mut r, "{'execute': 'blockdev-del', 'arguments': {'node-name': 'a'}}").1.contains("in use"));
    assert_eq!(r.qtest.ask("clock_step 5000000001\n"), "OK 5000000001");
    is(&order(&mut r, &del("first")).1, DONE);
    // A machine that begins again ends what was waiting.
    let mut paths = Vec::new();
    r.qmp.0.get_mut().write_all(b"{'execute': 'system_reset'}").unwrap();
    let (mut answered, mut reset) = (false, false);
    while !(answered && reset) {
        let line = r.qmp.get();
        let said = parse(line.as_bytes()).unwrap();
        match said.get("event").and_then(Value::text) {
            None => answered = true,
            Some("RESET") => reset = true,
            Some("DEVICE_DELETED") => paths.push(said.get("data").unwrap().get("path").and_then(Value::text).unwrap().to_string()),
            _ => {}
        }
    }
    assert_eq!(paths, gone("first"));
    is(&order(&mut r, &add("'driver': 'virtio-blk-pci', 'id': 'first', 'drive': 'a', 'bus': 'p2'")).1, DONE);
}

/// A device whose drive was taken away leaves with what it had, and not with another drive that is called the same now.
#[test]
fn a_device_without_its_drive_leaves_alone() {
    let mut r = start(&["-machine", "q35", "-global", "ICH9-LPC.acpi-pci-hotplug-with-bridge-support=off", "-nodefaults", "-drive", "if=none,id=d,driver=null-co", "-device", "pcie-root-port,id=p1,chassis=1", "-device", "pcie-root-port,id=p2,chassis=2"]);
    let person = |r: &mut Ran, line: &str| {
        let answer = r.answer(&format!("{{'execute': 'human-monitor-command', 'arguments': {{'command-line': '{line}'}}}}"));
        parse(answer.as_bytes()).unwrap().get("return").and_then(Value::text).unwrap_or_else(|| panic!("{line}: {answer}")).to_string()
    };
    let disk = |id: &str, bus: &str| format!("'driver': 'virtio-blk-pci', 'id': '{id}', 'drive': 'd', 'bus': '{bus}'");
    let leaves = |r: &mut Ran, id: &str| {
        let (mut paths, said) = order(r, &format!("{{'execute': 'device_del', 'arguments': {{'id': '{id}'}}}}"));
        is(&said, r#"{"return": {}}"#);
        while paths.len() < 2 {
            paths.extend(gone_in(&r.qmp.get()));
        }
    };
    r.does("device_add", &disk("x", "p1"));
    assert_eq!(person(&mut r, "drive_del d"), "");
    assert_eq!(person(&mut r, "drive_add 0 if=none,id=d,driver=null-co"), "OK\r\n");
    r.does("device_add", &disk("y", "p2"));
    leaves(&mut r, "x");
    // The second one still has its drive, until it leaves too.
    r.refuses("device_add", &disk("x", "p1"), "in use");
    leaves(&mut r, "y");
    r.does("device_add", &disk("x", "p1"));
    r.quits();
}

/// The guest is asked by the registers of ACPI, and gives the device back by them.
#[test]
fn what_a_guest_gives_back_by_acpi() {
    for (machine, port, bus, first) in [("pc", None, "pci.0", 0xae00), ("q35", Some("pcie-root-port,id=p1,chassis=1"), "p1", 0xcc0)] {
        let mut args = vec!["-machine", machine, "-nodefaults", "-blockdev", "driver=null-co,node-name=b"];
        args.extend(port.into_iter().flat_map(|p| ["-device", p]));
        let mut r = start(&args);
        let read = |r: &mut Ran, at: u32| u32::from_str_radix(r.qtest.ask(&format!("inl {:#x}\n", first + at)).trim_start_matches("OK 0x"), 16).unwrap();
        for _ in 0..3 {
            assert_eq!(r.qtest.ask(&format!("outl {:#x} 0\n", first + 0x10)), "OK");
            is(&order(&mut r, &format!("{{'execute': 'device_add', 'arguments': {{'driver': 'virtio-blk-pci', 'id': 'x', 'drive': 'b', 'bus': '{bus}'}}}}")).1, r#"{"return": {}}"#);
            let place = read(&mut r, 0);
            assert_eq!((place.count_ones(), read(&mut r, 0), read(&mut r, 4)), (1, 0, 0), "{machine}");
            // It may be asked again at once.
            for _ in 0..2 {
                let (gone, said) = order(&mut r, "{'execute': 'device_del', 'arguments': {'id': 'x'}}");
                is(&said, r#"{"return": {}}"#);
                assert_eq!((gone.len(), read(&mut r, 4)), (0, place), "{machine}");
            }
            assert_eq!(r.qtest.ask(&format!("outl {:#x} {place:#x}\n", first + 8)), "OK");
            for wanted in ["/machine/peripheral/x/virtio-backend", "/machine/peripheral/x"] {
                assert_eq!(event(&r.qmp.get(), "DEVICE_DELETED").get("data").unwrap().get("path").and_then(Value::text), Some(wanted));
            }
            assert_eq!(read(&mut r, 4), 0);
        }
        is(&order(&mut r, "{'execute': 'blockdev-del', 'arguments': {'node-name': 'b'}}").1, r#"{"return": {}}"#);
    }
}

/// A guest reads the tables, that are made with all the devices, while they come and go.
#[test]
fn the_tables_are_read_while_devices_come_and_go() {
    let at = tempfile::tempdir().unwrap();
    let firmware = at.path().join("firmware");
    std::fs::write(&firmware, vec![0xf4; 64 << 10]).unwrap();
    let mut r = start(&["-machine", "q35", "-global", "ICH9-LPC.acpi-pci-hotplug-with-bridge-support=off", "-nodefaults", "-bios", firmware.to_str().unwrap(), "-device", "pcie-root-port,id=p1,chassis=1"]);
    let Ran { qtest, qmp, .. } = &mut r;
    std::thread::scope(|s| {
        s.spawn(move || {
            for n in 0..2000 {
                assert_eq!(qtest.ask(&format!("outw 0x510 {:#x}\n", 0x20 + n % 24)), "OK");
                assert!(qtest.ask("inb 0x511\n").starts_with("OK"));
            }
        });
        for n in 0..300 {
            // They are made again after each reset.
            let text = if n % 3 == 2 {
                "{'execute': 'system_reset'}"
            } else if n % 3 == 0 { "{'execute': 'device_add', 'arguments': {'driver': 'virtio-rng-pci', 'id': 'x', 'bus': 'p1'}}"
            } else {
                "{'execute': 'device_del', 'arguments': {'id': 'x'}}"
            };
            let mut line = qmp.ask(text);
            while line.contains("\"event\"") {
                line = qmp.get();
            }
            is(&line, r#"{"return": {}}"#);
        }
    });
}

#[test]
fn the_clock_of_a_pc() {
    let mut r = start(&["-machine", "pc", "-nodefaults", "-rtc", "base=2026-12-30T10:20:30,clock=vm"]);
    let date = "{'execute': 'qom-get', 'arguments': {'path': '/machine', 'property': 'rtc-time'}}";
    is(&r.qmp.ask(date), r#"{"return": {"tm_year": 126, "tm_mon": 11, "tm_mday": 30, "tm_hour": 10, "tm_min": 20, "tm_sec": 30}}"#);
    // The guest puts its clock an hour ahead.
    assert_eq!(r.qtest.ask("outb 0x70 4\n"), "OK");
    r.qtest.ask("outb 0x71 0x11\n");
    let told = event(&r.qmp.get(), "RTC_CHANGE");
    assert!(told.get("data").and_then(|d| d.get("offset")).is_some());
    assert!(r.qmp.ask(date).contains(r#""tm_hour": 11"#));
}

#[test]
fn a_tablet_in_its_controller() {
    let mut r = start(&["-machine", "q35", "-nodefaults", "-device", "qemu-xhci,id=xhci,p2=2,p3=2,addr=4", "-device", "usb-hub,port=2", "-device", "usb-tablet,id=t,bus=xhci.0", "-device", "usb-kbd"]);
    let told = r.qmp.ask("{'execute': 'x-query-usb'}");
    let want = ["  Device 0.0, Port 2, Speed 12 Mb/s, Product QEMU USB Hub", "  Device 0.0, Port 1, Speed 480 Mb/s, Product QEMU USB Tablet, ID: t", "  Device 0.0, Port 2.1, Speed 12 Mb/s, Product QEMU USB Keyboard"];
    for line in want {
        assert!(told.contains(line), "{told}");
    }
}

#[test]
fn devices_of_usb_come_and_go() {
    const DONE: &str = r#"{"return": {}}"#;
    let mut r = start(&[
        "-machine", "q35", "-global", "ICH9-LPC.acpi-pci-hotplug-with-bridge-support=off", "-nodefaults", "-chardev", "null,id=c", "-netdev", "hubport,id=net,hubid=0",
        "-device", "pcie-root-port,id=p1,chassis=1", "-device", "piix3-usb-uhci,id=u,addr=4", "-device", "ich9-usb-ehci1,id=e",
    ]);
    let add = |what: &str| format!("{{'execute': 'device_add', 'arguments': {{{what}}}}}");
    let del = |id: &str| format!("{{'execute': 'device_del', 'arguments': {{'id': '{id}'}}}}");
    let gone = |ids: &[&str]| ids.iter().map(|id| format!("/machine/peripheral/{id}")).collect::<Vec<_>>();
    // The registers of the controller of the guest, and its first port: whether somebody is there, and whether that changed.
    for order in ["outl 0xcf8 0x80002020", "outl 0xcfc 0xc001", "outl 0xcf8 0x80002004", "outw 0xcfc 1"] {
        assert_eq!(r.qtest.ask(&format!("{order}\n")), "OK");
    }
    let port = |r: &mut Ran| {
        let said = r.qtest.ask("inw 0xc010\n");
        let now = u32::from_str_radix(said.strip_prefix("OK 0x").unwrap(), 16).unwrap() & 3;
        assert_eq!(r.qtest.ask("outw 0xc010 2\n"), "OK");
        now
    };
    port(&mut r);
    assert_eq!(port(&mut r), 0);
    let tablet = "'driver': 'usb-tablet', 'id': 't', 'bus': 'u.0', 'port': '1'";
    for _ in 0..3 {
        is(&order(&mut r, &add(tablet)).1, DONE);
        assert_eq!(port(&mut r), 3, "the guest sees that it came");
        assert!(order(&mut r, &add(tablet)).1.contains("Duplicate device ID 't'"));
        assert!(order(&mut r, &add(&tablet.replace("'t'", "'other'"))).1.contains("not found (in use?)"));
        assert_eq!(port(&mut r), 1);
        assert_eq!(order(&mut r, &del("t")), (gone(&["t"]), DONE.to_string()));
        assert_eq!(port(&mut r), 2, "the guest sees that it went");
        assert!(order(&mut r, &del("t")).1.contains("DeviceNotFound"));
    }
    // What cannot be leaves neither its name nor its net taken.
    assert!(order(&mut r, &add("'driver': 'usb-net', 'id': 'n', 'netdev': 'net', 'bus': 'no.0'")).1.contains("Bus 'no.0' not found"));
    for _ in 0..2 {
        is(&order(&mut r, &add("'driver': 'usb-net', 'id': 'n', 'netdev': 'net', 'bus': 'u.0'")).1, DONE);
        assert!(order(&mut r, &add("'driver': 'usb-net', 'id': 'm', 'netdev': 'net', 'bus': 'u.0'")).1.contains("in use"));
        assert_eq!(order(&mut r, &del("n")).0, gone(&["n"]));
    }
    // A hub goes with what is behind it, and a controller with all that it has.
    let behind = ["'driver': 'usb-hub', 'id': 'h', 'port': '1'", "'driver': 'usb-kbd', 'id': 'k', 'port': '1.2'"];
    for what in behind {
        is(&order(&mut r, &add(&format!("{what}, 'bus': 'u.0'"))).1, DONE);
    }
    assert_eq!(order(&mut r, &del("h")), (gone(&["k", "h"]), DONE.to_string()));
    assert!(!r.qmp.ask("{'execute': 'x-query-usb'}").contains("Product"));
    for _ in 0..2 {
        is(&order(&mut r, &add("'driver': 'qemu-xhci', 'id': 'x', 'bus': 'p1'")).1, DONE);
        for what in behind {
            is(&order(&mut r, &add(&format!("{what}, 'bus': 'x.0'"))).1, DONE);
        }
        assert_eq!(order(&mut r, &del("x")), (gone(&["k", "h", "x/xhci-core", "x"]), DONE.to_string()));
        assert!(order(&mut r, &add(&format!("{}, 'bus': 'x.0'", behind[0]))).1.contains("Bus 'x.0' not found"));
    }
    // What is not done yet is refused, and all stays as it was.
    assert!(order(&mut r, &add("'driver': 'ich9-usb-uhci1', 'id': 'l', 'masterbus': 'e.0', 'bus': 'p1'")).1.contains("Device 'ich9-usb-uhci1' does not support hotplugging"));
    is(&order(&mut r, &add("'driver': 'qemu-xhci', 'id': 'x', 'bus': 'p1'")).1, DONE);
    is(&order(&mut r, &add("'driver': 'usb-serial', 'id': 's', 'chardev': 'c', 'bus': 'x.0'")).1, DONE);
    for id in ["s", "x"] {
        let (paths, said) = order(&mut r, &del(id));
        assert_eq!(paths, [""; 0]);
        assert!(said.contains("s has a chardev"), "{said}");
    }
    assert!(r.qmp.ask("{'execute': 'x-query-usb'}").contains("ID: s"));
}

#[test]
fn a_card_of_usb_passes_what_there_is() {
    let at = tempfile::tempdir().unwrap();
    let [card, other] = ["card", "other"].map(|n| at.path().join(n));
    let far = std::os::unix::net::UnixDatagram::bind(&other).unwrap();
    far.set_read_timeout(Some(std::time::Duration::from_secs(20))).unwrap();
    let net = format!("dgram,id=net,local.type=unix,local.path={},remote.type=unix,remote.path={}", card.display(), other.display());
    let mut r = start(&["-machine", "q35", "-nodefaults", "-device", "piix3-usb-uhci,id=u,addr=4", "-netdev", &net]);
    is(&order(&mut r, "{'execute': 'device_add', 'arguments': {'driver': 'usb-net', 'id': 'n', 'netdev': 'net', 'bus': 'u.0', 'port': '1'}}").1, r#"{"return": {}}"#);

    const LISTS: u32 = 0x1000;
    const QUEUE: u32 = 0x2000;
    const BLOCKS: u32 = 0x3000;
    const BUFFER: u32 = 0x4000;
    const IN: u32 = 0x69;
    const OUT: u32 = 0xe1;
    const SETUP: u32 = 0x2d;
    fn does(r: &mut Ran, what: &str) -> String {
        let said = r.qtest.ask(&format!("{what}\n"));
        said.strip_prefix("OK").unwrap_or_else(|| panic!("{what}: {said}")).trim_start().to_string()
    }
    fn word(r: &mut Ran, at: u32) -> u32 {
        u64::from_str_radix(does(r, &format!("readl {at:#x}")).trim_start_matches("0x"), 16).unwrap() as u32
    }
    fn hex(b: &[u8]) -> String {
        b.iter().map(|b| format!("{b:02x}")).collect()
    }
    fn put(r: &mut Ran, at: u32, b: &[u8]) {
        does(r, &format!("write {at:#x} {} 0x{}", b.len(), hex(b)));
    }
    /// Blocks one after another for an end of the device, and some frames for them.
    fn passes(r: &mut Ran, end: u32, all: &[(u32, u32, u32)]) {
        for (n, (kind, len, buffer)) in all.iter().enumerate() {
            let at = BLOCKS + 32 * n as u32;
            let next = if n + 1 == all.len() { 1 } else { (at + 32) | 4 };
            put(r, at, &[next, 1 << 23, len.wrapping_sub(1) << 21 | end << 15 | kind, *buffer].map(u32::to_le_bytes).concat());
        }
        put(r, QUEUE + 4, &BLOCKS.to_le_bytes());
        does(r, "clock_step 4000000");
    }
    for n in 0..4 {
        put(&mut r, LISTS + 1024 * n, &(QUEUE | 2).to_le_bytes().repeat(256));
    }
    put(&mut r, QUEUE, &[1, 0, 0, 0, 1, 0, 0, 0]);
    // Its registers, a reset of its port, and it goes.
    for what in ["outl 0xcf8 0x80002020", "outl 0xcfc 0xc001", "outl 0xcf8 0x80002004", "outw 0xcfc 5", "outw 0xc010 0x200", "outw 0xc010 0", "outw 0xc010 0xe", "outl 0xc008 0x1000", "outw 0xc000 1"] {
        does(&mut r, what);
    }
    // Its first configuration, and the interface by which frames pass.
    for ask in [[0, 9, 1, 0, 0, 0, 0, 0], [1, 11, 1, 0, 1, 0, 0, 0]] {
        put(&mut r, BUFFER, &ask);
        passes(&mut r, 0, &[(SETUP, 8, BUFFER), (IN, 0, 0)]);
        assert_eq!(word(&mut r, QUEUE + 4) & 1, 1, "{ask:?}");
    }
    let goes: Vec<u8> = (0..74).collect();
    put(&mut r, BUFFER, &goes);
    passes(&mut r, 2, &[(OUT, 64, BUFFER), (OUT, 10, BUFFER + 64)]);
    let mut got = [0; 2000];
    let len = far.recv(&mut got).unwrap();
    assert_eq!(got[..len], goes);
    // And one that comes, when it comes.
    let comes: Vec<u8> = (100..160).collect();
    far.send_to(&comes, &card).unwrap();
    let is_in = (0..200).any(|_| {
        std::thread::sleep(std::time::Duration::from_millis(20));
        passes(&mut r, 2, &[(IN, 64, BUFFER + 256)]);
        word(&mut r, BLOCKS + 4) & 1 << 23 == 0
    });
    assert!(is_in, "nothing came");
    assert_eq!(word(&mut r, BLOCKS + 4) & 0x7ff, 59);
    assert_eq!(does(&mut r, &format!("read {:#x} 60", BUFFER + 256)), format!("0x{}", hex(&comes)));
}

#[test]
fn controllers_that_share_their_ports() {
    let mut r = start(&[
        "-machine", "q35", "-nodefaults",
        "-device", "ich9-usb-ehci1,id=e,addr=1d.7,multifunction=on",
        "-device", "ich9-usb-uhci1,masterbus=e.0,firstport=0,addr=1d.0,multifunction=on",
        "-device", "ich9-usb-uhci2,masterbus=e.0,firstport=2,addr=1d.1,multifunction=on",
        "-device", "usb-tablet,port=1,usb_version=1",
        "-device", "usb-tablet,port=6",
    ]);
    let told = r.qmp.ask("{'execute': 'x-query-usb'}");
    for line in ["  Device 0.0, Port 1, Speed 12 Mb/s, Product QEMU USB Tablet", "  Device 0.0, Port 6, Speed 480 Mb/s, Product QEMU USB Tablet"] {
        assert!(told.contains(line), "{told}");
    }
}

#[test]
fn those_of_usb_with_somebody_at_the_other_end() {
    let mut r = start(&[
        "-machine", "q35,hpet=off", "-nodefaults", "-chardev", "null,id=a", "-chardev", "null,id=b",
        "-device", "qemu-xhci,id=x,p2=4,p3=4",
        "-device", "ccid-card-passthru,chardev=a,bus=r.0", "-device", "usb-ccid,id=r",
        "-device", "u2f-emulated", "-device", "usb-serial,chardev=b", "-device", "usb-wacom-tablet",
    ]);
    let told = r.qmp.ask("{'execute': 'x-query-usb'}");
    for line in ["Port 1, Speed 12 Mb/s, Product QEMU USB CCID, ID: r", "Port 2, Speed 12 Mb/s, Product QEMU U2F USB key", "Port 3, Speed 12 Mb/s, Product QEMU USB Serial", "Port 4, Speed 12 Mb/s, Product QEMU PenPartner Tablet"] {
        assert!(told.contains(line), "{told}");
    }
}

#[test]
fn a_device_of_usb_that_has_no_place() {
    let bad = |args: &[&str]| {
        let out = run(PROGRAM, &[&["-accel", "qtest", "-machine", "q35", "-nodefaults"], args].concat());
        assert_eq!(out.status.code(), Some(1));
        String::from_utf8(out.stderr).unwrap()
    };
    let xhci = "qemu-xhci";
    assert!(bad(&["-boot", "cc"]).contains("Boot device 'c' was given twice"));
    assert!(bad(&["-device", xhci, "-device", "usb-mtp,rootdir=here"]).contains("usb-mtp: rootdir must be configured and be an absolute path"));
    assert!(bad(&["-device", xhci, "-device", "usb-mtp,rootdir=/not/there"]).contains("usb-mtp: rootdir does not exist/not readable"));
    assert!(bad(&["-device", xhci, "-device", "ccid-card-passthru"]).contains("No 'ccid-bus' bus found"));
    assert!(bad(&["-device", xhci, "-device", "usb-ccid", "-device", "ccid-card-passthru"]).contains("missing chardev"));
    assert!(bad(&["-device", xhci, "-device", "usb-ccid", "-device", "ccid-card-passthru,slot=1"]).contains("usb-ccid supports one slot, can't add 1"));
    assert!(bad(&["-device", xhci, "-device", "usb-serial"]).contains("Property chardev is required"));
    assert!(bad(&["-device", xhci, "-device", "u2f-emulated,cert=/x"]).contains("must be provided to manually configure"));
    assert!(bad(&["-device", "usb-tablet"]).contains("No 'usb-bus' bus found for device 'usb-tablet'"));
    assert!(bad(&["-device", "qemu-xhci,id=x", "-device", "usb-tablet,port=9"]).contains("usb port 9 (bus x.0) not found (in use?)"));
    assert!(bad(&["-device", "qemu-xhci,id=x,p2=1,p3=1", "-device", "usb-tablet", "-device", "usb-mouse"]).contains("tried to attach usb device QEMU USB Mouse to a bus with no free ports"));
    // One of USB 1 has no place in one of USB 2 without a companion.
    assert!(bad(&["-device", "usb-ehci,id=e", "-device", "usb-mouse,usb_version=1"]).contains("speed mismatch trying to attach usb device \"QEMU USB Mouse\""));
    let twice = "ich9-usb-uhci1,masterbus=e.0,firstport=0";
    assert!(bad(&["-device", "usb-ehci,id=e", "-device", twice, "-device", twice]).contains("port 0 has a companion assigned already"));
    assert!(bad(&["-device", "usb-ehci,id=e", "-device", "ich9-usb-uhci1,masterbus=e.0,firstport=6"]).contains("firstport must be between 0 and 4"));
}

#[test]
fn a_folder_as_a_player() {
    let dir = tempfile::tempdir().unwrap();
    let device = format!("usb-mtp,rootdir={},readonly=off", dir.path().display());
    let mut r = start(&["-machine", "q35", "-nodefaults", "-device", "qemu-xhci", "-device", &device]);
    let told = r.qmp.ask("{'execute': 'x-query-usb'}");
    assert!(told.contains("Speed 480 Mb/s, Product QEMU USB MTP"), "{told}");
}

#[test]
fn from_what_a_pc_starts() {
    let seen = |line: &[&str]| {
        let mut r = start(&[&["-machine", "pc", "-nodefaults"], line].concat());
        let mut both = || {
            let mut one = |at: u8| {
                assert_eq!(r.qtest.ask(&format!("outb 0x70 {at}\n")), "OK");
                let said = r.qtest.ask("inb 0x71\n");
                u8::from_str_radix(said.trim_start_matches("OK 0x"), 16).unwrap()
            };
            [one(0x38), one(0x3d)]
        };
        let first = both();
        event(&r.qmp.ask("{'execute': 'system_reset'}"), "RESET");
        is(&r.qmp.get(), r#"{"return": {}}"#);
        [first, both()]
    };
    assert_eq!(seen(&[]), [[0x30, 0x12]; 2]);
    assert_eq!(seen(&["-no-fd-bootchk", "-boot", "once=d", "-boot", "order=nda"]), [[1, 3], [0x11, 0x34]]);
    assert_eq!(seen(&["-boot", "order="]), [[0, 0]; 2]);
}

#[test]
fn what_a_pc_prints() {
    let dir = tempfile::tempdir().unwrap();
    let paper = dir.path().join("paper");
    let mut r = start(&["-machine", "pc", "-nodefaults", "-parallel", "none", "-parallel", &format!("file:{}", paper.display())]);
    assert_eq!(r.qtest.ask("inb 0x379\n"), "OK 0x00ff");
    for b in b"ink" {
        for order in [format!("outb 0x278 {b}\n"), "outb 0x27a 0x0d\n".into(), "outb 0x27a 0x0c\n".into()] {
            assert_eq!(r.qtest.ask(&order), "OK");
        }
        // It took it, and then it is free.
        let until = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while r.qtest.ask("inb 0x279\n") != "OK 0x00d9" {
            assert!(std::time::Instant::now() < until, "the printer is always busy");
        }
    }
    assert_eq!(std::fs::read(&paper).unwrap(), b"ink");
}
