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
    let at = tempfile::tempdir().unwrap();
    let [q, m] = ["q", "m"].map(|n| at.path().join(n));
    let [hq, hm] = [&q, &m].map(|p| UnixListener::bind(p).unwrap());
    let child = Command::new(PROGRAM)
        .args(["-qtest", &format!("unix:{}", q.display()), "-qtest-log", "/dev/null", "-chardev", &format!("socket,path={},id=char0", m.display())])
        .args(["-mon", "chardev=char0,mode=control", "-display", "none", "-audio", "none", "-machine", "none"])
        .args(more)
        .args(["-accel", "qtest"])
        .stdin(Stdio::null())
        .spawn()
        .unwrap();
    let [qtest, qmp] = [hq, hm].map(|h| {
        let s = h.accept().unwrap().0;
        s.set_read_timeout(Some(std::time::Duration::from_secs(30))).unwrap();
        Line(BufReader::new(s))
    });
    let mut ran = Ran { child, qtest, qmp, _at: at };
    let hello = parse(ran.qmp.get().as_bytes()).unwrap();
    assert!(hello.get("QMP").unwrap().get("version").unwrap().get("qemu").unwrap().get("major").is_some());
    is(&ran.qmp.ask("{'execute': 'qmp_capabilities'}"), r#"{"return": {}}"#);
    ran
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
    // The event comes before the answer, as the order was done before.
    event(&r.qmp.ask("{'execute': 'stop'}"), "STOP");
    is(&r.qmp.get(), r#"{"return": {}}"#);
    is(&r.qmp.ask("{'execute': 'quit'}"), r#"{"return": {}}"#);
    let end = event(&r.qmp.get(), "SHUTDOWN");
    assert_eq!(end.get("data"), Some(&parse(br#"{"guest": false, "reason": "host-qmp-quit"}"#).unwrap()));
    assert_eq!(r.child.wait().unwrap().code(), Some(0));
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
        assert!(said.starts_with(PROGRAM) && said.contains(text) && out.status.code() == Some(1), "{words:?}: {said}");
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
