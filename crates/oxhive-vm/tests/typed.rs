//! The password of `passwd` in a real terminal: it is never shown, and the terminal is left as it was.
#![cfg(target_os = "linux")]

use argon2::{Argon2, PasswordHash, PasswordVerifier};
use rustix::pty::{OpenptFlags, grantpt, openpt, ptsname, unlockpt};
use rustix::termios::{LocalModes, tcgetattr};
use std::fs::File;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const SECRET: &str = "ñandu-first-10";

struct Terminal {
    keys: File,
    inside: File,
    seen: Arc<Mutex<Vec<u8>>>,
    process: Child,
    data: PathBuf,
}

impl Drop for Terminal {
    fn drop(&mut self) {
        let _ = (self.process.kill(), self.process.wait());
        let _ = std::fs::remove_dir_all(&self.data);
    }
}

fn folder(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("oxhive-typed-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

impl Terminal {
    fn start(name: &str, command: &str, asks: &str) -> Self {
        let keys = openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY).unwrap();
        grantpt(&keys).unwrap();
        unlockpt(&keys).unwrap();
        let path = ptsname(&keys, Vec::new()).unwrap().into_string().unwrap();
        // Kept open: how it was left is read here.
        let inside = File::options().read(true).write(true).open(path).unwrap();
        let data = folder(name);
        // With a session of its own, so that Ctrl+C reaches it as it would a person's.
        let process = Command::new("setsid")
            .args(["--ctty", "--wait", env!("CARGO_BIN_EXE_oxhive-vm"), "--data"]).arg(&data).arg(command)
            .stdin(Stdio::from(inside.try_clone().unwrap()))
            .stdout(Stdio::from(inside.try_clone().unwrap()))
            .stderr(Stdio::from(inside.try_clone().unwrap()))
            .spawn()
            .unwrap();
        let keys = File::from(keys);
        let seen = Arc::new(Mutex::new(vec![]));
        let (mut from, to) = (keys.try_clone().unwrap(), seen.clone());
        std::thread::spawn(move || {
            let mut b = [0; 1024];
            while let Ok(n @ 1..) = from.read(&mut b) {
                to.lock().unwrap().extend_from_slice(&b[..n]);
            }
        });
        let t = Self { keys, inside, seen, process, data };
        t.asks(asks);
        assert!(!t.shows(), "the terminal shows what is typed");
        t
    }

    fn shows(&self) -> bool {
        tcgetattr(&self.inside).unwrap().local_modes.contains(LocalModes::ECHO)
    }

    fn screen(&self) -> String {
        String::from_utf8_lossy(&self.seen.lock().unwrap()).into_owned()
    }

    fn asks(&self, what: &str) {
        let begun = Instant::now();
        while !self.screen().contains(what) {
            assert!(begun.elapsed() < Duration::from_secs(30), "it did not ask {what:?}: {:?}", self.screen());
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn types(&mut self, keys: &str) {
        self.keys.write_all(keys.as_bytes()).unwrap();
    }

    fn ends(&mut self) -> Option<i32> {
        let begun = Instant::now();
        loop {
            if let Some(s) = self.process.try_wait().unwrap() {
                assert!(self.shows(), "the terminal was left without echo");
                assert!(!self.screen().contains("andu-"), "the password was shown: {:?}", self.screen());
                return s.code();
            }
            assert!(begun.elapsed() < Duration::from_secs(60), "it does not end: {:?}", self.screen());
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn changed(&self) -> bool {
        oxhive_vm::users::load(&self.data).unwrap().is_some()
    }
}

fn is(data: &std::path::Path, password: &str) -> bool {
    let users = oxhive_vm::users::load(data).unwrap().unwrap();
    let hash = &users.get(oxhive_vm::users::FIRST).unwrap().hash;
    Argon2::default().verify_password(password.as_bytes(), &PasswordHash::new(hash).unwrap()).is_ok()
}

#[test]
fn a_typed_password_is_not_shown_and_is_asked_for_twice() {
    let mut t = Terminal::start("twice", "passwd", "New password: ");
    // Ctrl+Z would leave the shell without echo.
    t.types("\x1a");
    t.types(&format!("{SECRET}\n"));
    t.asks("New password, again: ");
    assert!(!t.shows());
    t.types(&format!("{SECRET}\n"));
    assert_eq!(t.ends(), Some(0), "{}", t.screen());
    assert!(is(&t.data, SECRET));
}

#[test]
fn two_that_are_not_the_same_change_nothing() {
    let mut t = Terminal::start("different", "passwd", "New password: ");
    t.types(&format!("{SECRET}\n"));
    t.asks("New password, again: ");
    t.types(&format!("{SECRET}1\n"));
    assert_eq!(t.ends(), Some(1), "{}", t.screen());
    assert!(!t.changed());
}

#[test]
fn stopped_half_way_it_gives_the_echo_back() {
    for (key, signal) in [("\x03", libc::SIGINT), ("\x1c", libc::SIGQUIT), ("", libc::SIGTERM), ("", libc::SIGHUP)] {
        let mut t = Terminal::start("stopped", "passwd", "New password: ");
        t.types(&format!("{SECRET}\n"));
        t.asks("New password, again: ");
        t.types("ñandu-");
        if key.is_empty() {
            // They do not go in order with the keys: one that has not arrived when the program ends is shown by whoever has the terminal next.
            std::thread::sleep(Duration::from_millis(300));
            // SAFETY: a signal to the program of this test, that nobody has waited for yet.
            unsafe { libc::kill(t.process.id() as i32, signal) };
        }
        t.types(key);
        assert_eq!(t.ends(), Some(128 + signal), "{}", t.screen());
        assert!(!t.changed());
    }
}

#[test]
fn hash_password_does_not_show_it_either() {
    let mut t = Terminal::start("hash", "hash-password", "Password: ");
    t.types(&format!("{SECRET}\n"));
    t.asks("Password, again: ");
    t.types(&format!("{SECRET}\n"));
    assert_eq!(t.ends(), Some(0), "{}", t.screen());
    t.asks("$argon2id$");
}

#[test]
fn from_a_pipe_it_is_taken_once() {
    let data = folder("pipe");
    let run = |text: &str| {
        let mut p = Command::new(env!("CARGO_BIN_EXE_oxhive-vm")).arg("--data").arg(&data).arg("passwd").stdin(Stdio::piped()).stderr(Stdio::null()).spawn().unwrap();
        p.stdin.take().unwrap().write_all(text.as_bytes()).unwrap();
        p.wait().unwrap().success()
    };
    assert!(!run(""));
    assert!(run(&format!("{SECRET}\r\nanother line\n")));
    assert!(is(&data, SECRET));
    std::fs::remove_dir_all(&data).unwrap();
}
