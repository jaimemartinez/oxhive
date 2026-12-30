//! What each route demands, checked in a single place, and the routes about users.

use crate::manager::careful::along_here;
use crate::access::{Of, Permission::{self, *}, Rights, What};
use crate::api::App;
use crate::audit;
use crate::audit_api::{Asked, address};
use crate::auth::signing::{Lasting, Require, Rules};
use crate::auth::{Auth, Identity, Second};
use crate::error::{Error, Result};
use crate::going::{self, Still};
use crate::model::{Network, NewDisk, Settings};
use crate::passkeys::{Assertion, At, Origin};
use crate::remote::{self, Caller};
use crate::resources::Resources;
use crate::screen::Visit;
use crate::tasks::{Made, Task};
use crate::tls::Secured;
use crate::users::{Access, Role::{self, *}};
use oxhive_box::proto::is_box;
use axum::{
    Json,
    extract::{ConnectInfo, MatchedPath, Path, Query, RawPathParams, Request, State},
    http::{HeaderMap, StatusCode, header},
    middleware::Next,
    response::{AppendHeaders, IntoResponse, Response},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::HashSet;
use std::net::SocketAddr;
use std::sync::Arc;

pub enum Need {
    /// Anyone who proved who they are.
    Known,
    /// Only from the browser: a token must not make others, or it would outlive its revocation.
    Session,
    /// Administrators of everything, and only from the browser.
    Users,
    /// The role is enough: the handler shows only the machines the user sees.
    Some(Role),
    /// The same, but only a person of this node at the browser.
    Person(Role),
    /// The role, over every machine and the node itself.
    Node(Role),
    /// The role over the whole node or, with the permission, over a project: the handler checks in which one.
    Create(Role),
    /// The same as `Node`, but only for whoever came here directly: a node that manages this one does not go
    /// through it to a third one.
    Here(Role),
    /// The role, over the machine `{id}`.
    Vm(Role),
    /// The same for whoever may also use the whole node, because another machine comes out of it.
    FromVm(Role),
    /// The role, over the machine that `{backup}` belongs to.
    Backup(Role),
}
use Need::{Backup, FromVm, Here, Known, Node, Session, Vm};

/// Deny by default: whatever is not here is refused.
pub const RULES: &[(&str, &str, Need)] = &[
    ("GET", "/me", Known),
    ("POST", "/logout", Known),
    ("PUT", "/account/password", Session),
    ("POST", "/account/totp", Session),
    ("PUT", "/account/totp", Session),
    ("DELETE", "/account/totp", Session),
    ("POST", "/account/second-factor", Session),
    ("PUT", "/account/second-factor", Session),
    ("GET", "/account/passkeys", Session),
    ("POST", "/account/passkeys", Session),
    ("PUT", "/account/passkeys", Session),
    ("DELETE", "/account/passkeys/{passkey}", Session),
    ("GET", "/account/devices", Session),
    ("POST", "/account/devices", Session),
    ("DELETE", "/account/devices/{device}", Session),
    ("GET", "/account/tokens", Session),
    ("POST", "/account/tokens", Session),
    ("DELETE", "/account/tokens/{token}", Session),
    ("GET", "/account/sign-ins", Session),
    // It tells what everybody does.
    ("GET", "/audit", Node(Administrator)),
    ("GET", "/audit/verify", Node(Administrator)),
    ("GET", "/audit/export", Node(Administrator)),
    ("GET", "/audit/away", Node(Administrator)),
    ("PUT", "/audit/away", Need::Users),
    ("DELETE", "/audit/away", Need::Users),
    ("POST", "/account/company", Session),
    ("DELETE", "/account/company", Session),
    ("GET", "/users", Need::Users),
    ("POST", "/users", Need::Users),
    ("PUT", "/users/{name}", Need::Users),
    ("DELETE", "/users/{name}", Need::Users),
    ("DELETE", "/users/{name}/totp", Need::Users),
    ("DELETE", "/users/{name}/company", Need::Users),
    // From where each person comes in.
    ("GET", "/vpn", Need::Users),
    ("PUT", "/vpn/settings", Need::Users),
    ("DELETE", "/vpn/{user}/{device}", Need::Users),
    // Who may do what, and why.
    ("GET", "/sign-in", Need::Users),
    ("PUT", "/sign-in", Need::Users),
    ("GET", "/access", Need::Users),
    ("PUT", "/access/roles/{name}", Need::Users),
    ("DELETE", "/access/roles/{name}", Need::Users),
    ("PUT", "/access/groups/{name}", Need::Users),
    ("DELETE", "/access/groups/{name}", Need::Users),
    ("PUT", "/access/people/{name}", Need::Users),
    ("POST", "/access/tags", Need::Users),
    ("POST", "/access/tags/forget", Need::Users),
    ("GET", "/projects", Need::Some(Viewer)),
    // The handler shows only those that they may touch.
    ("GET", "/actions", Need::Some(Viewer)),
    ("POST", "/actions", Need::Some(Operator)),
    ("POST", "/actions/preview", Need::Some(Operator)),
    ("PUT", "/actions/{rule}", Need::Some(Operator)),
    ("DELETE", "/actions/{rule}", Need::Some(Operator)),
    ("POST", "/actions/{rule}/pause", Need::Some(Operator)),
    ("POST", "/actions/{rule}/skip", Need::Some(Operator)),
    ("POST", "/actions/{rule}/dismiss", Need::Some(Operator)),
    ("POST", "/actions/{rule}/try", Need::Some(Operator)),
    ("GET", "/vms/{id}/actions", Vm(Viewer)),
    // The handlers look at the project of each one.
    ("GET", "/catalogue", Need::Some(Viewer)),
    ("PUT", "/catalogue/{offer}", Need::Users),
    ("DELETE", "/catalogue/{offer}", Need::Users),
    ("GET", "/requests", Need::Some(Viewer)),
    ("POST", "/requests", Need::Person(Operator)),
    ("POST", "/requests/price", Need::Some(Operator)),
    ("POST", "/requests/longer", Need::Person(Operator)),
    ("DELETE", "/requests/{request}", Need::Person(Operator)),
    ("POST", "/requests/{request}/approve", Need::Person(Administrator)),
    ("POST", "/requests/{request}/refuse", Need::Person(Administrator)),
    ("PUT", "/projects/{tag}", Need::Users),
    ("DELETE", "/projects/{tag}", Need::Users),
    ("POST", "/access/preview", Need::Users),
    ("POST", "/access/explain", Need::Users),
    // Whoever chooses the provider and its rules decides who gets in.
    ("GET", "/oidc", Need::Users),
    ("PUT", "/oidc", Need::Users),
    ("DELETE", "/oidc", Need::Users),
    ("POST", "/oidc/check", Need::Users),
    ("GET", "/directory", Need::Users),
    ("PUT", "/directory", Need::Users),
    ("DELETE", "/directory", Need::Users),
    ("POST", "/directory/check", Need::Users),
    ("GET", "/node", Need::Some(Viewer)),
    ("GET", "/history", Need::Some(Viewer)),
    ("GET", "/metrics", Need::Some(Viewer)),
    ("GET", "/node/metrics", Node(Viewer)),
    ("GET", "/vms/{id}/metrics", Vm(Viewer)),
    // The same for everybody, and it says nothing of this node.
    ("GET", "/openapi.json", Known),
    // It lists machines of every node.
    ("GET", "/cluster", Node(Viewer)),
    ("PUT", "/cluster/nodes/{id}/maintenance", Node(Administrator)),
    ("GET", "/cluster/nodes/{id}/removal", Node(Administrator)),
    // They ask again for the password of whoever gives the order, which is the one of this node.
    ("DELETE", "/cluster/nodes/{id}", Here(Administrator)),
    ("POST", "/cluster/leave/plan", Node(Administrator)),
    ("POST", "/cluster/leave", Here(Administrator)),
    ("GET", "/cluster/vote", Node(Administrator)),
    ("PUT", "/cluster/vote", Node(Administrator)),
    ("DELETE", "/cluster/vote", Node(Administrator)),
    // The same, and it moves machines between nodes.
    ("GET", "/ha", Node(Viewer)),
    ("PUT", "/ha/machines/{id}", Node(Administrator)),
    ("DELETE", "/ha/machines/{id}", Node(Administrator)),
    ("POST", "/ha/machines/{id}/places", Node(Administrator)),
    ("POST", "/ha/machines/{id}/move", Node(Administrator)),
    ("DELETE", "/ha/machines/{id}/move", Node(Administrator)),
    ("POST", "/ha/machines/{id}/start-elsewhere", Node(Administrator)),
    ("POST", "/ha/plan", Node(Administrator)),
    ("POST", "/ha/maintenance", Node(Administrator)),
    ("DELETE", "/ha/maintenance/{node}", Node(Administrator)),
    ("POST", "/ha/maintenance/{node}/restart", Node(Administrator)),
    // The names, to choose one for a card; the rest only for those who see the whole node.
    ("GET", "/networks", Need::Some(Viewer)),
    // Of their machines, and what is in between only for those who see the whole node.
    ("GET", "/networks/map", Need::Some(Viewer)),
    ("GET", "/networks/map/machines", Need::Some(Viewer)),
    // The handler asks for each piece what its own route asks for.
    ("GET", "/networks/drawing", Need::Some(Viewer)),
    ("POST", "/networks/drawing", Need::Some(Viewer)),
    ("POST", "/networks/drawing/check", Need::Some(Viewer)),
    ("PUT", "/networks", Node(Administrator)),
    ("POST", "/networks/preview", Node(Administrator)),
    ("POST", "/networks/confirm", Node(Administrator)),
    ("POST", "/networks/revert", Node(Administrator)),
    ("POST", "/networks/groups/{id}/forget", Node(Administrator)),
    // It changes nothing, but it talks about any machine.
    ("POST", "/networks/explain", Node(Viewer)),
    ("POST", "/networks/follow", Node(Viewer)),
    ("POST", "/networks/try", Node(Administrator)),
    ("GET", "/networks/captures", Node(Administrator)),
    ("POST", "/networks/captures", Node(Administrator)),
    ("GET", "/networks/captures/{capture}", Node(Administrator)),
    ("DELETE", "/networks/captures/{capture}", Node(Administrator)),
    ("POST", "/networks/captures/{capture}/stop", Node(Administrator)),
    ("GET", "/networks/talks", Node(Viewer)),
    ("GET", "/networks/services", Node(Viewer)),
    ("GET", "/networks/seen", Node(Administrator)),
    ("GET", "/networks/seen/{network}", Node(Administrator)),
    ("PUT", "/networks/seen/{network}", Node(Administrator)),
    ("DELETE", "/networks/seen/{network}", Node(Administrator)),
    ("GET", "/networks/drafts/{rule}", Node(Administrator)),
    ("PUT", "/networks/drafts/{rule}", Node(Administrator)),
    ("DELETE", "/networks/drafts/{rule}", Node(Administrator)),
    ("GET", "/networks/past", Node(Administrator)),
    // It lists machines of every node.
    ("GET", "/networks/shared", Node(Viewer)),
    ("POST", "/networks/shared", Node(Administrator)),
    ("PUT", "/networks/shared/{id}", Node(Administrator)),
    ("DELETE", "/networks/shared/{id}", Node(Administrator)),
    ("POST", "/networks/shared/{id}/accept", Node(Administrator)),
    ("POST", "/networks/shared/{id}/resolve", Node(Administrator)),
    ("GET", "/modules", Node(Viewer)),
    ("GET", "/drives", Node(Viewer)),
    ("GET", "/drives/mirror", Node(Administrator)),
    ("POST", "/drives/mirror/put", Node(Administrator)),
    ("POST", "/drives/mirror/out", Node(Administrator)),
    ("POST", "/drives/mirror/check", Node(Administrator)),
    ("POST", "/drives/mirror/even", Node(Administrator)),
    ("POST", "/drives/mirror/pace", Node(Administrator)),
    ("POST", "/drives/mirror/blink", Node(Administrator)),
    ("GET", "/devices", Node(Administrator)),
    ("POST", "/vms/{id}/devices", Vm(Administrator)),
    ("PUT", "/vms/{id}/devices/{slot}", Vm(Administrator)),
    ("DELETE", "/vms/{id}/devices/{slot}", Vm(Administrator)),
    // They name machines, people and addresses.
    ("GET", "/logs", Node(Administrator)),
    ("GET", "/logs/report", Node(Administrator)),
    // It names who may be root. What is changed there needs the second factor too, if there is one.
    ("GET", "/setup", Node(Administrator)),
    ("PUT", "/setup/definition", Node(Administrator)),
    ("PUT", "/setup/kept/{point}", Node(Administrator)),
    ("DELETE", "/setup/kept/{point}", Node(Administrator)),
    ("POST", "/setup/show", Node(Administrator)),
    ("POST", "/setup/make", Node(Administrator)),
    ("POST", "/setup/confirm", Node(Administrator)),
    ("POST", "/setup/drop", Node(Administrator)),
    ("POST", "/setup/back/show", Node(Administrator)),
    ("POST", "/setup/back", Node(Administrator)),
    ("GET", "/setup/power", Node(Administrator)),
    ("POST", "/setup/power", Node(Administrator)),
    ("GET", "/setup/parts", Node(Administrator)),
    ("POST", "/setup/parts", Node(Administrator)),
    ("GET", "/ups", Node(Administrator)),
    ("DELETE", "/ups", Node(Administrator)),
    ("PUT", "/ups/watch", Node(Administrator)),
    ("GET", "/updates", Node(Administrator)),
    ("PUT", "/updates/package", Node(Administrator)),
    ("DELETE", "/updates/package", Node(Administrator)),
    ("POST", "/updates/start", Node(Administrator)),
    ("POST", "/updates/back", Node(Administrator)),
    // They go to the other nodes in the name of a user of this one.
    ("POST", "/updates/nodes", Need::Here(Administrator)),
    ("DELETE", "/updates/nodes", Need::Here(Administrator)),
    // It tells what an authority answered, and asking uses up what it allows.
    ("GET", "/https", Node(Administrator)),
    ("POST", "/https/renew", Node(Administrator)),
    // Alerts name any machine.
    ("GET", "/alerts", Node(Viewer)),
    ("POST", "/alerts/silences", Node(Operator)),
    ("DELETE", "/alerts/silences/{id}", Node(Operator)),
    ("POST", "/alerts/{key}/accept", Node(Operator)),
    // It makes this node connect to it, and tells it what goes wrong here: not even with a role of one's own.
    ("POST", "/alerts/destinations", Need::Users),
    ("DELETE", "/alerts/destinations/{name}", Need::Users),
    ("PUT", "/alerts/destinations/{name}/everyone", Need::Users),
    ("POST", "/alerts/destinations/{name}/test", Node(Administrator)),
    // They name any machine. Nothing here touches one.
    ("GET", "/balance", Node(Viewer)),
    ("GET", "/processors", Node(Viewer)),
    ("PUT", "/balance/rules", Node(Administrator)),
    ("POST", "/balance/rules/check", Node(Administrator)),
    ("PUT", "/balance/settings", Node(Administrator)),
    ("PUT", "/balance/way", Node(Administrator)),
    ("POST", "/balance/dismiss", Node(Administrator)),
    ("POST", "/balance/restore", Node(Administrator)),
    ("GET", "/advice", Node(Viewer)),
    ("GET", "/advice/costs", Node(Viewer)),
    ("GET", "/advice/report", Node(Viewer)),
    ("POST", "/advice/what-if", Node(Viewer)),
    ("POST", "/advice/refresh", Node(Operator)),
    ("POST", "/advice/{key}/dismiss", Node(Operator)),
    ("DELETE", "/advice/{key}/dismiss", Node(Operator)),
    ("PUT", "/advice/settings", Node(Administrator)),
    ("GET", "/vms", Need::Some(Viewer)),
    ("POST", "/vms", Need::Create(Administrator)),
    ("GET", "/vms/{id}", Vm(Viewer)),
    ("PUT", "/vms/{id}", Vm(Administrator)),
    ("DELETE", "/vms/{id}", Vm(Administrator)),
    ("POST", "/vms/{id}/power/{action}", Vm(Operator)),
    // It only runs in a guest that they can already type into.
    ("POST", "/vms/{id}/trim", Vm(Operator)),
    ("POST", "/vms/{id}/clone", FromVm(Administrator)),
    ("POST", "/vms/{id}/clone/cancel", Vm(Administrator)),
    // They are of the node, whoever has the machine.
    ("GET", "/vms/{id}/folders", FromVm(Administrator)),
    ("PUT", "/vms/{id}/folders", FromVm(Administrator)),
    ("GET", "/vms/{id}/export", Vm(Administrator)),
    ("POST", "/vms/{id}/export", Vm(Administrator)),
    ("GET", "/vms/{id}/export/file", Vm(Administrator)),
    ("POST", "/vms/{id}/export/cancel", Vm(Administrator)),
    ("POST", "/vms/{id}/copies", FromVm(Administrator)),
    // The copies may be of others, and take up the drive.
    ("POST", "/vms/{id}/copies/separate", FromVm(Administrator)),
    ("POST", "/vms/{id}/separate", Vm(Administrator)),
    // It creates a machine on another node and deletes this one.
    ("POST", "/vms/{id}/migrate", FromVm(Administrator)),
    ("POST", "/vms/{id}/migrate/check", FromVm(Administrator)),
    ("POST", "/vms/{id}/migrate/cancel", FromVm(Administrator)),
    ("POST", "/vms/{id}/migrate/pause", FromVm(Administrator)),
    ("POST", "/moves/{id}/decide", Node(Administrator)),
    ("GET", "/nodes", Node(Viewer)),
    // A paired node can create machines here: as delicate as creating a user.
    ("POST", "/nodes", Need::Users),
    ("PUT", "/nodes/listen", Need::Users),
    ("DELETE", "/nodes/listen", Need::Users),
    ("DELETE", "/nodes/{fingerprint}", Need::Users),
    ("PUT", "/nodes/{fingerprint}/manage", Need::Users),
    // The role here is only the ceiling: each node checks what it is asked against its own table.
    // The lists of machines of the users are about the ids of this node, so they reach no other.
    ("GET", "/fleet", Here(Viewer)),
    ("GET", "/at/{node}/{*path}", Here(Viewer)),
    ("POST", "/at/{node}/{*path}", Here(Viewer)),
    ("PUT", "/at/{node}/{*path}", Here(Viewer)),
    ("DELETE", "/at/{node}/{*path}", Here(Viewer)),
    ("GET", "/vms/{id}/links", Vm(Viewer)),
    ("PUT", "/vms/{id}/template", Vm(Administrator)),
    ("PUT", "/vms/{id}/guest", Vm(Administrator)),
    ("PUT", "/vms/{id}/security", Vm(Administrator)),
    ("GET", "/imports", Node(Administrator)),
    ("POST", "/imports/look", Node(Administrator)),
    ("PUT", "/imports/{name}", Node(Administrator)),
    ("GET", "/imports/{name}/upload", Node(Administrator)),
    ("POST", "/imports/{name}", Node(Administrator)),
    ("POST", "/arm/linux", Node(Administrator)),
    ("DELETE", "/imports/{name}", Node(Administrator)),
    ("POST", "/imports/{name}/cancel", Node(Administrator)),
    // This node connects to wherever they say.
    ("POST", "/origins", Here(Administrator)),
    ("GET", "/origins/{origin}", Here(Administrator)),
    ("DELETE", "/origins/{origin}", Here(Administrator)),
    ("POST", "/origins/{origin}/room", Here(Administrator)),
    ("GET", "/origins/{origin}/machines/{machine}", Here(Administrator)),
    ("POST", "/origins/{origin}/machines/{machine}", Here(Administrator)),
    ("POST", "/origins/{origin}/machines/{machine}/cancel", Here(Administrator)),
    ("POST", "/vms/{id}/arriving/session", Here(Administrator)),
    ("POST", "/vms/{id}/disks", Vm(Administrator)),
    ("POST", "/vms/{id}/repair", Vm(Administrator)),
    ("POST", "/vms/{id}/disks/{index}/resize", Vm(Administrator)),
    ("POST", "/vms/{id}/disks/{index}/move", Vm(Administrator)),
    ("POST", "/vms/{id}/disks/{index}/bus", Vm(Administrator)),
    ("POST", "/vms/{id}/encrypt", Vm(Administrator)),
    ("POST", "/vms/{id}/disks/{index}/detach", Vm(Administrator)),
    ("POST", "/vms/{id}/detached/{index}/attach", Vm(Administrator)),
    ("DELETE", "/vms/{id}/detached/{index}", Vm(Administrator)),
    ("POST", "/vms/{id}/changes/check", Vm(Administrator)),
    ("PUT", "/vms/{id}/disc", Vm(Administrator)),
    ("POST", "/vms/{id}/move/cancel", Vm(Administrator)),
    ("GET", "/storage", Need::Some(Viewer)),
    ("POST", "/storage", Node(Administrator)),
    ("GET", "/storage/pools", Node(Administrator)),
    ("GET", "/storage/replicated", Node(Viewer)),
    ("POST", "/storage/replicated", Node(Administrator)),
    ("DELETE", "/storage/replicated/{name}", Node(Administrator)),
    ("DELETE", "/storage/replicated/{name}/disks/{volume}", Node(Administrator)),
    ("POST", "/storage/replicated/{name}/disks/{volume}/go-on", Node(Administrator)),
    ("GET", "/storage/replicated/{name}/disks/{volume}/aside", Node(Administrator)),
    ("GET", "/storage/replicated/{name}/disks/{volume}/aside/file", Node(Administrator)),
    ("POST", "/storage/replicated/{name}/disks/{volume}/aside/discard", Node(Administrator)),
    ("DELETE", "/storage/{name}", Node(Administrator)),
    ("PUT", "/storage/{name}/safe-writes", Node(Administrator)),
    ("PUT", "/storage/{name}/write-safely", Node(Administrator)),
    ("GET", "/shares", Node(Administrator)),
    ("POST", "/shares", Node(Administrator)),
    ("POST", "/shares/examine", Node(Administrator)),
    ("DELETE", "/shares/{name}", Node(Administrator)),
    ("DELETE", "/storage/{name}/unused/{volume}", Node(Administrator)),
    ("GET", "/vms/{id}/snapshots", Vm(Viewer)),
    ("GET", "/snapshot-rule", Need::Some(Viewer)),
    ("PUT", "/snapshot-rule", Node(Administrator)),
    ("POST", "/snapshot-rule/preview", Node(Administrator)),
    ("GET", "/vms/{id}/snapshot-rule", Vm(Viewer)),
    ("PUT", "/vms/{id}/snapshot-rule", Vm(Administrator)),
    ("POST", "/vms/{id}/snapshot-rule/preview", Vm(Administrator)),
    ("GET", "/vms/{id}/memory", Vm(Viewer)),
    ("DELETE", "/vms/{id}/memory", Vm(Operator)),
    ("POST", "/vms/{id}/snapshots", Vm(Operator)),
    ("DELETE", "/vms/{id}/snapshots/{name}", Vm(Operator)),
    ("POST", "/vms/{id}/snapshots/{name}/rollback", Vm(Operator)),
    ("POST", "/vms/{id}/backups", Vm(Operator)),
    ("POST", "/vms/{id}/backups/cancel", Vm(Operator)),
    ("GET", "/backups", Need::Some(Viewer)),
    ("PUT", "/backups/policy", Node(Administrator)),
    ("POST", "/backups/policy/preview", Node(Administrator)),
    ("POST", "/backups/hours/preview", Node(Administrator)),
    ("PUT", "/vms/{id}/backups/policy", Vm(Administrator)),
    ("PUT", "/vms/{id}/replica", Vm(Administrator)),
    ("POST", "/vms/{id}/start-anyway", Vm(Administrator)),
    // All the machines of another server, and everything that is in them.
    ("GET", "/sites", Need::Users),
    ("PUT", "/sites/{name}/key", Need::Users),
    ("DELETE", "/sites/{name}/key", Need::Users),
    ("POST", "/sites/{name}/machines/{identity}/give-back", Need::Users),
    ("PUT", "/plans/{name}", Need::Users),
    ("DELETE", "/plans/{name}", Need::Users),
    ("POST", "/plans/{name}/run", Need::Users),
    ("POST", "/plans/{name}/cancel", Need::Users),
    ("DELETE", "/vms/{id}/replica", Vm(Administrator)),
    ("POST", "/vms/{id}/backups/policy/preview", Vm(Administrator)),
    // It cannot be undone, and it takes space.
    ("PUT", "/backups/{backup}/protection", Backup(Administrator)),
    // The last line of defence of a machine: an operator can make them, not destroy them.
    ("DELETE", "/backups/{backup}", Backup(Administrator)),
    ("GET", "/backups/{backup}/earlier", Node(Administrator)),
    ("DELETE", "/backups/{backup}/earlier", Node(Administrator)),
    // What is inside may be more than its operator sees on the screen, but it is of that machine.
    ("GET", "/backups/{backup}/files", Backup(Operator)),
    ("GET", "/backups/{backup}/files/{volume}", Backup(Operator)),
    ("GET", "/backups/{backup}/files/{volume}/{node}", Backup(Operator)),
    ("GET", "/backups/{backup}/files/{volume}/zip", Backup(Operator)),
    ("POST", "/backups/{backup}/run", Node(Operator)),
    ("POST", "/backups/{backup}/put-back", Backup(Administrator)),
    ("GET", "/vms/{id}/looks", Vm(Operator)),
    ("POST", "/vms/{id}/looks", Vm(Operator)),
    ("POST", "/vms/{id}/looks/accept", Vm(Administrator)),
    // It gives backups that may be of another machine to whoever sees this one.
    ("POST", "/vms/{id}/backups/claim", FromVm(Administrator)),
    ("POST", "/vms/{id}/connect", Vm(Administrator)),
    ("DELETE", "/vms/{id}/had", Vm(Administrator)),
    ("POST", "/vms/{id}/restored/keep", Vm(Administrator)),
    ("POST", "/vms/{id}/restored/back", Vm(Administrator)),
    ("POST", "/backups/{backup}/verify", Backup(Operator)),
    // It creates a machine, and the ids in use would tell which others exist.
    ("POST", "/backups/{backup}/restore", Node(Operator)),
    // It takes memory and disk from the whole node.
    ("POST", "/backups/{backup}/trial", Node(Operator)),
    ("POST", "/backups/{backup}/trial/cancel", Node(Operator)),
    ("GET", "/backups/{backup}/trial/screen", Backup(Operator)),
    ("PUT", "/backups/trials", Node(Administrator)),
    ("POST", "/backups/previous", Node(Administrator)),
    ("DELETE", "/backups/previous", Node(Administrator)),
    // The second repository may also have backups of other servers.
    ("GET", "/backups/copy", Node(Viewer)),
    ("POST", "/backups/copy", Node(Operator)),
    ("POST", "/backups/copy/cancel", Node(Operator)),
    ("PUT", "/backups/copy/place", Need::Users),
    ("DELETE", "/backups/copy/place", Need::Users),
    ("GET", "/backups/received", Need::Users),
    ("POST", "/backups/received", Need::Users),
    ("DELETE", "/backups/received/{name}", Need::Users),
    ("DELETE", "/backups/copy/{backup}", Node(Administrator)),
    ("POST", "/backups/copy/{backup}/verify", Node(Operator)),
    ("POST", "/backups/copy/{backup}/restore", Node(Operator)),
    // About the keys of the backups, like about users, only a person at the browser.
    ("POST", "/backups/key/{place}", Need::Users),
    ("PUT", "/backups/key/{place}", Need::Users),
    // The same for the keys of the encrypted disks.
    ("GET", "/encryption", Node(Administrator)),
    ("POST", "/encryption", Need::Users),
    ("POST", "/encryption/open", Need::Users),
    ("PUT", "/encryption/opening", Need::Users),
    ("POST", "/encryption/recovery", Need::Users),
    ("PUT", "/encryption/recovery", Need::Users),
    ("POST", "/encryption/recovery/try", Need::Users),
    ("POST", "/encryption/learn", Need::Users),
    // Whatever the guest has on screen may be private.
    ("GET", "/vms/{id}/screen", Vm(Operator)),
    ("GET", "/vms/{id}/console", Vm(Operator)),
    ("GET", "/vms/{id}/serial", Vm(Operator)),
    ("POST", "/vms/{id}/input", Vm(Operator)),
    // Containers have numbers of their own, so the lists of machines of the users have them too.
    ("GET", "/containers", Need::Some(Viewer)),
    ("POST", "/containers", Node(Administrator)),
    ("GET", "/containers/status", Node(Viewer)),
    ("GET", "/containers/images", Node(Viewer)),
    ("POST", "/containers/images", Node(Administrator)),
    ("POST", "/containers/images/cancel", Node(Administrator)),
    ("DELETE", "/containers/images/{image}", Node(Administrator)),
    // It asks a server on the internet.
    ("GET", "/containers/systems", Node(Administrator)),
    ("GET", "/containers/volumes", Node(Viewer)),
    ("POST", "/containers/volumes", Node(Administrator)),
    ("DELETE", "/containers/volumes/{name}", Node(Administrator)),
    ("POST", "/containers/volumes/{name}/resize", Node(Administrator)),
    ("PUT", "/containers/volumes/{name}/tags", Node(Administrator)),
    ("GET", "/containers/{id}", Vm(Viewer)),
    ("PUT", "/containers/{id}", Vm(Administrator)),
    ("DELETE", "/containers/{id}", Vm(Administrator)),
    ("PUT", "/containers/{id}/tags", Vm(Administrator)),
    ("POST", "/containers/{id}/power/{action}", Vm(Operator)),
    // A program may write anything there, like on a screen.
    ("GET", "/containers/{id}/logs", Vm(Operator)),
    ("GET", "/containers/{id}/metrics", Vm(Viewer)),
    ("POST", "/containers/{id}/terminal", Vm(Operator)),
    ("GET", "/containers/{id}/terminal/{term}", Vm(Operator)),
    ("POST", "/containers/{id}/terminal/{term}", Vm(Operator)),
    ("PUT", "/containers/{id}/terminal/{term}", Vm(Operator)),
    ("DELETE", "/containers/{id}/terminal/{term}", Vm(Operator)),
    ("POST", "/containers/{id}/snapshots", Vm(Operator)),
    ("DELETE", "/containers/{id}/snapshots/{name}", Vm(Operator)),
    ("POST", "/containers/{id}/snapshots/{name}/rollback", Vm(Operator)),
    ("POST", "/containers/{id}/copy", FromVm(Administrator)),
    ("POST", "/containers/{id}/connect", Vm(Administrator)),
    ("POST", "/containers/{id}/backups", Vm(Operator)),
    ("POST", "/containers/{id}/backups/cancel", Vm(Operator)),
    // The groups are of the firewall of the node.
    ("GET", "/isos", Need::Some(Viewer)),
    ("GET", "/systems", Need::Some(Viewer)),
    ("PUT", "/isos/{name}", Node(Administrator)),
    ("GET", "/isos/{name}/upload", Node(Administrator)),
    ("DELETE", "/isos/{name}", Node(Administrator)),
    // Its addresses may have a key in them.
    ("GET", "/downloads", Node(Administrator)),
    ("POST", "/downloads", Node(Administrator)),
    ("POST", "/downloads/look", Node(Administrator)),
    // It lets this node ask things of the inner network: not even with a role of one's own.
    ("PUT", "/downloads/inside", Need::Users),
    ("DELETE", "/downloads/{name}", Node(Administrator)),
    ("POST", "/downloads/{name}/resume", Node(Administrator)),
    ("GET", "/tasks", Need::Some(Viewer)),
    ("GET", "/tasks/{id}", Need::Some(Viewer)),
];

tokio::task_local! {
    static ME: Arc<Identity>;
}

/// Who makes the current request. Only inside the routes behind `authorize`.
pub fn me() -> Arc<Identity> {
    ME.with(Arc::clone)
}

/// The same, or nobody: what the node does by itself.
pub(crate) fn asking() -> Option<Arc<Identity>> {
    ME.try_with(Arc::clone).ok()
}

/// Whoever asks now goes on being who asks inside `work`, wherever it runs.
pub(crate) fn still_asking<F: Future>(work: F) -> impl Future<Output = F::Output> {
    as_whoever(asking(), work)
}

pub(crate) fn as_whoever<F: Future>(who: Option<Arc<Identity>>, work: F) -> impl Future<Output = F::Output> {
    let work = Box::pin(work);
    async move {
        match who {
            Some(who) => ME.scope(who, work).await,
            None => work.await,
        }
    }
}

/// Only the cookie of its kind counts: one set without encryption could come from anybody on the
/// way.
pub fn session_token(h: &HeaderMap, secure: Secured) -> Option<&str> {
    cookie(h, secure.cookie())
}

pub fn cookie<'a>(h: &'a HeaderMap, name: &str) -> Option<&'a str> {
    h.get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .find_map(|c| c.trim().strip_prefix(name)?.strip_prefix('='))
}

pub fn bearer(h: &HeaderMap) -> Option<&str> {
    let (scheme, token) = h.get(header::AUTHORIZATION)?.to_str().ok()?.split_once(' ')?;
    scheme.eq_ignore_ascii_case("bearer").then(|| token.trim())
}

/// With a token the cookie is not even looked at: it skipped the check against other sites.
fn identify(auth: &Auth, h: &HeaderMap, secure: Secured) -> Option<Identity> {
    match bearer(h) {
        Some(t) => auth.by_token(t),
        None => auth.by_session(session_token(h, secure)?),
    }
}

/// Whether who opens the page is already in, and sees the whole node.
pub(crate) fn sees_all(auth: &Auth, h: &HeaderMap, secure: Secured) -> bool {
    identify(auth, h, secure).is_some_and(|who| who.access.everywhere() && !auth.must_set_up(&who))
}

/// All that somebody who has to set up a second factor can do until then.
const SETTING_UP: &[(&str, &str)] = &[
    ("GET", "/me"), ("POST", "/logout"), ("POST", "/account/totp"), ("PUT", "/account/totp"), ("POST", "/account/second-factor"), ("PUT", "/account/second-factor"),
    ("GET", "/account/passkeys"), ("POST", "/account/passkeys"), ("PUT", "/account/passkeys"),
];
/// For how many seconds nobody has touched the page that asks: it refreshes itself, and that is not using it.
const IDLE_HEADER: &str = "x-oxhive-idle";

pub async fn authorize(State(app): State<App>, path: MatchedPath, params: RawPathParams, mut req: Request, next: Next) -> Response {
    let caller = req.extensions().get::<Caller>().map(|c| c.0.clone());
    let who = caller.or_else(|| identify(&app.auth, req.headers(), Secured::of(req.extensions(), req.headers())));
    let who = who.or_else(|| crate::advice::reader(&app, req.headers(), req.method().as_str(), path.as_str().strip_prefix("/api")?));
    let who = who.or_else(|| crate::balance::reader(&app, req.headers(), req.method().as_str(), path.as_str().strip_prefix("/api")?));
    let Some(who) = who else {
        return Error { status: StatusCode::UNAUTHORIZED, message: "Log in first".into() }.into_response();
    };
    let param = |name: &str| params.iter().find(|(k, _)| *k == name).map(|(_, v)| v);
    let method = if req.method() == "HEAD" { "GET" } else { req.method().as_str() };
    let path = path.as_str().strip_prefix("/api").unwrap_or_default();
    let need = RULES.iter().find(|(m, p, _)| *m == method && *p == path).map(|(_, _, n)| n);
    let (from, method) = (address(&req), method.to_string());
    let forward = (path == audit::actions::ELSEWHERE).then(|| remote::forward(&app, &method, req.uri().path())).flatten();
    let asked = Asked { app: &app, who: &who, method: &method, path, params: &params, from, forward };
    if let Some(session) = &who.session {
        app.auth.used(session, req.headers().get(IDLE_HEADER).and_then(|v| v.to_str().ok()?.parse().ok()).unwrap_or(0));
        if !SETTING_UP.contains(&(method.as_str(), path)) && app.auth.must_set_up(&who) {
            return Error { status: StatusCode::FORBIDDEN, message: "A second factor is required here: set yours up first".into() }.into_response();
        }
    }
    let what = match check(&app, &who, need, path, Permission::of(&method, path), param).await {
        Ok(w) => w,
        Err(e) => {
            asked.refused(&e).await;
            return e.into_response();
        }
    };
    let there = asked.forward.as_ref().map(|f| f.role);
    let p = if matches!(need, Some(Here(_))) { None } else { Permission::of(&method, path) };
    let may: Arc<dyn Fn(&Rights) -> bool + Send + Sync> = match *need.expect("it was checked") {
        Known | Session => Arc::new(|_| true),
        Need::Users => Arc::new(Rights::rules),
        Need::Create(role) => Arc::new(move |r| r.projects().next().is_some() || enough(r, role, p, What::Node)),
        Need::Some(role) | Need::Person(role) | Here(role) | Node(role) | Vm(role) | FromVm(role) | Backup(role) => Arc::new(move |r| enough(r, role, p, what)),
    };
    let headers = Asker { headers: req.headers().clone(), secure: Secured::of(req.extensions(), req.headers()), caller: req.extensions().get().cloned() };
    let transfer = still(&app, &who, &headers, there, may.clone(), Lasting::Transfer);
    if method == "GET" && req.headers().contains_key(header::UPGRADE)
        && let Some(draft) = asked.watched()
    {
        let still = still(&app, &who, &headers, there, may.clone(), Lasting::Console);
        req.extensions_mut().insert(Visit { audit: app.tasks.audit.clone(), draft, still });
    }
    let me = Arc::new(who.clone());
    let sending = transfer.clone();
    let req = req.map(|b| going::asking(b, sending));
    let res = asked.recorded(matches!(need, Some(Known | Session)), req, |req| ME.scope(me, next.run(req))).await;
    let res = if who.access.everywhere() { res } else { modest_error(&app, res).await };
    res.map(|b| going::asking(b, transfer))
}

/// An error for whoever only sees some machines, which may come from anywhere: without the folders of the node.
async fn modest_error(app: &App, res: Response) -> Response {
    let json = res.headers().get(header::CONTENT_TYPE).is_some_and(|t| t.as_bytes().starts_with(b"application/json"));
    if !json || !(res.status().is_client_error() || res.status().is_server_error()) {
        return res;
    }
    let (mut parts, body) = res.into_parts();
    let Ok(body) = axum::body::to_bytes(body, 1 << 20).await else { return Error { status: parts.status, message: "The reason cannot be shown".into() }.into_response() };
    let Ok(mut v) = serde_json::from_slice::<Value>(&body) else { return Response::from_parts(parts, body.into()) };
    app.manager.hide_folders(&mut v, &["error"]);
    parts.headers.remove(header::CONTENT_LENGTH);
    Response::from_parts(parts, v.to_string().into())
}

/// What a request said about who sends it.
struct Asker {
    headers: HeaderMap,
    secure: Secured,
    caller: Option<Caller>,
}

/// Whether the one who began something that lasts could still begin it: the session goes on, and the
/// permission too. Of one that goes on to another node, that they still have here the role that it takes `there`,
/// which that node only heard at the beginning; and there, whatever that node says.
fn still(app: &App, who: &Identity, from: &Asker, there: Option<Role>, may: Arc<dyn Fn(&Rights) -> bool + Send + Sync>, what: Lasting) -> Still {
    let app = app.clone();
    if let Some(c) = from.caller.clone() {
        return Arc::new(move || app.manager.nodes.peer(&c.1).is_ok() && app.manager.nodes.remote.granted(&c.1).is_some_and(|role| may(&Access { role, vms: None }.into())));
    }
    let good = move |w: Identity| may(&w.access) && there.is_none_or(|r| w.access.role_everywhere() >= Some(r));
    if let Some(session) = who.session.clone() {
        let held = (what == Lasting::Transfer).then(|| app.auth.going(&session));
        return Arc::new(move || {
            let _ = &held;
            app.auth.goes_on(&session, what).is_some_and(|w| !app.auth.must_set_up(&w) && good(w))
        });
    }
    let (headers, secure) = (from.headers.clone(), from.secure);
    // A program of this node that only reads has nothing that could be taken away.
    if identify(&app.auth, &headers, secure).is_none() {
        return Arc::new(|| true);
    }
    Arc::new(move || identify(&app.auth, &headers, secure).is_some_and(&good))
}

const ONLY_SOME: &str = "You only have access to some machines";

/// `None` when it takes one of the built-in roles.
pub(crate) fn lacking(p: Option<Permission>) -> Error {
    let why = p.map(|p| format!(": it needs \u{201c}{}\u{201d}", p.about().text)).unwrap_or_default();
    Error { status: StatusCode::FORBIDDEN, message: format!("Your role does not allow this{why}") }
}

/// The role of `need` is enough, and so is a role of one's own with the permission `p`. What a user
/// does not see answers exactly like what does not exist.
async fn check<'a>(app: &App, who: &Identity, need: Option<&Need>, path: &str, p: Option<Permission>, param: impl Fn(&str) -> Option<&'a str>) -> Result<What<'static>> {
    let refuse = |m: &str| Err::<What, _>(Error { status: StatusCode::FORBIDDEN, message: m.into() });
    let access = &who.access;
    let (role, what, p) = match need {
        None => return refuse("This route is not open to anyone"),
        Some(Known) => return Ok(What::Something),
        Some(Session | Need::Users | Need::Person(_) | Here(_)) if who.is_remote() => return refuse("This can only be done from the web interface of that node"),
        Some(Session | Need::Users | Need::Person(_)) if who.session.is_none() => return refuse("This cannot be done with a token"),
        Some(Session) => return Ok(What::Something),
        Some(Need::Some(role) | Need::Person(role)) => (role, What::Something, p),
        Some(Need::Users) if access.rules() => return Ok(What::Node),
        Some(Need::Users) if access.everywhere() => return Err(lacking(None)),
        Some(Need::Users) => return refuse(ONLY_SOME),
        Some(Need::Create(_)) if access.projects().next().is_some() => return Ok(What::Something),
        Some(Node(role) | Need::Create(role)) => (role, What::Node, p),
        // The other node only understands the built-in roles.
        Some(Here(role)) => (role, What::Node, None),
        Some(Vm(role) | FromVm(role)) => {
            let id = param("id").unwrap_or_default();
            // They share the lists of the users but not the numbers, so one is never taken for the other.
            let boxes = path.starts_with("/containers/");
            if !id.parse().is_ok_and(|id| access.sees(id) && is_box(id) == boxes) {
                return Err(Error::not_found(format!("{} {id} does not exist", if boxes { "Container" } else { "Machine" })));
            }
            let whole = matches!(need, Some(FromVm(_)));
            (role, if whole { What::Node } else { id.parse().map_or(What::Node, What::Machine) }, p)
        }
        Some(Backup(role)) => {
            let id = param("backup").unwrap_or_default();
            let owner = backup_owner(app, id).await;
            if !access.everywhere() && !owner.is_some_and(|vm| access.sees(vm)) {
                return Err(Error::not_found("That backup does not exist"));
            }
            (role, owner.map_or(What::Node, What::Machine), p)
        }
    };
    if enough(access, *role, p, what) {
        return Ok(what);
    }
    Err(if what == What::Node && !access.everywhere() { Error { status: StatusCode::FORBIDDEN, message: ONLY_SOME.into() } } else { lacking(p) })
}

/// One about the node counts for a machine only if it was given over everything, although the built-in roles of that machine are enough.
fn enough(access: &Rights, role: Role, p: Option<Permission>, what: What) -> bool {
    let node = p.filter(|p| matches!(what, What::Machine(_)) && p.about().of == Of::Node);
    access.pass(role, if node.is_some() { None } else { p }, what) || node.is_some() && access.pass(role, node, What::Node)
}

// ---- What a machine uses ----

/// NAT and bridges go wherever the node goes, so they take every network.
pub(crate) fn network_of(n: &Network) -> What<'_> {
    match n {
        Network::Named { network, .. } => What::Network(network),
        _ => What::Node,
    }
}

/// New cards only go to the networks that whoever asks may use. What there was may be kept.
pub(crate) fn check_networks(before: &[&Settings], after: &Settings) -> Result<()> {
    let me = me();
    let had = |n: &Network| before.iter().flat_map(|s| &s.networks).any(|c| network_of(&c.network) == network_of(n) && (matches!(n, Network::Named { .. }) || c.network == *n));
    match after.networks.iter().map(|c| &c.network).find(|n| !had(n) && !me.access.may(NetworkUse, network_of(n))) {
        Some(n) => Err(Error { status: StatusCode::FORBIDDEN, message: format!("You may not use {}", n.describe()) }),
        None => Ok(()),
    }
}

/// Whether a machine made from another one, or from a backup, is made without what puts that one before the others.
pub(crate) fn modest() -> bool {
    !me().access.may(VmPriority, What::Node)
}

/// What one gets the others do not, so it is decided by whoever has them all.
pub(crate) fn check_resources(before: Option<Resources>, after: &mut Settings) -> Result<()> {
    let same = after.resources.is_none_or(|r| r == before.unwrap_or_default());
    if me().access.may(VmPriority, What::Node) {
        return Ok(());
    }
    // Whatever they are when its turn comes: somebody may be changing them now.
    after.resources = None;
    if same { Ok(()) } else { Err(lacking(Some(VmPriority))) }
}

pub(crate) fn check_location(location: Option<&str>) -> Result<()> {
    // How many copies there are is of the disk, not of the location.
    let location = location.map(|l| l.split_once(':').map_or(l, |(name, _)| name));
    if me().access.may(StorageUse, What::Location(location)) {
        return Ok(());
    }
    Err(Error { status: StatusCode::FORBIDDEN, message: location.map_or("You may not put disks in the data folder".into(), |l| format!("You may not put disks in {l}")) })
}

pub(crate) fn check_disks(disks: &[NewDisk]) -> Result<()> {
    disks.iter().try_for_each(|d| check_location(d.location.as_deref()))
}

/// Only a person who decides what others may do, and at the browser: a tag may give this machine
/// to somebody.
pub(crate) fn gives_access() -> bool {
    let me = me();
    me.access.rules() && me.session.is_some() && !me.is_remote()
}

pub(crate) async fn backup_owner(app: &App, id: &str) -> Option<u32> {
    let all = app.manager.backups().await.ok()?;
    own_machine(all["items"].as_array()?.iter().find(|b| b["id"] == id)?)
}

/// The machine that it is of. One of an earlier machine with the same number is of nobody who only
/// sees some, and neither is one that nobody knows whose it is.
fn own_machine(b: &Value) -> Option<u32> {
    owner_of(b, "vm").filter(|_| b["of"] == "own")
}

fn owner_of(v: &Value, key: &str) -> Option<u32> {
    v[key].as_u64()?.try_into().ok()
}

// ---- Lists, reduced to what the user sees ----

/// The load of the whole node would give away that there are other machines.
pub async fn node(State(app): State<App>) -> Json<Value> {
    let mut v = app.manager.node();
    if !me().access.everywhere() {
        (v["cpu_percent"], v["memory_used"], v["memory_could"], v["memory_besides"]) = (Value::Null, Value::Null, Value::Null, Value::Null);
    } else {
        v["audit_failing"] = json!(app.tasks.audit.failing().is_some());
    }
    Json(v)
}

pub async fn history(State(app): State<App>) -> Json<Value> {
    let (mut v, access) = (app.manager.history(), &me().access);
    if !access.everywhere() {
        v["node"] = json!({ "cpu": [], "memory": [] });
        if let Some(vms) = v["vms"].as_object_mut() {
            vms.retain(|id, _| id.parse().is_ok_and(|id| access.sees(id)));
        }
    }
    Json(v)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Range {
    /// `hour`, `day`, `week`, `month`, `year` or `detail` (the year by two hours), up to now.
    range: String,
}

pub async fn node_usage(State(app): State<App>, Query(q): Query<Range>) -> Result<Json<Value>> {
    Ok(Json(app.manager.usage(None, &q.range).await?))
}

pub async fn vm_usage(State(app): State<App>, Path(id): Path<u32>, Query(q): Query<Range>) -> Result<Json<Value>> {
    Ok(Json(app.manager.usage(Some(id), &q.range).await?))
}

/// For Prometheus, with an API token. The same as the pages show: whoever sees some machines does
/// not learn of the others, nor of the load of the node.
pub async fn metrics(State(app): State<App>) -> impl IntoResponse {
    let access = &me().access;
    ([(header::CONTENT_TYPE, "text/plain; version=0.0.4; charset=utf-8")], app.manager.prometheus(access.everywhere(), |id| access.sees(id)))
}

/// What Oxhive says of a machine, and not what somebody wrote in it.
const SAID: &[&str] = &["problem", "arriving", "sharing", "apart", "copy_flaw", "unread", "folder_trouble", "lost", "migration", "restoring", "backup", "export", "disk_move", "device_states", "confinement", "changes", "unsettled"];

fn show_vm(app: &App, mut v: Value, access: &Rights, left: Option<&crate::manager::LeftGroups>) -> Value {
    if !access.everywhere() {
        app.manager.hide_folders(&mut v, SAID);
    }
    crate::manager::tell_left(&mut v, left, access.may(NetworksManage, What::Node));
    // What is free in a location would show the disks of the others.
    if !access.everywhere() && let Some(s) = v.pointer_mut("/copies/space").and_then(Value::as_object_mut) {
        s.insert("free".into(), Value::Null);
    }
    if !owner_of(&v, "address_of").is_none_or(|id| access.sees(id)) {
        v["address_of"] = Value::Null;
    }
    // How loaded the node is, and who else is on it.
    if !access.everywhere() && v["ended_by"].is_object() {
        v["ended_by"]["memory"] = Value::Null;
    }
    v
}

pub async fn vms(State(app): State<App>) -> Result<Json<Vec<Value>>> {
    let access = &me().access;
    let (all, left) = (app.manager.list().iter().map(serde_json::to_value).collect::<std::result::Result<Vec<_>, _>>()?, app.manager.left_groups());
    Ok(Json(all.into_iter().filter_map(|v| Some((owner_of(&v, "id").filter(|id| access.sees(*id))?, v))).map(|(id, v)| show_vm(&app, v, access, left.get(&id))).collect()))
}

pub async fn vm(State(app): State<App>, Path(id): Path<u32>) -> Result<Json<Value>> {
    Ok(Json(show_vm(&app, serde_json::to_value(app.manager.view(id)?)?, &me().access, app.manager.left_groups().get(&id))))
}

pub async fn links(State(app): State<App>, Path(id): Path<u32>) -> Result<Json<Value>> {
    let (mut v, access) = (app.manager.links(id).await?, &me().access);
    let hidden = |v: &Value| !v.as_u64().and_then(|id| id.try_into().ok()).is_some_and(|id| access.sees(id));
    if hidden(&v["template"]) {
        v["template"] = Value::Null;
    }
    if v.get("original").is_some_and(hidden) {
        v["original"] = Value::Null;
    }
    for of in ["machines", "copies"] {
        if let Some(list) = v.get_mut(of).and_then(Value::as_array_mut) {
            list.retain(|m| !hidden(m));
        }
    }
    Ok(Json(v))
}

/// Space and disks would give away the other machines: only what is needed to choose one.
pub async fn storage(State(app): State<App>) -> Json<Vec<Value>> {
    let all = app.manager.storage().await;
    if me().access.everywhere() {
        return Json(all);
    }
    let mine = |s: &Value| me().access.told(StorageUse, What::Location(s["name"].as_str()));
    Json(all.into_iter().filter(mine).map(|s| {
        let mut v = json!({ "name": s["name"], "ready": s["ready"] });
        // Of one kept in several nodes, how safe it is and how a disk can be kept there, but not in which nodes.
        if s["several"].is_object() {
            v["several"] = json!({ "health": s["several"]["health"], "choices": s["several"]["choices"] });
        }
        v
    }).collect())
}

pub async fn backups(State(app): State<App>) -> Result<Json<Value>> {
    let (mut v, access) = (app.manager.backups_page().await?, &me().access);
    if !access.everywhere() {
        // Whether there is one, and nothing more, for whoever may copy a machine there.
        if access.may(VmReplicate, What::Something) {
            v["second_place"] = json!(v["repositories"]["copy"].is_object());
        }
        (v["location"], v["beside_machines"], v["unreadable"], v["repositories"], v["unknown"], v["not_freed"]) = (Value::Null, json!(false), json!([]), Value::Null, json!({}), Value::Null);
        if v.get("error").is_some() {
            v["error"] = json!("The backups are not available now");
        }
        for of in ["/own_rules", "/held", "/replicas", "/away", "/last_whole", "/revisions/own_rules", "/revisions/replicas"] {
            if let Some(all) = v.pointer_mut(of).and_then(Value::as_object_mut) {
                all.retain(|id, _| id.parse().is_ok_and(|id| access.sees(id)));
            }
        }
        // The reason is about the other place.
        v["replicas"].as_object_mut().into_iter().flat_map(|r| r.values_mut()).for_each(|r| r["error"] = Value::Null);
        if let Some(items) = v["items"].as_array_mut() {
            items.retain(|b| own_machine(b).is_some_and(|id| access.sees(id)));
            // Nor when somebody else made a backup, although they share something.
            let seen: HashSet<u64> = items.iter().filter_map(|b| b["created"].as_u64()).collect();
            for v in items.iter_mut().filter_map(|b| b["verified"].as_object_mut()) {
                if v.get("shared_with").and_then(Value::as_u64).is_some_and(|at| !seen.contains(&at)) {
                    v.remove("shared_with");
                }
            }
            // What was not added is already in the backup of someone else.
            items.iter_mut().for_each(|b| b["added"] = Value::Null);
            // The reason may be about the drive or the backups of someone else.
            items.iter_mut().filter_map(|b| b["copy"].as_object_mut()).for_each(|c| drop(c.remove("reason")));
        }
    }
    Ok(Json(v))
}

pub async fn tasks(State(app): State<App>) -> Json<Vec<Task>> {
    let me = me();
    let seen = |t: &Task| me.access.everywhere() || t.vm.map_or(t.user == me.user, |id| me.access.sees(id) && of_now(&app, t));
    Json(app.tasks.list().into_iter().filter(seen).map(|t| told(&app, t)).collect())
}

/// One of a machine that is gone is not of the next one with its number. If it is not known, it is not told either.
fn of_now(app: &App, t: &Task) -> bool {
    app.tasks.is_of_now(t) == Some(true)
}

/// With what one under way is doing, if it is known, and how whoever asks can stop it.
fn told(app: &App, mut t: Task) -> Task {
    let me = me();
    if t.ended.is_none() {
        if t.message.is_none() {
            t.message = t.vm.and_then(|id| app.manager.starting_note(id));
        }
        let (progress, cancel) = app.tasks.progress(t.id);
        (t.progress, t.cancel) = (progress, cancel.filter(|c| may_cancel(&me, &t, c)));
    }
    t.made = app.tasks.made_now(&t).filter(|id| me.access.sees(*id)).map(|id| Made { id, machine: None });
    // Where something comes from may be a place that is only told to who can ask for it.
    if t.vm.is_none() && t.user != me.user && !enough(&me.access, Administrator, None, What::Node) {
        t.place = None;
    }
    if !me.access.everywhere() {
        let plain = |s: &mut Option<String>| *s = s.take().map(|s| app.manager.without_folders(&s));
        plain(&mut t.message);
        plain(&mut t.place);
        t.progress.iter_mut().for_each(|p| plain(&mut p.doing));
    }
    t.machine = None;
    t
}

/// The rule of a request that is written whole, like `POST /vms/100/move/cancel`.
pub(crate) fn rule_of(request: &str) -> Option<&'static (&'static str, &'static str, Need)> {
    let (method, path) = request.split_once(' ')?;
    let same = |rule: &str| rule.split('/').count() == path.split('/').count() && rule.split('/').zip(path.split('/')).all(|(r, p)| r == p || r.starts_with('{') && !p.is_empty());
    // One written out counts before one with a name in its place.
    RULES.iter().filter(|(m, r, _)| *m == method && same(r)).max_by_key(|(_, r, _)| r.split('/').filter(|s| !s.starts_with('{')).count())
}

/// Only so as not to offer what would be refused: the request itself is judged as any other.
fn may_cancel(me: &Identity, t: &Task, request: &str) -> bool {
    let Some((method, rule, need)) = rule_of(request) else { return false };
    let p = Permission::of(method, rule);
    match need {
        Vm(role) => t.vm.is_some_and(|id| enough(&me.access, *role, p, What::Machine(id))),
        // A connection with another platform is of whoever opened it.
        Here(role) => !me.is_remote() && t.user == me.user && enough(&me.access, *role, None, What::Node),
        FromVm(role) | Node(role) => enough(&me.access, *role, p, What::Node),
        _ => false,
    }
}

/// Also whatever the user started: after deleting a machine it is no longer on their list.
pub async fn task(State(app): State<App>, Path(id): Path<u64>) -> Result<Json<Task>> {
    let me = me();
    let seen = |t: &Task| me.access.everywhere() || t.user == me.user || t.vm.is_some_and(|id| me.access.sees(id) && of_now(&app, t));
    app.tasks.get(id).filter(seen).map(|t| Json(told(&app, t))).ok_or_else(|| Error::not_found("That task does not exist"))
}

// ---- Users and my account ----

/// Runs it where it may block and, if it goes well, leaves it in the log.
pub(crate) async fn change<T: Send + 'static>(app: &App, f: impl FnOnce(&Auth, &Identity) -> Result<(String, T)> + Send + 'static) -> Result<T> {
    let (auth, me) = (app.auth.clone(), me());
    let user = me.user.clone();
    let (action, out) = tokio::task::spawn_blocking(along_here(move || f(&auth, &me))).await??;
    app.tasks.spawn(&action, None, &user, async { Ok(()) });
    Ok(out)
}

pub(crate) type Address = ConnectInfo<SocketAddr>;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewPassword {
    current: String,
    new: String,
    /// The ids of the passkeys that stay. The others are removed.
    #[serde(default)]
    keep_passkeys: Vec<String>,
}

pub async fn change_password(State(app): State<App>, ConnectInfo(addr): Address, secure: Secured, Json(b): Json<NewPassword>) -> Result<Response> {
    note_unlinks(&app, &me().user);
    change(&app, move |auth, me| Ok(("change own password".into(), auth.change_password(addr.ip(), me, &b.current, &b.new, &b.keep_passkeys)?))).await?;
    // The one of before went with the password of before.
    let known = app.auth.know_browser(&me().user, false, secure).map(|c| (header::SET_COOKIE, c));
    Ok((StatusCode::NO_CONTENT, AppendHeaders(known.into_iter().collect::<Vec<_>>())).into_response())
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Proof {
    #[serde(default)]
    password: String,
    #[serde(default)]
    code: String,
    /// In the place of the code.
    #[serde(default)]
    passkey: Option<Assertion>,
}

impl Proof {
    /// The password and what goes after it.
    pub fn split(self, at: Option<Origin>) -> (String, Second) {
        (self.password, Second { code: self.code, passkey: self.passkey, at, browser: None })
    }
}

/// The second factor of whoever is at the browser, if they have one: for what a session left open is not enough.
pub async fn prove(app: &App, proof: Proof, at: Option<Origin>) -> Result<()> {
    let (auth, me, second) = (app.auth.clone(), me(), proof.split(at).1);
    tokio::task::spawn_blocking(move || auth.prove_second(&me, &second)).await?
}

/// What is asked of everybody to sign in, and for how long.
pub async fn signing(State(app): State<App>) -> Json<Rules> {
    Json(app.auth.signing())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewRules {
    second_factor: Require,
    /// Null for never.
    #[serde(deserialize_with = "Option::deserialize")]
    idle_minutes: Option<u64>,
    longest_hours: u64,
    #[serde(default)]
    proof: Proof,
}

/// Whoever finds a session open does not make it easier to get in.
pub async fn set_signing(State(app): State<App>, At(at): At, Json(b): Json<NewRules>) -> Result<StatusCode> {
    prove(&app, b.proof, at).await?;
    let rules = Rules { second_factor: b.second_factor, idle_minutes: b.idle_minutes, longest_hours: b.longest_hours };
    change(&app, move |auth, me| Ok(("change what is asked to sign in".into(), auth.set_signing(me, rules)?))).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn begin_enrol(State(app): State<App>, ConnectInfo(addr): Address, At(at): At, Json(b): Json<Proof>) -> Result<Json<Value>> {
    let (auth, me, (password, second)) = (app.auth.clone(), me(), b.split(at));
    Ok(Json(tokio::task::spawn_blocking(move || auth.begin_enrol(addr.ip(), &me, &password, &second)).await??))
}

pub async fn enrol(State(app): State<App>, Json(b): Json<Proof>) -> Result<Json<Value>> {
    let codes = change(&app, move |auth, me| Ok(("turn on own second factor".into(), auth.enrol(me, &b.code)?))).await?;
    Ok(Json(json!({ "recovery": codes })))
}

pub async fn end_second_factor(State(app): State<App>, ConnectInfo(addr): Address, At(at): At, Json(b): Json<Proof>) -> Result<StatusCode> {
    let (password, second) = b.split(at);
    change(&app, move |auth, me| Ok(("turn off own second factor".into(), auth.end_second_factor(addr.ip(), me, &password, &second)?))).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn tokens(State(app): State<App>) -> Json<Vec<Value>> {
    Json(app.auth.tokens(&me().user))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewToken {
    password: String,
    name: String,
    /// Null for one that does not expire.
    #[serde(deserialize_with = "Option::deserialize")]
    days: Option<u32>,
    access: Access,
}

/// An id that is free today would silently give access to whatever machine takes it later.
pub(crate) fn check_vms(app: &App, who: &Rights, access: &Access) -> Result<()> {
    for id in access.vms.iter().flatten() {
        if !who.sees(*id) || app.manager.view(*id).is_err() && !app.manager.has_box(*id) {
            return Err(Error::bad(format!("Machine {id} does not exist")));
        }
    }
    Ok(())
}

pub async fn create_token(State(app): State<App>, ConnectInfo(addr): Address, Json(b): Json<NewToken>) -> Result<(StatusCode, Json<Value>)> {
    check_vms(&app, &me().access, &b.access)?;
    let token = change(&app, move |auth, me| {
        let token = auth.create_token(addr.ip(), me, &b.password, &b.name, b.days, b.access)?;
        Ok((format!("create API token {}", b.name), token))
    })
    .await?;
    Ok((StatusCode::OK, Json(json!({ "token": token }))))
}

pub async fn revoke_token(State(app): State<App>, Path(id): Path<String>) -> Result<StatusCode> {
    if let Some(t) = app.auth.tokens(&me().user).iter().find(|t| t["id"] == id) {
        audit::note("name", t["name"].clone());
    }
    change(&app, move |auth, me| Ok((format!("revoke API token {}", auth.revoke_token(&me.user, &id)?), ()))).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn users(State(app): State<App>) -> Json<Vec<Value>> {
    Json(app.auth.users())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewUser {
    name: String,
    password: String,
    access: Access,
}

pub async fn create_user(State(app): State<App>, Json(b): Json<NewUser>) -> Result<StatusCode> {
    check_vms(&app, &me().access, &b.access)?;
    change(&app, move |auth, _| Ok((format!("create user {}", b.name), auth.create_user(&b.name, &b.password, b.access)?))).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UserChange {
    access: Access,
    disabled: bool,
    #[serde(default)]
    password: Option<String>,
}

/// Your own secrets are changed in your account, which asks for the current password.
fn not_mine(name: &str) -> Result<()> {
    if me().user == name {
        return Err(Error::bad("Change your own password and second factor in your account"));
    }
    Ok(())
}

/// A new password also takes away the company account.
fn note_unlinks(app: &App, user: &str) {
    if app.auth.linked(user) {
        audit::note("unlinks_company_account", true);
    }
}

pub async fn update_user(State(app): State<App>, Path(name): Path<String>, Json(b): Json<UserChange>) -> Result<StatusCode> {
    check_vms(&app, &me().access, &b.access)?;
    if b.password.is_some() {
        not_mine(&name)?;
    }
    if b.password.is_some() || b.disabled {
        note_unlinks(&app, &name);
    }
    change(&app, move |auth, _| Ok((format!("change user {name}"), auth.update_user(&name, b.access, b.disabled, b.password.as_deref())?))).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn delete_user(State(app): State<App>, Path(name): Path<String>) -> Result<StatusCode> {
    change(&app, move |auth, _| Ok((format!("delete user {name}"), auth.delete_user(&name)?))).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn reset_second_factor(State(app): State<App>, Path(name): Path<String>) -> Result<StatusCode> {
    not_mine(&name)?;
    change(&app, move |auth, _| Ok((format!("turn off the second factor of {name}"), auth.reset_second_factor(&name)?))).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every `.route(...)` behind `authorize`, as `METHOD /path`, read from the source because
    /// a router cannot be asked for its routes.
    fn routes(source: &str, from: &str, to: &str) -> Vec<String> {
        let start = source.find(from).unwrap();
        let end = start + source[start..].find(to).unwrap();
        let mut out = vec![];
        for r in source[start..end].split(".route(").skip(1) {
            let path = r.split('"').nth(1).unwrap();
            let handlers = &r[r.find("\",").unwrap() + 2..];
            // Only the calls that are not inside another one: get(...).post(...)
            let (mut depth, mut word, before) = (0, String::new(), out.len());
            for c in handlers.chars() {
                match c {
                    '(' => {
                        if depth == 0 && !["layer", "disable"].contains(&word.as_str()) {
                            assert!(["get", "post", "put", "delete", "patch"].contains(&word.as_str()), "{path}: unknown method {word}");
                            out.push(format!("{} {path}", word.to_uppercase()));
                        }
                        depth += 1;
                    }
                    ')' => depth -= 1,
                    _ => {}
                }
                if depth < 0 {
                    break;
                }
                if c.is_alphanumeric() || c == '_' { word.push(c) } else { word.clear() }
            }
            assert!(out.len() > before, "{path} has no methods");
        }
        out
    }

    #[test]
    fn every_route_declares_what_it_needs() {
        let mut routes = self::routes(include_str!("api.rs"), "let private = Router::new()", ".route_layer(");
        routes.extend(self::routes(include_str!("watch.rs"), "pub fn bridge()", "\n}"));
        routes.extend(self::routes(include_str!("advice.rs"), "pub fn bridge()", "\n}"));
        routes.extend(self::routes(include_str!("balance.rs"), "pub fn bridge()", "\n}"));
        routes.extend(self::routes(include_str!("ha_api.rs"), "pub fn bridge()", "\n}"));
        routes.extend(self::routes(include_str!("leave_api.rs"), "pub fn bridge()", "\n}"));
        routes.extend(self::routes(include_str!("vote_api.rs"), "pub fn bridge()", "\n}"));
        routes.extend(self::routes(include_str!("folders_api.rs"), "pub fn bridge()", "\n}"));
        routes.extend(self::routes(include_str!("export_api.rs"), "pub fn bridge()", "\n}"));
        routes.extend(self::routes(include_str!("origin_api.rs"), "pub fn bridge()", "\n}"));
        routes.extend(self::routes(include_str!("care.rs"), "pub fn bridge()", "\n}"));
        routes.extend(self::routes(include_str!("devices.rs"), "pub fn bridge()", "\n}"));
        routes.extend(self::routes(include_str!("downloads.rs"), "pub fn bridge()", "\n}"));
        routes.extend(self::routes(include_str!("arm_linux.rs"), "pub fn bridge()", "\n}"));
        routes.extend(self::routes(include_str!("manager/shares.rs"), "pub(crate) fn bridge()", "\n}"));
        routes.extend(self::routes(include_str!("logs.rs"), "pub fn bridge()", "\n}"));
        routes.extend(self::routes(include_str!("setup.rs"), "pub fn bridge()", "\n}"));
        routes.extend(self::routes(include_str!("power.rs"), "pub fn bridge()", "\n}"));
        routes.extend(self::routes(include_str!("parts.rs"), "pub fn bridge()", "\n}"));
        routes.extend(self::routes(include_str!("ups.rs"), "pub fn bridge()", "\n}"));
        routes.extend(self::routes(include_str!("mirror.rs"), "pub fn bridge()", "\n}"));
        routes.extend(self::routes(include_str!("updates.rs"), "pub fn bridge()", "\n}"));
        routes.extend(self::routes(include_str!("vpn_api.rs"), "pub fn bridge()", "\n}"));
        routes.extend(self::routes(include_str!("snapshots_api.rs"), "pub fn bridge()", "\n}"));
        routes.extend(self::routes(include_str!("copies_api.rs"), "pub fn bridge()", "\n}"));
        routes.extend(self::routes(include_str!("actions_api.rs"), "pub fn bridge()", "\n}"));
        routes.extend(self::routes(include_str!("requests_api.rs"), "pub fn bridge()", "\n}"));
        routes.extend(self::routes(include_str!("containers.rs"), "pub fn router()", "\n}"));
        let mut rules: Vec<_> = RULES.iter().map(|(m, p, _)| format!("{m} {p}")).collect();
        routes.sort();
        rules.sort();
        assert_eq!(routes, rules, "api.rs on the left, RULES on the right");
        // What stops each work, as `follow` writes it.
        for (request, rule) in [("POST /vms/100/move/cancel", "/vms/{id}/move/cancel"), ("POST /backups/copy/cancel", "/backups/copy/cancel"), ("POST /backups/a-1-b/trial/cancel", "/backups/{backup}/trial/cancel"), ("DELETE /downloads/a.iso", "/downloads/{name}"), ("POST /origins/a/machines/b%2Fc/cancel", "/origins/{origin}/machines/{machine}/cancel")] {
            assert_eq!(rule_of(request).unwrap().1, rule);
        }
        for request in ["", "POST", "POST /nothing", "GET /downloads/a.iso", "DELETE /downloads/", "POST /vms/100/move/cancel/x"] {
            assert!(rule_of(request).is_none(), "{request}");
        }
        rules.dedup();
        assert_eq!(rules.len(), RULES.len(), "a rule is repeated");
        for (_, path, need) in RULES {
            match need {
                Vm(_) | FromVm(_) => assert!(path.starts_with("/vms/{id}") || path.starts_with("/containers/{id}"), "{path}"),
                Backup(_) => assert!(path.contains("{backup}"), "{path}"),
                // Without looking at the id it would be open to those who do not see it.
                Known | Session | Need::Some(_) | Need::Person(_) => assert!(!path.contains("/vms/{") && !path.contains("/containers/{") && !path.contains("{backup}"), "{path}"),
                Node(_) | Here(_) | Need::Users | Need::Create(_) => {}
            }
        }
    }
}
