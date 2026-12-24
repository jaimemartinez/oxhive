use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use oxhive_vm::{api, auth, manager::Manager, modules::Modules, qemu::{self, Tools}, tasks::Tasks};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;

/// Oxhive: QEMU virtual machine manager.
#[derive(Parser)]
#[command(version)]
struct Cli {
    /// Data folder (default: .oxhive in your home folder)
    #[arg(long, global = true, env = "OXHIVE_DATA")]
    data: Option<PathBuf>,
    #[command(subcommand)]
    command: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Start the web server and the API
    Serve {
        #[arg(long, default_value = "127.0.0.1:8080")]
        listen: SocketAddr,
        /// Folder containing qemu-system-x86_64 and qemu-img
        #[arg(long, env = "OXHIVE_QEMU_DIR")]
        qemu_dir: Option<PathBuf>,
        /// Accelerators in order of preference
        #[arg(long, value_delimiter = ',', default_value = if cfg!(target_os = "linux") { "kvm,tcg" } else if cfg!(windows) { "whpx,tcg" } else { "tcg" })]
        accel: Vec<String>,
        /// Data folder of oxhive-cluster (default: `cluster` in the data folder)
        #[arg(long, env = "OXHIVE_CLUSTER_DATA")]
        cluster_dir: Option<PathBuf>,
        /// Folder for the backups, better on another drive (default: `backups` in the data folder)
        #[arg(long, env = "OXHIVE_BACKUP_DIR")]
        backup_dir: Option<PathBuf>,
        /// Status address of the supervisor
        #[arg(long, default_value = "127.0.0.1:8090")]
        supervisor: SocketAddr,
        /// Shut down cleanly when standard input closes
        #[arg(long)]
        supervised: bool,
    },
    /// Change the password of a user (read from standard input), with the server stopped
    Passwd {
        #[arg(long, default_value = oxhive_vm::users::FIRST)]
        user: String,
        /// Also turn off the second factor, for someone who lost it
        #[arg(long)]
        drop_second_factor: bool,
    },
}

/// In its own thread: a pending stdin read must not hold up the runtime shutdown.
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
        None => std::env::home_dir().context("cannot find your home folder; use --data")?.join(".oxhive"),
    };
    let data = std::path::absolute(data)?;
    std::fs::create_dir_all(&data)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&data, std::fs::Permissions::from_mode(0o700))?;
    }

    match cli.command {
        Cmd::Passwd { user, drop_second_factor } => {
            // A running server would overwrite the change.
            let lock = std::fs::File::create(data.join("lock"))?;
            lock.try_lock().context("stop Oxhive first: it is using this data folder")?;
            eprintln!("New password (it will be visible as you type):");
            let mut p = String::new();
            std::io::stdin().read_line(&mut p)?;
            auth::set_password(&data, &user, p.trim_end_matches(['\r', '\n']), drop_second_factor).map_err(|e| anyhow::anyhow!(e.message))?;
            eprintln!("Password changed; the API tokens of {user} are revoked.");
        }
        Cmd::Serve { listen, qemu_dir, accel, cluster_dir, backup_dir, supervisor, supervised } => {
            qemu::keep_stdio_private();
            // Two servers on the same disks would corrupt them.
            let lock = std::fs::File::create(data.join("lock"))?;
            lock.try_lock().context("another Oxhive is already using this data folder")?;

            let tools = Tools::find(qemu_dir.as_deref())?;
            let (auth, generated) = auth::Auth::load(&data)?;
            let backup_dir = std::path::absolute(backup_dir.unwrap_or_else(|| data.join("backups")))?;
            let manager = Manager::new(data.clone(), backup_dir, tools, accel)?;
            let tasks = Arc::new(Tasks::load(data.join("tasks.jsonl")));
            let monitor = tokio::spawn(manager.clone().monitor());
            tokio::spawn(manager.clone().schedule_backups(tasks.clone()));
            let autostart = tokio::spawn(manager.clone().autostart(tasks.clone()));

            let listener = tokio::net::TcpListener::bind(listen).await?;
            println!("Oxhive at http://{}  (data: {})", listener.local_addr()?, data.display());
            if let Some(p) = generated {
                println!("First start. User: admin  Password: {p}");
                println!("Write it down: it will not be shown again. Change it in \"My account\".");
            }
            if !listen.ip().is_loopback() {
                eprintln!("WARNING: listening beyond this machine without encryption. Put an HTTPS proxy in front.");
            }
            let modules = Modules { cluster_dir: cluster_dir.unwrap_or_else(|| data.join("cluster")), supervisor };
            let app = api::router(api::App { manager: manager.clone(), tasks, auth: Arc::new(auth), modules: Arc::new(modules) });
            axum::serve(listener, app.into_make_service_with_connect_info::<SocketAddr>())
                .with_graceful_shutdown(async move {
                    tokio::select! {
                        _ = tokio::signal::ctrl_c() => {}
                        _ = stdin_closed(), if supervised => {}
                    }
                    println!("Closing; running machines keep running.");
                })
                .await?;
            autostart.abort();
            monitor.abort();
            manager.disconnect().await;
            drop(lock);
        }
    }
    Ok(())
}
