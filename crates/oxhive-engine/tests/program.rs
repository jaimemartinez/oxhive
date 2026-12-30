// Own
//! The program as a test of QEMU starts it.
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::process::{Child, Command, Stdio};

const PROGRAM: &str = env!("CARGO_BIN_EXE_oxhive-engine");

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
    assert!(ran.qmp.get().starts_with(r#"{"QMP": {"version": {"qemu": {"major": "#));
    assert_eq!(ran.qmp.ask("{'execute': 'qmp_capabilities'}"), r#"{"return": {}}"#);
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
    assert_eq!(r.qmp.ask("{'execute': 'query-name'}"), r#"{"return": {"name": "one"}}"#);
    assert_eq!(r.qmp.ask("{'execute': 'query-status'}"), r#"{"return": {"running": true, "status": "running"}}"#);
    // The event comes before the answer, as the order was done before.
    assert!(r.qmp.ask("{'execute': 'stop'}").ends_with(r#""event": "STOP"}"#));
    assert_eq!(r.qmp.get(), r#"{"return": {}}"#);
    assert_eq!(r.qmp.ask("{'execute': 'quit'}"), r#"{"return": {}}"#);
    assert!(r.qmp.get().ends_with(r#""event": "SHUTDOWN", "data": {"guest": false, "reason": "host-qmp-quit"}}"#));
    assert_eq!(r.child.wait().unwrap().code(), Some(0));
}

#[test]
fn before_the_machine_is_made() {
    let mut r = start(&["--preconfig"]);
    assert_eq!(r.qmp.ask("{'execute': 'query-status'}"), r#"{"return": {"running": false, "status": "prelaunch"}}"#);
    assert!(r.qmp.ask("{'execute': 'query-cpus-fast'}").contains("is permitted only after machine initialization has completed"));
    assert!(r.qmp.ask("{'execute': 'x-exit-preconfig'}").ends_with(r#""event": "RESUME"}"#));
    assert_eq!(r.qmp.get(), r#"{"return": {}}"#);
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
        (&["-machine", "none"][..], "only -accel qtest"),
        (&["-accel", "qtest"], "No machine specified"),
        (&["-accel", "qtest", "-machine", "x"], "-machine x: unsupported machine type"),
        (&["-device", "x"], "-device x: that is not there yet"),
        (&["-nothing"], "-nothing: there is no such option"),
        (&["-m", "x"], "-m x: Parameter 'size' expects size"),
        (&["-mon", "chardev=a,mode=control"], "chardev \"a\" not found"),
    ] {
        let out = Command::new(PROGRAM).args(words).stdin(Stdio::null()).output().unwrap();
        let said = String::from_utf8(out.stderr).unwrap();
        assert!(said.starts_with(PROGRAM) && said.contains(text) && out.status.code() == Some(1), "{words:?}: {said}");
    }
}
