//! Módulo de mentira para los tests. Uso: `modulo_falso [clave=valor | opción]... --supervised`
//!
//! - `pids=F`       añade su PID a F al arrancar
//! - `health=PUERTO` responde 200 en ese puerto hasta que exista el fichero de `hang=F`
//! - `exit=CÓDIGO`  termina enseguida
//! - `deaf`         ignora el cierre de stdin
//! - `spam`         escribe líneas numeradas sin parar
//! - `child=F`      lanza un nieto que hereda la salida y anota en F su puerto
use std::io::{Read, Write};
use std::net::TcpListener;
use std::process::{Command, Stdio, exit};
use std::time::Duration;

#[allow(clippy::zombie_processes)] // el nieto debe sobrevivirnos
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let val = |k: &str| args.iter().find_map(|a| a.strip_prefix(k)?.strip_prefix('=').map(str::to_owned));
    let has = |k: &str| args.iter().any(|a| a == k);

    if let Some(f) = val("grandchild") {
        // Vive hasta que alguien se conecte (o un minuto, por si el test muere antes).
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        std::fs::write(f, l.local_addr().unwrap().to_string()).unwrap();
        std::thread::spawn(|| {
            std::thread::sleep(Duration::from_secs(60));
            exit(1)
        });
        let (mut c, _) = l.accept().unwrap();
        c.write_all(b"vivo").unwrap();
        return;
    }
    if let Some(f) = val("pids") {
        let mut f = std::fs::OpenOptions::new().create(true).append(true).open(f).unwrap();
        writeln!(f, "{}", std::process::id()).unwrap();
    }
    if let Some(c) = val("exit") {
        exit(c.parse().unwrap());
    }
    println!("listo");
    if let Some(f) = val("child") {
        Command::new(std::env::current_exe().unwrap()).arg(format!("grandchild={f}")).stdin(Stdio::null()).spawn().unwrap();
    }
    if let Some(p) = val("health") {
        let l = TcpListener::bind(format!("127.0.0.1:{p}")).unwrap();
        let hang = val("hang").unwrap_or_default();
        std::thread::spawn(move || {
            let mut stuck = Vec::new();
            for mut c in l.incoming().flatten() {
                if std::path::Path::new(&hang).exists() {
                    stuck.push(c); // acepta y calla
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
                println!("línea {i}");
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
    println!("adiós");
}
