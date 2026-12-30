//! REST API and interface files.

use crate::access_api;
use crate::projects::{self, Bound, Size, Step};
use crate::advice;
use crate::balance;
use crate::audit::note;
use crate::audit_api;
use crate::auth::{Auth, Login, Second, guesses};
use crate::error::{Error, Result};
use crate::ha_api;
use crate::light::lighten;
use crate::audit_api::Of;
use crate::join::Joined;
use crate::manager::careful::{along, looked};
use crate::manager::{android::NewAndroid, door, ports::written};
use crate::manager::{BackupHours, BackupLook, is_backup_name, Destination, Disks, Download, Sender, Input, Manager, NewClone, NewImport, Opens, OwnRule, Place, Policy, NewPlan, PlanRun, ReplicaRule, SafeWrites, Snapshot, TrialPolicy, Trip, CHANGED_SINCE, check_image_name, seen};
use crate::model::{Bus, NewDisk, Settings, check_iso_name};
use crate::modules::Modules;
use crate::networks;
use crate::nodes::Peer;
use crate::directory_api;
use crate::https_api;
use crate::oidc_api;
use crate::passkeys::{Assertion, At};
use crate::passkeys_api;
use crate::remote;
use crate::seed::NewGuest;
use crate::systems::Filled;
use crate::tasks::{Summary, Tasks};
use crate::tls::Secured;
use crate::users_api::{self, authorize, bearer, me, session_token};
use crate::watch;
use crate::whole;
use axum::{
    Json, Router,
    body::Body,
    extract::{ConnectInfo, DefaultBodyLimit, Path, Query, Request, State},
    http::{HeaderMap, HeaderValue, Method, StatusCode, header},
    middleware::{self, Next},
    response::{AppendHeaders, IntoResponse, Response},
    routing::{delete, get, post, put},
};
use oxhive_backup::retention::Keep;
use oxhive_files::wire::What;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::net::SocketAddr;
use std::sync::Arc;

pub const COOKIE: &str = "oxhive_session";
/// Header required for changes: another site cannot send it without CORS permission.
pub const CSRF_HEADER: &str = "x-oxhive";

#[derive(Clone)]
pub struct App {
    pub manager: Arc<Manager>,
    pub tasks: Arc<Tasks>,
    pub auth: Arc<Auth>,
    pub modules: Arc<Modules>,
}

pub type Accepted = (StatusCode, Json<Value>);

impl App {
    /// Runs an operation as a task and answers with its id.
    pub(crate) fn run<F, T: Summary>(&self, action: &str, vm: Option<u32>, work: impl FnOnce(Arc<Manager>) -> F) -> Accepted
    where
        F: Future<Output = Result<T>> + Send + 'static,
    {
        let id = self.tasks.spawn(action, vm, &me().user, along(work(self.manager.clone())));
        (StatusCode::ACCEPTED, Json(json!({ "task": id })))
    }
}

pub fn router(app: App) -> Router {
    let (auth, audit) = (app.auth.clone(), app.tasks.audit.clone());
    app.manager.use_people(&auth);
    audit_api::know_names(&audit, &app.manager);
    app.manager.tell_identities(&app.tasks);
    let machines = app.manager.list().into_iter().map(|v| (v.id(), v.settings().tags.clone()));
    if let Err(e) = auth.settle_tags(&machines.chain(app.manager.tagged_boxes()).collect(), &app.manager.tagged_volumes().into_iter().collect()) {
        eprintln!("Warning: the access given by tags could not be brought up to date: {}", e.message);
    }
    let modules = app.modules.clone();
    app.manager.follow_tags(auth.clone(), audit.clone(), Box::new(move || {
        let modules = modules.clone();
        Box::pin(async move { modules.cluster_names().await })
    }));
    app.manager.follow_shelf(Box::new(app.modules.clone()));
    app.manager.on_release(Arc::new(move |id| audit_api::forget_vm(&audit, &auth, id)));
    let audit = app.tasks.audit.clone();
    app.manager.on_left(Arc::new(move |id, name, groups| audit_api::left_groups(&audit, id, name, groups)));
    let audit = app.tasks.audit.clone();
    app.manager.on_tidied(Arc::new(move |network, groups, cards| audit_api::cards_left_groups(&audit, network, groups, cards)));
    // Each one needs its line in `users_api::RULES`, or it is refused.
    let private = Router::new()
        .route("/me", get(async |State(a): State<App>| Json(a.auth.me(&me()))))
        .route("/logout", post(logout))
        .route("/node", get(users_api::node))
        .route("/history", get(users_api::history))
        .route("/metrics", get(users_api::metrics))
        .route("/node/metrics", get(users_api::node_usage))
        .route("/vms/{id}/metrics", get(users_api::vm_usage))
        .route("/openapi.json", get(async || asset("application/json", include_str!("openapi.json"))))
        .route("/processors", get(async |State(a): State<App>| Json(a.manager.processors_view().await)))
        .route("/cluster", get(async |State(a): State<App>| Json(a.modules.cluster().await)))
        .route("/cluster/nodes/{id}/maintenance", put(maintenance))
        .route("/networks", get(networks::list).put(networks::change))
        .route("/networks/map", get(crate::net_map::summary))
        .route("/networks/map/machines", get(crate::net_map::machines))
        .route("/networks/preview", post(networks::preview))
        .route("/networks/drawing", get(crate::drawing::last).post(crate::drawing::draw))
        .route("/networks/drawing/check", post(crate::drawing::check))
        .route("/networks/confirm", post(networks::confirm))
        .route("/networks/revert", post(networks::revert))
        .route("/networks/groups/{id}/forget", post(networks::forget_groups))
        .route("/networks/explain", post(networks::explain))
        .route("/networks/follow", post(crate::traffic::follow))
        .route("/networks/try", post(crate::traffic::try_it))
        .route("/networks/captures", get(crate::traffic::captures).post(crate::traffic::capture))
        .route("/networks/captures/{capture}", get(crate::traffic::download).delete(crate::traffic::delete))
        .route("/networks/captures/{capture}/stop", post(crate::traffic::stop))
        .route("/networks/talks", get(networks::talks))
        .route("/networks/services", get(networks::services))
        .route("/networks/seen", get(networks::seen_where))
        .route("/networks/seen/{network}", get(networks::seen).put(networks::turn_seen).delete(networks::forget_seen))
        .route("/networks/drafts/{rule}", get(networks::draft).put(networks::write_draft).delete(networks::drop_draft))
        .route("/networks/past", get(networks::past))
        .route("/networks/shared", get(networks::shared).post(networks::create_shared))
        .route("/networks/shared/{id}", put(networks::edit_shared).delete(networks::leave_shared))
        .route("/networks/shared/{id}/accept", post(networks::accept_shared))
        .route("/networks/shared/{id}/resolve", post(networks::resolve_shared))
        .route("/https", get(https_api::view))
        .route("/https/renew", post(https_api::renew))
        .route("/modules", get(async |State(a): State<App>| Json(a.modules.supervisor().await)))
        .route("/vms", get(users_api::vms).post(create_vm))
        .route("/vms/{id}", get(users_api::vm).put(update_vm).delete(delete_vm))
        .route("/vms/{id}/power/{action}", post(power))
        .route("/vms/{id}/trim", post(trim))
        .route("/vms/{id}/clone", post(clone_vm))
        .route("/vms/{id}/clone/cancel", post(async |State(a): State<App>, Path(id): Path<u32>| a.manager.cancel_clone(id).map(|_| StatusCode::NO_CONTENT)))
        .route("/vms/{id}/links", get(users_api::links))
        .route("/vms/{id}/template", put(set_template))
        .route("/vms/{id}/guest", put(set_guest))
        .route("/vms/{id}/security", put(set_security))
        .route("/vms/{id}/disks", post(add_disk))
        .route("/vms/{id}/repair", post(repair))
        .route("/vms/{id}/disks/{index}/resize", post(resize_disk))
        .route("/vms/{id}/disks/{index}/move", post(move_disk))
        .route("/vms/{id}/disks/{index}/bus", post(change_bus))
        .route("/vms/{id}/encrypt", post(async |State(a): State<App>, Path(id): Path<u32>| a.manager.view(id).map(|_| a.run("encrypt the disks", Some(id), move |m| async move { m.encrypt_disks(id).await }))))
        .route("/vms/{id}/disks/{index}/detach", post(detach_disk))
        .route("/vms/{id}/detached/{index}/attach", post(attach_disk))
        .route("/vms/{id}/detached/{index}", delete(delete_detached))
        .route("/vms/{id}/changes/check", post(check_changes))
        .route("/vms/{id}/disc", put(set_disc))
        .route("/vms/{id}/move/cancel", post(async |State(a): State<App>, Path(id): Path<u32>| a.manager.cancel_disk_move(id).map(|_| StatusCode::NO_CONTENT)))
        .route("/storage", get(users_api::storage).post(add_location))
        .route("/storage/pools", get(async |State(a): State<App>| a.manager.pools().await.map(Json)))
        .route("/storage/replicated", get(async |State(a): State<App>| a.manager.replicated_page().await.map(Json)).post(join_replicated))
        .route("/storage/replicated/{name}", delete(leave_replicated))
        .route("/storage/replicated/{name}/disks/{volume}", delete(delete_replicated))
        .route("/storage/replicated/{name}/disks/{volume}/go-on", post(go_on_replicated))
        .route("/storage/replicated/{name}/disks/{volume}/aside", get(async |State(a): State<App>, Path((name, volume)): Path<(String, String)>| a.manager.aside_replicated(&name, &volume).await.map(Json)))
        .route("/storage/replicated/{name}/disks/{volume}/aside/file", get(save_aside))
        .route("/storage/replicated/{name}/disks/{volume}/aside/discard", post(discard_aside))
        .route("/storage/{name}", delete(remove_location))
        .route("/storage/{name}/safe-writes", put(set_safe_writes))
        .route("/storage/{name}/write-safely", put(write_safely))
        .route("/storage/{name}/unused/{volume}", delete(delete_unused))
        .route("/vms/{id}/snapshots", get(list_snapshots).post(create_snapshot))
        .route("/vms/{id}/snapshots/{name}", delete(delete_snapshot))
        .route("/vms/{id}/snapshots/{name}/rollback", post(rollback_snapshot))
        .route("/vms/{id}/backups", post(backup_vm))
        .route("/vms/{id}/backups/cancel", post(async |State(a): State<App>, Path(id): Path<u32>| a.manager.cancel_backup(id).map(|_| StatusCode::NO_CONTENT)))
        .route("/vms/{id}/migrate", post(migrate))
        .route("/vms/{id}/migrate/check", post(check_migration))
        .route("/vms/{id}/migrate/cancel", post(async |State(a): State<App>, Path(id): Path<u32>| a.manager.cancel_migration(id).map(|_| StatusCode::NO_CONTENT)))
        .route("/vms/{id}/migrate/pause", post(allow_pause))
        .route("/nodes", get(async |State(a): State<App>| Json(a.manager.nodes_view())).post(pair))
        .route("/nodes/listen", put(crate::listen::open).delete(crate::listen::close))
        .route("/nodes/{fingerprint}", delete(unpair))
        .route("/nodes/{fingerprint}/manage", put(remote::grant))
        .route("/fleet", get(remote::fleet))
        .route("/at/{node}/{*path}", get(remote::proxy).post(remote::proxy).put(remote::proxy).delete(remote::proxy))
        .route("/moves/{id}/decide", post(decide_move))
        .route("/vms/{id}/backups/policy", put(own_rule))
        .route("/vms/{id}/start-anyway", post(async |State(a): State<App>, Path(id): Path<u32>| a.run("start without asking the other site", Some(id), move |m| async move { m.start_anyway(id).await })))
        .route("/sites", get(async |State(a): State<App>| a.manager.sites_page().await.map(Json)))
        .route("/sites/{name}/key", put(open_site).delete(close_site))
        .route("/sites/{name}/machines/{identity}/give-back", post(async |State(a): State<App>, Path((site, i)): Path<(String, String)>| a.run("give a machine back to its site", None, move |m| async move { m.give_back(site, i).await })))
        .route("/plans/{name}", put(async |State(a): State<App>, Path(name): Path<String>, Json(p): Json<NewPlan>| a.manager.set_plan_and_names(&name, p).map(|_| StatusCode::NO_CONTENT)).delete(async |State(a): State<App>, Path(name): Path<String>| a.manager.set_plan(&name, None).map(|_| StatusCode::NO_CONTENT)))
        .route("/plans/{name}/run", post(async |State(a): State<App>, Path(name): Path<String>, Json(how): Json<PlanRun>| a.run(&format!("carry out the plan {name}"), None, move |m| async move { m.run_plan(name, how).await })))
        .route("/plans/{name}/cancel", post(async |State(a): State<App>, Path(_): Path<String>| a.manager.cancel_plan().map(|_| StatusCode::NO_CONTENT)))
        .route("/vms/{id}/replica", put(set_replica).delete(stop_replica))
        .route("/vms/{id}/backups/policy/preview", post(preview_own_rule))
        .route("/backups", get(users_api::backups))
        .route("/backups/policy", put(backup_policy))
        .route("/backups/policy/preview", post(preview_rule))
        .route("/backups/hours/preview", post(preview_hours))
        .route("/backups/{backup}/protection", put(protect_backup))
        .route("/backups/{backup}", delete(delete_backup))
        .route("/backups/{backup}/earlier", get(async |State(a): State<App>, Path(id): Path<String>| a.manager.preview_earlier(id).await.map(Json)).delete(delete_earlier))
        .route("/backups/{backup}/files", get(async |State(a): State<App>, Path(id): Path<String>| a.manager.backup_volumes(id).await.map(Json)))
        .route("/backups/{backup}/files/{volume}", get(backup_folder))
        .route("/backups/{backup}/files/{volume}/{node}", get(backup_file))
        .route("/backups/{backup}/files/{volume}/zip", get(backup_zip))
        .route("/backups/{backup}/run", post(run_backup))
        .route("/backups/{backup}/put-back", post(put_back))
        .route("/vms/{id}/looks", get(async |State(a): State<App>, Path(id): Path<u32>| a.manager.looks(id).await.map(Json)).post(look_at_backups))
        .route("/vms/{id}/looks/accept", post(async |State(a): State<App>, Path(id): Path<u32>| a.manager.accept_looks(id).await.map(|_| StatusCode::NO_CONTENT)))
        .route("/vms/{id}/backups/claim", post(async |State(a): State<App>, Path(id): Path<u32>| a.manager.claim_backups(id).await.map(|_| StatusCode::NO_CONTENT)))
        .route("/vms/{id}/connect", post(connect))
        .route("/vms/{id}/had", delete(async |State(a): State<App>, Path(id): Path<u32>| a.manager.forget_had(id).map(|()| StatusCode::NO_CONTENT)))
        .route("/vms/{id}/restored/keep", post(keep_restored))
        .route("/vms/{id}/restored/back", post(go_back))
        .route("/backups/{backup}/verify", post(verify_backup))
        .route("/backups/{backup}/restore", post(restore_backup))
        .route("/backups/{backup}/trial", post(try_backup))
        .route("/backups/{backup}/trial/cancel", post(async |State(a): State<App>, Path(id): Path<String>| a.manager.cancel_trial(&id).map(|_| StatusCode::NO_CONTENT)))
        .route("/backups/{backup}/trial/screen", get(trial_screen))
        .route("/backups/trials", put(trial_policy))
        .route("/backups/previous", post(bring_backups).delete(leave_previous))
        .route("/backups/copy", get(async |State(a): State<App>| a.manager.copies().await.map(Json)).post(copy_backups))
        .route("/backups/copy/cancel", post(async |State(a): State<App>| a.manager.cancel_copies().map(|_| StatusCode::NO_CONTENT)))
        .route("/backups/copy/place", put(set_destination).delete(forget_destination))
        .route("/backups/received", get(async |State(a): State<App>| a.manager.senders().await.map(Json)).post(async |State(a): State<App>, Json(s): Json<Sender>| a.manager.add_sender(s).map(Json)))
        .route("/backups/received/{name}", delete(async |State(a): State<App>, Path(key): Path<String>| a.manager.remove_sender(&key).map(|_| StatusCode::NO_CONTENT)))
        .route("/backups/copy/{backup}", delete(delete_copy))
        .route("/backups/copy/{backup}/verify", post(verify_copy))
        .route("/backups/copy/{backup}/restore", post(restore_copy))
        .route("/encryption", get(async |State(a): State<App>| a.manager.encryption().await.map(Json)).post(begin_encryption))
        .route("/encryption/open", post(open_encryption))
        .route("/encryption/opening", put(change_opening))
        .route("/encryption/recovery", post(async |State(a): State<App>| a.manager.offer_recovery(asking()).map(|r| Json(json!({ "recovery": r })))).put(renew_recovery))
        .route("/encryption/recovery/try", post(try_recovery))
        .route("/encryption/learn", post(learn_keys))
        .route("/backups/key/{place}", post(offer_key).put(create_repository))
        .route("/vms/{id}/screen", get(screen))
        .route("/vms/{id}/input", post(input))
        .route("/vms/{id}/console", get(crate::screen::session::console))
        .route("/vms/{id}/serial", get(crate::serial::text))
        .route("/isos", get(list_isos))
        .route("/systems", get(async || Json(crate::systems::all())))
        .route("/isos/{name}", put(upload_iso).layer(DefaultBodyLimit::disable()).delete(delete_iso))
        .route("/isos/{name}/upload", get(iso_fits))
        .route("/imports", get(async |State(a): State<App>| a.manager.images().await.map(Json)))
        .route("/imports/look", post(look_at_backup))
        .route("/imports/{name}", put(upload_image).layer(DefaultBodyLimit::disable()).post(import_image).delete(delete_image))
        .route("/imports/{name}/upload", get(image_fits))
        .route("/imports/{name}/cancel", post(async |State(a): State<App>, Path(name): Path<String>| a.manager.cancel_import(&name).map(|_| StatusCode::NO_CONTENT)))
        .route("/tasks", get(users_api::tasks))
        .route("/tasks/{id}", get(users_api::task))
        .route("/account/password", put(users_api::change_password))
        .route("/account/totp", post(users_api::begin_enrol).put(users_api::enrol).delete(users_api::end_second_factor))
        .route("/account/second-factor", post(passkeys_api::begin_proof).put(passkeys_api::require))
        .route("/account/passkeys", get(passkeys_api::list).post(passkeys_api::begin).put(passkeys_api::add))
        .route("/account/passkeys/{passkey}", delete(passkeys_api::remove))
        .route("/account/tokens", get(users_api::tokens).post(users_api::create_token))
        .route("/account/tokens/{token}", delete(users_api::revoke_token))
        .route("/account/sign-ins", get(audit_api::sign_ins))
        .route("/audit", get(audit_api::list))
        .route("/audit/verify", get(audit_api::check))
        .route("/audit/export", get(audit_api::export))
        .route("/audit/away", get(audit_api::away).put(audit_api::send_away).delete(audit_api::keep_here))
        .route("/users", get(users_api::users).post(users_api::create_user))
        .route("/users/{name}", put(users_api::update_user).delete(users_api::delete_user))
        .route("/users/{name}/totp", delete(users_api::reset_second_factor))
        .route("/users/{name}/company", delete(oidc_api::unlink_user))
        .route("/sign-in", get(users_api::signing).put(users_api::set_signing))
        .route("/access", get(access_api::view))
        .route("/access/roles/{name}", put(access_api::set_role).delete(access_api::delete_role))
        .route("/access/groups/{name}", put(access_api::set_group).delete(access_api::delete_group))
        .route("/access/people/{name}", put(access_api::set_person))
        .route("/access/tags", post(access_api::accept))
        .route("/access/tags/forget", post(access_api::forget))
        .route("/projects", get(projects::list))
        .route("/projects/{tag}", put(projects::set).delete(projects::remove))
        .route("/access/preview", post(access_api::preview))
        .route("/access/explain", post(access_api::explain))
        .route("/account/company", post(oidc_api::link).delete(oidc_api::unlink))
        .route("/oidc", get(oidc_api::view).put(oidc_api::save).delete(oidc_api::remove))
        .route("/oidc/check", post(oidc_api::check))
        .route("/directory", get(directory_api::view).put(directory_api::save).delete(directory_api::remove))
        .route("/directory/check", post(directory_api::check))
        .merge(crate::containers::router())
        .merge(watch::bridge())
        .merge(advice::bridge())
        .merge(balance::bridge())
        .merge(ha_api::bridge())
        .merge(crate::leave_api::bridge())
        .merge(crate::vote_api::bridge())
        .merge(crate::folders_api::bridge())
        .merge(crate::export_api::bridge())
        .merge(crate::origin_api::bridge())
        .merge(crate::care::bridge())
        .merge(crate::devices::bridge())
        .merge(crate::downloads::bridge())
        .merge(crate::arm_linux::bridge())
        .merge(crate::manager::shares::bridge())
        .merge(crate::logs::bridge())
        .merge(crate::setup::bridge())
        .merge(crate::power::bridge())
        .merge(crate::parts::bridge())
        .merge(crate::ups::bridge())
        .merge(crate::mirror::bridge())
        .merge(crate::updates::bridge())
        .merge(crate::vpn_api::bridge())
        .merge(crate::snapshots_api::bridge())
        .merge(crate::copies_api::bridge())
        .merge(crate::actions_api::bridge())
        .merge(crate::requests_api::bridge())
        .route_layer(middleware::from_fn(looked))
        .route_layer(middleware::from_fn_with_state(app.clone(), same_machine))
        .route_layer(middleware::from_fn_with_state(app.clone(), authorize));

    let api = Router::new()
        .route("/login", post(login))
        .merge(oidc_api::open())
        .merge(directory_api::open())
        .merge(passkeys_api::open())
        .merge(private)
        .fallback(async || Error::not_found("Unknown route"))
        .layer(middleware::from_fn(require_csrf_header))
        .layer(middleware::from_fn(lighten));

    Router::new()
        .nest("/api", api)
        .route("/healthz", get(async || "ok"))
        .merge(watch::feed())
        .merge(ha_api::feed(&app))
        .route("/", get(whole::page))
        .route("/whole/{name}", get(whole::part))
        .route("/app.js", get(async || asset("text/javascript; charset=utf-8", include_str!("../ui/app.js"))))
        .route("/pages.js", get(async || asset("text/javascript; charset=utf-8", include_str!("../ui/pages.js"))))
        .route("/nav.js", get(async || asset("text/javascript; charset=utf-8", include_str!("../ui/nav.js"))))
        .route("/marks.js", get(async || asset("text/javascript; charset=utf-8", include_str!("../ui/marks.js"))))
        .route("/signs.js", get(async || asset("text/javascript; charset=utf-8", include_str!("../ui/signs.js"))))
        .route("/activity.js", get(async || asset("text/javascript; charset=utf-8", include_str!("../ui/activity.js"))))
        .route("/processors.js", get(async || asset("text/javascript; charset=utf-8", include_str!("../ui/processors.js"))))
        .route("/overview.js", get(async || asset("text/javascript; charset=utf-8", include_str!("../ui/overview.js"))))
        .route("/machines.js", get(async || asset("text/javascript; charset=utf-8", include_str!("../ui/machines.js"))))
        .route("/machine.js", get(async || asset("text/javascript; charset=utf-8", include_str!("../ui/machine.js"))))
        .route("/change.js", get(async || asset("text/javascript; charset=utf-8", include_str!("../ui/change.js"))))
        .route("/settings.js", get(async || asset("text/javascript; charset=utf-8", include_str!("../ui/settings.js"))))
        .route("/android.js", get(async || asset("text/javascript; charset=utf-8", include_str!("../ui/android.js"))))
        .route("/arm.js", get(async || asset("text/javascript; charset=utf-8", include_str!("../ui/arm.js"))))
        .route("/arm-fast.js", get(async || asset("text/javascript; charset=utf-8", include_str!("../ui/arm-fast.js"))))
        .route("/downloads.js", get(async || asset("text/javascript; charset=utf-8", include_str!("../ui/downloads.js"))))
        .route("/images.js", get(async || asset("text/javascript; charset=utf-8", include_str!("../ui/images.js"))))
        .route("/vote.js", get(async || asset("text/javascript; charset=utf-8", include_str!("../ui/vote.js"))))
        .route("/leave.js", get(async || asset("text/javascript; charset=utf-8", include_str!("../ui/leave.js"))))
        .route("/cluster.js", get(async || asset("text/javascript; charset=utf-8", include_str!("../ui/cluster.js"))))
        .route("/discs.js", get(async || asset("text/javascript; charset=utf-8", include_str!("../ui/discs.js"))))
        .route("/systems.js", get(async || asset("text/javascript; charset=utf-8", include_str!("../ui/systems.js"))))
        .route("/create.js", get(async || asset("text/javascript; charset=utf-8", include_str!("../ui/create.js"))))
        .route("/upload.js", get(async || asset("text/javascript; charset=utf-8", include_str!("../ui/upload.js"))))
        .route("/steps.js", get(async || asset("text/javascript; charset=utf-8", include_str!("../ui/steps.js"))))
        .route("/together.js", get(async || asset("text/javascript; charset=utf-8", include_str!("../ui/together.js"))))
        .route("/lib.js", get(async || asset("text/javascript; charset=utf-8", include_str!("../ui/lib.js"))))
        .route("/widgets.js", get(async || asset("text/javascript; charset=utf-8", include_str!("../ui/widgets.js"))))
        .route("/networks.js", get(async || asset("text/javascript; charset=utf-8", include_str!("../ui/networks.js"))))
        .route("/map.js", get(async || asset("text/javascript; charset=utf-8", include_str!("../ui/map.js"))))
        .route("/paths.js", get(async || asset("text/javascript; charset=utf-8", include_str!("../ui/paths.js"))))
        .route("/drawing.js", get(async || asset("text/javascript; charset=utf-8", include_str!("../ui/drawing.js"))))
        .route("/sketch.js", get(async || asset("text/javascript; charset=utf-8", include_str!("../ui/sketch.js"))))
        .route("/editor.js", get(async || asset("text/javascript; charset=utf-8", include_str!("../ui/editor.js"))))
        .route("/reactions.js", get(async || asset("text/javascript; charset=utf-8", include_str!("../ui/reactions.js"))))
        .route("/requests.js", get(async || asset("text/javascript; charset=utf-8", include_str!("../ui/requests.js"))))
        .route("/scheduled.js", get(async || asset("text/javascript; charset=utf-8", include_str!("../ui/scheduled.js"))))
        .route("/projects.js", get(async || asset("text/javascript; charset=utf-8", include_str!("../ui/projects.js"))))
        .route("/access.js", get(async || asset("text/javascript; charset=utf-8", include_str!("../ui/access.js"))))
        .route("/services.js", get(async || asset("text/javascript; charset=utf-8", include_str!("../ui/services.js"))))
        .route("/captures.js", get(async || asset("text/javascript; charset=utf-8", include_str!("../ui/captures.js"))))
        .route("/exits.js", get(async || asset("text/javascript; charset=utf-8", include_str!("../ui/exits.js"))))
        .route("/seen.js", get(async || asset("text/javascript; charset=utf-8", include_str!("../ui/seen.js"))))
        .route("/draft.js", get(async || asset("text/javascript; charset=utf-8", include_str!("../ui/draft.js"))))
        .route("/way.js", get(async || asset("text/javascript; charset=utf-8", include_str!("../ui/way.js"))))
        .route("/talks.js", get(async || asset("text/javascript; charset=utf-8", include_str!("../ui/talks.js"))))
        .route("/cards.js", get(async || asset("text/javascript; charset=utf-8", include_str!("../ui/cards.js"))))
        .route("/users.js", get(async || asset("text/javascript; charset=utf-8", include_str!("../ui/users.js"))))
        .route("/passkeys.js", get(async || asset("text/javascript; charset=utf-8", include_str!("../ui/passkeys.js"))))
        .route("/vpn.js", get(async || asset("text/javascript; charset=utf-8", include_str!("../ui/vpn.js"))))
        .route("/wireguard.js", get(async || asset("text/javascript; charset=utf-8", include_str!("../ui/wireguard.js"))))
        .route("/qr.js", get(async || asset("text/javascript; charset=utf-8", include_str!("../ui/qr.js"))))
        .route("/oidc.js", get(async || asset("text/javascript; charset=utf-8", include_str!("../ui/oidc.js"))))
        .route("/certificate.js", get(async || asset("text/javascript; charset=utf-8", include_str!("../ui/certificate.js"))))
        .route("/directory.js", get(async || asset("text/javascript; charset=utf-8", include_str!("../ui/directory.js"))))
        .route("/shared.js", get(async || asset("text/javascript; charset=utf-8", include_str!("../ui/shared.js"))))
        .route("/guest.js", get(async || asset("text/javascript; charset=utf-8", include_str!("../ui/guest.js"))))
        .route("/templates.js", get(async || asset("text/javascript; charset=utf-8", include_str!("../ui/templates.js"))))
        .route("/storage.js", get(async || asset("text/javascript; charset=utf-8", include_str!("../ui/storage.js"))))
        .route("/encryption.js", get(async || asset("text/javascript; charset=utf-8", include_str!("../ui/encryption.js"))))
        .route("/replicated.js", get(async || asset("text/javascript; charset=utf-8", include_str!("../ui/replicated.js"))))
        .route("/advice.js", get(async || asset("text/javascript; charset=utf-8", include_str!("../ui/advice.js"))))
        .route("/alerts.js", get(async || asset("text/javascript; charset=utf-8", include_str!("../ui/alerts.js"))))
        .route("/chats.js", get(async || asset("text/javascript; charset=utf-8", include_str!("../ui/chats.js"))))
        .route("/destinations.js", get(async || asset("text/javascript; charset=utf-8", include_str!("../ui/destinations.js"))))
        .route("/security.js", get(async || asset("text/javascript; charset=utf-8", include_str!("../ui/security.js"))))
        .route("/files.js", get(async || asset("text/javascript; charset=utf-8", include_str!("../ui/files.js"))))
        .route("/copies.js", get(async || asset("text/javascript; charset=utf-8", include_str!("../ui/copies.js"))))
        .route("/had.js", get(async || asset("text/javascript; charset=utf-8", include_str!("../ui/had.js"))))
        .route("/putback.js", get(async || asset("text/javascript; charset=utf-8", include_str!("../ui/putback.js"))))
        .route("/looks.js", get(async || asset("text/javascript; charset=utf-8", include_str!("../ui/looks.js"))))
        .route("/sites.js", get(async || asset("text/javascript; charset=utf-8", include_str!("../ui/sites.js"))))
        .route("/replicas.js", get(async || asset("text/javascript; charset=utf-8", include_str!("../ui/replicas.js"))))
        .route("/far.js", get(async || asset("text/javascript; charset=utf-8", include_str!("../ui/far.js"))))
        .route("/snapshots.js", get(async || asset("text/javascript; charset=utf-8", include_str!("../ui/snapshots.js"))))
        .route("/hours.js", get(async || asset("text/javascript; charset=utf-8", include_str!("../ui/hours.js"))))
        .route("/retain.js", get(async || asset("text/javascript; charset=utf-8", include_str!("../ui/retain.js"))))
        .route("/backups.js", get(async || asset("text/javascript; charset=utf-8", include_str!("../ui/backups.js"))))
        .route("/console.js", get(async || asset("text/javascript; charset=utf-8", include_str!("../ui/console.js"))))
        .route("/containers.js", get(async || asset("text/javascript; charset=utf-8", include_str!("../ui/containers.js"))))
        .route("/screen.js", get(async || asset("text/javascript; charset=utf-8", include_str!("../ui/screen.js"))))
        .route("/screen-worker.js", get(async || asset("text/javascript; charset=utf-8", include_str!("../ui/screen-worker.js"))))
        .route("/screen-keys.js", get(async || asset("text/javascript; charset=utf-8", include_str!("../ui/screen-keys.js"))))
        .route("/text-console.js", get(async || asset("text/javascript; charset=utf-8", include_str!("../ui/text-console.js"))))
        .route("/terminal.js", get(async || asset("text/javascript; charset=utf-8", include_str!("../ui/terminal.js"))))
        .route("/terminal-core.js", get(async || asset("text/javascript; charset=utf-8", include_str!("../ui/terminal-core.js"))))
        .route("/guest-tools.js", get(async || asset("text/javascript; charset=utf-8", include_str!("../ui/guest-tools.js"))))
        .route("/screen-text.js", get(async || asset("text/javascript; charset=utf-8", include_str!("../ui/screen-text.js"))))
        .route("/screen.css", get(async || asset("text/css; charset=utf-8", include_str!("../ui/screen.css"))))
        .route("/nodes.js", get(async || asset("text/javascript; charset=utf-8", include_str!("../ui/nodes.js"))))
        .route("/migrate.js", get(async || asset("text/javascript; charset=utf-8", include_str!("../ui/migrate.js"))))
        .route("/folders.js", get(async || asset("text/javascript; charset=utf-8", include_str!("../ui/folders.js"))))
        .route("/origin.js", get(async || asset("text/javascript; charset=utf-8", include_str!("../ui/origin.js"))))
        .route("/export.js", get(async || asset("text/javascript; charset=utf-8", include_str!("../ui/export.js"))))
        .route("/balance.js", get(async || asset("text/javascript; charset=utf-8", include_str!("../ui/balance.js"))))
        .route("/ha.js", get(async || asset("text/javascript; charset=utf-8", include_str!("../ui/ha.js"))))
        .route("/audit.js", get(async || asset("text/javascript; charset=utf-8", include_str!("../ui/audit.js"))))
        .route("/signing.js", get(async || asset("text/javascript; charset=utf-8", include_str!("../ui/signing.js"))))
        .route("/usage.js", get(async || asset("text/javascript; charset=utf-8", include_str!("../ui/usage.js"))))
        .route("/devices.js", get(async || asset("text/javascript; charset=utf-8", include_str!("../ui/devices.js"))))
        .route("/resources.js", get(async || asset("text/javascript; charset=utf-8", include_str!("../ui/resources.js"))))
        .route("/drives.js", get(async || asset("text/javascript; charset=utf-8", include_str!("../ui/drives.js"))))
        .route("/zone.js", get(async || asset("text/javascript; charset=utf-8", include_str!("../ui/zone.js"))))
        .route("/zones.js", get(async || asset("text/javascript; charset=utf-8", include_str!("../ui/zones.js"))))
        .route("/mirror.js", get(async || asset("text/javascript; charset=utf-8", include_str!("../ui/mirror.js"))))
        .route("/ups.js", get(async || asset("text/javascript; charset=utf-8", include_str!("../ui/ups.js"))))
        .route("/power.js", get(async || asset("text/javascript; charset=utf-8", include_str!("../ui/power.js"))))
        .route("/setup.js", get(async || asset("text/javascript; charset=utf-8", include_str!("../ui/setup.js"))))
        .route("/empty.js", get(async || asset("text/javascript; charset=utf-8", include_str!("../ui/empty.js"))))
        .route("/grow.js", get(async || asset("text/javascript; charset=utf-8", include_str!("../ui/grow.js"))))
        .route("/off.js", get(async || asset("text/javascript; charset=utf-8", include_str!("../ui/off.js"))))
        .route("/holds.js", get(async || asset("text/javascript; charset=utf-8", include_str!("../ui/holds.js"))))
        .route("/ports.js", get(async || asset("text/javascript; charset=utf-8", include_str!("../ui/ports.js"))))
        .route("/updates.js", get(async || asset("text/javascript; charset=utf-8", include_str!("../ui/updates.js"))))
        .route("/logs.js", get(async || asset("text/javascript; charset=utf-8", include_str!("../ui/logs.js"))))
        .route("/style.css", get(async || asset("text/css; charset=utf-8", include_str!("../ui/style.css"))))
        .layer(middleware::from_fn(security_headers))
        .with_state(app)
}

fn asset(mime: &'static str, body: &'static str) -> impl IntoResponse {
    ([(header::CONTENT_TYPE, mime)], body)
}

// ---- Security ----

async fn security_headers(req: Request, next: Next) -> Response {
    let mut res = next.run(req).await;
    for (k, v) in [
        ("content-security-policy", "default-src 'self'; img-src 'self' blob: data:; frame-ancestors 'none'; base-uri 'none'; form-action 'self'"),
        ("x-content-type-options", "nosniff"),
        ("referrer-policy", "no-referrer"),
        // No page of another site shares a group of windows with this one, nor takes in what it answers.
        ("cross-origin-opener-policy", "same-origin"),
        ("cross-origin-resource-policy", "same-origin"),
    ] {
        res.headers_mut().insert(k, HeaderValue::from_static(v));
    }
    // Nothing is left on the disk of whoever looks, but the page itself, which is the same for everybody and says so.
    res.headers_mut().entry(header::CACHE_CONTROL).or_insert(HeaderValue::from_static("no-store"));
    res
}

/// Numbers are used again. A request that says which machine it means, with `?machine=IDENTITY`, does
/// nothing if that number is of another one by now.
async fn same_machine(State(app): State<App>, req: Request, next: Next) -> Response {
    let said = req.uri().query().and_then(|q| q.split('&').find_map(|p| p.strip_prefix("machine=")));
    let id = req.uri().path().split_once("/vms/").and_then(|(_, rest)| rest.split('/').next()?.parse().ok());
    if let (Some(said), Some(id)) = (said, id) {
        match app.manager.view(id) {
            Ok(v) if v.identity() == Some(said) => {}
            Ok(_) => return Error::conflict(format!("Machine {id} is not the one that was shown: its number is of another one now. Nothing was done")).into_response(),
            Err(e) => return e.into_response(),
        }
    }
    next.run(req).await
}

async fn require_csrf_header(req: Request, next: Next) -> Response {
    let read_only = matches!(*req.method(), Method::GET | Method::HEAD);
    // A browser only adds the cookie by itself, never a token.
    if !read_only && bearer(req.headers()).is_none() && !req.headers().contains_key(CSRF_HEADER) {
        let message = format!("Missing header {CSRF_HEADER}");
        return Error { status: StatusCode::FORBIDDEN, message }.into_response();
    }
    next.run(req).await
}

#[derive(Deserialize)]
struct Credentials {
    user: String,
    password: String,
    /// From the authenticator or a recovery one, for those who use a second factor.
    #[serde(default)]
    code: String,
    /// In the place of the code.
    #[serde(default)]
    passkey: Option<Assertion>,
    /// The password is that of the directory of the company. It has to be said: a password of here is never sent there.
    #[serde(default)]
    directory: bool,
}

/// The password is right and is not enough. `passkey` is what the page needs to ask for one.
pub(crate) fn needs_second(passkey: Option<Value>) -> Response {
    let text = if passkey.is_some() { "Use your passkey, or enter a code" } else { "Enter the code from your authenticator, or a recovery code" };
    (StatusCode::UNAUTHORIZED, Json(json!({ "error": text, "second_factor": true, "passkey": passkey }))).into_response()
}

async fn login(
    State(app): State<App>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    secure: Secured,
    At(at): At,
    headers: HeaderMap,
    Json(c): Json<Credentials>,
) -> Result<Response> {
    let (auth, typed, directory) = (app.auth.clone(), c.user.clone(), c.directory);
    let browser = guesses::sent(&headers, &typed, directory, secure);
    let (name, with_code) = (c.user.clone(), c.passkey.is_some() || !c.code.trim().is_empty());
    // Apart from the connection: whoever hangs up without waiting is recorded too.
    let enter = auth.clone();
    let attempt = tokio::spawn(async move {
        let second = Second { code: c.code, passkey: c.passkey, at, browser };
        if c.directory {
            return directory_api::enter(&app, addr.ip(), &c.user, &c.password, second).await;
        }
        let result = tokio::task::spawn_blocking(move || enter.login(addr.ip(), &c.user, &c.password, &second)).await?;
        audit_api::signed_in(&app, addr.ip(), &name, with_code, &result).await;
        result.map(|l| (l, name))
    });
    let (login, user) = attempt.await??;
    Ok(match login {
        Login::Ok(token) => {
            let cookies = std::iter::once(secure.set_cookie(&token, auth.longest())).chain(auth.know_browser(&typed, directory, secure));
            (AppendHeaders(cookies.map(|c| (header::SET_COOKIE, c)).collect::<Vec<_>>()), Json(json!({ "user": user }))).into_response()
        }
        Login::NeedsCode(passkey) => needs_second(passkey),
    })
}

async fn logout(State(app): State<App>, secure: Secured, headers: HeaderMap) -> impl IntoResponse {
    if let Some(t) = session_token(&headers, secure) {
        app.auth.logout(t);
    }
    ([(header::SET_COOKIE, secure.set_cookie("", 0))], StatusCode::NO_CONTENT)
}

// ---- Backups ----

async fn backup_vm(State(app): State<App>, Path(id): Path<u32>) -> Accepted {
    app.run("back up", Some(id), |m| async move { m.backup(id, false).await })
}

async fn verify_backup(State(app): State<App>, Path(backup): Path<String>) -> Accepted {
    app.run(&format!("verify backup {backup}"), None, |m| async move { m.verify_backup(Place::First, backup).await })
}

async fn delete_backup(State(app): State<App>, Path(backup): Path<String>) -> Accepted {
    app.run(&format!("delete backup {backup}"), None, |m| async move { m.delete_backup(Place::First, backup).await })
}

async fn delete_earlier(State(app): State<App>, Path(backup): Path<String>) -> Accepted {
    app.run(&format!("delete the backups of the earlier machine of {backup}"), None, |m| async move { m.delete_earlier(backup).await })
}

#[derive(Deserialize)]
struct Restore {
    /// Id of the new machine; by default the original one if it is free.
    #[serde(default)]
    id: Option<u32>,
    /// Gives it a network address of its own instead of the one it had.
    #[serde(default)]
    new_address: bool,
    /// One for all the disks or one for each; if empty, where they were.
    #[serde(default)]
    locations: Vec<Option<String>>,
}

/// A machine made from another one or from a backup, and whether it was left without what put that one before the others.
fn made(new: (u32, bool)) -> Option<String> {
    with(new, door::made(new.0))
}

/// The same, with what there already is to say of it.
fn with((id, dropped): (u32, bool), told: Option<String>) -> Option<String> {
    let less = dropped.then(|| format!("Machine {id} is made with the normal importance and the same limits: giving a machine more than that is up to whoever may decide what each one gets of the node"));
    Some([told, less].into_iter().flatten().collect::<Vec<_>>().join(". ")).filter(|s| !s.is_empty())
}

async fn restored(m: &Manager, new: (u32, bool)) -> Result<Option<String>> {
    Ok(with(new, m.restored_note(new.0).await))
}

async fn restore_backup(State(app): State<App>, Path(backup): Path<String>, Json(r): Json<Restore>) -> Accepted {
    let modest = users_api::modest();
    app.run(&format!("restore backup {backup}"), None, move |m| async move { restored(&m, m.restore_as(Place::First, backup, r.id, r.new_address, r.locations, modest).await?).await })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RunBackup {
    id: Option<u32>,
    #[serde(default)]
    new_address: bool,
    #[serde(default)]
    locations: Vec<Option<String>>,
    /// Without network, until somebody connects it.
    #[serde(default)]
    isolated: bool,
}

async fn run_backup(State(app): State<App>, Path(backup): Path<String>, Json(p): Json<RunBackup>) -> Result<Accepted> {
    door::running_new()?;
    let modest = users_api::modest();
    Ok(app.run(&format!("start a machine from backup {backup}"), None, move |m| async move { restored(&m, m.run_as(backup, p.id, p.new_address, p.locations, true, p.isolated, modest).await?).await }))
}

/// Over the machine that it was made from.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PutBack {
    /// Numbers of the disks; if empty, the whole machine.
    #[serde(default)]
    disks: Vec<usize>,
    /// It starts at once from the backup, and the disks arrive meanwhile. It also takes the permission to start the machine.
    #[serde(default)]
    start: bool,
}

async fn put_back(State(app): State<App>, Path(backup): Path<String>, Json(p): Json<PutBack>) -> Result<Accepted> {
    let action = format!("restore backup {backup} over its machine");
    // Of one that has no machine here, it is said there why not.
    let Some(id) = users_api::backup_owner(&app, &backup).await.filter(|id| !oxhive_box::proto::is_box(*id)) else {
        return Ok(app.run(&action, None, |m| crate::tasks::apart(move || async move { m.put_back(backup, p.disks, p.start).await })));
    };
    if p.start {
        door::starting_restored(id)?;
    }
    let old = app.manager.machine_of(backup.clone()).await?;
    let (now, largest) = (app.manager.view(id)?, app.manager.largest_disks(id)?);
    let wanted = || old.every_disk().filter(|(n, _)| p.disks.is_empty() || p.disks.contains(n));
    // Those that the machine no longer has go back to where they were; the others stay where they are.
    for (_, d) in wanted().filter(|(n, _)| !now.has_disk(*n)) {
        users_api::check_location(d.place.as_ref().map(|p| p.location.as_str()))?;
    }
    let more = wanted().fold(0u64, |n, (i, d)| n.saturating_add(d.size_gib.saturating_sub(largest.get(i).copied().unwrap_or(0))));
    let (bound, step) = (Bound::on(&app, id), Step::AddDisk(more));
    if more > 0 {
        bound.check(step)?;
    }
    Ok(app.run(&action, Some(id), move |m| async move {
        // The others of its project only wait for it if it grows.
        let _turn = if more > 0 { bound.turn(step).await? } else { vec![] };
        crate::tasks::apart(|| m.put_back(backup, p.disks, p.start)).await
    }))
}

/// It gets back the cards that it had, so whoever asks has to be able to use those networks.
async fn connect(State(app): State<App>, Path(id): Path<u32>) -> Result<StatusCode> {
    app.manager.view(id)?;
    app.manager.connect_isolated(id).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn look_at_backups(State(app): State<App>, Path(id): Path<u32>) -> Accepted {
    app.run("look for signs of an attack in the backups", Some(id), |m| async move { m.look_at_backups(id).await })
}

async fn keep_restored(State(app): State<App>, Path(id): Path<u32>) -> Accepted {
    app.run("keep the restored machine", Some(id), |m| async move { m.keep_restored(id).await })
}

async fn go_back(State(app): State<App>, Path(id): Path<u32>) -> Accepted {
    app.run("go back to before the restore", Some(id), |m| async move { m.go_back(id).await })
}

// ---- Files inside a backup ----

#[derive(Deserialize)]
struct Folder {
    /// The one of an entry of another folder.
    #[serde(default)]
    node: Option<u64>,
    #[serde(default)]
    find: Option<String>,
}

async fn backup_folder(State(app): State<App>, Path((backup, volume)): Path<(String, usize)>, Query(q): Query<Folder>) -> Result<Json<Value>> {
    Ok(Json(app.manager.backup_folder(backup, volume, q.node, q.find).await?))
}

#[derive(Deserialize)]
struct SaveAs {
    /// Name for whoever downloads it.
    #[serde(default)]
    name: Option<String>,
}

#[derive(Deserialize)]
struct Bundle {
    #[serde(default)]
    node: Option<u64>,
    /// Entries of the folder, separated by commas; without them, all.
    #[serde(default)]
    only: Option<String>,
    #[serde(default)]
    name: Option<String>,
}

/// Always to be saved, never to be shown: what is inside was written by a guest.
fn attachment(name: Option<String>, d: Download) -> Response {
    let name = name.filter(|n| !n.is_empty()).unwrap_or_else(|| "file".into());
    let plain: String = name.chars().take(150).map(|c| if c.is_ascii_alphanumeric() || " .-_()+".contains(c) { c } else { '_' }).collect();
    let coded: String = name.chars().take(150).collect::<String>().bytes().map(|b| if b.is_ascii_alphanumeric() || b".-_".contains(&b) { char::from(b).to_string() } else { format!("%{b:02X}") }).collect();
    let mut res = Response::new(Body::empty());
    let h = res.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static("application/octet-stream"));
    if let Ok(v) = HeaderValue::from_str(&format!("attachment; filename=\"{plain}\"; filename*=UTF-8''{coded}")) {
        h.insert(header::CONTENT_DISPOSITION, v);
    }
    if let Some(size) = d.size {
        h.insert(header::CONTENT_LENGTH, size.into());
    }
    *res.body_mut() = Body::from_stream(d.stream());
    res
}

async fn backup_file(State(app): State<App>, Path((backup, volume, node)): Path<(String, usize, u64)>, Query(q): Query<SaveAs>) -> Result<Response> {
    Ok(attachment(q.name, app.manager.backup_download(backup, What::File { volume, node }).await?))
}

async fn backup_zip(State(app): State<App>, Path((backup, volume)): Path<(String, usize)>, Query(q): Query<Bundle>) -> Result<Response> {
    let only = q.only.iter().flat_map(|o| o.split(',')).filter(|n| !n.is_empty()).map(str::parse).collect::<std::result::Result<Vec<u64>, _>>().map_err(|_| Error::bad("That is not a list of files"))?;
    Ok(attachment(q.name, app.manager.backup_download(backup, What::Zip { volume, node: q.node, only }).await?))
}

async fn try_backup(State(app): State<App>, Path(backup): Path<String>) -> Accepted {
    app.run(&format!("test restore of backup {backup}"), None, |m| async move { m.try_backup(backup).await })
}

async fn trial_screen(State(app): State<App>, Path(backup): Path<String>) -> Result<impl IntoResponse> {
    Ok(([(header::CONTENT_TYPE, "image/png")], app.manager.trial_screen(&backup).await?))
}

async fn trial_policy(State(app): State<App>, Json(p): Json<TrialPolicy>) -> Accepted {
    app.run("change automatic test restores", None, |m| async move { m.set_trial_policy(p) })
}

async fn bring_backups(State(app): State<App>) -> Accepted {
    app.run("bring the backups of the previous repository", None, |m| async move { m.bring_backups().await })
}

async fn leave_previous(State(app): State<App>) -> Accepted {
    app.run("leave the backups of the previous repository where they are", None, |m| async move { m.leave_previous() })
}

async fn copy_backups(State(app): State<App>) -> Accepted {
    app.run("copy backups to the second repository", None, |m| async move { m.copy_backups().await })
}

async fn set_destination(State(app): State<App>, Json(d): Json<Destination>) -> Result<Json<Value>> {
    app.manager.set_destination(d).await.map(Json)
}

async fn forget_destination(State(app): State<App>) -> Accepted {
    app.run("stop copying the backups far away", None, |m| async move { m.forget_destination() })
}

async fn verify_copy(State(app): State<App>, Path(backup): Path<String>) -> Accepted {
    app.run(&format!("verify second copy {backup}"), None, |m| async move { m.verify_backup(Place::Copy, backup).await })
}

async fn delete_copy(State(app): State<App>, Path(backup): Path<String>) -> Accepted {
    app.run(&format!("delete second copy {backup}"), None, |m| async move { m.delete_backup(Place::Copy, backup).await })
}

async fn restore_copy(State(app): State<App>, Path(backup): Path<String>, Json(r): Json<Restore>) -> Accepted {
    let modest = users_api::modest();
    app.run(&format!("restore second copy {backup}"), None, move |m| async move { restored(&m, m.restore_as(Place::Copy, backup, r.id, r.new_address, r.locations, modest).await?).await })
}

/// To create an encrypted repository where there is none. The recovery key is given only in the
/// reply to the first request, and nothing is created until the second one brings it back.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NewRepository {
    #[serde(default)]
    recovery: String,
    /// Accepts that the repository there was before is lost.
    #[serde(default)]
    again: bool,
}

/// The key is only for the session that asked for it.
fn asking() -> String {
    let me = me();
    format!("{} {}", me.user, me.session.as_deref().unwrap_or_default())
}

async fn offer_key(State(app): State<App>, Path(place): Path<Place>, Json(b): Json<NewRepository>) -> Result<Json<Value>> {
    Ok(Json(json!({ "recovery": app.manager.offer_key(place, asking(), b.again).await? })))
}

async fn create_repository(State(app): State<App>, Path(place): Path<Place>, Json(b): Json<NewRepository>) -> Accepted {
    let by = asking();
    app.run("create encrypted backup repository", None, |m| async move { m.create_repository(place, by, b.recovery, b.again).await })
}

/// The general policy, as somebody asks for it.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NewPolicy {
    /// Hours between automatic backups; null turns them off.
    every_hours: Option<u32>,
    /// Good automatic backups kept for each machine. A number means that many of the newest.
    #[serde(deserialize_with = "crate::manager::keep_or_number")]
    keep: Keep,
    /// Days during which nobody can delete a new backup; null for none.
    #[serde(default)]
    protect_days: Option<u32>,
    /// At which hours they begin; null leaves them as they are.
    #[serde(default)]
    hours: Option<BackupHours>,
}

async fn backup_policy(State(app): State<App>, Json(b): Json<NewPolicy>) -> Accepted {
    let p = Policy { every_hours: b.every_hours, keep: b.keep, protect_days: b.protect_days };
    app.run("change automatic backups", None, |m| async move { m.set_backup_policy_and_hours(p, b.hours) })
}

/// Nothing is changed by asking.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct HoursPreview {
    /// Hours between automatic backups.
    every_hours: u32,
    hours: BackupHours,
}

async fn preview_hours(State(app): State<App>, Json(b): Json<HoursPreview>) -> Result<Json<Value>> {
    Ok(Json(app.manager.preview_hours(b.hours, b.every_hours)?))
}

/// How this node opens its encrypted disks after a restart, and the recovery key that was shown before.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NewEncryption {
    recovery: String,
    opens: Opens,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Recovery {
    recovery: String,
}

/// The passphrase of the encrypted disks, or their recovery key.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OpenDisks {
    secret: String,
}

/// The recovery key of the node that encrypted what is in that location.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LearnKeys {
    location: String,
    recovery: String,
}

async fn begin_encryption(State(app): State<App>, Json(b): Json<NewEncryption>) -> Result<StatusCode> {
    app.manager.begin_encryption(&asking(), &b.recovery, b.opens).await.map(|_| StatusCode::NO_CONTENT)
}

async fn open_encryption(State(app): State<App>, Json(b): Json<OpenDisks>) -> Result<StatusCode> {
    app.manager.open_encryption(b.secret).await.map(|_| StatusCode::NO_CONTENT)
}

async fn change_opening(State(app): State<App>, Json(b): Json<Opens>) -> Result<StatusCode> {
    app.manager.change_opening(b).await.map(|_| StatusCode::NO_CONTENT)
}

async fn renew_recovery(State(app): State<App>, Json(b): Json<Recovery>) -> Result<StatusCode> {
    app.manager.renew_recovery(&asking(), &b.recovery).await.map(|_| StatusCode::NO_CONTENT)
}

async fn try_recovery(State(app): State<App>, Json(b): Json<Recovery>) -> Result<StatusCode> {
    app.manager.try_recovery(b.recovery).await.map(|_| StatusCode::NO_CONTENT)
}

async fn learn_keys(State(app): State<App>, Json(b): Json<LearnKeys>) -> Result<Json<Value>> {
    Ok(Json(json!({ "keys": app.manager.learn_keys(&b.location, b.recovery).await? })))
}

/// Its own rule, or none to follow the general one.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OneRule {
    rule: Option<OwnRule>,
}

async fn own_rule(State(app): State<App>, Path(id): Path<u32>, Json(b): Json<OneRule>) -> Accepted {
    app.run("change how long the backups stay", Some(id), |m| async move { m.set_own_rule(id, b.rule) })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SiteKey {
    /// The recovery key or the passphrase of its copies.
    secret: String,
}

async fn open_site(State(app): State<App>, Path(name): Path<String>, Json(k): Json<SiteKey>) -> Result<StatusCode> {
    app.manager.open_site(name, k.secret).await.map(|_| StatusCode::NO_CONTENT)
}

async fn close_site(State(app): State<App>, Path(name): Path<String>) -> Result<StatusCode> {
    app.manager.close_site(name).await.map(|_| StatusCode::NO_CONTENT)
}

async fn set_replica(State(app): State<App>, Path(id): Path<u32>, Json(r): Json<ReplicaRule>) -> Accepted {
    app.run("copy to the other site all the time", Some(id), move |m| async move { m.set_replica(id, Some(r)).await })
}

async fn stop_replica(State(app): State<App>, Path(id): Path<u32>) -> Accepted {
    app.run("stop copying to the other site", Some(id), move |m| async move { m.set_replica(id, None).await })
}

/// Nothing is changed by asking.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RulePreview {
    keep: Keep,
}

async fn preview_rule(State(app): State<App>, Json(b): Json<RulePreview>) -> Result<Json<Value>> {
    Ok(Json(app.manager.preview_rule(None, b.keep).await?))
}

async fn preview_own_rule(State(app): State<App>, Path(id): Path<u32>, Json(b): Json<RulePreview>) -> Result<Json<Value>> {
    let mut v = app.manager.preview_rule(Some(id), b.keep).await?;
    if !me().access.everywhere() {
        // How much is shared with the backups of others is not theirs to know.
        v["freed"] = Value::Null;
    }
    Ok(Json(v))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Protection {
    /// From now.
    days: u32,
}

async fn protect_backup(State(app): State<App>, Path(backup): Path<String>, Json(b): Json<Protection>) -> Accepted {
    app.run(&format!("protect backup {backup}"), None, |m| async move { m.protect_backup(Place::First, backup, b.days).await })
}

// ---- Other nodes ----

async fn pair(State(app): State<App>, Json(p): Json<Peer>) -> Accepted {
    app.run(&format!("pair with node {}", p.name), None, |m| async move { m.nodes.pair(p) })
}

async fn unpair(State(app): State<App>, Path(fingerprint): Path<String>) -> Result<Accepted> {
    let name = app.manager.nodes.peer(&fingerprint)?.name;
    note("name", name.as_str());
    Ok(app.run(&format!("unpair node {name}"), None, |m| async move { m.unpair(&fingerprint) }))
}

#[derive(Deserialize)]
struct Target {
    node: String,
    #[serde(default)]
    location: Option<String>,
    #[serde(default)]
    disks: Option<Disks>,
}

async fn check_migration(State(app): State<App>, Path(id): Path<u32>, Json(t): Json<Target>) -> Result<Json<Value>> {
    let names = crate::balance::may_name(&me());
    let (v, left) = tokio::join!(app.manager.check_migration(id, &t.node, t.location, t.disks), app.manager.left_if_moved(id, &t.node));
    let mut v = v?;
    // Not known is not nobody.
    v["people"] = json!(match left {
        Ok(l) => l.map(|l| l.tell(names)),
        Err(e) => Some(format!("it is not known who would lose it: {}", e.message)),
    });
    Ok(Json(v))
}

#[derive(Deserialize)]
struct LongerPause {
    /// The machine may be stopped if it is expected to be for less than these ms, up to 10000.
    pause_ms: u64,
}

async fn allow_pause(State(app): State<App>, Path(id): Path<u32>, Json(p): Json<LongerPause>) -> Result<StatusCode> {
    app.manager.allow_pause(id, p.pause_ms)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn migrate(State(app): State<App>, Path(id): Path<u32>, Json(t): Json<Trip>) -> Result<Accepted> {
    app.manager.view(id)?;
    note("to", app.manager.nodes.known(&t.node));
    Ok(app.run("migrate", Some(id), |m| async move { m.migrate(id, t).await }))
}

#[derive(Deserialize)]
struct Decision {
    /// The machine stays on this node; otherwise, its copy here is deleted.
    here: bool,
}

async fn decide_move(State(app): State<App>, Path(id): Path<String>, Json(d): Json<Decision>) -> Accepted {
    let action = if d.here { "keep the machine of a migration" } else { "give up the machine of a migration" };
    app.run(action, None, |m| async move { m.decide(&id, d.here).await })
}

// ---- Cluster ----

#[derive(Deserialize)]
struct Maintenance {
    active: bool,
}

async fn maintenance(State(app): State<App>, Path(id): Path<u64>, Json(m): Json<Maintenance>) -> Accepted {
    let modules = app.modules.clone();
    let action = format!("{} maintenance on node {id}", if m.active { "start" } else { "end" });
    app.run(&action, None, |_| async move { modules.set_maintenance(id, m.active).await })
}

// ---- Machines ----

#[derive(Deserialize)]
struct NewVm {
    id: Option<u32>,
    settings: Settings,
    #[serde(default)]
    disks: Vec<NewDisk>,
    #[serde(default)]
    guest: Option<NewGuest>,
    /// It is an Android, which this node downloads and prepares. Its only disk in `disks` is the one for what people keep.
    #[serde(default)]
    android: Option<NewAndroid>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Looked {
    /// The `revision` that the machine had when you looked at it: if it is another one by the time the change is made, nothing is done.
    revision: Option<String>,
    /// The `identity` of the machine that you mean.
    #[allow(dead_code)]
    machine: Option<String>,
}

#[derive(Deserialize)]
struct Alone {
    /// Refuse it if there is already a machine with that name, or one is being created.
    #[serde(default)]
    unique_name: bool,
}

async fn create_vm(State(app): State<App>, Query(q): Query<Alone>, Json(Filled(mut b)): Json<Filled<NewVm>>) -> Result<Accepted> {
    if let Some(a) = &b.android {
        a.settle(&mut b.settings, &mut b.disks)?;
        if b.guest.is_some() {
            return Err(Error::bad("An Android does not take an initial configuration"));
        }
    }
    b.settings.validate()?;
    crate::systems::check_new(&b.settings)?;
    door::settings(None, &mut b.settings)?;
    users_api::check_disks(&b.disks)?;
    app.manager.check_addresses(None, &[], &written(&b.settings))?;
    let (bound, step) = (Bound::new_machine(&app, b.id, &b.settings)?, Step::Create(Size::new(&b.settings, &b.disks)));
    bound.check(step)?;
    let tags = if users_api::gives_access() { b.settings.tags.clone() } else { bound.joins() };
    let (auth, tasks, by) = (app.auth.clone(), app.tasks.clone(), me().user.clone());
    b.guest.iter().try_for_each(NewGuest::validate)?;
    let name = q.unique_name.then(|| app.manager.hold_name(&b.settings.name)).transpose()?;
    Ok(app.run("create", b.id, |m| async move {
        crate::tasks::about(&b.settings.name);
        let _name = name;
        if let Some(a) = &b.android {
            // Before anything is made: it may take long, or not come.
            m.bring_android(&tasks, a, &by).await?;
        }
        let turn = bound.turn(step).await?;
        let id = m.create(b.id, b.settings, b.disks).await?;
        note("new", id);
        if let Err(e) = tokio::task::spawn_blocking(move || auth.accept(id, &tags)).await? {
            // Whoever made it would not see it, and it would not count.
            if !bound.joins().is_empty() {
                m.delete(id).await?;
            }
            return Err(e);
        }
        m.sign_tags(Some(id), &by);
        drop(turn);
        if b.guest.is_some() {
            m.set_guest(id, b.guest).await?;
        }
        if let Some(a) = b.android
            && let Err(e) = m.fill_android(id, a).await
        {
            // It has nothing yet, and nobody has used it.
            m.delete(id).await?;
            return Err(e);
        }
        m.write_disks_safely(None, Some(id)).await
    }))
}

async fn clone_vm(State(app): State<App>, Path(id): Path<u32>, Query(q): Query<Alone>, Json(b): Json<NewClone>) -> Result<Accepted> {
    app.manager.view(id)?;
    b.guest.iter().try_for_each(NewGuest::validate)?;
    let action = format!("{} {}", if b.linked { "create linked machine" } else { "copy to" }, b.name.escape_debug());
    let modest = users_api::modest();
    let name = q.unique_name.then(|| app.manager.hold_name(&b.name)).transpose()?;
    Ok(app.run(&action, Some(id), move |m| async move {
        let _name = name;
        m.clone_as(id, b, modest).await.map(made)
    }))
}

#[derive(Deserialize)]
struct Template {
    active: bool,
}

async fn set_template(State(app): State<App>, Path(id): Path<u32>, Query(q): Query<Looked>, Json(t): Json<Template>) -> Result<Accepted> {
    app.manager.view(id)?;
    let action = if t.active { "turn into template" } else { "turn back into machine" };
    Ok(app.run(action, Some(id), |m| async move { seen(q.revision, m.set_template(id, t.active)).await }))
}

/// `null` removes the configuration.
async fn set_guest(State(app): State<App>, Path(id): Path<u32>, Query(q): Query<Looked>, Json(g): Json<Option<NewGuest>>) -> Result<Accepted> {
    app.manager.view(id)?;
    g.iter().try_for_each(NewGuest::validate)?;
    Ok(app.run("change initial configuration", Some(id), |m| async move { seen(q.revision, m.set_guest(id, g)).await }))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Security {
    secure_boot: bool,
    tpm: bool,
    /// Adds the certificates of Microsoft of 2023 to those that the machine trusts, if it has Secure Boot. It changes what its TPM
    /// measures, so BitLocker asks for its recovery key the next time unless it was suspended.
    #[serde(default)]
    certificates_2023: bool,
}

async fn set_security(State(app): State<App>, Path(id): Path<u32>, Query(q): Query<Looked>, Json(s): Json<Security>) -> Result<Accepted> {
    app.manager.view(id)?;
    let word = |on| if on { "on" } else { "off" };
    let (secure, tpm) = (word(s.secure_boot), word(s.tpm));
    let action = if s.certificates_2023 { format!("set Secure Boot {} and TPM {}, with the certificates of 2023", secure, tpm) } else { format!("set Secure Boot {} and TPM {}", secure, tpm) };
    Ok(app.run(&action, Some(id), |m| async move {
        let work = async {
            let before = m.view(id)?.settings().clone();
            if (before.secure_boot, before.tpm) != (s.secure_boot, s.tpm) || !s.certificates_2023 {
                m.set_security(id, s.secure_boot, s.tpm).await?;
            }
            // Turned on now, it gets them with the rest at its next start.
            if s.certificates_2023 && before.secure_boot && s.secure_boot { m.renew_keys(id).await } else { Ok(()) }
        };
        seen(q.revision, work).await
    }))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct UpdateWhen {
    /// `next-start` keeps for the next start what cannot change while the machine runs. It has to be
    /// shut down and started from here: restarting from inside is not enough. The same settings it
    /// has now forget what was waiting. `now` changes at once what can be, and only what is left
    /// waits: `POST /vms/{id}/changes/check` says which is which.
    at: Option<UpdateAt>,
    /// The `revision` that the machine had when you looked at it: if it is another one by the time the change is made,
    /// nothing is done. To keep what others changed instead, send `seen`.
    revision: Option<String>,
    /// The `identity` of the machine that you mean.
    #[allow(dead_code)]
    machine: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NewSettings {
    /// The settings that you were shown before changing them. What others changed since is kept, and `theirs` in the answer
    /// says what it was. What both changed is not saved, nor anything else: it answers 409, with `clashes` (each `field`, what
    /// you had `seen`, `theirs` and `mine`), `now` to send as `seen` the next time, and `joined`, that is all the rest already
    /// put together. Without it, what is sent replaces what there is.
    #[serde(default)]
    seen: Option<Settings>,
    #[serde(flatten)]
    settings: Settings,
}

impl NewSettings {
    /// What is wanted over what there is now, and the revision that it counts on. `waits`: what cannot change now may wait.
    fn over(&self, m: &Manager, id: u32, waits: bool) -> Result<(Settings, Joined, Option<Settings>, Option<String>)> {
        let Some(seen) = &self.seen else { return Ok((self.settings.clone(), Joined::default(), None, None)) };
        let (now, revision) = m.in_front(id, waits)?;
        let (s, joined) = crate::join::settings(seen, &now, &self.settings);
        Ok((s, joined, Some(now), Some(revision)))
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "kebab-case")]
enum UpdateAt {
    NextStart,
    Now,
}

/// Those it has, and those that wait for its next start.
pub(crate) fn had_addresses(now: &crate::manager::VmView) -> Vec<(String, std::net::Ipv4Addr)> {
    written(now.settings()).into_iter().chain(now.next().into_iter().flat_map(written)).collect()
}

async fn update_vm(State(app): State<App>, Path(id): Path<u32>, Query(q): Query<UpdateWhen>, Json(b): Json<NewSettings>) -> Result<Accepted> {
    let now = app.manager.view(id)?;
    let waits = q.at.is_some();
    let (mut s, joined, there, _) = b.over(&app.manager, id, waits)?;
    if let Some(no) = audit_api::clashes(&app, Of::Machine(id), &joined, there, &s).await {
        return Ok(no);
    }
    door::settings(Some(now.settings()), &mut s)?;
    s.validate()?;
    app.manager.check_same_folders(id, &s)?;
    app.manager.check_addresses(Some(id), &had_addresses(&now), &written(&s))?;
    app.manager.check_node_ports(&now, &s)?;
    let (bound, step) = (Bound::on(&app, id), Step::settings(&s));
    bound.check_tags(&s.tags)?;
    bound.check(step)?;
    let (auth, by, gives) = (app.auth.clone(), me().user.clone(), users_api::gives_access());
    let theirs = audit_api::theirs(&app, Of::Machine(id), &joined).await;
    let (status, mut answer) = app.run("configure", Some(id), move |m| async move {
        let mut tries = 0;
        let (new, done) = loop {
            // Whatever was changed since the request came is joined too, and looked at like the rest.
            let now = m.view(id)?;
            let (mut s, joined, there, revision) = b.over(&m, id, waits)?;
            if let Some(why) = joined.why_not() {
                return Err(Error::conflict(why));
            }
            if there.is_some() {
                door::settings(Some(now.settings()), &mut s)?;
                s.validate()?;
                m.check_addresses(Some(id), &had_addresses(&now), &written(&s))?;
                m.check_node_ports(&now, &s)?;
            }
            // Only those that whoever asks has just put: the others may be there without anybody accepting them.
            let new: Vec<_> = s.tags.iter().filter(|t| gives && !now.settings().tags.contains(t)).cloned().collect();
            let step = Step::settings(&s);
            let _turn = bound.turn(step).await?;
            // It may have entered a project since.
            bound.check_tags(&s.tags)?;
            // A tag that somebody else has just put is not taken away by this.
            let late = m.view(id)?.settings().tags.iter().filter(|t| there.as_ref().is_some_and(|n| !n.tags.contains(t))).cloned().collect::<Vec<_>>();
            let (left, before) = (s.tags.iter().cloned().chain(late).collect::<Vec<_>>(), auth.clone());
            tokio::task::spawn_blocking(move || before.untag(id, &left)).await??;
            let done = seen(q.revision.clone().or(revision), Box::pin(async {
                match q.at {
                    Some(UpdateAt::Now) => m.change(id, s).await,
                    _ => m.update(id, s, waits).await.map(|_| None),
                }
            })).await;
            tries += 1;
            if b.seen.is_none() || q.revision.is_some() || tries == 20 || !done.as_ref().is_err_and(|e| e.message == CHANGED_SINCE) {
                break (new, done);
            }
        };
        // The tags it has now decide, whoever else was changing them.
        let tags = m.view(id).map(|v| v.settings().tags.clone()).unwrap_or_default();
        let good = done.is_ok();
        tokio::task::spawn_blocking(move || {
            if good {
                auth.accept(id, &new)?;
            }
            auth.untag(id, &tags)
        }).await??;
        m.sign_tags(Some(id), &by);
        done
    });
    if !joined.theirs.is_empty() {
        answer["theirs"] = json!(theirs);
    }
    Ok((status, answer))
}

async fn check_changes(State(app): State<App>, Path(id): Path<u32>, Json(b): Json<NewSettings>) -> Result<Json<Value>> {
    let now = app.manager.view(id)?;
    // Of what both changed, what is there: it is asked about when it is saved.
    let (mut s, ..) = b.over(&app.manager, id, true)?;
    door::settings(Some(now.settings()), &mut s)?;
    app.manager.check_addresses(Some(id), &had_addresses(&now), &written(&s))?;
    app.manager.check_node_ports(&now, &s)?;
    let gone = now.settings().tags.iter().any(|t| !s.tags.contains(t));
    let mut v = app.manager.preview(id, s).await?;
    if gone && app.manager.is_protected(id) {
        v["cut_off"] = json!(app.manager.cut_off().await);
    }
    Ok(Json(v))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Disc {
    /// Null to leave the drive empty.
    #[serde(deserialize_with = "Option::deserialize")]
    iso: Option<String>,
    /// Take out the one there is even if the system of the machine is using it.
    #[serde(default)]
    force: bool,
}

async fn set_disc(State(app): State<App>, Path(id): Path<u32>, Json(d): Json<Disc>) -> Result<Accepted> {
    app.manager.view(id)?;
    let action = if d.iso.is_some() { "change disc" } else { "eject disc" };
    Ok(app.run(action, Some(id), |m| async move { m.set_disc(id, d.iso, d.force).await }))
}

async fn delete_vm(State(app): State<App>, Path(id): Path<u32>, Query(q): Query<Looked>) -> Result<Accepted> {
    app.manager.view(id)?;
    Ok(app.run("delete", Some(id), |m| async move {
        let on = m.is_on_networks(id);
        seen(q.revision, m.delete(id)).await?;
        Ok(if on { m.tell_gone().await } else { None })
    }))
}

async fn power(State(app): State<App>, Path((id, action)): Path<(u32, String)>) -> Result<Accepted> {
    app.manager.view(id)?;
    app.manager.note_hand(id);
    let vm = Some(id);
    Ok(match action.as_str() {
        "start" if app.manager.is_protected(id) => ha_api::start(&app, id),
        "start" => {
            let told = me().access.may(crate::access::Permission::NodeView, crate::access::What::Node);
            app.run("start", vm, move |m| async move {
                if told { m.start_told(id).await? } else { m.start(id).await? }
                Ok(m.clock_said(id))
            })
        }
        "start-menu" => app.run("start", vm, |m| async move { m.start_with_menu(id).await }),
        "start-without-devices" if !app.manager.is_protected(id) => app.run("start without its devices", vm, |m| async move { m.start_without_devices(id).await }),
        "stop" => app.run("force stop", vm, |m| async move { m.stop(id).await }),
        "shutdown" => app.run("shut down", vm, |m| async move { m.shutdown(id).await }),
        "reboot" => app.run("restart", vm, |m| async move { m.reboot(id).await }),
        "reset" => app.run("reset", vm, |m| async move { m.command(id, "system_reset").await }),
        "pause" => app.run("pause", vm, |m| async move { m.command(id, "stop").await }),
        "suspend" => app.run("suspend", vm, |m| async move { m.suspend(id).await }),
        "resume" if app.manager.is_held(id) => ha_api::resume_held(&app, id),
        "resume" => app.run("resume", vm, |m| async move { m.command(id, "cont").await }),
        _ => return Err(Error::not_found("Unknown action")),
    })
}

async fn trim(State(app): State<App>, Path(id): Path<u32>) -> Result<Accepted> {
    app.manager.view(id)?;
    Ok(app.run("release unused space", Some(id), |m| async move { m.trim(id).await }))
}

async fn add_disk(State(app): State<App>, Path(id): Path<u32>, Query(q): Query<Looked>, Json(d): Json<NewDisk>) -> Result<Accepted> {
    app.manager.view(id)?;
    users_api::check_location(d.location.as_deref())?;
    let (bound, step) = (Bound::on(&app, id), Step::AddDisk(d.size_gib));
    bound.check(step)?;
    Ok(app.run("add disk", Some(id), |m| async move {
        let _turn = bound.turn(step).await?;
        seen(q.revision, m.add_disk(id, d)).await?;
        m.write_disks_safely(None, Some(id)).await
    }))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Repair {
    /// Where a copy of each damaged disk is kept before touching it. None is the data folder. Without room for it, nothing is repaired.
    pub location: Option<String>,
    /// Does not check nor repair anything, and lets the machine start like that. Refused if a disk is known to be damaged.
    #[serde(default)]
    pub unchecked: bool,
}

/// Those that an error of their drive may have damaged.
async fn repair(State(app): State<App>, Path(id): Path<u32>, Json(b): Json<Repair>) -> Result<Accepted> {
    app.manager.view(id)?;
    users_api::check_location(b.location.as_deref())?;
    Ok(app.run("repair disks", Some(id), move |m| async move { m.repair_disks(id, b.location, b.unchecked).await }))
}

#[derive(Deserialize)]
pub struct Resize {
    pub size_gib: u64,
}

async fn resize_disk(
    State(app): State<App>,
    Path((id, index)): Path<(u32, usize)>,
    Query(q): Query<Looked>,
    Json(b): Json<Resize>,
) -> Result<Accepted> {
    app.manager.view(id)?;
    let (bound, step) = (Bound::on(&app, id), Step::Resize(index, b.size_gib));
    bound.check(step)?;
    Ok(app.run("grow disk", Some(id), |m| async move {
        let _turn = bound.turn(step).await?;
        seen(q.revision, m.resize_disk(id, index, b.size_gib)).await
    }))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DiskBus {
    /// Its system has to have the driver already, or it does not start until this is changed back.
    bus: Bus,
}

async fn change_bus(State(app): State<App>, Path((id, index)): Path<(u32, usize)>, Json(b): Json<DiskBus>) -> Result<Accepted> {
    app.manager.view(id)?;
    Ok(app.run(&format!("change the kind of disk {index}"), Some(id), move |m| async move { m.change_bus(id, index, b.bus).await }))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Detach {
    /// Even if the system of the machine uses it, or if that is not known.
    #[serde(default)]
    sure: bool,
}

async fn detach_disk(State(app): State<App>, Path((id, index)): Path<(u32, usize)>, Json(d): Json<Detach>) -> Result<Accepted> {
    app.manager.view(id)?;
    Ok(app.run(&format!("detach disk {index}"), Some(id), |m| async move { m.detach_disk(id, index, d.sure).await }))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Attach {
    /// Another machine of this node. Without it, the one it was in.
    #[serde(default)]
    to: Option<u32>,
}

async fn attach_disk(State(app): State<App>, Path((id, index)): Path<(u32, usize)>, Json(a): Json<Attach>) -> Result<Accepted> {
    app.manager.view(id)?;
    let Some(to) = a.to.filter(|t| *t != id) else {
        return Ok(app.run(&format!("attach disk {index}"), Some(id), |m| async move { m.attach_disk(id, index, None).await }));
    };
    let (me, gone) = (me(), || Error::not_found("That machine does not exist"));
    // The same answer as if it were not there.
    if !me.access.sees(to) || app.manager.view(to).is_err() {
        return Err(gone());
    }
    if !me.access.may(crate::access::Permission::VmConfigure, crate::access::What::Machine(to)) {
        return Err(Error { status: StatusCode::FORBIDDEN, message: format!("You may not change the disks of machine {to}") });
    }
    note("to", to);
    // It is taken from what one project has and counted in that of the other.
    let size = app.manager.largest_disks(id)?.get(index).copied().unwrap_or(0);
    let (bound, step) = (Bound::on(&app, to), Step::AddDisk(size));
    bound.check(step)?;
    Ok(app.run(&format!("attach disk {index}"), Some(id), move |m| async move {
        let _turn = bound.turn(step).await?;
        m.attach_disk(id, index, Some(to)).await
    }))
}

async fn delete_detached(State(app): State<App>, Path((id, index)): Path<(u32, usize)>) -> Result<Accepted> {
    app.manager.view(id)?;
    Ok(app.run(&format!("delete detached disk {index}"), Some(id), |m| async move { m.delete_detached(id, index).await }))
}

// ---- Storage locations ----

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Move {
    /// Null for the data folder. It must be said: by mistake a disk would move there.
    #[serde(deserialize_with = "Option::deserialize")]
    location: Option<String>,
    /// Copies it while the machine runs although it is not known whether its QEMU can lose a write then.
    #[serde(default)]
    risk: bool,
}

async fn move_disk(State(app): State<App>, Path((id, index)): Path<(u32, usize)>, Query(q): Query<Looked>, Json(b): Json<Move>) -> Result<Accepted> {
    app.manager.view(id)?;
    users_api::check_location(b.location.as_deref())?;
    Ok(app.run(&format!("move disk {index}"), Some(id), |m| async move { seen(q.revision, crate::tasks::apart(|| m.move_disk_knowing(id, index, b.location, b.risk))).await }))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NewLocation {
    name: String,
    /// One of the two: a folder, or a pool of `GET /storage/pools`.
    #[serde(default)]
    path: Option<String>,
    #[serde(default)]
    pool: Option<String>,
}

async fn add_location(State(app): State<App>, Json(b): Json<NewLocation>) -> Accepted {
    let action = format!("add storage location {}", b.name.escape_debug());
    app.run(&action, None, |m| async move {
        match (b.path, b.pool) {
            (Some(path), None) => m.add_location(&b.name, &path).await,
            (None, Some(pool)) => m.add_pool(&b.name, &pool).await,
            _ => Err(Error::bad("Say either a folder or a pool")),
        }
    })
}

async fn remove_location(State(app): State<App>, Path(name): Path<String>) -> Accepted {
    let action = format!("remove storage location {}", name.escape_debug());
    app.run(&action, None, |m| async move { m.remove_location(&name).await })
}

#[derive(Deserialize)]
struct SafeWritesAnswer {
    answer: SafeWrites,
}

async fn set_safe_writes(State(app): State<App>, Path(name): Path<String>, Json(b): Json<SafeWritesAnswer>) -> Result<StatusCode> {
    app.manager.set_safe_writes(&name, b.answer)?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WriteSafely {
    /// The disks that are there are written again, one by one, with all their blocks. With it on, asking again does those that are left.
    on: bool,
}

async fn write_safely(State(app): State<App>, Path(name): Path<String>, Json(b): Json<WriteSafely>) -> Accepted {
    let action = format!("{} {}", if b.on { "write safely in" } else { "stop writing safely in" }, name.escape_debug());
    app.run(&action, None, |m| async move { m.write_safely(&name, b.on).await })
}

/// A location kept in several nodes. Each of them gets the same, except for what it provides.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NewReplicated {
    /// Random, chosen by whoever creates it.
    id: String,
    name: String,
    /// Grows with each change of its nodes.
    rev: u64,
    members: Vec<ReplicatedNode>,
    /// How many nodes can fail without stopping the disks that do not say otherwise.
    failures: u32,
    /// Where this node keeps its part: one of its locations that is a folder, or null for the data
    /// folder. Only counts when it joins, like the space, which it needs then.
    #[serde(default)]
    location: Option<String>,
    #[serde(default)]
    capacity_mib: Option<u64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReplicatedNode {
    /// Its number in the location, from 1 to 255.
    slot: u32,
    fingerprint: String,
    name: String,
    /// Where its store listens, as host:port.
    address: String,
    /// It votes but keeps no data.
    #[serde(default)]
    witness: bool,
    /// It takes the place of another one, whose data it does not have.
    #[serde(default)]
    replaced: bool,
    /// The rack, room or building that would fail with it. The copies of a disk go to different ones.
    #[serde(default)]
    place: String,
}

async fn join_replicated(State(app): State<App>, Json(b): Json<NewReplicated>) -> Accepted {
    use oxhive_store::api::{Member, Pool};
    let action = format!("join replicated location {}", b.name.escape_debug());
    let members = b.members.into_iter().map(|m| Member { slot: m.slot, fingerprint: m.fingerprint, name: m.name, address: m.address, witness: m.witness, replaced: m.replaced, place: m.place }).collect();
    let pool = Pool { id: b.id, name: b.name, rev: b.rev, members, failures: b.failures };
    app.run(&action, None, |m| async move { m.join_replicated(pool, b.location.as_deref(), b.capacity_mib).await })
}

async fn leave_replicated(State(app): State<App>, Path(name): Path<String>) -> Accepted {
    let action = format!("leave replicated location {}", name.escape_debug());
    app.run(&action, None, |m| async move { m.leave_replicated(&name).await })
}

async fn go_on_replicated(State(app): State<App>, Path((name, volume)): Path<(String, String)>) -> Accepted {
    let action = format!("go on with replicated disk {}", volume.escape_debug());
    app.run(&action, None, |m| async move { m.go_on_replicated(&name, &volume).await })
}

async fn save_aside(State(app): State<App>, Path((name, volume)): Path<(String, String)>) -> Result<Response> {
    let tar = app.manager.aside_file(&name, &volume).await?;
    Ok(([(header::CONTENT_TYPE, "application/x-tar"), (header::CONTENT_DISPOSITION, "attachment; filename=\"put-aside.tar\"")], tar).into_response())
}

/// What was read before deciding: see `aside_replicated`.
#[derive(Deserialize)]
struct SeenAside {
    seen: String,
}

async fn discard_aside(State(app): State<App>, Path((name, volume)): Path<(String, String)>, Json(b): Json<SeenAside>) -> Accepted {
    let action = format!("discard what was put aside of replicated disk {}", volume.escape_debug());
    app.run(&action, None, |m| async move { m.discard_aside(&name, &volume, &b.seen).await })
}

async fn delete_replicated(State(app): State<App>, Path((name, volume)): Path<(String, String)>) -> Accepted {
    let action = format!("delete replicated disk {}", volume.escape_debug());
    app.run(&action, None, |m| async move { m.delete_replicated(&name, &volume).await })
}

async fn delete_unused(State(app): State<App>, Path((name, volume)): Path<(String, String)>) -> Accepted {
    let action = format!("delete unused volume {}", volume.escape_debug());
    app.run(&action, None, |m| async move { m.delete_unused(&name, &volume).await })
}

#[derive(Deserialize)]
struct NewSnapshot {
    name: String,
    /// With its memory too, to return to it running. Only of a running machine.
    #[serde(default)]
    memory: bool,
}

#[derive(Deserialize)]
struct Return {
    /// To the memory that it had too: it goes on running from that moment. It also takes the permission to start the machine.
    #[serde(default)]
    memory: bool,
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
    Ok(app.run("create snapshot", Some(id), |m| async move { if b.memory { m.snapshot_with_memory(id, &b.name).await } else { m.snapshot_create(id, &b.name).await } }))
}

async fn rollback_snapshot(State(app): State<App>, Path((id, name)): Path<(u32, String)>, Query(q): Query<Return>) -> Result<Accepted> {
    app.manager.view(id)?;
    if q.memory {
        door::returning(id)?;
    }
    Ok(app.run("restore snapshot", Some(id), |m| async move { if q.memory { m.snapshot_return(id, &name).await.map(|said| Some(said.into_iter().chain(m.clock_said(id)).collect::<Vec<_>>().join(". "))) } else { m.snapshot_rollback(id, &name).await.map(|_| None) } }))
}

async fn delete_snapshot(State(app): State<App>, Path((id, name)): Path<(u32, String)>) -> Result<Accepted> {
    app.manager.view(id)?;
    Ok(app.run("delete snapshot", Some(id), |m| async move { m.snapshot_delete(id, &name).await }))
}

async fn screen(State(app): State<App>, Path(id): Path<u32>) -> Result<impl IntoResponse> {
    Ok(([(header::CONTENT_TYPE, "image/png")], app.manager.screen(id).await?))
}

async fn input(State(app): State<App>, Path(id): Path<u32>, Json(ev): Json<Vec<Input>>) -> Result<StatusCode> {
    app.manager.input(id, ev).await?;
    Ok(StatusCode::NO_CONTENT)
}

// ---- Images to import ----

async fn upload_image(State(app): State<App>, Path(name): Path<String>, body: Body) -> Result<StatusCode> {
    if is_backup_name(&name) {
        app.manager.downloads.release(&name)?;
        app.manager.receive_backup(&name, body.into_data_stream()).await?;
        return Ok(StatusCode::CREATED);
    }
    check_image_name(&name)?;
    app.manager.downloads.release(&name)?;
    app.manager.uploads.receive(app.manager.import_dir(), &name, body, None, false).await
}

/// The most that is read of its beginning: the head is in it, however it is compressed.
const HEAD_OF_BACKUP: usize = 4 << 20;

async fn look_at_backup(State(app): State<App>, body: Body) -> Result<Json<BackupLook>> {
    let start = axum::body::to_bytes(body, HEAD_OF_BACKUP).await.map_err(|_| Error::bad("Send only the beginning of the backup, up to 4 MiB"))?;
    app.manager.look_at_backup(start).await.map(Json)
}

async fn image_fits(State(app): State<App>, Path(name): Path<String>, Query(q): Query<Coming>) -> Result<StatusCode> {
    // The backup of another platform is opened while it arrives, and says by itself what is wrong.
    if is_backup_name(&name) {
        return Ok(StatusCode::NO_CONTENT);
    }
    check_image_name(&name)?;
    app.manager.uploads.refuses(&app.manager.import_dir(), &name, q.size)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn import_image(State(app): State<App>, Path(name): Path<String>, Json(b): Json<NewImport>) -> Result<Accepted> {
    if !is_backup_name(&name) {
        check_image_name(&name)?;
    }
    b.guest.iter().try_for_each(NewGuest::validate)?;
    Ok(app.run(&format!("import {name}"), b.id, |m| async move { m.import_image(name, b).await.map(door::made) }))
}

async fn delete_image(State(app): State<App>, Path(name): Path<String>) -> Result<StatusCode> {
    app.manager.delete_image(&name)?;
    Ok(StatusCode::NO_CONTENT)
}

// ---- ISOs ----

#[derive(Serialize)]
struct Iso {
    name: String,
    size: u64,
    /// The processors it starts on, if the disc says so.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    arch: Vec<&'static str>,
    /// On a PC, the firmwares of a machine that it starts with: `bios`, `uefi`, both or neither. Absent if it is not known. One only of 32 bits does not start with UEFI, which is of 64 here.
    #[serde(skip_serializing_if = "Option::is_none")]
    firmware: Option<Vec<&'static str>>,
    /// What it lacks, if it is shorter than its own header says.
    #[serde(skip_serializing_if = "Option::is_none")]
    missing: Option<u64>,
}

async fn list_isos(State(app): State<App>) -> Result<Json<Vec<Iso>>> {
    let mut out = vec![];
    let mut dir = tokio::fs::read_dir(app.manager.iso_dir()).await?;
    while let Some(e) = dir.next_entry().await? {
        let name = e.file_name().to_string_lossy().into_owned();
        if check_iso_name(&name).is_ok() {
            let (path, size) = (e.path(), e.metadata().await?.len());
            let (starts, missing) = tokio::task::spawn_blocking(move || (crate::disc::of(&path), crate::manager::disc_cut(&path).ok().flatten().map(|m| m.0))).await?;
            out.push(Iso { name, size, arch: starts.arch, firmware: starts.firmware, missing });
        }
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(Json(out))
}

#[derive(Deserialize)]
struct Published {
    /// The SHA-256 that its author published: what arrives with another one is not kept.
    sha256: Option<String>,
    /// Kept even if it is shorter than its own header says. With the right `sha256` it is not needed.
    #[serde(default)]
    as_it_is: bool,
}

async fn upload_iso(State(app): State<App>, Path(name): Path<String>, Query(q): Query<Published>, body: Body) -> Result<StatusCode> {
    check_iso_name(&name)?;
    let sum = q.sha256.map(|s| s.trim().to_lowercase());
    if sum.as_ref().is_some_and(|s| s.len() != 64 || !s.bytes().all(|b| b.is_ascii_hexdigit())) {
        return Err(Error::bad("A SHA-256 has 64 digits, from 0 to 9 and from a to f"));
    }
    app.manager.downloads.release(&name)?;
    app.manager.uploads.receive(app.manager.iso_dir(), &name, body, sum, !q.as_it_is).await
}

#[derive(Deserialize)]
struct Coming {
    /// In bytes.
    size: u64,
}

async fn iso_fits(State(app): State<App>, Path(name): Path<String>, Query(q): Query<Coming>) -> Result<StatusCode> {
    check_iso_name(&name)?;
    app.manager.uploads.refuses(&app.manager.iso_dir(), &name, q.size)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn delete_iso(State(app): State<App>, Path(name): Path<String>) -> Result<StatusCode> {
    check_iso_name(&name)?;
    if let Some(id) = app.manager.iso_in_use(&name) {
        return Err(Error::conflict(format!("The ISO is assigned to machine {id}")));
    }
    let path = app.manager.iso_dir().join(&name);
    if !path.is_file() {
        return Err(Error::not_found("That ISO does not exist"));
    }
    // A machine that started with it may still be running, although it is not in its drive any more.
    tokio::task::spawn_blocking(move || crate::manager::discard(&path, crate::manager::When::After)).await??;
    // What was known of where it came from goes with it.
    let _ = app.manager.downloads.release(&name);
    Ok(StatusCode::NO_CONTENT)
}
