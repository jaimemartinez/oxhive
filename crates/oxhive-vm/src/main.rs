use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use oxhive_vm::{api, auth, manager::{Manager, Places}, modules::Modules, networks::Net, qemu::{self, Tools}, tasks::Tasks, tls};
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

// There is only one, read at the start.
#[allow(clippy::large_enum_variant)]
#[derive(Subcommand)]
enum Cmd {
    /// Start the web server and the API
    Serve {
        /// Address without encryption, for this machine and the supervisor
        #[arg(long, default_value = "127.0.0.1:8080")]
        listen: SocketAddr,
        /// Address for HTTPS, to reach it from other machines (for example 0.0.0.0:8443)
        #[arg(long, env = "OXHIVE_HTTPS")]
        https: Option<SocketAddr>,
        /// Certificate chain in PEM; read again when it changes (default: a self-signed one)
        #[arg(long, env = "OXHIVE_HTTPS_CERT", requires = "https_key", requires = "https")]
        https_cert: Option<PathBuf>,
        /// Private key of the certificate in PEM
        #[arg(long, env = "OXHIVE_HTTPS_KEY", requires = "https_cert")]
        https_key: Option<PathBuf>,
        /// Name or address to include in the self-signed certificate; can be repeated
        #[arg(long, value_parser = tls::check_name, requires = "https", conflicts_with = "https_cert")]
        https_name: Vec<String>,
        /// Allows --listen on an address that other machines reach. Only for an HTTPS proxy in
        /// front: passwords travel unencrypted from it to here
        #[arg(long)]
        plain_http_behind_proxy: bool,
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
        /// Address where paired nodes can move machines to this one, for example 0.0.0.0:8445
        /// (default: machines can leave but not arrive)
        #[arg(long, env = "OXHIVE_NODE_LISTEN")]
        node_listen: Option<SocketAddr>,
        /// File with the passphrase of the backups, outside their folder. The repository is then
        /// encrypted: create it from the web interface or with `oxhive-backup init`
        #[arg(long, env = "OXHIVE_BACKUP_KEY_FILE")]
        backup_key_file: Option<PathBuf>,
        /// Folder of another drive for a second copy of the backups, always encrypted
        #[arg(long, env = "OXHIVE_BACKUP_COPY_DIR", requires = "backup_copy_key_file")]
        backup_copy_dir: Option<PathBuf>,
        /// File with the passphrase of the second copy
        #[arg(long, env = "OXHIVE_BACKUP_COPY_KEY_FILE", requires = "backup_copy_dir")]
        backup_copy_key_file: Option<PathBuf>,
        /// Status address of the supervisor
        #[arg(long, default_value = "127.0.0.1:8090")]
        supervisor: SocketAddr,
        /// Where oxhive-net serves the VM manager: a socket, or an address of this machine for
        /// trials, which also needs --net-token-file
        #[arg(long, env = "OXHIVE_NET", default_value = "/run/oxhive-net/vm.sock")]
        net: String,
        #[arg(long, env = "OXHIVE_NET_TOKEN_FILE")]
        net_token_file: Option<PathBuf>,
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
        Cmd::Serve { listen, https, https_cert, https_key, https_name, plain_http_behind_proxy, qemu_dir, accel, cluster_dir, backup_dir, backup_key_file, backup_copy_dir, backup_copy_key_file, node_listen, supervisor, net, net_token_file, supervised } => {
            qemu::keep_stdio_private();
            tls::check_plain(listen, plain_http_behind_proxy)?;
            // Two servers on the same disks would corrupt them.
            let lock = std::fs::File::create(data.join("lock"))?;
            lock.try_lock().context("another Oxhive is already using this data folder")?;

            let tools = Tools::find(qemu_dir.as_deref())?;
            let (auth, generated) = auth::Auth::load(&data)?;
            let full = |p: Option<PathBuf>| p.map(std::path::absolute).transpose();
            let backups = Places {
                first: full(backup_dir)?.unwrap_or_else(|| data.join("backups")),
                first_key: full(backup_key_file)?,
                second: full(backup_copy_dir)?.zip(full(backup_copy_key_file)?),
            };
            let manager = Manager::with_backups(data.clone(), backups, tools, accel)?;
            manager.use_net(match net.parse() {
                Ok(addr) => Net::Tcp { addr, token_file: net_token_file.context("an address for --net also needs --net-token-file")? },
                Err(_) => Net::Socket(net.into()),
            });
            let tasks = Arc::new(Tasks::load(data.join("tasks.jsonl")));
            let monitor = tokio::spawn(manager.clone().monitor());
            tokio::spawn(manager.clone().watch_ports());
            tokio::spawn(manager.clone().schedule_backups(tasks.clone()));
            let watch = tokio::spawn(manager.clone().watch_storage());
            tokio::spawn(manager.clone().keep_copies(tasks.clone()));
            tokio::spawn(manager.clone().schedule_trials(tasks.clone()));
            let autostart = tokio::spawn(manager.clone().autostart(tasks.clone()));

            let listener = tokio::net::TcpListener::bind(listen).await?;
            println!("Oxhive at http://{}  (data: {})", listener.local_addr()?, data.display());
            if let Some(p) = generated {
                println!("First start. User: admin  Password: {p}");
                println!("Write it down: it will not be shown again. Change it in \"My account\".");
            }
            let modules = Modules { cluster_dir: cluster_dir.unwrap_or_else(|| data.join("cluster")), supervisor };
            let app = api::router(api::App { manager: manager.clone(), tasks: tasks.clone(), auth: Arc::new(auth), modules: Arc::new(modules) });
            // Only now: finishing a move frees an id, and the router says what that takes.
            let moves = tokio::spawn(manager.clone().follow_moves(tasks.clone()));
            if let Some(address) = node_listen {
                let l = tokio::net::TcpListener::bind(address).await.with_context(|| format!("could not listen at {address} for other nodes"))?;
                tokio::spawn(manager.clone().serve_nodes(l, tasks.clone()));
            }
            let (stop, mut stopped) = tokio::sync::watch::channel(false);
            let secure = https.map(|addr| {
                let mut names = https_name;
                names.extend((!addr.ip().is_unspecified()).then(|| addr.ip().to_string()));
                let options = tls::Options { own: https_cert.zip(https_key), folder: data.join("tls"), names };
                tokio::spawn(tls::serve(addr, options, app.clone(), stopped.clone()))
            });
            tokio::spawn(async move {
                tokio::select! {
                    _ = tokio::signal::ctrl_c() => {}
                    _ = stdin_closed(), if supervised => {}
                }
                println!("Closing; running machines keep running.");
                let _ = stop.send(true);
            });
            // The proxy speaks HTTPS with the browsers even if it does not say so.
            let app = if plain_http_behind_proxy { app.layer(axum::Extension(tls::Secured(true))) } else { app };
            axum::serve(listener, app.into_make_service_with_connect_info::<SocketAddr>())
                .with_graceful_shutdown(async move {
                    let _ = stopped.wait_for(|s| *s).await;
                })
                .await?;
            if let Some(s) = secure {
                s.await??;
            }
            autostart.abort();
            monitor.abort();
            watch.abort();
            moves.abort();
            manager.disconnect().await;
            drop(lock);
        }
    }
    Ok(())
}
