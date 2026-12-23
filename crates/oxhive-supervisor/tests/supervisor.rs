use oxhive_supervisor::config::{Config, HealthUrl, Log, Module, Policy};
use oxhive_supervisor::http;
use oxhive_supervisor::supervisor::{ModuleStatus, State, Supervisor};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

struct Dir(PathBuf);
impl Dir {
    fn new() -> Self {
        static N: AtomicU32 = AtomicU32::new(0);
        let d = std::env::temp_dir().join(format!("oxhive-sup-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
        std::fs::create_dir_all(&d).unwrap();
        Self(d)
    }
    fn arg(&self, key: &str, file: &str) -> String {
        format!("{key}={}", self.0.join(file).display())
    }
    fn read(&self, file: &str) -> String {
        std::fs::read_to_string(self.0.join(file)).unwrap_or_default()
    }
}
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// El ejemplo `modulo_falso`, que `cargo test` compila junto a los tests.
fn fake() -> PathBuf {
    let bin = Path::new(env!("CARGO_BIN_EXE_oxhive"));
    let p = bin.parent().unwrap().join("examples").join(format!("modulo_falso{}", std::env::consts::EXE_SUFFIX));
    assert!(p.is_file(), "falta {}; usa «cargo test -p oxhive-supervisor»", p.display());
    p
}

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

fn module(name: &str, args: &[String]) -> Module {
    Module { name: name.into(), command: fake(), args: args.to_vec(), env: Default::default(), health_url: None }
}

fn with_health(mut m: Module) -> Module {
    let port = free_port();
    m.args.push(format!("health={port}"));
    m.health_url = Some(HealthUrl::parse(&format!("http://127.0.0.1:{port}/healthz")).unwrap());
    m
}

fn config(modules: Vec<Module>) -> Config {
    Config {
        policy: Policy {
            restart_base_secs: 0.05,
            restart_max_secs: 0.4,
            max_failures: 4,
            failed_retry_secs: 1.0,
            health_interval_secs: 0.1,
            health_timeout_secs: 0.3,
            health_failures: 3,
            stop_grace_secs: 5.0,
            ..Policy::default()
        },
        modules,
        ..Config::default()
    }
}

fn get(s: &Supervisor, name: &str) -> ModuleStatus {
    s.status().get().into_iter().find(|m| m.name == name).unwrap()
}

async fn until(what: &str, mut ok: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(20);
    while !ok() {
        assert!(Instant::now() < end, "no se cumplió a tiempo: {what}");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

fn knock(addr: &str) -> String {
    let mut c = std::net::TcpStream::connect(addr).expect("el nieto debía seguir vivo");
    let mut s = String::new();
    c.read_to_string(&mut s).unwrap();
    s
}

#[tokio::test(flavor = "multi_thread")]
async fn un_fallo_no_afecta_a_los_demas() {
    let d = Dir::new();
    let mut missing = module("ausente", &[]);
    missing.command = d.0.join("no-existe");
    let mut c = config(vec![
        missing,
        module("roto", &["exit=3".into(), d.arg("pids", "roto")]),
        with_health(module("sano", &[d.arg("pids", "sano")])),
    ]);
    c.policy.failed_retry_secs = 3.0;
    let s = Supervisor::start(c, &d.0).unwrap();
    until("sano en marcha", || get(&s, "sano").state == State::Running).await;
    let pid = get(&s, "sano").pid.unwrap();
    until("roto en failed", || get(&s, "roto").state == State::Failed).await;
    let roto = get(&s, "roto");
    assert!(roto.last_exit.unwrap().contains("terminó por su cuenta"));
    // Al llegar a «failed» se han hecho justo los intentos permitidos, y no hay más de inmediato.
    assert_eq!(d.read("roto").lines().count(), 4);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(d.read("roto").lines().count(), 4);
    // Pero se sigue intentando de tarde en tarde.
    until("ausente en failed", || get(&s, "ausente").state == State::Failed).await;
    assert!(get(&s, "ausente").last_exit.unwrap().contains("no se pudo lanzar"));
    until("reintento lento", || d.read("roto").lines().count() == 5).await;

    let sano = get(&s, "sano");
    assert_eq!((sano.pid, sano.restarts, sano.healthy), (Some(pid), 0, Some(true)));
    assert_eq!(d.read("sano").trim(), pid.to_string());
    s.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn reinicia_con_espera_creciente() {
    let d = Dir::new();
    let mut c = config(vec![module("roto", &["exit=1".into()])]);
    (c.policy.restart_base_secs, c.policy.restart_max_secs, c.policy.max_failures) = (0.2, 10.0, 100);
    let t = Instant::now();
    let s = Supervisor::start(c, &d.0).unwrap();
    until("cuatro lanzamientos", || get(&s, "roto").restarts >= 3).await;
    // Mínimo con jitter: (0,2 + 0,4 + 0,8) / 2.
    assert!(t.elapsed() >= Duration::from_millis(700), "{:?}", t.elapsed());
    // Parar durante la espera es inmediato.
    until("en espera", || get(&s, "roto").state == State::Backoff).await;
    let (t, r) = (Instant::now(), s.status());
    s.shutdown().await;
    assert!(t.elapsed() < Duration::from_millis(500));
    assert_eq!(r.get()[0].state, State::Stopped);
}

#[tokio::test(flavor = "multi_thread")]
async fn un_rato_sano_borra_los_fallos() {
    let d = Dir::new();
    let hang = d.0.join("hang");
    let mut c = config(vec![with_health(module("a", &[d.arg("hang", "hang")]))]);
    c.policy.reset_after_secs = 0.5;
    let s = Supervisor::start(c, &d.0).unwrap();
    until("en marcha", || get(&s, "a").state == State::Running).await;
    std::fs::write(&hang, "").unwrap();
    until("reiniciado", || get(&s, "a").failures == 1).await;
    std::fs::remove_file(&hang).unwrap();
    until("olvidado", || get(&s, "a").failures == 0).await;
    assert_eq!(get(&s, "a").state, State::Running);
    s.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn reinicia_un_modulo_colgado_sin_matar_a_sus_hijos() {
    let d = Dir::new();
    let args = ["deaf".into(), d.arg("hang", "hang"), d.arg("child", "nieto"), d.arg("pids", "pids")];
    let mut c = config(vec![with_health(module("colgado", &args)), with_health(module("sano", &[]))]);
    c.policy.stop_grace_secs = 0.3;
    let s = Supervisor::start(c, &d.0).unwrap();
    until("en marcha", || s.status().get().iter().all(|m| m.state == State::Running)).await;
    until("nieto listo", || !d.read("nieto").is_empty()).await;
    let (old, sano, nieto) = (get(&s, "colgado").pid, get(&s, "sano").pid, d.read("nieto"));
    std::fs::remove_file(d.0.join("nieto")).unwrap();

    std::fs::write(d.0.join("hang"), "").unwrap();
    until("detectado", || get(&s, "colgado").last_exit.is_some()).await;
    std::fs::remove_file(d.0.join("hang")).unwrap();
    until("reiniciado", || {
        let m = get(&s, "colgado");
        m.state == State::Running && m.pid != old
    })
    .await;
    let why = get(&s, "colgado").last_exit.unwrap();
    assert!(why.contains("colgado") && why.contains("a la fuerza"), "{why}");
    // El nieto tiene heredada la salida del módulo muerto: ni ha caído ni ha retenido el reinicio.
    assert_eq!(knock(&nieto), "vivo");
    assert_eq!((get(&s, "sano").pid, get(&s, "sano").restarts), (sano, 0));

    until("segundo nieto", || !d.read("nieto").is_empty()).await;
    s.shutdown().await;
    assert_eq!(knock(&d.read("nieto")), "vivo");
}

#[tokio::test(flavor = "multi_thread")]
async fn parada_ordenada_y_forzada() {
    let d = Dir::new();
    let mut c = config(vec![module("bueno", &[]), module("sordo", &["deaf".into()])]);
    c.policy.stop_grace_secs = 1.0;
    let s = Supervisor::start(c, &d.0).unwrap();
    until("arrancados", || ["bueno", "sordo"].iter().all(|n| d.read(&format!("logs/{n}.log")).contains("listo"))).await;
    let (t, r) = (Instant::now(), s.status());
    s.shutdown().await;
    assert!(t.elapsed() >= Duration::from_secs(1) && t.elapsed() < Duration::from_secs(4), "{:?}", t.elapsed());
    let m = r.get();
    assert!(m.iter().all(|m| m.state == State::Stopped && m.pid.is_none()));
    assert!(m[0].last_exit.as_ref().unwrap().contains("ordenado"), "{m:?}");
    assert!(m[1].last_exit.as_ref().unwrap().contains("a la fuerza"), "{m:?}");
    assert!(d.read("logs/bueno.log").contains("adiós"));
}

#[tokio::test(flavor = "multi_thread")]
async fn rota_el_registro_en_marcha() {
    let d = Dir::new();
    let mut c = config(vec![module("spam", &["spam".into()])]);
    c.log = Log { max_bytes: 1024, keep: 2 };
    let s = Supervisor::start(c, &d.0).unwrap();
    let old = |n: u32| d.0.join(format!("logs/spam.log.{n}"));
    until("dos rotaciones", || old(2).is_file()).await;
    // Tras vaciarlo, el módulo sigue escribiendo desde el principio, sin dejar un hueco de ceros.
    until("sigue escribiendo", || d.read("logs/spam.log").contains("línea")).await;
    assert!(!d.read("logs/spam.log").contains('\0'));
    assert_eq!(get(&s, "spam").restarts, 0);
    s.shutdown().await;
    assert!(!old(3).exists());
    assert!(std::fs::metadata(old(2)).unwrap().len() <= 2048);
}

fn oxhive() -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_oxhive"));
    c.env_remove("OXHIVE_DATA");
    c
}

fn start_run(data: &Path, cfg: &Path) -> std::process::Child {
    let mut c = oxhive();
    c.args(["run", "--supervised", "--data"]).arg(data).arg("--config").arg(cfg);
    c.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn ejecutable_de_punta_a_punta() {
    let d = Dir::new();
    let addr = format!("127.0.0.1:{}", free_port());
    let file = d.0.join("oxhive.toml");
    // Cadenas literales de TOML: las barras de Windows no se interpretan.
    std::fs::write(
        &file,
        format!(
            "listen = '{addr}'\n[[modules]]\nname = 'falso'\ncommand = '{}'\nargs = ['{}']\n[modules.env]\nSECRETO = 'xyzzy'\n",
            fake().display(),
            d.arg("child", "nieto"),
        ),
    )
    .unwrap();
    let mut run = start_run(&d.0, &file);
    let status = || oxhive().args(["status", "--json", "--listen", &addr]).output().unwrap();
    until("estado disponible", || status().status.success()).await;
    until("en marcha", || String::from_utf8_lossy(&status().stdout).contains("running")).await;
    until("nieto listo", || !d.read("nieto").is_empty()).await;
    let out = String::from_utf8(status().stdout).unwrap();
    assert!(out.contains("\"falso\"") && !out.contains("xyzzy"), "{out}");
    let table = oxhive().args(["status", "--config"]).arg(&file).output().unwrap();
    assert!(String::from_utf8_lossy(&table.stdout).contains("en marcha"));

    let sock = addr.parse().unwrap();
    assert_eq!(http::fetch(sock, "/healthz", true, Duration::from_secs(2)).await.unwrap(), b"ok");
    assert!(http::fetch(sock, "/otra", true, Duration::from_secs(2)).await.is_err());

    // Un segundo supervisor con los mismos datos se niega a arrancar.
    let second = start_run(&d.0, &file).wait_with_output().unwrap();
    assert!(!second.status.success() && String::from_utf8_lossy(&second.stderr).contains("ya hay otro"));

    // Cierra al cerrarse stdin, y el nieto vivo no mantiene abiertas nuestras tuberías.
    drop(run.stdin.take());
    let t = Instant::now();
    let out = tokio::task::spawn_blocking(move || run.wait_with_output().unwrap()).await.unwrap();
    assert!(out.status.success() && t.elapsed() < Duration::from_secs(10));
    assert!(String::from_utf8_lossy(&out.stderr).contains("cierre ordenado"));
    assert!(!status().status.success());
    assert_eq!(knock(&d.read("nieto")), "vivo");
}
