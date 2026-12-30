//! Routes of the directory: signing in with it, and its settings.

use crate::api::App;
use crate::audit::{Doing, note};
use crate::audit_api::{self, Entrance};
use crate::auth::{Entered, Login, Second, Witness};
use crate::directory::{self, DirectorySettings, DirectoryTrial};
use crate::error::{Error, Result};
use crate::users_api::{change, check_vms, me};
use axum::{Json, Router, extract::State, http::StatusCode, routing::get};
use serde_json::{Value, json};
use std::net::IpAddr;

/// Open to anybody: whether the page has to offer it.
pub fn open() -> Router<App> {
    Router::new().route("/login/directory", get(async |State(a): State<App>| Json(a.auth.directory.public())))
}

fn no_access() -> Error {
    Error { status: StatusCode::FORBIDDEN, message: "Your account of the directory has no access here. Ask an administrator".into() }
}

/// Returns the session and the name of the user, which may not be the one that was typed.
pub async fn enter(app: &App, ip: IpAddr, typed: &str, password: &str, second: Second) -> Result<(Login, String)> {
    let with_code = second.given();
    let (mut seen, result) = arrive(app, ip, typed, password, second).await;
    let end = result.as_ref().map(|l| matches!(l, Login::Ok(_))).map_err(|e| match e.status {
        StatusCode::TOO_MANY_REQUESTS => "too many attempts",
        StatusCode::SERVICE_UNAVAILABLE => "the directory could not be asked",
        StatusCode::FORBIDDEN => "disabled or without a rule",
        StatusCode::UNAUTHORIZED if e.message == crate::auth::WRONG_CODE => "wrong code",
        StatusCode::UNAUTHORIZED => "wrong user or password",
        _ => "not accepted",
    });
    seen.second_factor = with_code;
    audit_api::by_directory(&app.tasks.audit, ip, &seen, end).await;
    result.map(|l| (l, seen.user.unwrap_or_default()))
}

async fn arrive(app: &App, ip: IpAddr, typed: &str, password: &str, second: Second) -> (Entrance, Result<Login>) {
    let mut seen = Entrance::default();
    let r = async {
        if app.auth.directory.public().is_null() {
            return Err(Error::not_found("There is no directory to sign in with"));
        }
        // Counted before asking: each try may also count there to lock the account.
        let tried = app.auth.count_directory(ip, typed, second.browser.as_deref())?;
        let (proven, revision) = match app.auth.directory.prove(typed, password).await {
            Ok(Some(p)) => p,
            Ok(None) => return Err(Error { status: StatusCode::UNAUTHORIZED, message: "Wrong user or password".into() }),
            Err(e) => {
                app.auth.directory_right(ip, tried);
                app.auth.directory.note(&format!("{e:#}"));
                return Err(Error { status: StatusCode::SERVICE_UNAVAILABLE, message: "The directory is not available now. An administrator can see why in Users, Directory".into() });
            }
        };
        app.auth.directory_right(ip, tried);
        seen.who = Some(proven.who.clone());
        let (auth, log) = (app.auth.clone(), Witness { audit: app.tasks.audit.clone(), from: Some(ip.to_canonical().to_string()) });
        match tokio::task::spawn_blocking(move || auth.enter(&proven, &second, revision, &log)).await?? {
            Entered::Ok(token, name, created) => {
                if created {
                    Doing::told().run(async { app.tasks.spawn(&format!("create user {name} from the directory"), None, "oxhive", async { Ok(()) }) }).await;
                }
                seen.user = Some(name);
                Ok(Login::Ok(token))
            }
            Entered::NeedsCode(name, passkey) => {
                seen.user = Some(name);
                Ok(Login::NeedsCode(passkey))
            }
            Entered::NoAccess(name) => {
                seen.user = name;
                Err(no_access())
            }
        }
    }
    .await;
    (seen, r)
}

// ---- Administration ----

pub async fn view(State(app): State<App>) -> Result<Json<Value>> {
    Ok(Json(app.auth.directory.view()?))
}

fn complete(app: &App, new: DirectorySettings) -> Result<DirectorySettings> {
    let new = app.auth.directory.complete(new)?;
    new.rules.iter().try_for_each(|r| check_vms(app, &me().access, &r.access))?;
    Ok(new)
}

pub async fn save(State(app): State<App>, Json(new): Json<DirectorySettings>) -> Result<StatusCode> {
    let new = complete(&app, new)?;
    for (k, v) in [("servers", json!(new.servers)), ("rules", json!(new.rules.len())), ("own_authority", json!(!new.ca.is_empty()))] {
        note(k, v);
    }
    change(&app, move |auth, me| Ok(("change the settings of the directory".into(), auth.set_directory(Some(new), me)?))).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn remove(State(app): State<App>) -> Result<StatusCode> {
    change(&app, move |auth, me| Ok(("remove the settings of the directory".into(), auth.set_directory(None, me)?))).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Of what is on the form, before saving it.
pub async fn check(State(app): State<App>, Json(b): Json<DirectoryTrial>) -> Result<Json<Value>> {
    Ok(Json(directory::check(&complete(&app, b.settings)?, b.person.trim()).await))
}
