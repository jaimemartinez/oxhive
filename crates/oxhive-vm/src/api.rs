//! API REST y ficheros de la interfaz.

use crate::auth::{Auth, Login, SESSION_SECS, USER};
use crate::error::{Error, Result};
use crate::manager::{Input, Manager, Snapshot, VmView};
use crate::model::{Disk, Settings, check_iso_name};
use crate::tasks::{Task, Tasks};
use axum::{
    Json, Router,
    body::Body,
    extract::{ConnectInfo, DefaultBodyLimit, Path, Request, State},
    http::{HeaderMap, HeaderValue, Method, StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{delete, get, post, put},
};
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::net::SocketAddr;
use std::sync::Arc;
use tokio::io::AsyncWriteExt;

const COOKIE: &str = "oxhive_session";
/// Cabecera obligatoria en los cambios: otra web no puede enviarla sin permiso CORS.
pub const CSRF_HEADER: &str = "x-oxhive";

#[derive(Clone)]
pub struct App {
    pub manager: Arc<Manager>,
    pub tasks: Arc<Tasks>,
    pub auth: Arc<Auth>,
}

type Accepted = (StatusCode, Json<Value>);

impl App {
    /// Ejecuta una operación como tarea y responde con su id.
    fn run<F>(&self, action: &str, vm: Option<u32>, work: impl FnOnce(Arc<Manager>) -> F) -> Accepted
    where
        F: Future<Output = Result<()>> + Send + 'static,
    {
        let id = self.tasks.spawn(action, vm, USER, work(self.manager.clone()));
        (StatusCode::ACCEPTED, Json(json!({ "task": id })))
    }
}

pub fn router(app: App) -> Router {
    let private = Router::new()
        .route("/me", get(async || Json(json!({ "user": USER }))))
        .route("/logout", post(logout))
        .route("/node", get(async |State(a): State<App>| Json(a.manager.node())))
        .route("/vms", get(async |State(a): State<App>| Json(a.manager.list())).post(create_vm))
        .route("/vms/{id}", get(get_vm).put(update_vm).delete(delete_vm))
        .route("/vms/{id}/power/{action}", post(power))
        .route("/vms/{id}/disks", post(add_disk))
        .route("/vms/{id}/disks/{index}/resize", post(resize_disk))
        .route("/vms/{id}/snapshots", get(list_snapshots).post(create_snapshot))
        .route("/vms/{id}/snapshots/{name}", delete(delete_snapshot))
        .route("/vms/{id}/snapshots/{name}/rollback", post(rollback_snapshot))
        .route("/vms/{id}/screen", get(screen))
        .route("/vms/{id}/input", post(input))
        .route("/isos", get(list_isos))
        .route("/isos/{name}", put(upload_iso).layer(DefaultBodyLimit::disable()).delete(delete_iso))
        .route("/tasks", get(async |State(a): State<App>| Json(a.tasks.list())))
        .route("/tasks/{id}", get(get_task))
        .route_layer(middleware::from_fn_with_state(app.clone(), require_session));

    let api = Router::new()
        .route("/login", post(login))
        .merge(private)
        .fallback(async || Error::not_found("Ruta desconocida"))
        .layer(middleware::from_fn(require_csrf_header));

    Router::new()
        .nest("/api", api)
        .route("/healthz", get(async || "ok"))
        .route("/", get(async || asset("text/html; charset=utf-8", include_str!("../ui/index.html"))))
        .route("/app.js", get(async || asset("text/javascript; charset=utf-8", include_str!("../ui/app.js"))))
        .route("/style.css", get(async || asset("text/css; charset=utf-8", include_str!("../ui/style.css"))))
        .layer(middleware::from_fn(security_headers))
        .with_state(app)
}

fn asset(mime: &'static str, body: &'static str) -> impl IntoResponse {
    ([(header::CONTENT_TYPE, mime)], body)
}

// ---- Seguridad ----

async fn security_headers(req: Request, next: Next) -> Response {
    let mut res = next.run(req).await;
    for (k, v) in [
        ("content-security-policy", "default-src 'self'; img-src 'self' blob: data:; frame-ancestors 'none'; base-uri 'none'; form-action 'self'"),
        ("x-content-type-options", "nosniff"),
        ("referrer-policy", "no-referrer"),
        ("cache-control", "no-store"),
    ] {
        res.headers_mut().insert(k, HeaderValue::from_static(v));
    }
    res
}

async fn require_csrf_header(req: Request, next: Next) -> Response {
    let read_only = matches!(*req.method(), Method::GET | Method::HEAD);
    if !read_only && !req.headers().contains_key(CSRF_HEADER) {
        let message = format!("Falta la cabecera {CSRF_HEADER}");
        return Error { status: StatusCode::FORBIDDEN, message }.into_response();
    }
    next.run(req).await
}

fn session_token(h: &HeaderMap) -> Option<&str> {
    h.get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .find_map(|c| c.trim().strip_prefix(COOKIE)?.strip_prefix('='))
}

async fn require_session(State(app): State<App>, req: Request, next: Next) -> Response {
    if session_token(req.headers()).is_some_and(|t| app.auth.valid(t)) {
        return next.run(req).await;
    }
    Error { status: StatusCode::UNAUTHORIZED, message: "Inicia sesión".into() }.into_response()
}

#[derive(Deserialize)]
struct Credentials {
    user: String,
    password: String,
}

async fn login(
    State(app): State<App>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    Json(c): Json<Credentials>,
) -> Result<Response> {
    let auth = app.auth.clone();
    let result = tokio::task::spawn_blocking(move || auth.login(addr.ip(), &c.user, &c.password)).await??;
    match result {
        Login::Ok(token) => {
            let cookie = format!("{COOKIE}={token}; HttpOnly; SameSite=Strict; Path=/; Max-Age={SESSION_SECS}");
            Ok(([(header::SET_COOKIE, cookie)], Json(json!({ "user": USER }))).into_response())
        }
        Login::Denied => {
            Err(Error { status: StatusCode::UNAUTHORIZED, message: "Usuario o contraseña incorrectos".into() })
        }
        Login::TooMany => Err(Error {
            status: StatusCode::TOO_MANY_REQUESTS,
            message: "Demasiados intentos; espera unos minutos".into(),
        }),
    }
}

async fn logout(State(app): State<App>, headers: HeaderMap) -> impl IntoResponse {
    if let Some(t) = session_token(&headers) {
        app.auth.logout(t);
    }
    let cookie = format!("{COOKIE}=; HttpOnly; SameSite=Strict; Path=/; Max-Age=0");
    ([(header::SET_COOKIE, cookie)], StatusCode::NO_CONTENT)
}

// ---- Máquinas ----

#[derive(Deserialize)]
struct NewVm {
    id: Option<u32>,
    settings: Settings,
    #[serde(default)]
    disks: Vec<Disk>,
}

async fn create_vm(State(app): State<App>, Json(b): Json<NewVm>) -> Result<Accepted> {
    b.settings.validate()?;
    Ok(app.run("crear", b.id, |m| async move { m.create(b.id, b.settings, b.disks).await.map(drop) }))
}

async fn get_vm(State(app): State<App>, Path(id): Path<u32>) -> Result<Json<VmView>> {
    Ok(Json(app.manager.view(id)?))
}

async fn update_vm(State(app): State<App>, Path(id): Path<u32>, Json(s): Json<Settings>) -> Result<Accepted> {
    app.manager.view(id)?;
    s.validate()?;
    Ok(app.run("configurar", Some(id), |m| async move { m.update(id, s).await }))
}

async fn delete_vm(State(app): State<App>, Path(id): Path<u32>) -> Result<Accepted> {
    app.manager.view(id)?;
    Ok(app.run("eliminar", Some(id), |m| async move { m.delete(id).await }))
}

async fn power(State(app): State<App>, Path((id, action)): Path<(u32, String)>) -> Result<Accepted> {
    app.manager.view(id)?;
    let vm = Some(id);
    Ok(match action.as_str() {
        "start" => app.run("arrancar", vm, |m| async move { m.start(id).await }),
        "stop" => app.run("forzar parada", vm, |m| async move { m.stop(id).await }),
        "shutdown" => app.run("apagar", vm, |m| async move { m.shutdown(id).await }),
        "reset" => app.run("reiniciar", vm, |m| async move { m.command(id, "system_reset").await }),
        "pause" => app.run("pausar", vm, |m| async move { m.command(id, "stop").await }),
        "resume" => app.run("reanudar", vm, |m| async move { m.command(id, "cont").await }),
        _ => return Err(Error::not_found("Acción desconocida")),
    })
}

async fn add_disk(State(app): State<App>, Path(id): Path<u32>, Json(d): Json<Disk>) -> Result<Accepted> {
    app.manager.view(id)?;
    Ok(app.run("añadir disco", Some(id), |m| async move { m.add_disk(id, d).await }))
}

#[derive(Deserialize)]
struct Resize {
    size_gib: u64,
}

async fn resize_disk(
    State(app): State<App>,
    Path((id, index)): Path<(u32, usize)>,
    Json(b): Json<Resize>,
) -> Result<Accepted> {
    app.manager.view(id)?;
    Ok(app.run("ampliar disco", Some(id), |m| async move { m.resize_disk(id, index, b.size_gib).await }))
}

#[derive(Deserialize)]
struct NewSnapshot {
    name: String,
}

async fn list_snapshots(State(app): State<App>, Path(id): Path<u32>) -> Result<Json<Vec<Snapshot>>> {
    Ok(Json(app.manager.snapshots(id).await?))
}

async fn create_snapshot(
    State(app): State<App>,
    Path(id): Path<u32>,
    Json(b): Json<NewSnapshot>,
) -> Result<Accepted> {
    app.manager.view(id)?;
    Ok(app.run("crear instantánea", Some(id), |m| async move { m.snapshot_create(id, &b.name).await }))
}

async fn rollback_snapshot(State(app): State<App>, Path((id, name)): Path<(u32, String)>) -> Result<Accepted> {
    app.manager.view(id)?;
    Ok(app.run("restaurar instantánea", Some(id), |m| async move { m.snapshot_rollback(id, &name).await }))
}

async fn delete_snapshot(State(app): State<App>, Path((id, name)): Path<(u32, String)>) -> Result<Accepted> {
    app.manager.view(id)?;
    Ok(app.run("eliminar instantánea", Some(id), |m| async move { m.snapshot_delete(id, &name).await }))
}

async fn screen(State(app): State<App>, Path(id): Path<u32>) -> Result<impl IntoResponse> {
    Ok(([(header::CONTENT_TYPE, "image/png")], app.manager.screen(id).await?))
}

async fn input(State(app): State<App>, Path(id): Path<u32>, Json(ev): Json<Vec<Input>>) -> Result<StatusCode> {
    app.manager.input(id, ev).await?;
    Ok(StatusCode::NO_CONTENT)
}

// ---- ISOs ----

#[derive(Serialize)]
struct Iso {
    name: String,
    size: u64,
}

async fn list_isos(State(app): State<App>) -> Result<Json<Vec<Iso>>> {
    let mut out = vec![];
    let mut dir = tokio::fs::read_dir(app.manager.iso_dir()).await?;
    while let Some(e) = dir.next_entry().await? {
        let name = e.file_name().to_string_lossy().into_owned();
        if check_iso_name(&name).is_ok() {
            out.push(Iso { name, size: e.metadata().await?.len() });
        }
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(Json(out))
}

async fn upload_iso(State(app): State<App>, Path(name): Path<String>, body: Body) -> Result<StatusCode> {
    check_iso_name(&name)?;
    let dest = app.manager.iso_dir().join(&name);
    if dest.exists() {
        return Err(Error::conflict("Ya existe una ISO con ese nombre"));
    }
    // Se sube a un temporal (create_new: dos subidas iguales no se pisan) y se renombra al acabar.
    let part = app.manager.iso_dir().join(format!("{name}.part"));
    let mut file = tokio::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&part)
        .await
        .map_err(|_| Error::conflict("Ya hay una subida en curso con ese nombre"))?;
    let _cleanup = RemoveOnDrop(part.clone());
    let mut stream = body.into_data_stream();
    while let Some(chunk) = stream.next().await {
        file.write_all(&chunk?).await?;
    }
    file.sync_all().await?;
    drop(file);
    tokio::fs::rename(&part, &dest).await?;
    Ok(StatusCode::CREATED)
}

/// Borra el temporal también si el cliente corta la subida y se cancela la petición.
struct RemoveOnDrop(std::path::PathBuf);
impl Drop for RemoveOnDrop {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

async fn delete_iso(State(app): State<App>, Path(name): Path<String>) -> Result<StatusCode> {
    check_iso_name(&name)?;
    if let Some(id) = app.manager.iso_in_use(&name) {
        return Err(Error::conflict(format!("La ISO está asignada a la máquina {id}")));
    }
    let path = app.manager.iso_dir().join(&name);
    if !path.is_file() {
        return Err(Error::not_found("No existe esa ISO"));
    }
    tokio::fs::remove_file(path).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn get_task(State(app): State<App>, Path(id): Path<u64>) -> Result<Json<Task>> {
    app.tasks.get(id).map(Json).ok_or_else(|| Error::not_found("No existe esa tarea"))
}
