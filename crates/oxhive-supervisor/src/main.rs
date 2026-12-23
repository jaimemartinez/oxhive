use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use oxhive_supervisor::{config::Config, http, supervisor::{State, Supervisor}};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Oxhive: lanza los módulos por separado, los vigila y los reinicia.
#[derive(Parser)]
#[command(name = "oxhive", version)]
struct Cli {
    #[command(subcommand)]
    command: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Lanza los módulos y los vigila hasta que se pare con Ctrl-C
    Run {
        /// Fichero TOML; sin él, lanza solo «oxhive-vm serve»
        #[arg(long)]
        config: Option<PathBuf>,
        /// Carpeta de datos (por defecto, .oxhive en tu carpeta personal)
        #[arg(long, env = "OXHIVE_DATA")]
        data: Option<PathBuf>,
        /// Cerrar ordenadamente cuando se cierre la entrada estándar
        #[arg(long)]
        supervised: bool,
    },
    /// Muestra el estado de los módulos
    Status {
        /// Fichero TOML del que tomar la dirección
        #[arg(long)]
        config: Option<PathBuf>,
        /// Dirección del supervisor
        #[arg(long, conflicts_with = "config")]
        listen: Option<SocketAddr>,
        #[arg(long)]
        json: bool,
    },
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    let rt = tokio::runtime::Runtime::new()?;
    let result = rt.block_on(async {
        match cli.command {
            Cmd::Run { config, data, supervised } => run(config.as_deref(), data, supervised).await,
            Cmd::Status { config, listen, json } => status(config.as_deref(), listen, json).await,
        }
    });
    // Una operación de disco atascada no debe retener la salida.
    rt.shutdown_timeout(Duration::from_secs(1));
    result
}

async fn run(config: Option<&Path>, data: Option<PathBuf>, supervised: bool) -> Result<()> {
    keep_stdio_private();
    let cfg = Config::load(config)?;
    let data = match data {
        Some(d) => d,
        None => std::env::home_dir().context("no encuentro tu carpeta personal; usa --data")?.join(".oxhive"),
    };
    std::fs::create_dir_all(&data).with_context(|| format!("no puedo crear {}", data.display()))?;
    // Dos supervisores lanzarían los mismos módulos por duplicado.
    let lock = std::fs::File::create(data.join("supervisor.lock"))?;
    lock.try_lock().context("ya hay otro oxhive en marcha con esta carpeta de datos")?;

    // Antes de lanzar nada: una señal temprana ya debe cerrar en orden.
    let stop = stop_requested(supervised)?;
    let listen = cfg.listen;
    let sup = Supervisor::start(cfg, &data)?;
    let server = tokio::spawn(http::serve(listen, sup.status()));
    stop.await;
    let reader = sup.status();
    sup.shutdown().await;
    server.abort();
    for m in reader.get().iter().filter(|m| m.state != State::Stopped) {
        use std::io::Write;
        let _ = writeln!(std::io::stderr(), "oxhive: [{}] sigue sin cerrarse (PID {:?})", m.name, m.pid);
    }
    drop(lock);
    Ok(())
}

/// Instala los avisos de parada y devuelve la espera a que llegue alguno.
fn stop_requested(supervised: bool) -> Result<impl Future<Output = ()>> {
    let (tx, mut rx) = tokio::sync::mpsc::channel::<()>(1);
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        for kind in [SignalKind::interrupt(), SignalKind::terminate(), SignalKind::hangup()] {
            let (mut s, tx) = (signal(kind)?, tx.clone());
            tokio::spawn(async move {
                s.recv().await;
                let _ = tx.send(()).await;
            });
        }
    }
    #[cfg(windows)]
    {
        use tokio::signal::windows;
        macro_rules! on {
            ($($event:ident),*) => {$({
                let (mut s, tx) = (windows::$event()?, tx.clone());
                tokio::spawn(async move {
                    s.recv().await;
                    let _ = tx.send(()).await;
                });
            })*};
        }
        on!(ctrl_c, ctrl_break, ctrl_close, ctrl_shutdown);
    }
    if supervised {
        let tx = tx.clone();
        // En un hilo propio: una lectura pendiente de stdin no debe retener el cierre del runtime.
        std::thread::spawn(move || {
            let _ = std::io::copy(&mut std::io::stdin(), &mut std::io::sink());
            let _ = tx.blocking_send(());
        });
    }
    Ok(async move {
        let _tx = tx;
        rx.recv().await;
    })
}

/// Impide que los módulos y sus VMs hereden la salida del supervisor: en Windows la mantendrían
/// abierta después de cerrarlo y bloquearían a quien la esté leyendo.
fn keep_stdio_private() {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::{HANDLE_FLAG_INHERIT, SetHandleInformation};
        use windows_sys::Win32::System::Console::{GetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE};
        for id in [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
            // SAFETY: solo cambia un indicador del descriptor propio; si no es válido, la llamada falla sin efecto.
            unsafe { SetHandleInformation(GetStdHandle(id), HANDLE_FLAG_INHERIT, 0) };
        }
    }
}

async fn status(config: Option<&Path>, listen: Option<SocketAddr>, json: bool) -> Result<()> {
    let addr = match listen {
        Some(a) => a,
        None => Config::load(config)?.listen,
    };
    let st = http::fetch_status(addr).await?;
    if json {
        println!("{}", serde_json::to_string_pretty(&st)?);
        return Ok(());
    }
    println!("{:<20} {:<9} {:>8} {:>10}  ÚLTIMA SALIDA", "MÓDULO", "ESTADO", "PID", "REINICIOS");
    for m in st.modules {
        let state = match m.state {
            State::Starting => "arranca",
            State::Running if m.healthy == Some(false) => "dudoso",
            State::Running => "en marcha",
            State::Backoff => "espera",
            State::Failed => "FALLIDO",
            State::Stopping => "cerrando",
            State::Stopped => "parado",
        };
        let pid = m.pid.map_or("-".into(), |p| p.to_string());
        println!("{:<20} {state:<9} {pid:>8} {:>10}  {}", m.name, m.restarts, m.last_exit.as_deref().unwrap_or("-"));
    }
    Ok(())
}
