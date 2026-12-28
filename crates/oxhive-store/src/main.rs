#[cfg(not(test))]
#[macro_use]
#[path = "../../oxhive-supervisor/src/shared/say.rs"]
mod say;

use clap::{Parser, ValueEnum};
use oxhive_store::disk::FileDisk;
use oxhive_store::engine::{Config, Engine, Format};
use oxhive_store::replica::Replica;
use oxhive_store::tcp;
use serde_json::{Value, json};
use std::error::Error;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Oxhive replicated block store (EXPERIMENTAL: do not trust it with data).
#[derive(Parser)]
#[command(version)]
struct Cli {
    /// Data directory of this replica
    #[arg(long, env = "OXHIVE_STORE_DATA")]
    data: Option<PathBuf>,
    /// Prepare the directory and exit. Use "replacement" if it takes the place of a lost replica
    #[arg(long, value_enum, requires = "data")]
    format: Option<Mode>,
    /// Address of /healthz and /v1/status (loopback only)
    #[arg(long, env = "OXHIVE_STORE_LISTEN", default_value = "127.0.0.1:8093")]
    listen: SocketAddr,
    /// Serve writers on this address (loopback only, unauthenticated)
    #[arg(long, env = "OXHIVE_STORE_REPLICA")]
    replica: Option<SocketAddr>,
    /// Maximum log size, in MiB
    #[arg(long, env = "OXHIVE_STORE_CAPACITY", default_value_t = 10240)]
    capacity: u64,
    /// Continuous scrub of stored data, in KiB per second (0: none)
    #[arg(long, env = "OXHIVE_STORE_SCRUB", default_value_t = 1024)]
    scrub: u64,
    /// Exit when standard input closes
    #[arg(long)]
    supervised: bool,
}

#[derive(Clone, Copy, ValueEnum)]
enum Mode {
    New,
    Replacement,
}

type Shared = Result<Arc<Mutex<Replica>>, String>;

fn main() -> Result<(), Box<dyn Error>> {
    let cli = Cli::parse();
    if let (Some(mode), Some(dir)) = (cli.format, &cli.data) {
        let mode = match mode {
            Mode::New => Format::New,
            Mode::Replacement => Format::Replacement,
        };
        Engine::format(Box::new(FileDisk::open(dir)?), mode)?;
        println!("Directory ready.");
        return Ok(());
    }
    if cli.supervised {
        // Every confirmed write is already fsynced: exiting is enough.
        std::thread::spawn(|| {
            let _ = std::io::copy(&mut std::io::stdin(), &mut std::io::sink());
            std::process::exit(0);
        });
    }
    let web = tcp::listen(cli.listen)?;
    println!("Block store (experimental) at http://{}", web.local_addr()?);

    // Serves even without an engine, to be able to explain what is wrong.
    let shared: Shared = match &cli.data {
        None => Err("no data directory was given (--data)".into()),
        Some(dir) => open(dir, cli.capacity).map(|e| Arc::new(Mutex::new(Replica::new(e)))).map_err(|e| e.to_string()),
    };
    match &shared {
        Err(e) => eprintln!("No storage: {e}"),
        Ok(replica) => {
            if let Some(addr) = cli.replica {
                let (listener, replica) = (tcp::listen(addr)?, replica.clone());
                println!("Replica at {} (unauthenticated)", listener.local_addr()?);
                std::thread::spawn(move || tcp::serve(listener, replica));
            }
            if cli.scrub > 0 {
                let replica = replica.clone();
                std::thread::spawn(move || scrub(&replica, cli.scrub << 10));
            }
        }
    }
    serve_http(web, shared)
}

fn open(dir: &Path, capacity_mib: u64) -> Result<Engine, Box<dyn Error>> {
    let cfg = Config { capacity: capacity_mib << 20, ..Config::default() };
    let e = Engine::open(Box::new(FileDisk::open(dir)?), cfg)?;
    for c in &e.report().corruption {
        eprintln!("DAMAGE DETECTED: {c}");
    }
    Ok(e)
}

fn scrub(replica: &Mutex<Replica>, rate: u64) {
    loop {
        let mut read = 0;
        if let Ok(mut r) = replica.lock() {
            // /v1/status reports an engine that is out of service.
            read = r.engine.scrub(rate.min(1 << 20)).map_or(0, |s| s.read);
            let _ = r.engine.maintain();
        }
        std::thread::sleep(Duration::from_secs_f64((read as f64 / rate as f64).max(1.0)));
    }
}

fn status(shared: &Shared) -> Value {
    let base = |state: &str, why: String| json!({ "module": "store", "experimental": true, "state": state, "explanation": why });
    let replica = match shared {
        Err(e) => return base("unavailable", format!("No storage: {e}.")),
        Ok(r) => r,
    };
    let Ok(r) = replica.lock() else { return base("unavailable", "Internal error: restart the module.".into()) };
    let e = &r.engine;
    if let Some(why) = e.failure() {
        return base("unavailable", format!("Replica out of service after a disk error: {why}. Check the disk and restart the module."));
    }
    let mut all_ok = true;
    let volumes: Vec<Value> = e
        .volumes()
        .map(|(id, m)| {
            let (healthy, lost) = (e.healthy(id), e.lost(id).len());
            all_ok &= healthy && lost == 0;
            let why = if !healthy {
                "Suspect replica: it lost data without knowing which. It does not vote until the writer rebuilds it.".into()
            } else if lost > 0 {
                format!("{lost} blocks are missing due to damage; the writer will restore them from another replica.")
            } else {
                "Local replica intact as of the last check.".to_string()
            };
            json!({
                "id": id, "blocks": m.blocks, "written": e.block_count(id), "lost": lost,
                "promised_epoch": m.promised.0, "sealed_epoch": m.sealed, "trusted": healthy, "explanation": why,
            })
        })
        .collect();
    let mut out = if all_ok {
        base("ok", "Local replica in service. Whether each volume is healthy, degraded or without quorum is known by its writer.".into())
    } else {
        base("degraded", "The local replica has volumes to repair.".into())
    };
    out["volumes"] = volumes.into();
    out["log_bytes"] = e.used().into();
    out["segments"] = e.segments().into();
    out["last_open"] = serde_json::to_value(e.report()).unwrap_or_default();
    out
}

/// Minimal HTTP: two GET routes, one request per connection.
fn serve_http(listener: TcpListener, shared: Shared) -> Result<(), Box<dyn Error>> {
    let (shared, active) = (Arc::new(shared), Arc::new(AtomicUsize::new(0)));
    loop {
        let Ok((stream, _)) = listener.accept() else {
            std::thread::sleep(Duration::from_millis(50));
            continue;
        };
        if active.load(Ordering::Relaxed) >= 32 {
            continue;
        }
        active.fetch_add(1, Ordering::Relaxed);
        let (shared, active) = (shared.clone(), active.clone());
        std::thread::spawn(move || {
            let _ = answer(stream, &shared);
            active.fetch_sub(1, Ordering::Relaxed);
        });
    }
}

fn answer(mut s: TcpStream, shared: &Shared) -> std::io::Result<()> {
    s.set_read_timeout(Some(Duration::from_secs(5)))?;
    s.set_write_timeout(Some(Duration::from_secs(5)))?;
    let (mut req, mut buf) = (Vec::new(), [0; 1024]);
    while !req.windows(4).any(|w| w == b"\r\n\r\n") {
        let n = s.read(&mut buf)?;
        if n == 0 || req.len() > 16 << 10 {
            return Ok(());
        }
        req.extend_from_slice(&buf[..n]);
    }
    let req = String::from_utf8_lossy(&req);
    let mut lines = req.split("\r\n");
    let mut first = lines.next().unwrap_or("").split(' ');
    let (method, path) = (first.next().unwrap_or(""), first.next().unwrap_or(""));
    let host = lines.find_map(|l| l.split_once(':').filter(|(k, _)| k.eq_ignore_ascii_case("host")).map(|(_, v)| v.trim()));
    // Keep a website open in the browser from reading this through a domain of its own.
    let local = host.is_none_or(|h| h == "localhost" || h.starts_with("localhost:") || h.parse::<SocketAddr>().is_ok_and(|a| a.ip().is_loopback()) || h == "127.0.0.1" || h == "[::1]");
    let (code, kind, body) = match (local, method, path) {
        (false, ..) => ("403 Forbidden", "text/plain; charset=utf-8", "Host not allowed".to_string()),
        (_, "GET", "/healthz") => ("200 OK", "text/plain; charset=utf-8", "ok".into()),
        (_, "GET", "/v1/status") => ("200 OK", "application/json", status(shared).to_string()),
        (_, "GET", _) => ("404 Not Found", "text/plain; charset=utf-8", "Not found".into()),
        _ => ("405 Method Not Allowed", "text/plain; charset=utf-8", "GET only".into()),
    };
    write!(s, "HTTP/1.1 {code}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len())
}
