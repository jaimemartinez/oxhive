#[path = "../../oxhive-supervisor/src/shared/threads.rs"]
mod threads;

#[cfg(not(test))]
#[macro_use]
#[path = "../../oxhive-supervisor/src/shared/say.rs"]
mod say;

use clap::Parser;
use oxhive_store::daemon::{Daemon, Options};
use serde_json::{Value, json};
use std::error::Error;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

/// Oxhive replicated disks: keeps the copies of this node and serves the disks to its machines.
#[derive(Parser)]
#[command(version)]
struct Cli {
    /// Data folder of the VM manager, with the identity of this node and the ones it is paired with
    #[arg(long, env = "OXHIVE_DATA", default_value = "data")]
    data: PathBuf,
    /// Address for the other nodes, opened once there is a location. Only the paired ones get in, always encrypted
    #[arg(long, env = "OXHIVE_STORE_NODES", default_value = "0.0.0.0:14793")]
    nodes: SocketAddr,
    /// Address of /healthz and /v1/status (loopback only)
    #[arg(long, env = "OXHIVE_STORE_LISTEN", default_value = "127.0.0.1:8093")]
    listen: SocketAddr,
    /// Limit for bringing copies up to date, in MiB per second
    #[arg(long, env = "OXHIVE_STORE_REPAIR", default_value_t = 100)]
    repair: u64,
    /// Continuous scrub of the stored data, in MiB per second (0: none)
    #[arg(long, env = "OXHIVE_STORE_SCRUB", default_value_t = 8)]
    scrub: u64,
    /// Exit when standard input closes
    #[arg(long)]
    supervised: bool,
}

type Shared = Result<Arc<Daemon>, String>;

fn main() -> Result<(), Box<dyn Error>> {
    let cli = Cli::parse();
    if cli.supervised {
        // Every confirmed write is already on disk: exiting is enough.
        std::thread::spawn(|| {
            let _ = std::io::copy(&mut std::io::stdin(), &mut std::io::sink());
            std::process::exit(0);
        });
    }
    if !cli.listen.ip().is_loopback() {
        return Err("--listen has to be a loopback address: it is neither encrypted nor authenticated".into());
    }
    let web = TcpListener::bind(cli.listen)?;
    println!("Replicated disks at http://{}", web.local_addr()?);
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().thread_stack_size(threads::STACK).build()?;
    let up = Arc::new(OnceLock::<Shared>::new());
    #[cfg(unix)]
    {
        // From the beginning: opening much data takes its time.
        let (up, rt) = (up.clone(), rt.handle().clone());
        let alive = move || {
            let _ = up.get().and_then(|s| s.as_ref().ok()).map(|d| d.status());
            let _ = rt.block_on(rt.spawn(async {}));
        };
        if let Err(e) = oxhive_store::watchdog::start(alive) {
            eprintln!("Cannot tell systemd that it works: {e}");
        }
    }
    let options = Options { repair: cli.repair.max(1) << 20, scrub: cli.scrub << 20, ..Options::new(cli.data.clone()) };
    // The manager creates the identity the first time that it starts.
    while !cli.data.join("node.pem").exists() {
        std::thread::sleep(Duration::from_secs(1));
    }
    let shared: Shared = rt.block_on(async {
        let daemon = Daemon::start(options).map_err(|e| e.to_string())?;
        tokio::spawn(daemon.clone().hear(cli.nodes, |at| println!("Other nodes at {at}")));
        Ok(daemon)
    });
    match &shared {
        // It goes on, to be able to explain what is wrong.
        Err(e) => eprintln!("Not in service: {e}"),
        Ok(d) => {
            #[cfg(unix)]
            {
                let d = d.clone();
                std::thread::spawn(move || {
                    if let Err(e) = d.control() {
                        eprintln!("Cannot answer the manager: {e}");
                        std::process::exit(1);
                    }
                });
            }
            #[cfg(not(unix))]
            let _ = d;
        }
    }
    let _ = up.set(shared.clone());
    serve_http(web, shared)
}

fn status(shared: &Shared) -> Value {
    match shared {
        Err(e) => json!({ "module": "store", "state": "unavailable", "explanation": e }),
        Ok(d) => {
            let pools = d.status();
            let (disks, bad) = pools.iter().flat_map(|p| &p.disks).fold((0, 0), |(n, bad), (_, s)| (n + 1, bad + (s.safety != oxhive_store::api::Safety::Complete) as usize));
            let why = if bad == 0 { format!("{disks} disks, all complete.") } else { format!("{bad} of {disks} disks are not complete.") };
            json!({ "module": "store", "state": if bad == 0 { "ok" } else { "degraded" }, "explanation": why, "locations": pools })
        }
    }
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
