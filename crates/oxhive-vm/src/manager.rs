//! Ciclo de vida de las máquinas virtuales.
//!
//! Regla principal: una VM se considera parada solo cuando su proceso ha muerto.
//! Mientras exista, no se tocan sus discos aunque QMP no responda.

use crate::error::{Error, Result};
use crate::model::{Disk, Firmware, MAX_DISKS, MAX_ID, MIN_ID, Network, Settings, Vm, is_safe_name};
use crate::qemu::{self, Tools, build_args, disk_path, process_name};
use crate::qmp::{self, Endpoint};
use anyhow::Context;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};
use tokio::process::Command;

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Runtime {
    pid: u32,
    qmp: Endpoint,
    #[serde(skip, default = "unknown")]
    status: String,
    #[serde(skip)]
    cpu: f32,
    #[serde(skip)]
    memory: u64,
}

fn unknown() -> String {
    "unknown".into()
}

struct Entry {
    vm: RwLock<Vm>,
    runtime: RwLock<Option<Runtime>>,
    /// Serializa las operaciones que cambian la VM.
    op: tokio::sync::Mutex<()>,
    qmp: tokio::sync::Mutex<qmp::Connection>,
}

#[derive(Serialize)]
pub struct VmView {
    #[serde(flatten)]
    vm: Vm,
    status: String,
    /// Porcentaje sobre el total de núcleos asignados.
    cpu_percent: f32,
    memory_used: u64,
}

#[derive(Serialize)]
pub struct Snapshot {
    name: String,
    created: u64,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum Input {
    Key { code: String, down: bool },
    /// Coordenadas absolutas, 0..=32767.
    Move { x: u16, y: u16 },
    Button { button: Button, down: bool },
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Button {
    Left,
    Middle,
    Right,
    WheelUp,
    WheelDown,
}

pub struct Manager {
    pub data: PathBuf,
    tools: Tools,
    accel: Vec<String>,
    vms: RwLock<BTreeMap<u32, Arc<Entry>>>,
    create: tokio::sync::Mutex<()>,
    sys: Mutex<System>,
}

pub fn write_atomic(path: &Path, bytes: &[u8]) -> anyhow::Result<()> {
    use std::io::Write;
    let tmp = path.with_extension("tmp");
    let mut f = std::fs::File::create(&tmp).with_context(|| format!("no se pudo escribir {}", tmp.display()))?;
    f.write_all(bytes)?;
    f.sync_all()?;
    drop(f);
    std::fs::rename(&tmp, path)?;
    Ok(())
}

impl Entry {
    fn new(vm: Vm, runtime: Option<Runtime>) -> Arc<Self> {
        Arc::new(Self { vm: RwLock::new(vm), runtime: RwLock::new(runtime), op: Default::default(), qmp: Default::default() })
    }

    fn vm(&self) -> Vm {
        self.vm.read().unwrap().clone()
    }

    fn runtime(&self) -> Option<Runtime> {
        self.runtime.read().unwrap().clone()
    }

    fn require_stopped(&self) -> Result<()> {
        match self.runtime() {
            None => Ok(()),
            Some(_) => Err(Error::conflict("La máquina debe estar parada para hacer esto")),
        }
    }

    async fn qmp(&self, cmd: &str, args: Option<Value>) -> Result<Value> {
        let rt = self.runtime().ok_or_else(|| Error::conflict("La máquina no está en marcha"))?;
        Ok(self.qmp.lock().await.execute(&rt.qmp, cmd, args).await?)
    }
}

impl Manager {
    pub fn new(data: PathBuf, tools: Tools, accel: Vec<String>) -> anyhow::Result<Arc<Self>> {
        for d in ["vms", "iso"] {
            std::fs::create_dir_all(data.join(d))?;
        }
        let mut vms = BTreeMap::new();
        for e in std::fs::read_dir(data.join("vms"))? {
            let dir = e?.path();
            let Some(id) = dir.file_name().and_then(|n| n.to_str()).and_then(|n| n.parse::<u32>().ok()) else {
                continue;
            };
            let file = dir.join("config.json");
            if !file.exists() {
                eprintln!("Aviso: {} no tiene config.json, se ignora", dir.display());
                continue;
            }
            let vm: Vm = serde_json::from_slice(&std::fs::read(&file)?)
                .with_context(|| format!("configuración dañada: {}", file.display()))?;
            anyhow::ensure!(vm.id == id, "el id de {} no coincide con su carpeta", file.display());
            // VMs que siguieron en marcha tras cerrar el servidor; el sondeo confirma si aún viven.
            let rt = std::fs::read(dir.join("runtime.json")).ok().and_then(|b| serde_json::from_slice(&b).ok());
            vms.insert(id, Entry::new(vm, rt));
        }
        Ok(Arc::new(Self {
            data,
            tools,
            accel,
            vms: RwLock::new(vms),
            create: Default::default(),
            sys: Mutex::new(System::new()),
        }))
    }

    fn vm_dir(&self, id: u32) -> PathBuf {
        self.data.join("vms").join(id.to_string())
    }

    pub fn iso_dir(&self) -> PathBuf {
        self.data.join("iso")
    }

    fn entry(&self, id: u32) -> Result<Arc<Entry>> {
        let vms = self.vms.read().unwrap();
        vms.get(&id).cloned().ok_or_else(|| Error::not_found(format!("No existe la máquina {id}")))
    }

    fn entries(&self) -> Vec<Arc<Entry>> {
        self.vms.read().unwrap().values().cloned().collect()
    }

    fn save(&self, entry: &Entry, vm: Vm) -> Result<()> {
        write_atomic(&self.vm_dir(vm.id).join("config.json"), &serde_json::to_vec_pretty(&vm)?)?;
        *entry.vm.write().unwrap() = vm;
        Ok(())
    }

    fn view_of(entry: &Entry) -> VmView {
        let vm = entry.vm();
        let rt = entry.runtime();
        VmView {
            status: rt.as_ref().map_or("stopped".into(), |r| r.status.clone()),
            cpu_percent: rt.as_ref().map_or(0.0, |r| (r.cpu / vm.settings.cores as f32).min(100.0)),
            memory_used: rt.as_ref().map_or(0, |r| r.memory),
            vm,
        }
    }

    pub fn list(&self) -> Vec<VmView> {
        self.entries().iter().map(|e| Self::view_of(e)).collect()
    }

    pub fn view(&self, id: u32) -> Result<VmView> {
        Ok(Self::view_of(&*self.entry(id)?))
    }

    pub fn node(&self) -> Value {
        let sys = self.sys.lock().unwrap();
        json!({
            "hostname": System::host_name(),
            "os": System::long_os_version(),
            "uptime": System::uptime(),
            "cores": sys.cpus().len(),
            "cpu_percent": sys.global_cpu_usage(),
            "memory_total": sys.total_memory(),
            "memory_used": sys.used_memory(),
            "version": env!("CARGO_PKG_VERSION"),
            "uefi_supported": self.tools.uefi.is_some(),
            "bridge_supported": cfg!(target_os = "linux"),
        })
    }

    // ---- Procesos ----

    /// Uso de CPU y memoria si `pid` sigue siendo un proceso de QEMU.
    fn probe(&self, pid: u32) -> Option<(f32, u64)> {
        let pid = Pid::from_u32(pid);
        let mut sys = self.sys.lock().unwrap();
        let kind = ProcessRefreshKind::nothing().with_cpu().with_memory();
        sys.refresh_processes_specifics(ProcessesToUpdate::Some(&[pid]), true, kind);
        let p = sys.process(pid)?;
        p.name().to_string_lossy().starts_with("qemu-system").then(|| (p.cpu_usage(), p.memory()))
    }

    fn clear_runtime(&self, entry: &Entry, pid: u32) {
        let mut rt = entry.runtime.write().unwrap();
        // Puede haberse reiniciado entretanto con otro proceso.
        if rt.as_ref().is_some_and(|r| r.pid == pid) {
            let _ = std::fs::remove_file(self.vm_dir(entry.vm().id).join("runtime.json"));
            *rt = None;
        }
    }

    /// Actualiza estado y métricas de una VM.
    async fn refresh(&self, entry: &Entry) {
        let Some(rt) = entry.runtime() else { return };
        let Some((cpu, memory)) = self.probe(rt.pid) else {
            return self.clear_runtime(entry, rt.pid);
        };
        let status = match entry.qmp("query-status", None).await {
            Ok(v) => v["status"].as_str().unwrap_or("unknown").to_string(),
            Err(_) => unknown(),
        };
        if let Some(r) = entry.runtime.write().unwrap().as_mut()
            && r.pid == rt.pid
        {
            (r.cpu, r.memory, r.status) = (cpu, memory, status);
        }
    }

    /// Descarta datos de ejecución heredados cuyo PID pertenece ya a otra cosa.
    async fn adopt(&self) {
        for e in self.entries() {
            let Some(rt) = e.runtime() else { continue };
            if self.probe(rt.pid).is_none() {
                self.clear_runtime(&e, rt.pid);
            } else if let Ok(v) = e.qmp("query-name", None).await
                && v["name"] != process_name(e.vm().id)
            {
                self.clear_runtime(&e, rt.pid);
            }
        }
    }

    pub async fn monitor(self: Arc<Self>) {
        self.adopt().await;
        loop {
            {
                let mut sys = self.sys.lock().unwrap();
                sys.refresh_cpu_usage();
                sys.refresh_memory();
            }
            for e in self.entries() {
                self.refresh(&e).await;
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
    }

    /// Suelta las conexiones con QEMU para que otro proceso pueda tomar el control.
    pub async fn disconnect(&self) {
        for e in self.entries() {
            e.qmp.lock().await.close();
        }
    }

    // ---- Creación y configuración ----

    fn check_iso(&self, s: &Settings) -> Result<()> {
        match &s.iso {
            Some(iso) if !self.iso_dir().join(iso).is_file() => Err(Error::bad(format!("No existe la ISO {iso}"))),
            _ => Ok(()),
        }
    }

    async fn create_disk(&self, dir: &Path, index: usize, disk: &Disk) -> Result<()> {
        let path = disk_path(dir, index);
        if path.exists() {
            return Err(Error::conflict(format!("Ya existe {}", path.display())));
        }
        let size = format!("{}G", disk.size_gib);
        qemu::img(&self.tools, ["create".as_ref(), "-q".as_ref(), "-f".as_ref(), "qcow2".as_ref(), path.as_os_str(), size.as_ref()])
            .await?;
        Ok(())
    }

    pub async fn create(&self, id: Option<u32>, settings: Settings, disks: Vec<Disk>) -> Result<u32> {
        settings.validate()?;
        self.check_iso(&settings)?;
        if disks.len() > MAX_DISKS {
            return Err(Error::bad(format!("Máximo {MAX_DISKS} discos")));
        }
        disks.iter().try_for_each(Disk::validate)?;

        let _guard = self.create.lock().await;
        let free = |id: u32| !self.vms.read().unwrap().contains_key(&id) && !self.vm_dir(id).exists();
        let id = match id {
            Some(id) if !(MIN_ID..=MAX_ID).contains(&id) => {
                return Err(Error::bad(format!("El id debe estar entre {MIN_ID} y {MAX_ID}")));
            }
            Some(id) if !free(id) => return Err(Error::conflict(format!("El id {id} ya está en uso"))),
            Some(id) => id,
            None => (MIN_ID..=MAX_ID).find(|id| free(*id)).ok_or_else(|| Error::conflict("No quedan ids libres"))?,
        };

        let dir = self.vm_dir(id);
        std::fs::create_dir(&dir)?;
        let build = async {
            for (i, d) in disks.iter().enumerate() {
                self.create_disk(&dir, i, d).await?;
            }
            let vm = Vm { id, settings, disks: disks.clone() };
            let entry = Entry::new(vm.clone(), None);
            self.save(&entry, vm)?;
            Ok(entry)
        };
        match build.await {
            Ok(entry) => {
                self.vms.write().unwrap().insert(id, entry);
                Ok(id)
            }
            Err(e) => {
                // La carpeta la acabamos de crear nosotros.
                let _ = std::fs::remove_dir_all(&dir);
                Err(e)
            }
        }
    }

    pub async fn update(&self, id: u32, settings: Settings) -> Result<()> {
        settings.validate()?;
        self.check_iso(&settings)?;
        let e = self.entry(id)?;
        let _op = e.op.lock().await;
        e.require_stopped()?;
        self.save(&e, Vm { settings, ..e.vm() })
    }

    pub async fn delete(&self, id: u32) -> Result<()> {
        let e = self.entry(id)?;
        let _op = e.op.lock().await;
        e.require_stopped()?;
        // Se quita antes de la lista para que nadie la arranque a medio borrar.
        self.vms.write().unwrap().remove(&id);
        if let Err(err) = tokio::fs::remove_dir_all(self.vm_dir(id)).await {
            if self.vm_dir(id).join("config.json").exists() {
                self.vms.write().unwrap().insert(id, e.clone());
            }
            return Err(err.into());
        }
        Ok(())
    }

    pub async fn add_disk(&self, id: u32, disk: Disk) -> Result<()> {
        disk.validate()?;
        let e = self.entry(id)?;
        let _op = e.op.lock().await;
        e.require_stopped()?;
        let mut vm = e.vm();
        if vm.disks.len() >= MAX_DISKS {
            return Err(Error::bad(format!("Máximo {MAX_DISKS} discos")));
        }
        self.create_disk(&self.vm_dir(id), vm.disks.len(), &disk).await?;
        vm.disks.push(disk);
        self.save(&e, vm)
    }

    pub async fn resize_disk(&self, id: u32, index: usize, size_gib: u64) -> Result<()> {
        let e = self.entry(id)?;
        let _op = e.op.lock().await;
        e.require_stopped()?;
        let mut vm = e.vm();
        let disk = vm.disks.get_mut(index).ok_or_else(|| Error::not_found("No existe ese disco"))?;
        if size_gib <= disk.size_gib {
            return Err(Error::bad("Los discos solo se pueden ampliar"));
        }
        disk.size_gib = size_gib;
        disk.validate()?;
        let path = disk_path(&self.vm_dir(id), index);
        let size = format!("{size_gib}G");
        qemu::img(&self.tools, ["resize".as_ref(), "-q".as_ref(), "-f".as_ref(), "qcow2".as_ref(), path.as_os_str(), size.as_ref()])
            .await?;
        self.save(&e, vm)
    }

    // ---- Encendido ----

    fn pick_endpoint(&self, id: u32) -> anyhow::Result<Endpoint> {
        if cfg!(unix) {
            let path = self.vm_dir(id).join("qmp.sock");
            return Ok(Endpoint::Unix(path.to_string_lossy().into_owned()));
        }
        let l = std::net::TcpListener::bind(("127.0.0.1", 0))?;
        Ok(Endpoint::Tcp(l.local_addr()?.port()))
    }

    pub async fn start(self: &Arc<Self>, id: u32) -> Result<()> {
        let e = self.entry(id)?;
        let _op = e.op.lock().await;
        if e.runtime().is_some() {
            return Err(Error::conflict("La máquina ya está en marcha"));
        }
        // Pudo borrarse mientras esperábamos el turno.
        self.entry(id)?;
        let vm = e.vm();
        self.check_iso(&vm.settings)?;
        if let Network::User { forwards } = &vm.settings.network {
            for f in forwards {
                if std::net::TcpListener::bind(("127.0.0.1", f.host)).is_err() {
                    return Err(Error::conflict(format!("El puerto {} del host está ocupado", f.host)));
                }
            }
        }

        let dir = self.vm_dir(id);
        if vm.settings.firmware == Firmware::Uefi {
            let (_, template) =
                self.tools.uefi.as_ref().ok_or_else(|| Error::bad("No encuentro el firmware UEFI de QEMU en este equipo"))?;
            let vars = qemu::vars_path(&dir);
            if !vars.exists() {
                // Por contenido y no con copy(): la plantilla puede ser de solo lectura.
                write_atomic(&vars, &std::fs::read(template)?)?;
            }
        }
        let endpoint = self.pick_endpoint(id)?;
        let log_path = dir.join("qemu.log");
        let log = std::fs::File::create(&log_path)?;
        let mut cmd = Command::new(&self.tools.system);
        let code = self.tools.uefi.as_ref().map(|(code, _)| code.as_path());
        cmd.args(build_args(&vm, &dir, &self.iso_dir(), &endpoint, &self.accel, code))
            .stdin(Stdio::null())
            .stdout(log.try_clone()?)
            .stderr(log);
        qemu::detach(&mut cmd);
        let mut child = cmd.spawn().context("no se pudo ejecutar QEMU")?;
        let pid = child.id().context("QEMU terminó al arrancar")?;
        let rt = Runtime { pid, qmp: endpoint, status: "starting".into(), cpu: 0.0, memory: 0 };
        if let Err(err) = write_atomic(&dir.join("runtime.json"), &serde_json::to_vec(&rt)?) {
            let _ = child.kill().await;
            return Err(err.into());
        }
        e.qmp.lock().await.close();
        *e.runtime.write().unwrap() = Some(rt);

        let deadline = Instant::now() + Duration::from_secs(20);
        let failure = loop {
            if child.try_wait()?.is_some() {
                let text = std::fs::read(&log_path).unwrap_or_default();
                break format!("QEMU terminó al arrancar: {}", String::from_utf8_lossy(&text).trim());
            }
            if e.qmp("query-status", None).await.is_ok() {
                let (this, e2) = (self.clone(), e.clone());
                tokio::spawn(async move {
                    let _ = child.wait().await;
                    this.clear_runtime(&e2, pid);
                });
                self.refresh(&e).await;
                return Ok(());
            }
            if Instant::now() > deadline {
                let _ = child.kill().await;
                break "QEMU no respondió tras arrancar".to_string();
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        };
        self.clear_runtime(&e, pid);
        Err(anyhow::anyhow!(failure).into())
    }

    /// Apagado inmediato, como quitar el cable.
    pub async fn stop(&self, id: u32) -> Result<()> {
        let e = self.entry(id)?;
        let _op = e.op.lock().await;
        let rt = e.runtime().ok_or_else(|| Error::conflict("La máquina ya está parada"))?;
        let _ = e.qmp("quit", None).await;
        for i in 0..100 {
            if self.probe(rt.pid).is_none() {
                self.clear_runtime(&e, rt.pid);
                return Ok(());
            }
            if i == 50
                && let Some(p) = self.sys.lock().unwrap().process(Pid::from_u32(rt.pid))
            {
                p.kill();
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        Err(anyhow::anyhow!("El proceso {} de QEMU no termina", rt.pid).into())
    }

    /// Pide el apagado por ACPI y espera a que el sistema invitado lo complete.
    pub async fn shutdown(&self, id: u32) -> Result<()> {
        let e = self.entry(id)?;
        let pid = e.runtime().ok_or_else(|| Error::conflict("La máquina ya está parada"))?.pid;
        self.command(id, "system_powerdown").await?;
        // Sin retener `op`: así se puede forzar la parada mientras tanto.
        for _ in 0..120 {
            if e.runtime().is_none_or(|r| r.pid != pid) {
                return Ok(());
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        Err(anyhow::anyhow!("El sistema invitado no se apagó en 60 s; puedes forzar la parada").into())
    }

    /// Órdenes QMP simples: `stop`, `cont`, `system_reset`, `system_powerdown`.
    pub async fn command(&self, id: u32, cmd: &str) -> Result<()> {
        let e = self.entry(id)?;
        let _op = e.op.lock().await;
        e.qmp(cmd, None).await?;
        self.refresh(&e).await;
        Ok(())
    }

    // ---- Instantáneas (con la VM parada) ----

    async fn disk_snapshots(&self, path: &Path) -> Result<Vec<Snapshot>> {
        let out = qemu::img(&self.tools, ["info".as_ref(), "--output=json".as_ref(), path.as_os_str()]).await?;
        let info: Value = serde_json::from_str(&out)?;
        let list = info["snapshots"].as_array().cloned().unwrap_or_default();
        Ok(list
            .iter()
            .map(|s| Snapshot {
                name: s["name"].as_str().unwrap_or_default().into(),
                created: s["date-sec"].as_u64().unwrap_or(0),
            })
            .collect())
    }

    pub async fn snapshots(&self, id: u32) -> Result<Vec<Snapshot>> {
        let e = self.entry(id)?;
        let _op = e.op.lock().await;
        e.require_stopped()?;
        if e.vm().disks.is_empty() {
            return Ok(vec![]);
        }
        self.disk_snapshots(&disk_path(&self.vm_dir(id), 0)).await
    }

    async fn snapshot_cmd(&self, flag: &str, name: &str, path: &Path) -> Result<()> {
        qemu::img(&self.tools, ["snapshot".as_ref(), flag.as_ref(), name.as_ref(), path.as_os_str()]).await?;
        Ok(())
    }

    /// Comprueba el estado y devuelve, por disco, si ya contiene la instantánea.
    async fn snapshot_presence(&self, e: &Entry, name: &str) -> Result<Vec<(PathBuf, bool)>> {
        e.require_stopped()?;
        // Sin dígitos solos: qemu-img los confundiría con el id interno.
        if !is_safe_name(name, 40) || name.bytes().all(|b| b.is_ascii_digit()) {
            return Err(Error::bad("Nombre no válido: hasta 40 letras, números, «.», «-» o «_», con alguna letra"));
        }
        let vm = e.vm();
        if vm.disks.is_empty() {
            return Err(Error::bad("La máquina no tiene discos"));
        }
        let mut out = vec![];
        for i in 0..vm.disks.len() {
            let p = disk_path(&self.vm_dir(vm.id), i);
            let has = self.disk_snapshots(&p).await?.iter().any(|s| s.name == name);
            out.push((p, has));
        }
        Ok(out)
    }

    pub async fn snapshot_create(&self, id: u32, name: &str) -> Result<()> {
        let e = self.entry(id)?;
        let _op = e.op.lock().await;
        let disks = self.snapshot_presence(&e, name).await?;
        if disks.iter().any(|(_, has)| *has) {
            return Err(Error::conflict(format!("Ya existe la instantánea {name}")));
        }
        for (i, (p, _)) in disks.iter().enumerate() {
            if let Err(err) = self.snapshot_cmd("-c", name, p).await {
                for (p, _) in &disks[..i] {
                    let _ = self.snapshot_cmd("-d", name, p).await;
                }
                return Err(err);
            }
        }
        Ok(())
    }

    pub async fn snapshot_rollback(&self, id: u32, name: &str) -> Result<()> {
        let e = self.entry(id)?;
        let _op = e.op.lock().await;
        let disks = self.snapshot_presence(&e, name).await?;
        if !disks.iter().all(|(_, has)| *has) {
            return Err(Error::conflict(format!("La instantánea {name} no existe en todos los discos")));
        }
        for (p, _) in &disks {
            self.snapshot_cmd("-a", name, p).await?;
        }
        // Volver atrás puede cambiar el tamaño del disco si se amplió después.
        let mut vm = e.vm();
        for (d, (p, _)) in vm.disks.iter_mut().zip(&disks) {
            let out = qemu::img(&self.tools, ["info".as_ref(), "--output=json".as_ref(), p.as_os_str()]).await?;
            if let Some(b) = serde_json::from_str::<Value>(&out)?["virtual-size"].as_u64() {
                d.size_gib = b >> 30;
            }
        }
        self.save(&e, vm)
    }

    pub async fn snapshot_delete(&self, id: u32, name: &str) -> Result<()> {
        let e = self.entry(id)?;
        let _op = e.op.lock().await;
        let disks = self.snapshot_presence(&e, name).await?;
        if !disks.iter().any(|(_, has)| *has) {
            return Err(Error::not_found(format!("No existe la instantánea {name}")));
        }
        for (p, _) in disks.iter().filter(|(_, has)| *has) {
            self.snapshot_cmd("-d", name, p).await?;
        }
        Ok(())
    }

    // ---- Consola ----

    /// Captura de pantalla en PNG.
    pub async fn screen(&self, id: u32) -> Result<Vec<u8>> {
        let e = self.entry(id)?;
        let rt = e.runtime().ok_or_else(|| Error::conflict("La máquina no está en marcha"))?;
        let path = self.vm_dir(id).join("screen.png");
        // El cerrojo cubre también la lectura para no mezclar capturas simultáneas.
        let mut qmp = e.qmp.lock().await;
        let args = json!({ "filename": path.to_string_lossy(), "format": "png" });
        qmp.execute(&rt.qmp, "screendump", Some(args)).await?;
        Ok(tokio::fs::read(&path).await?)
    }

    pub async fn input(&self, id: u32, events: Vec<Input>) -> Result<()> {
        if events.is_empty() {
            return Ok(());
        }
        let mut out = vec![];
        for ev in events {
            match ev {
                Input::Key { code, down } => out.push(
                    json!({"type":"key","data":{"down":down,"key":{"type":"qcode","data":code}}}),
                ),
                Input::Move { x, y } => {
                    for (axis, v) in [("x", x), ("y", y)] {
                        out.push(json!({"type":"abs","data":{"axis":axis,"value":v.min(32767)}}));
                    }
                }
                Input::Button { button, down } => {
                    out.push(json!({"type":"btn","data":{"down":down,"button":button}}));
                }
            }
        }
        self.entry(id)?.qmp("input-send-event", Some(json!({ "events": out }))).await?;
        Ok(())
    }

    pub fn iso_in_use(&self, name: &str) -> Option<u32> {
        self.entries().iter().map(|e| e.vm()).find(|v| v.settings.iso.as_deref() == Some(name)).map(|v| v.id)
    }
}
