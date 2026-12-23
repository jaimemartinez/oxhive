use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use oxhive_vm::{api, auth, manager::Manager, qemu::{self, Tools}, tasks::Tasks};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;

/// Oxhive: gestor de máquinas virtuales QEMU.
#[derive(Parser)]
#[command(version)]
struct Cli {
    /// Carpeta de datos (por defecto, .oxhive en tu carpeta personal)
    #[arg(long, global = true, env = "OXHIVE_DATA")]
    data: Option<PathBuf>,
    #[command(subcommand)]
    command: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Inicia el servidor web y la API
    Serve {
        #[arg(long, default_value = "127.0.0.1:8080")]
        listen: SocketAddr,
        /// Carpeta con qemu-system-x86_64 y qemu-img
        #[arg(long, env = "OXHIVE_QEMU_DIR")]
        qemu_dir: Option<PathBuf>,
        /// Aceleradores por orden de preferencia
        #[arg(long, value_delimiter = ',', default_value = if cfg!(target_os = "linux") { "kvm,tcg" } else if cfg!(windows) { "whpx,tcg" } else { "tcg" })]
        accel: Vec<String>,
        /// Cerrar ordenadamente cuando se cierre la entrada estándar
        #[arg(long)]
        supervised: bool,
    },
    /// Cambia la contraseña de admin (la lee de la entrada estándar)
    Passwd,
}

/// En un hilo propio: una lectura pendiente de stdin no debe retener el cierre del runtime.
async fn stdin_closed() {
    let (tx, rx) = tokio::sync::oneshot::channel::<()>();
    std::thread::spawn(move || {
        let _ = std::io::copy(&mut std::io::stdin(), &mut std::io::sink());
        drop(tx);
    });
    let _ = rx.await;
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    let data = match cli.data {
        Some(d) => d,
        None => std::env::home_dir().context("no encuentro tu carpeta personal; usa --data")?.join(".oxhive"),
    };
    let data = std::path::absolute(data)?;
    std::fs::create_dir_all(&data)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&data, std::fs::Permissions::from_mode(0o700))?;
    }

    match cli.command {
        Cmd::Passwd => {
            eprintln!("Nueva contraseña (se verá al escribirla):");
            let mut p = String::new();
            std::io::stdin().read_line(&mut p)?;
            auth::set_password(&data, p.trim_end_matches(['\r', '\n']))?;
            eprintln!("Contraseña cambiada. Reinicia el servidor si está en marcha.");
        }
        Cmd::Serve { listen, qemu_dir, accel, supervised } => {
            qemu::keep_stdio_private();
            // Dos servidores sobre los mismos discos los corromperían.
            let lock = std::fs::File::create(data.join("lock"))?;
            lock.try_lock().context("ya hay otro Oxhive usando esta carpeta de datos")?;

            let tools = Tools::find(qemu_dir.as_deref())?;
            let (auth, generated) = auth::Auth::load(&data)?;
            let manager = Manager::new(data.clone(), tools, accel)?;
            let tasks = Arc::new(Tasks::load(data.join("tasks.jsonl")));
            let monitor = tokio::spawn(manager.clone().monitor());

            let listener = tokio::net::TcpListener::bind(listen).await?;
            println!("Oxhive en http://{}  (datos: {})", listener.local_addr()?, data.display());
            if let Some(p) = generated {
                println!("Primer arranque. Usuario: admin  Contraseña: {p}");
                println!("Apúntala: no se volverá a mostrar. Cámbiala con «oxhive-vm passwd».");
            }
            if !listen.ip().is_loopback() {
                eprintln!("AVISO: escuchas fuera de este equipo sin cifrar. Pon delante un proxy con HTTPS.");
            }
            let app = api::router(api::App { manager: manager.clone(), tasks, auth: Arc::new(auth) });
            axum::serve(listener, app.into_make_service_with_connect_info::<SocketAddr>())
                .with_graceful_shutdown(async move {
                    tokio::select! {
                        _ = tokio::signal::ctrl_c() => {}
                        _ = stdin_closed(), if supervised => {}
                    }
                    println!("Cerrando; las máquinas en marcha siguen funcionando.");
                })
                .await?;
            monitor.abort();
            manager.disconnect().await;
            drop(lock);
        }
    }
    Ok(())
}
