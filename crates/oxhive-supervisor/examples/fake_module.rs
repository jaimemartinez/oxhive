//! Fake module for the tests. Usage: `fake_module [key=value | option]... --supervised`
//!
//! - `pids=F`       appends its PID to F on startup
//! - `health=PORT`  answers 200 on that port until the file in `hang=F` exists
//! - `busy`         works without a rest while that file exists
//! - `exit=CODE`    exits right away
//! - `deaf`         ignores stdin closing
//! - `spam`         writes numbered lines non-stop
//! - `child=F`      starts a grandchild that inherits the output and writes its port to F
use std::io::{Read, Write};
use std::net::TcpListener;
use std::process::{Command, Stdio, exit};
use std::time::Duration;

#[allow(clippy::zombie_processes)] // the grandchild must outlive us
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let val = |k: &str| args.iter().find_map(|a| a.strip_prefix(k)?.strip_prefix('=').map(str::to_owned));
    let has = |k: &str| args.iter().any(|a| a == k);

    if let Some(f) = val("grandchild") {
        // Lives until someone connects (or one minute, in case the test dies first).
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        std::fs::write(f, l.local_addr().unwrap().to_string()).unwrap();
        std::thread::spawn(|| {
            std::thread::sleep(Duration::from_secs(60));
            exit(1)
        });
        let (mut c, _) = l.accept().unwrap();
        c.write_all(b"alive").unwrap();
        return;
    }
    if let Some(f) = val("pids") {
        let mut f = std::fs::OpenOptions::new().create(true).append(true).open(f).unwrap();
        writeln!(f, "{}", std::process::id()).unwrap();
    }
    if let Some(c) = val("exit") {
        exit(c.parse().unwrap());
    }
    println!("ready");
    if let Some(f) = val("child") {
        Command::new(std::env::current_exe().unwrap()).arg(format!("grandchild={f}")).stdin(Stdio::null()).spawn().unwrap();
    }
    if let Some(p) = val("health") {
        let l = TcpListener::bind(format!("127.0.0.1:{p}")).unwrap();
        let hang = val("hang").unwrap_or_default();
        if has("busy") {
            let hang = hang.clone();
            std::thread::spawn(move || loop {
                if std::path::Path::new(&hang).exists() {
                    let end = std::time::Instant::now() + Duration::from_millis(20);
                    while std::time::Instant::now() < end {}
                } else {
                    std::thread::sleep(Duration::from_millis(10));
                }
            });
        }
        std::thread::spawn(move || {
            let mut stuck = Vec::new();
            for mut c in l.incoming().flatten() {
                if std::path::Path::new(&hang).exists() {
                    stuck.push(c); // accepts and stays silent
                    continue;
                }
                let _ = c.read(&mut [0; 1024]);
                let _ = c.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok");
            }
        });
    }
    if has("spam") {
        std::thread::spawn(|| {
            for i in 0..u64::MAX {
                println!("line {i}");
                std::thread::sleep(Duration::from_micros(100));
            }
        });
    }
    if has("deaf") || !has("--supervised") {
        loop {
            std::thread::sleep(Duration::from_secs(60));
        }
    }
    let _ = std::io::copy(&mut std::io::stdin(), &mut std::io::sink());
    println!("bye");
}
