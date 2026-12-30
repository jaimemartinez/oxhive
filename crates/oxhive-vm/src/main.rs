#[path = "../../oxhive-supervisor/src/shared/threads.rs"]
mod threads;

#[cfg(not(test))]
#[macro_use]
#[path = "../../oxhive-supervisor/src/shared/say.rs"]
mod say;
mod typed;

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use oxhive_vm::{api, audit::{self, Audit, Limits}, audit_api, auth, confine, manager::{self, Manager, Places}, modules::Modules, networks::Net, qemu::{self, Tools}, tasks::Tasks, tls};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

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
        /// Name or address to include in the certificate; can be repeated
        #[arg(long, env = "OXHIVE_HTTPS_NAME", value_delimiter = ',', value_parser = tls::check_name, requires = "https", conflicts_with = "https_cert")]
        https_name: Vec<String>,
        /// Get the certificate for the names of --https-name, and renew it, from the authority with
        /// this ACME address. It has to reach this node at port 443, or see --https-acme-http
        #[arg(long, env = "OXHIVE_HTTPS_ACME", requires = "https_name")]
        https_acme: Option<String>,
        /// You have read the terms of that authority and accept them
        #[arg(long, env = "OXHIVE_HTTPS_ACME_AGREE", requires = "https_acme")]
        https_acme_agree: bool,
        /// Where the authority writes if something is wrong with the certificate
        #[arg(long, env = "OXHIVE_HTTPS_ACME_MAIL", requires = "https_acme")]
        https_acme_mail: Option<String>,
        /// Certificate in PEM of a private authority, to trust its ACME address
        #[arg(long, env = "OXHIVE_HTTPS_ACME_CA", requires = "https_acme")]
        https_acme_ca: Option<PathBuf>,
        /// Answer to the authority without encryption at this address, which it has to reach at port
        /// 80 (for example 0.0.0.0:80), or at the socket with this path, which somebody else leads port 80
        /// to. It is only open while a certificate is asked for
        #[arg(long, env = "OXHIVE_HTTPS_ACME_HTTP", requires = "https_acme")]
        https_acme_http: Option<tls::acme::Place>,
        /// Allows --listen on an address that other machines reach. Only for an HTTPS proxy in
        /// front: passwords travel unencrypted from it to here
        #[arg(long)]
        plain_http_behind_proxy: bool,
        /// Address or network of a proxy in front, whose Forwarded or X-Forwarded-For says who the
        /// client is; can be repeated. From anywhere else those headers count for nothing
        #[arg(long, env = "OXHIVE_TRUSTED_PROXY", value_delimiter = ',')]
        trusted_proxy: Vec<oxhive_vm::proxies::Net>,
        /// Folder containing qemu-system-x86_64 and qemu-img
        #[arg(long, env = "OXHIVE_QEMU_DIR")]
        qemu_dir: Option<PathBuf>,
        /// Accelerators in order of preference
        #[arg(long, value_delimiter = ',', default_value = if cfg!(target_os = "linux") { "kvm,tcg" } else if cfg!(windows) { "whpx,tcg" } else { "tcg" })]
        accel: Vec<String>,
        /// Data folder of oxhive-cluster (default: `cluster` in the data folder)
        #[arg(long, env = "OXHIVE_CLUSTER_DATA")]
        cluster_dir: Option<PathBuf>,
        /// Whether each QEMU and its helpers may only touch the files of their own machine (Linux)
        #[arg(long, env = "OXHIVE_CONFINEMENT", value_enum, default_value_t)]
        confinement: confine::Mode,
        /// Two machines never run at the same moment on the two halves of one core (Linux, SMT or Hyper-Threading). The node can do less work
        #[arg(long, env = "OXHIVE_CORES_APART")]
        cores_apart: bool,
        /// Folder for the backups, better on another drive (default: `backups` in the data folder)
        #[arg(long, env = "OXHIVE_BACKUP_DIR")]
        backup_dir: Option<PathBuf>,
        /// Address where paired nodes can move machines to this one, or manage it if allowed, for example 0.0.0.0:8445
        /// (default: what was chosen in the page, and until then machines can leave but not arrive)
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
        /// Where oxhive-volumes serves the VM manager, for disks on LVM or ZFS volumes
        #[arg(long, env = "OXHIVE_VOLUMES", default_value = "/run/oxhive-volumes/vm.sock")]
        volumes: PathBuf,
        /// Where oxhive-shares serves the VM manager: connecting network drives
        #[arg(long, env = "OXHIVE_SHARES", default_value = "/run/oxhive-shares/vm.sock")]
        shares: PathBuf,
        /// Where oxhive-folders serves the VM manager, for folders of the node inside the machines
        #[arg(long, env = "OXHIVE_FOLDERS", default_value = "/run/oxhive-folders/vm.sock")]
        folders: PathBuf,
        /// Where oxhive-node serves the VM manager: the health of the drives and the messages of the services
        #[arg(long, env = "OXHIVE_NODE_SERVICE", default_value = "/run/oxhive-node/vm.sock")]
        node_service: PathBuf,
        /// Where oxhive-mirror serves the VM manager: the two drives of the system
        #[arg(long, env = "OXHIVE_MIRROR", default_value = "/run/oxhive-mirror/vm.sock")]
        mirror: PathBuf,
        /// Where oxhive-devices serves the VM manager: the devices of the node that machines can have
        #[arg(long, env = "OXHIVE_DEVICES_SERVICE", default_value = "/run/oxhive-devices/vm.sock")]
        devices_service: PathBuf,
        /// Where oxhive-seal serves the VM manager: the key of the encrypted disks, wrapped with the TPM
        #[arg(long, env = "OXHIVE_SEAL", default_value = "/run/oxhive-seal/vm.sock")]
        seal: PathBuf,
        /// Where oxhive-keeper serves the VM manager: how the node is set up, and its repairs
        #[arg(long, env = "OXHIVE_KEEPER", default_value = "/run/oxhive-keeper/vm.sock")]
        keeper: PathBuf,
        /// Where oxhive-update serves the VM manager: changing the version of Oxhive
        #[arg(long, env = "OXHIVE_UPDATE_SERVICE", default_value = "/run/oxhive-update/vm.sock")]
        update_service: PathBuf,
        /// Where oxhive-trace serves the VM manager: following a packet, and captures
        #[arg(long, env = "OXHIVE_TRACE_SERVICE", default_value = "/run/oxhive-trace/vm.sock")]
        trace_service: PathBuf,
        /// Where oxhive-box serves the VM manager, for containers
        #[arg(long, env = "OXHIVE_BOXES", default_value = "/run/oxhive-box/vm.sock")]
        boxes: PathBuf,
        /// Most that the audit log takes, in MiB: the oldest part goes when there is no room
        #[arg(long, env = "OXHIVE_AUDIT_MIB", default_value_t = 64, value_parser = clap::value_parser!(u64).range(1..=1 << 20))]
        audit_mib: u64,
        /// Days that the audit log is kept (default: while there is room)
        #[arg(long, env = "OXHIVE_AUDIT_DAYS", value_parser = clap::value_parser!(u32).range(1..=36500))]
        audit_days: Option<u32>,
        /// Shut down cleanly when standard input closes
        #[arg(long)]
        supervised: bool,
    },
    /// Used by the server to hand over a backup to the machine that runs from it
    #[command(hide = true)]
    Feed { request: String },
    /// Used by the server for the backups in a drive that may hang, apart from everything else
    #[command(hide = true)]
    KeepFolder { dir: PathBuf },
    /// Used by the server to read the files inside a backup, apart from everything else
    #[command(hide = true)]
    ReadFiles { request: String },
    /// Used by the server to open a backup of Proxmox VE, apart from everything else
    #[command(hide = true)]
    ReadBackup,
    /// Shut down every running machine because the node is shutting down, once the server is
    /// closed. If the node is not shutting down it does nothing
    LeaveWithNode {
        /// Seconds for each machine; those that take longer are switched off
        #[arg(long, env = "OXHIVE_LEAVE_EACH", default_value_t = 90, value_parser = clap::value_parser!(u64).range(1..=3600))]
        each: u64,
        /// Seconds for all of them
        #[arg(long, env = "OXHIVE_LEAVE_ALL", default_value_t = 300, value_parser = clap::value_parser!(u64).range(1..=7200))]
        all: u64,
        /// Do it even if the node is not shutting down
        #[arg(long)]
        now: bool,
    },
    /// Change the password of a user (read from standard input), with the server stopped
    Passwd {
        #[arg(long, default_value = oxhive_vm::users::FIRST)]
        user: String,
        /// Also turn off the second factor, for someone who lost it
        #[arg(long)]
        drop_second_factor: bool,
        /// Also forget what is asked of everybody to sign in: a second factor, and how long a session lasts
        #[arg(long)]
        drop_sign_in_rules: bool,
        /// What comes is not the password but what hash-password gave
        #[arg(long)]
        hashed: bool,
    },
    /// Read a password and write what is kept of it, for the answers of the installer
    HashPassword,
    /// Takes the limits off the disks of a machine when standard input closes
    #[command(hide = true)]
    ReleaseDisks { of: String },
    /// Write what this version understands in the configuration of a machine, for its package
    #[command(hide = true)]
    Understands,
    /// Look at the audit log, also while the server runs
    Audit {
        #[command(subcommand)]
        command: AuditCmd,
    },
}

#[derive(Subcommand)]
enum AuditCmd {
    /// Check that no record was changed or removed; fails if so
    Verify {
        /// Last record kept somewhere else, as NUMBER:HASH: the log must still have it
        #[arg(long, value_parser = audit_api::parse_head)]
        head: Option<audit::Head>,
        /// Look at what a log server received from one node, a record in each line, and not at the log of this one
        #[arg(long, value_name = "FILE")]
        received: Option<PathBuf>,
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

fn main() -> Result<()> {
    // Before there are other threads: what it gives up, it gives up for one.
    #[cfg(target_os = "linux")]
    if std::env::args_os().nth(1).is_some_and(|a| a == confine::LAUNCHER) {
        confine::launcher::run();
    }
    manager::this_is_the_program();
    #[cfg(target_os = "linux")]
    if std::env::args_os().nth(1).is_some_and(|a| a == oxhive_vm::guard::GUARD) {
        oxhive_vm::guard::process::run();
    }
    #[cfg(target_os = "linux")]
    if std::env::args_os().nth(1).is_some_and(|a| a == confine::RELAY) {
        confine::relay::run();
    }
    #[cfg(target_os = "linux")]
    if std::env::args_os().nth(1).is_some_and(|a| a == oxhive_vm::tpm::keeper::KEEPER) {
        oxhive_vm::tpm::keeper::run();
    }
    let cli = Cli::parse();
    if matches!(cli.command, Cmd::Serve { .. }) {
        oxhive_vm::memory::prepare();
        oxhive_vm::memory::watch();
    }
    match &cli.command {
        Cmd::Feed { request } => oxhive_vm::manager::feed::main(request),
        Cmd::KeepFolder { dir } => manager::hands::main(dir),
        Cmd::ReadFiles { request } => oxhive_files::main(request),
        Cmd::ReadBackup => oxhive_files::read_vma(),
        _ => threads::run(serve(cli)),
    }
}

/// Two on the same data would damage it. The PID is for whoever has to close a server that hangs.
fn lock(data: &Path) -> std::io::Result<std::fs::File> {
    use std::io::Write;
    let mut f = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(data.join("lock"))?;
    f.try_lock()?;
    // With the drive full it cannot be written, and the lock is just as good.
    if let Err(e) = f.set_len(0).and_then(|()| write!(f, "{}", std::process::id())) {
        eprintln!("Warning: the number of this process could not be noted: {e}");
    }
    Ok(f)
}

/// The one before may still be ending, after an update or a crash: a few seconds, and no more.
async fn lock_soon(data: &Path) -> std::io::Result<std::fs::File> {
    let begun = Instant::now();
    loop {
        match lock(data) {
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock && begun.elapsed() < Duration::from_secs(5) => tokio::time::sleep(Duration::from_millis(100)).await,
            r => return r,
        }
    }
}

/// Waits for the server to close and, if it hangs, ends it: the machines are not its children.
async fn lock_after_server(data: &Path) -> Result<std::fs::File> {
    let begun = Instant::now();
    let mut ended = false;
    loop {
        let e = match lock(data) {
            Ok(f) => return Ok(f),
            Err(e) => e,
        };
        if begun.elapsed() > Duration::from_secs(20) {
            anyhow::bail!("the server does not let go of {}: {e}", data.display());
        }
        if begun.elapsed() > Duration::from_secs(10) && !ended {
            ended = true;
            let pid = std::fs::read_to_string(data.join("lock")).ok().and_then(|t| t.trim().parse().ok()).map(sysinfo::Pid::from_u32);
            let mut sys = sysinfo::System::new();
            if let Some(pid) = pid {
                sys.refresh_processes(sysinfo::ProcessesToUpdate::Some(&[pid]), true);
                if let Some(p) = sys.process(pid).filter(|p| p.name().to_string_lossy().starts_with("oxhive-vm")) {
                    println!("The server does not close; ending it");
                    p.kill();
                }
            }
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

/// Whether systemd is stopping the whole node. If it cannot be known, it is taken for granted:
/// shutting a machine down cleanly is better than having it killed.
async fn node_is_leaving() -> bool {
    let ask = tokio::process::Command::new("systemctl").arg("is-system-running").stdin(std::process::Stdio::null()).kill_on_drop(true).output();
    match tokio::time::timeout(Duration::from_secs(10), ask).await {
        Ok(Ok(out)) => match String::from_utf8_lossy(&out.stdout).trim() {
            "stopping" | "unknown" | "offline" | "" => true,
            other => {
                println!("The node is not shutting down ({other}): the machines keep running.");
                false
            }
        },
        _ => true,
    }
}

async fn serve(cli: Cli) -> Result<()> {
    use std::io::Write;
    if let Cmd::ReleaseDisks { of } = &cli.command {
        return manager::stand_guard(of).await;
    }
    // They need no data folder.
    if let Cmd::Understands = cli.command {
        writeln!(std::io::stdout(), "{}", manager::unread::understood().into_iter().collect::<Vec<_>>().join(" "))?;
        return Ok(());
    }
    if let Cmd::HashPassword = cli.command {
        let p = typed::secret("Password", true).await?;
        writeln!(std::io::stdout(), "{}", auth::hash_password(&p).map_err(|e| anyhow::anyhow!(e.message))?)?;
        return Ok(());
    }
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
        Cmd::KeepFolder { .. } | Cmd::ReadFiles { .. } | Cmd::ReadBackup | Cmd::Feed { .. } | Cmd::ReleaseDisks { .. } | Cmd::HashPassword | Cmd::Understands => unreachable!("done before"),
        Cmd::LeaveWithNode { each, all, now } => {
            if !now && !node_is_leaving().await {
                return Ok(());
            }
            let _lock = lock_after_server(&data).await?;
            // It creates nothing, so it needs neither QEMU nor the drive of the backups.
            let tools = Tools { system: PathBuf::new(), img: PathBuf::new(), uefi: None, secure: None, swtpm: None, arm: Default::default(), confine: Default::default(), templates: Default::default() };
            let manager = Manager::new(data.clone(), data.join("backups"), tools, vec![])?;
            // Nor the module of the volumes: the machines already have theirs open.
            manager.use_volumes(PathBuf::new());
            let tasks = Arc::new(Tasks::load(data.join("tasks.jsonl")));
            tasks.audit.limit(Limits::NONE);
            audit_api::know_names(&tasks.audit, &manager);
            manager.leave_with_node(&tasks, manager::Limits { each: Duration::from_secs(each), all: Duration::from_secs(all) }).await;
            tasks.audit.close();
            println!("Done.");
        }
        Cmd::Passwd { user, drop_second_factor, drop_sign_in_rules, hashed } => {
            // A running server would overwrite the change.
            let _lock = lock(&data).context("stop Oxhive first: it is using this data folder")?;
            let p = typed::secret(if hashed { "Hash of the new password" } else { "New password" }, !hashed).await?;
            let linked = oxhive_vm::users::load(&data)?.is_some_and(|u| u.get(&user).is_some_and(|u| u.company.is_some()));
            let fields = [("name", user.as_str().into()), ("drop_second_factor", drop_second_factor.into()), ("drop_sign_in_rules", drop_sign_in_rules.into()), ("unlinks_company_account", linked.into())];
            let set = if hashed { auth::set_hash } else { auth::set_password };
            let change = || {
                set(&data, &user, &p, drop_second_factor)?;
                if drop_sign_in_rules { auth::signing::forget(&data) } else { Ok(()) }
            };
            audit_api::from_command(&Audit::new(data.join("audit")), "cli.passwd", &fields, change).map_err(|e| anyhow::anyhow!(e.message))?;
            eprintln!("Password changed; the API tokens of {user} are revoked.");
        }
        Cmd::Audit { command: AuditCmd::Verify { head, received } } => {
            anyhow::ensure!(audit_api::verify_command(&data.join("audit"), head, received.as_deref())?, "the audit log is not as it was written");
        }
        Cmd::Serve { listen, https, https_cert, https_key, https_name, https_acme, https_acme_agree, https_acme_mail, https_acme_ca, https_acme_http, plain_http_behind_proxy, trusted_proxy, qemu_dir, accel, cluster_dir, confinement, cores_apart, backup_dir, backup_key_file, backup_copy_dir, backup_copy_key_file, node_listen, supervisor, net, net_token_file, audit_mib, audit_days, volumes, shares, folders, node_service, devices_service, trace_service, seal, keeper, mirror, update_service, boxes, supervised } => {
            qemu::keep_stdio_private();
            tls::check_plain(listen, plain_http_behind_proxy)?;
            let authority = https_acme.map(|a| tls::acme::Authority::new(&a, https_acme_agree, https_acme_mail, https_acme_ca.as_deref(), https_acme_http, &https_name)).transpose()?;
            // Two servers on the same disks would corrupt them.
            let lock = lock_soon(&data).await.map_err(|e| match e.kind() {
                std::io::ErrorKind::WouldBlock => anyhow::anyhow!("another Oxhive is already using this data folder"),
                _ => anyhow::Error::from(e).context(format!("cannot lock {}", data.join("lock").display())),
            })?;
            #[cfg(target_os = "linux")]
            if supervised {
                match oxhive_vm::kept::keep_program() {
                    Ok(bytes) => println!("The program stays in memory: {} MiB", bytes.div_ceil(1 << 20)),
                    Err(e) => eprintln!("Warning: the program cannot be kept in memory ({e}): if the node runs out, the page may take long to answer"),
                }
            }

            if cores_apart {
                confine::keep_cores_apart();
            }
            let tools = Tools { confine: confinement, ..Tools::find(qemu_dir.as_deref())? };
            let (auth, generated) = auth::Auth::load(&data)?;
            let auth = Arc::new(auth);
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
            manager.use_volumes(volumes);
            manager.use_shares(shares);
            manager.use_folders(folders);
            manager.use_node_service(node_service);
            manager.use_mirror(mirror);
            manager.use_devices_service(devices_service);
            manager.use_sealer(seal);
            manager.use_keeper(keeper);
            manager.use_update_service(update_service);
            manager.use_trace_service(trace_service);
            manager.delete_old_captures();
            manager.use_boxes(boxes);
            let tasks = Arc::new(Tasks::load(data.join("tasks.jsonl")));
            let audit = tasks.audit.clone();
            audit.limit(Limits { total: audit_mib << 20, days: audit_days });
            audit_api::know_names(&audit, &manager);
            manager.use_audit(audit.clone());
            manager.use_people(&auth);
            manager.tell_identities(&tasks);
            manager.use_tasks(tasks.clone());
            let started = audit::Draft::new("server.start", audit::Actor::System).field("version", env!("CARGO_PKG_VERSION"));
            audit.event(started, audit::Outcome::Ok).await;
            tokio::spawn(audit.clone().tend());
            tokio::spawn(audit.clone().send_away());
            let monitor = tokio::spawn(manager.clone().monitor());
            tokio::spawn(manager.clone().watch_ports());
            tokio::spawn(manager.clone().watch_shared());
            tokio::spawn(manager.clone().follow_guests());
            tokio::spawn(manager.clone().follow_shared());
            tokio::spawn(manager.clone().follow_usage());
            manager.share_node();
            tokio::spawn(manager.clone().follow_shares());
            tokio::spawn(manager.clone().follow_ends());
            tokio::spawn(manager.clone().follow_memory());
            tokio::spawn(manager.clone().follow_boxes(tasks.clone()));
            tokio::spawn(manager.clone().schedule_backups(tasks.clone()));
            tokio::spawn(manager.clone().check_backups(tasks.clone()));
            tokio::spawn(manager.clone().schedule_snapshots(tasks.clone()));
            tokio::spawn(manager.clone().follow_arrivals());
            let watch = tokio::spawn(manager.clone().watch_storage());
            manager.follow_downloads(&tasks);
            tokio::spawn(manager.clone().follow_drives());
            tokio::spawn(manager.clone().follow_devices());
            tokio::spawn(manager.clone().follow_setup());
            tokio::spawn(manager.clone().follow_ups(tasks.clone()));
            tokio::spawn(manager.clone().keep_copies(tasks.clone()));
            tokio::spawn(manager.clone().keep_replicas());
            tokio::spawn(manager.clone().follow_site());
            tokio::spawn(manager.clone().follow_plans(tasks.clone()));
            tokio::spawn(manager.clone().schedule_trials(tasks.clone()));
            tokio::spawn(manager.clone().keep_keys());
            let autostart = tokio::spawn(manager.clone().autostart(tasks.clone()));

            let listener = tokio::net::TcpListener::bind(listen).await?;
            println!("Oxhive at http://{}  (data: {})", listener.local_addr()?, data.display());
            if let Some(p) = generated {
                println!("First start. User: admin  Password: {p}");
                println!("Write it down: it will not be shown again. Change it in \"My account\".");
            }
            let modules = Modules { cluster_dir: cluster_dir.unwrap_or_else(|| data.join("cluster")), supervisor };
            tokio::spawn(auth.clone().follow_directory(audit.clone()));
            let modules = Arc::new(modules);
            tokio::spawn(oxhive_vm::vote_api::keep_telling(manager.clone(), modules.clone()));
            let parts = api::App { manager: manager.clone(), tasks: tasks.clone(), auth, modules };
            tokio::spawn(oxhive_vm::vpn_api::keep(parts.clone()));
            tokio::spawn(oxhive_vm::actions_api::keep(parts.clone()));
            let app = api::router(parts.clone());
            let secure = https.map(|addr| {
                let mut names = https_name;
                names.extend((!addr.ip().is_unspecified()).then(|| addr.ip().to_string()));
                (addr, tls::Certs::new(tls::Options { own: https_cert.zip(https_key), folder: data.join("tls"), names, authority }))
            });
            // For its page.
            let app = match &secure {
                Some((_, certs)) => app.layer(axum::Extension(certs.clone())),
                None => app,
            };
            oxhive_vm::remote::open(&manager, app.clone());
            oxhive_vm::open_rollouts(&parts, app.clone());
            // Only now: finishing a move frees an id, and the router says what that takes.
            let moves = tokio::spawn(manager.clone().follow_moves(tasks.clone()));
            if let Some(address) = node_listen {
                let l = tokio::net::TcpListener::bind(address).await.with_context(|| format!("could not listen at {address} for other nodes"))?;
                tokio::spawn(manager.clone().serve_nodes(l, tasks.clone()));
            } else {
                manager.reopen_to_nodes(tasks.clone()).await;
            }
            let proxies = oxhive_vm::proxies::Proxies::new(trusted_proxy);
            let (stop, stopped) = tokio::sync::watch::channel(false);
            let secure = secure.map(|(addr, certs)| tokio::spawn(tls::serve(addr, certs, app.clone(), proxies.clone(), stopped.clone())));
            tokio::spawn(async move {
                tokio::select! {
                    _ = tokio::signal::ctrl_c() => {}
                    _ = stdin_closed(), if supervised => {}
                }
                println!("Closing; running machines keep running.");
                let _ = stop.send(true);
            });
            // The proxy speaks HTTPS with the browsers even if it does not say so.
            let secured = plain_http_behind_proxy.then_some(tls::Secured(true));
            tls::serve_plain(listener, app, proxies, secured, stopped).await;
            if let Some(s) = secure {
                s.await??;
            }
            autostart.abort();
            monitor.abort();
            watch.abort();
            moves.abort();
            manager.save_box_usage().await;
            manager.disconnect().await;
            audit.event_now(audit::Draft::new("server.stop", audit::Actor::System), audit::Outcome::Ok);
            audit.let_out(std::time::Duration::from_secs(2)).await;
            audit.close();
            drop(lock);
        }
    }
    Ok(())
}
