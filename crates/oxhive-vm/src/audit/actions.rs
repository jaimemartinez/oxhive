//! The catalogue: what is recorded of each route, and how it is told.

use super::{Entry, Machine, clean};
use serde_json::Value;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Class {
    /// Destroys something or changes who may do what: without a record on disk it is refused.
    Strict,
    /// If it cannot be recorded it goes on, with a warning.
    Normal,
    /// Looked at or typed on many times in a row: one record when it starts and one when it ends.
    Watched,
    /// Not recorded, because it changes nothing.
    Quiet,
}
use Class::{Normal, Quiet, Strict, Watched};

pub struct Action {
    pub method: &'static str,
    pub path: &'static str,
    pub class: Class,
    pub id: &'static str,
    /// "ana could not ..."
    pub todo: &'static str,
    /// "ana ..."
    pub done: &'static str,
    /// What is kept of the body, and nothing else of it: `a.b`, `*` for each one in a list, and
    /// a final `?` to say only whether it was there, or `#` to keep it only if it is a number or a
    /// yes or no: what is wrong in its place may be any text. With `=` and some words, only those are
    /// written. Never free text or anything secret.
    pub body: &'static [&'static str],
}

const fn a(method: &'static str, path: &'static str, class: Class, id: &'static str, todo: &'static str, done: &'static str, body: &'static [&'static str]) -> Action {
    Action { method, path, class, id, todo, done, body }
}
const fn quiet(method: &'static str, path: &'static str) -> Action {
    a(method, path, Quiet, "", "", "", &[])
}

const SETTINGS: &[&str] = &["name", "cores", "memory_mib", "arch", "iso", "firmware", "boot", "secure_boot", "tpm", "networks.*.mode", "networks.*.network", "networks.*.any_address", "networks.*.dhcp_server", "networks.*.hardware_address", "autostart?", "tags", "note?", "screen.card", "screen.pointer", "screen.tools", "screen.sound", "system", "os", "processor", "resources.importance", "resources.cpu_share", "resources.cpu_limit", "resources.disk_limit", "resources.disk_operations", "resources.network_limit", "resources.cpu_guaranteed", "resources.memory_guaranteed", "resources.connection_limit#", "nested#"];

/// Each route that changes something needs its line, or it is refused. `{vm}` is the machine;
/// the rest, parameters of the route and fields. A value in the place of `{action}` goes first.
pub const ACTIONS: &[Action] = &[
    a("POST", "/logout", Normal, "session.logout", "log out", "logged out", &[]),
    a("PUT", "/account/password", Strict, "account.password", "change their own password", "changed their own password", &[]),
    a("POST", "/account/totp", Normal, "account.factor_begin", "start setting up their second factor", "started setting up their second factor", &[]),
    a("PUT", "/account/totp", Strict, "account.factor_on", "turn on their second factor", "turned on their second factor", &[]),
    a("DELETE", "/account/totp", Strict, "account.factor_off", "turn off their second factor", "turned off their second factor", &[]),
    quiet("POST", "/account/second-factor"),
    a("PUT", "/account/second-factor", Strict, "account.passkeys_on", "ask for their passkeys after their password", "made their passkeys their second factor", &[]),
    a("POST", "/account/passkeys", Normal, "passkey.begin", "start adding a passkey", "started adding a passkey", &[]),
    a("PUT", "/account/passkeys", Strict, "passkey.add", "add the passkey {name}", "added the passkey {name}", &["name"]),
    a("DELETE", "/account/passkeys/{passkey}", Strict, "passkey.remove", "remove the passkey {name}", "removed the passkey {name}", &[]),
    a("POST", "/account/devices", Strict, "vpn.add", "add the device {name} for remote access", "added the device {name} for remote access", &["name"]),
    a("DELETE", "/account/devices/{device}", Strict, "vpn.remove", "remove the device {name} from remote access", "removed the device {name} from remote access", &[]),
    a("PUT", "/vpn/settings", Strict, "vpn.settings", "change the settings of remote access", "changed the settings of remote access", &["on", "address", "port", "range"]),
    a("DELETE", "/vpn/{user}/{device}", Strict, "vpn.cut", "cut the device {name} of {user}", "cut the device {name} of {user}", &[]),
    a("POST", "/account/tokens", Strict, "token.create", "create the API token {name}", "created the API token {name}", &["name", "days", "access.role", "access.vms"]),
    a("DELETE", "/account/tokens/{token}", Strict, "token.revoke", "revoke the API token {name}", "revoked the API token {name}", &[]),
    a("POST", "/users", Strict, "user.create", "create user {name}", "created user {name} as {access.role}", &["name", "access.role", "access.vms"]),
    a("PUT", "/users/{name}", Strict, "user.update", "change user {name}", "changed user {name}", &["access.role", "access.vms", "disabled", "password?"]),
    a("DELETE", "/users/{name}", Strict, "user.delete", "delete user {name}", "deleted user {name}", &[]),
    a("PUT", "/sign-in", Strict, "signin.rules", "change what is asked to sign in", "changed what is asked to sign in", &["second_factor", "idle_minutes", "longest_hours"]),
    a("PUT", "/access/roles/{name}", Strict, "role.change", "change the role {name}", "changed the role {name}", &["permissions"]),
    a("DELETE", "/access/roles/{name}", Strict, "role.delete", "delete the role {name}", "deleted the role {name}", &[]),
    a("PUT", "/access/groups/{name}", Strict, "group.change", "change the group {name}", "changed the group {name}", &["members", "grants.*.role", "grants.*.on.kind", "grants.*.on.machines", "grants.*.on.tag", "grants.*.on.network", "grants.*.on.location"]),
    a("DELETE", "/access/groups/{name}", Strict, "group.delete", "delete the group {name}", "deleted the group {name}", &[]),
    a("PUT", "/access/people/{name}", Strict, "user.grants", "change the roles given to {name}", "changed the roles given to {name}", &["grants.*.role", "grants.*.on.kind", "grants.*.on.machines", "grants.*.on.tag", "grants.*.on.network", "grants.*.on.location"]),
    a("POST", "/access/tags", Strict, "tag.accept", "let the tag {tag} give access to machines", "let the tag {tag} give access to machines", &["tag", "machines", "volumes"]),
    a("POST", "/access/tags/forget", Strict, "tag.forget", "forget what the tag {tag} had and is no longer there", "forgot what the tag {tag} had and is no longer there", &["tag"]),
    a("PUT", "/projects/{tag}", Strict, "project.change", "change the limits of the project {tag}", "changed the limits of the project {tag}", &["limits.machines", "limits.cores", "limits.memory_mib", "limits.disk_gib", "snapshots"]),
    a("DELETE", "/projects/{tag}", Strict, "project.delete", "remove the limits of the project {tag}", "removed the limits of the project {tag}", &[]),
    quiet("POST", "/access/preview"),
    quiet("POST", "/access/explain"),
    a("DELETE", "/users/{name}/company", Strict, "user.company_unlink", "unlink user {name} from the company account", "unlinked user {name} from the company account", &[]),
    a("POST", "/account/company", Normal, "account.company_begin", "start linking their user to the company account", "started linking their user to the company account", &[]),
    a("DELETE", "/account/company", Strict, "account.company_unlink", "unlink their user from the company account", "unlinked their user from the company account", &[]),
    // The addresses are noted once checked: what somebody types there could have a password.
    a("PUT", "/oidc", Strict, "company.change", "change the settings of the company account", "changed the settings of the company account", &["enabled", "name", "client_id", "client_secret?", "scopes", "claim", "session_hours", "rules.*.group", "rules.*.access.role", "rules.*.access.vms"]),
    a("DELETE", "/oidc", Strict, "company.remove", "remove the settings of the company account", "removed the settings of the company account", &[]),
    a("POST", "/oidc/check", Normal, "company.check", "try the settings of the company account", "tried the settings of the company account", &[]),
    a("PUT", "/directory", Strict, "directory.change", "change the settings of the directory", "changed the settings of the directory", &["enabled", "name", "kind", "account", "secret?", "base", "groups_base", "login", "id", "filter", "session_hours", "rules.*.group", "rules.*.access.role", "rules.*.access.vms"]),
    a("DELETE", "/directory", Strict, "directory.remove", "remove the settings of the directory", "removed the settings of the directory", &[]),
    a("POST", "/directory/check", Normal, "directory.check", "try the settings of the directory", "tried the settings of the directory", &["person"]),
    a("POST", "/storage", Strict, "storage.add", "add the storage location {name}", "added the storage location {name}", &["name", "path", "pool"]),
    a("DELETE", "/storage/{name}", Strict, "storage.remove", "remove the storage location {name}", "removed the storage location {name}", &[]),
    a("PUT", "/storage/{name}/safe-writes", Strict, "storage.safe_writes", "say whether the server of {name} confirms only what is on its drive", "said whether the server of {name} confirms only what is on its drive", &["answer"]),
    a("PUT", "/storage/{name}/write-safely", Strict, "storage.write_safely", "change whether the disks in {name} keep each write before it is confirmed", "changed whether the disks in {name} keep each write before it is confirmed", &["on"]),
    a("POST", "/shares", Strict, "share.connect", "connect the network drive {name}", "connected the network drive {name}", &["name", "kind", "server", "folder", "user?", "port", "number", "domain", "password?", "safe_writes", "erase?", "take"]),
    a("POST", "/shares/examine", Normal, "share.examine", "look at what is in a drive of {server}", "looked at what is in a drive of {server}", &["kind", "server", "folder", "port", "number"]),
    a("DELETE", "/shares/{name}", Strict, "share.disconnect", "disconnect the network drive {name}", "disconnected the network drive {name}", &[]),
    a("POST", "/storage/replicated", Strict, "storage.join", "join the replicated location {name}", "joined the replicated location {name}, or learned of its changes", &["name", "rev", "members.*.name", "failures", "location", "capacity_mib"]),
    a("DELETE", "/storage/replicated/{name}", Strict, "storage.leave", "leave the replicated location {name}", "left the replicated location {name}", &[]),
    a("DELETE", "/storage/replicated/{name}/disks/{volume}", Strict, "storage.replicated_delete", "delete disk {volume} from the replicated location {name}, on every node", "deleted disk {volume} from the replicated location {name}, on every node", &[]),
    a("POST", "/storage/replicated/{name}/disks/{volume}/go-on", Strict, "storage.replicated_go_on", "go on with disk {volume} of the replicated location {name}, without the data that only one node has", "went on with disk {volume} of the replicated location {name}, without the data that only one node had", &[]),
    a("GET", "/storage/replicated/{name}/disks/{volume}/aside/file", Strict, "storage.replicated_aside", "save what was put aside of disk {volume} of the replicated location {name}", "saved what was put aside of disk {volume} of the replicated location {name}", &[]),
    a("POST", "/storage/replicated/{name}/disks/{volume}/aside/discard", Strict, "storage.replicated_discard", "discard for good what was put aside of disk {volume} of the replicated location {name}", "discarded for good what was put aside of disk {volume} of the replicated location {name}", &[]),
    a("DELETE", "/storage/{name}/unused/{volume}", Strict, "storage.volume_delete", "delete volume {volume}, which no machine has, from location {name}", "deleted volume {volume}, which no machine had, from location {name}", &[]),
    a("DELETE", "/users/{name}/totp", Strict, "user.factor_off", "turn off the second factor of {name}", "turned off the second factor of {name}", &[]),
    a("PUT", "/cluster/nodes/{id}/maintenance", Normal, "node.maintenance", "change the maintenance of node {id}", "changed the maintenance of node {id}", &["active"]),
    a("DELETE", "/cluster/nodes/{id}", Strict, "node.remove", "remove the node {name} from the cluster", "removed the node {name} from the cluster", &[]),
    quiet("POST", "/cluster/leave/plan"),
    a("PUT", "/cluster/vote", Strict, "cluster.vote", "give the third vote of the cluster to another place", "gave the third vote of the cluster to a {kind}", &["drive", "witness.name", "witness.code?"]),
    a("DELETE", "/cluster/vote", Strict, "cluster.vote_off", "take the third vote of the cluster away", "took the third vote of the cluster away", &[]),
    a("POST", "/cluster/leave", Strict, "node.leave", "empty this node and take it out of the cluster", "began to empty this node to take it out of the cluster", &["accept_risk#"]),
    a("PUT", "/ha/machines/{id}", Normal, "ha.protect", "protect machine {id} with high availability", "protected machine {id} with high availability", &["order#"]),
    a("DELETE", "/ha/machines/{id}", Strict, "ha.unprotect", "remove the high availability of machine {id}", "removed the high availability of machine {id}", &[]),
    quiet("POST", "/ha/machines/{id}/places"),
    a("POST", "/ha/machines/{id}/move", Normal, "ha.move", "move protected machine {id} to another node", "asked to move protected machine {id} to another node", &["to#", "restart#", "accept_power_cut#"]),
    a("DELETE", "/ha/machines/{id}/move", Normal, "ha.move_cancel", "cancel the move of protected machine {id}", "cancelled the move of protected machine {id}", &[]),
    a("POST", "/ha/machines/{id}/start-elsewhere", Strict, "ha.start_elsewhere", "say that machine {id} no longer runs on node {node}, so that it starts elsewhere", "said that machine {id} no longer runs on node {node}, so that it starts elsewhere", &["node#", "it_is_off_there#"]),
    quiet("POST", "/ha/plan"),
    a("POST", "/ha/maintenance", Strict, "ha.maintenance", "empty this node for maintenance", "began to empty this node for maintenance", &["accept_risk#", "accept_stops#", "accept_power_cut#", "leave#", "stop#"]),
    a("DELETE", "/ha/maintenance/{node}", Strict, "ha.maintenance_end", "end the maintenance of node {node}", "ended the maintenance of node {node}", &[]),
    a("POST", "/ha/maintenance/{node}/restart", Strict, "ha.maintenance_restart", "let machine {machine} be shut down to empty node {node}", "let machine {machine} be shut down to empty node {node}", &["machine#", "accept_power_cut#"]),
    a("PUT", "/networks", Strict, "network.change", "change the networks", "changed the networks", &["accept_risk#"]),
    a("POST", "/networks/drawing", Strict, "network.draw", "apply a drawing of the networks", "applied a drawing of the networks", &["accept_risk#"]),
    quiet("POST", "/networks/preview"),
    quiet("POST", "/networks/drawing/check"),
    a("POST", "/networks/confirm", Normal, "network.confirm", "keep the network change", "kept the network change", &[]),
    a("POST", "/networks/groups/{id}/forget", Normal, "network.groups_forget", "leave machine or container {id} out of the groups where it was", "left machine or container {id} out of the groups where it was", &[]),
    // Never refused: it is the way back.
    a("POST", "/networks/revert", Normal, "network.revert", "undo the network change", "undid the network change", &[]),
    quiet("POST", "/networks/explain"),
    quiet("POST", "/networks/follow"),
    a("POST", "/networks/try", Normal, "network.try", "follow a packet from {from} to {to} on {service}", "followed a packet from {from} to {to} on {service}", &["from", "to", "service"]),
    a("POST", "/networks/captures", Strict, "traffic.capture", "capture the traffic of machine {machine} on {network}", "started to capture the traffic of machine {machine} on {network}", &["machine", "network", "seconds", "mib", "whole"]),
    a("GET", "/networks/captures/{capture}", Strict, "traffic.download", "download the capture {capture}", "downloaded the capture {capture}", &[]),
    a("DELETE", "/networks/captures/{capture}", Strict, "traffic.delete", "delete the capture {capture}", "deleted the capture {capture}", &[]),
    a("POST", "/networks/captures/{capture}/stop", Normal, "traffic.stop", "stop the capture {capture}", "stopped the capture {capture}", &[]),
    a("GET", "/networks/seen/{network}", Strict, "traffic.history", "look at what was seen on {network}", "looked at what was seen on {network}", &[]),
    a("PUT", "/networks/seen/{network}", Strict, "traffic.keep", "change whether what is seen on {network} is kept", "changed whether what is seen on {network} is kept", &["on"]),
    a("DELETE", "/networks/seen/{network}", Strict, "traffic.forget", "delete what was seen on {network}", "deleted what was seen on {network}", &[]),
    a("GET", "/networks/drafts/{rule}", Strict, "traffic.draft", "look at what was seen for a rule", "looked at what was seen for a rule", &[]),
    a("PUT", "/networks/drafts/{rule}", Normal, "network.draft", "write a draft of rules", "wrote a draft of rules", &[]),
    a("DELETE", "/networks/drafts/{rule}", Strict, "network.undraft", "throw away a draft of rules", "threw away a draft of rules", &[]),
    a("POST", "/networks/shared", Strict, "network.share", "create the network between nodes {name}", "created the network between nodes {name}", &["name", "cidr", "members"]),
    a("PUT", "/networks/shared/{id}", Strict, "network.share_change", "change the network between nodes {id}", "changed the network between nodes {id}", &["change.members"]),
    a("DELETE", "/networks/shared/{id}", Strict, "network.share_leave", "leave the network between nodes {id}", "left the network between nodes {id}", &[]),
    a("POST", "/networks/shared/{id}/accept", Strict, "network.share_accept", "accept the network between nodes {id}", "accepted the network between nodes {id}", &[]),
    a("POST", "/networks/shared/{id}/resolve", Strict, "network.share_resolve", "choose a version of the network between nodes {id}", "chose a version of the network between nodes {id}", &["node", "ours"]),
    a("POST", "/alerts/silences", Normal, "alert.silence", "silence the alert {target}", "silenced the alert {target} for {minutes} minutes", &["target", "minutes"]),
    a("DELETE", "/alerts/silences/{id}", Normal, "alert.unsilence", "end silence {id}", "ended silence {id}", &[]),
    a("POST", "/alerts/{key}/accept", Normal, "alert.accept", "accept the alert {key}", "accepted the alert {key}", &[]),
    a("POST", "/alerts/destinations", Strict, "alert.destination_add", "send the alerts to {destination.name}", "added {destination.name} to those who are told of the alerts", &["destination.name", "destination.kind", "destination.inside#"]),
    a("DELETE", "/alerts/destinations/{name}", Strict, "alert.destination_remove", "stop sending the alerts to {name}", "removed {name} from those who are told of the alerts", &[]),
    a("POST", "/alerts/destinations/{name}/test", Normal, "alert.test", "send a test alert to {name}", "sent a test alert to {name}", &[]),
    a("PUT", "/balance/rules", Normal, "balance.rules", "change the rules between machines", "changed the rules between machines", &[]),
    quiet("POST", "/balance/rules/check"),
    a("PUT", "/balance/settings", Normal, "balance.settings", "change from when a node has too much work", "changed from when a node has too much work", &["limit#"]),
    a("PUT", "/balance/way", Normal, "balance.way", "change whether machines move between nodes by themselves", "changed whether machines move between nodes by themselves", &["itself#", "from#", "to#", "protected#", "pause#"]),
    a("POST", "/balance/dismiss", Normal, "balance.dismiss", "put away the advice to move a machine", "put away the advice to move a machine", &[]),
    a("POST", "/balance/restore", Normal, "balance.restore", "bring back the advice to move machines", "brought back the advice to move machines", &[]),
    quiet("POST", "/advice/what-if"),
    quiet("POST", "/advice/refresh"),
    a("POST", "/advice/{key}/dismiss", Normal, "advice.dismiss", "put away the advice {key}", "put away the advice {key}", &[]),
    a("DELETE", "/advice/{key}/dismiss", Normal, "advice.restore", "bring back the advice {key}", "brought back the advice {key}", &[]),
    a("PUT", "/advice/settings", Normal, "advice.settings", "change the prices and groups of the costs", "changed the prices and groups of the costs", &["weekly#"]),
    a("POST", "/vms", Normal, "vm.create", "create machine {settings.name}", "created machine {new} {settings.name}", &["id", "settings.name", "settings.cores", "settings.memory_mib", "settings.iso", "disks.*.size_gib", "disks.*.location", "android.shape", "android.arm"]),
    a("PUT", "/vms/{id}", Normal, "vm.update", "configure machine {vm}", "configured machine {vm}", SETTINGS),
    a("DELETE", "/vms/{id}", Strict, "vm.delete", "delete machine {vm}", "deleted machine {vm}", &[]),
    a("POST", "/vms/{id}/power/start", Normal, "vm.start", "start machine {vm}", "started machine {vm}", &[]),
    a("POST", "/vms/{id}/power/start-menu", Normal, "vm.start_menu", "start machine {vm} in its boot menu", "started machine {vm} in its boot menu", &[]),
    a("POST", "/vms/{id}/power/start-without-devices", Normal, "vm.start_without_devices", "start machine {vm} without the devices that are missing", "started machine {vm} without the devices that were missing", &[]),
    a("POST", "/vms/{id}/power/stop", Normal, "vm.stop", "force machine {vm} to stop", "forced machine {vm} to stop", &[]),
    a("POST", "/vms/{id}/power/shutdown", Normal, "vm.shutdown", "shut down machine {vm}", "shut down machine {vm}", &[]),
    a("POST", "/vms/{id}/power/reset", Normal, "vm.reset", "reset machine {vm}", "reset machine {vm}", &[]),
    a("POST", "/vms/{id}/power/pause", Normal, "vm.pause", "pause machine {vm}", "paused machine {vm}", &[]),
    a("POST", "/vms/{id}/power/suspend", Normal, "vm.suspend", "suspend machine {vm}", "suspended machine {vm}", &[]),
    a("DELETE", "/vms/{id}/memory", Strict, "vm.forget_memory", "forget the memory of suspended machine {vm}", "forgot the memory of suspended machine {vm}", &[]),
    a("POST", "/vms/{id}/power/resume", Normal, "vm.resume", "resume machine {vm}", "resumed machine {vm}", &[]),
    a("POST", "/vms/{id}/power/{action}", Normal, "vm.power", "send “{action}” to machine {vm}", "sent “{action}” to machine {vm}", &[]),
    a("POST", "/vms/{id}/clone", Normal, "vm.clone", "copy machine {vm} to {name}", "copied machine {vm} to {new} {name}", &["id", "name", "linked", "locations"]),
    a("PUT", "/vms/{id}/folders", Strict, "vm.folders", "change the folders of the node that machine {vm} sees", "changed the folders of the node that machine {vm} sees", &["folders.*.name", "folders.*.write"]),
    a("POST", "/vms/{id}/export", Normal, "vm.export", "export machine {vm}", "exported machine {vm} as {format}", &["format", "disk", "uncompressed"]),
    a("POST", "/vms/{id}/export/cancel", Normal, "vm.export_cancel", "cancel the export of machine {vm}", "cancelled the export of machine {vm}", &[]),
    a("GET", "/vms/{id}/export/file", Watched, "vm.export_file", "", "downloaded the disks of machine {vm}", &[]),
    a("POST", "/vms/{id}/copies", Normal, "vm.copy_running", "copy machine {vm} as it is now to {name}", "copied machine {vm} as it was to {new} ({name})", &["name", "count", "start", "separate", "locations"]),
    a("POST", "/vms/{id}/copies/separate", Normal, "vm.separate_copies", "separate the copies of machine {vm}", "began to separate the copies of machine {vm}", &[]),
    a("POST", "/vms/{id}/separate", Normal, "vm.separate", "separate machine {vm} from the one that it was copied from", "began to separate machine {vm} from the one that it was copied from", &[]),
    a("POST", "/vms/{id}/clone/cancel", Normal, "vm.clone_cancel", "cancel the copy of machine {vm}", "cancelled the copy of machine {vm}", &[]),
    a("POST", "/vms/{id}/migrate", Strict, "vm.migrate", "move machine {vm} to {to}", "moved machine {vm} to {to}", &["node", "location", "limit_mib", "lose"]),
    quiet("POST", "/vms/{id}/migrate/check"),
    a("POST", "/vms/{id}/migrate/cancel", Normal, "vm.migrate_cancel", "cancel the migration of machine {vm}", "cancelled the migration of machine {vm}", &[]),
    a("POST", "/vms/{id}/migrate/pause", Normal, "vm.migrate_pause", "accept a longer pause in the migration of machine {vm}", "accepted a longer pause in the migration of machine {vm}", &["pause_ms"]),
    a("POST", "/moves/{id}/decide", Strict, "vm.migrate_decide", "settle the migration {id} by hand", "settled the migration {id} by hand", &["here"]),
    a("POST", "/https/renew", Normal, "https.renew", "ask for an HTTPS certificate", "asked for an HTTPS certificate", &[]),
    a("POST", "/nodes", Strict, "node.pair", "pair this node with {name}", "paired this node with {name}", &["name", "fingerprint", "address"]),
    a("PUT", "/nodes/listen", Strict, "node.listen", "let paired nodes reach this one at port {port}", "let paired nodes reach this one at port {port}", &["port"]),
    a("DELETE", "/nodes/listen", Strict, "node.unlisten", "stop letting other nodes reach this one", "stopped letting other nodes reach this one", &[]),
    a("DELETE", "/nodes/{fingerprint}", Strict, "node.unpair", "unpair node {name}", "unpaired node {name}", &[]),
    a("PUT", "/nodes/{fingerprint}/manage", Strict, "node.manage", "change what node {name} may do here", "changed what node {name} may do here to {role}", &["role"]),
    a("PUT", "/vms/{id}/template", Normal, "vm.template", "change whether machine {vm} is a template", "changed whether machine {vm} is a template", &["active"]),
    a("PUT", "/vms/{id}/guest", Normal, "vm.guest", "change the initial configuration of machine {vm}", "changed the initial configuration of machine {vm}", &[]),
    a("POST", "/vms/{id}/trim", Normal, "vm.trim", "release the unused space of machine {vm}", "released the unused space of machine {vm}", &[]),
    a("PUT", "/vms/{id}/security", Strict, "vm.security", "change Secure Boot and TPM of machine {vm}", "changed Secure Boot and TPM of machine {vm}", &["secure_boot", "tpm", "certificates_2023"]),
    a("PUT", "/imports/{name}", Normal, "image.upload", "upload the image {name}", "uploaded the image {name}", &[]),
    a("POST", "/arm/linux", Normal, "vm.linux_arm", "create machine {name} with Linux for ARM", "created machine {new} {name} with Linux for ARM", &["id", "name", "system", "programs", "cores", "memory_mib", "disk_gib", "location"]),
    a("POST", "/imports/{name}", Normal, "image.import", "import the image {name}", "imported the image {name} as machine {new}", &["id", "cores", "memory_mib", "location", "missing_as_zeros"]),
    // The rest is noted once checked: the password may have been written in another place.
    a("POST", "/origins", Strict, "origin.connect", "connect to another platform", "connected to another platform", &["kind"]),
    a("DELETE", "/origins/{origin}", Strict, "origin.disconnect", "disconnect from another platform", "disconnected from another platform", &[]),
    a("POST", "/origins/{origin}/machines/{machine}", Strict, "origin.bring", "bring the machine {machine} from another platform", "brought the machine {machine} from another platform as machine {new}", &["id", "name", "images", "locations", "networks.*.card", "networks.*.mode", "networks.*.network", "networks.*.keep_address", "networks.*.any_address", "networks.*.dhcp_server", "start"]),
    a("POST", "/vms/{id}/arriving/session", Strict, "origin.reopen", "sign in again where the disks of machine {vm} are", "signed in again where the disks of machine {vm} are", &[]),
    a("POST", "/origins/{origin}/machines/{machine}/cancel", Normal, "origin.cancel", "stop bringing the machine {machine}", "stopped bringing the machine {machine}", &[]),
    a("DELETE", "/imports/{name}", Strict, "image.delete", "delete the image {name}", "deleted the image {name}", &[]),
    a("POST", "/imports/{name}/cancel", Normal, "image.cancel", "cancel the import of {name}", "cancelled the import of {name}", &[]),
    a("POST", "/vms/{id}/devices", Normal, "device.give", "give {device} to machine {vm}", "gave {device} to machine {vm}", &["device", "optional"]),
    a("PUT", "/vms/{id}/devices/{slot}", Normal, "device.change", "change whether machine {vm} starts without its device {slot}", "changed whether machine {vm} starts without its device {slot}", &["optional"]),
    a("DELETE", "/vms/{id}/devices/{slot}", Strict, "device.take", "take device {slot} away from machine {vm}", "took device {slot} away from machine {vm}", &[]),
    a("POST", "/vms/{id}/disks", Normal, "disk.add", "add a disk to machine {vm}", "added a disk of {size_gib} GiB to machine {vm}", &["size_gib", "bus", "location"]),
    a("POST", "/vms/{id}/repair", Normal, "disk.repair", "check and repair the disks of machine {vm}", "checked and repaired the disks of machine {vm}", &["location", "unchecked"]),
    a("POST", "/vms/{id}/disks/{index}/resize", Normal, "disk.resize", "grow disk {index} of machine {vm}", "grew disk {index} of machine {vm} to {size_gib} GiB", &["size_gib"]),
    a("POST", "/vms/{id}/encrypt", Normal, "disk.encrypt", "encrypt the disks of machine {vm}", "encrypted the disks of machine {vm}", &[]),
    a("POST", "/vms/{id}/disks/{index}/move", Normal, "disk.move", "move disk {index} of machine {vm} to another location", "moved disk {index} of machine {vm} to another location", &["location"]),
    a("POST", "/vms/{id}/disks/{index}/bus", Normal, "disk.bus", "change the kind of disk {index} of machine {vm}", "changed disk {index} of machine {vm} to {bus}", &["bus"]),
    a("POST", "/vms/{id}/disks/{index}/detach", Normal, "disk.detach", "detach disk {index} of machine {vm}", "detached disk {index} of machine {vm}", &["sure"]),
    a("POST", "/vms/{id}/detached/{index}/attach", Normal, "disk.attach", "attach the detached disk {index} of machine {vm}", "attached the detached disk {index} of machine {vm}", &[]),
    a("DELETE", "/vms/{id}/detached/{index}", Strict, "disk.delete", "delete the detached disk {index} of machine {vm}", "deleted the detached disk {index} of machine {vm}", &[]),
    quiet("POST", "/vms/{id}/changes/check"),
    a("PUT", "/vms/{id}/disc", Normal, "vm.disc", "change the disc of machine {vm}", "changed the disc of machine {vm}", &["iso", "force"]),
    a("POST", "/vms/{id}/move/cancel", Normal, "disk.move_cancel", "cancel moving a disk of machine {vm}", "cancelled moving a disk of machine {vm}", &[]),
    a("POST", "/actions", Strict, "rule.create", "make the rule {name}", "made the rule {name}", &["name", "on.machines", "on.tag", "on.all", "when.kind", "when.act", "when.days", "when.from", "when.to", "when.at", "when.date", "when.event", "when.how", "zone", "cut_minutes", "then.what", "then.machine", "then.destination"]),
    a("PUT", "/actions/{rule}", Strict, "rule.change", "change the rule {name}", "changed the rule {name}", &["name", "on.machines", "on.tag", "on.all", "when.kind", "when.act", "when.days", "when.from", "when.to", "when.at", "when.date", "when.event", "when.how", "zone", "cut_minutes", "then.what", "then.machine", "then.destination"]),
    a("DELETE", "/actions/{rule}", Strict, "rule.delete", "delete the rule {rule}", "deleted the rule {rule}", &[]),
    a("POST", "/actions/{rule}/pause", Strict, "rule.pause", "pause the rule {rule} or go on with it", "paused the rule {rule} or went on with it", &["paused"]),
    a("POST", "/actions/{rule}/skip", Normal, "rule.skip", "leave out the next time of the rule {rule}", "changed whether the next time of the rule {rule} is left out", &["at#"]),
    a("POST", "/actions/{rule}/try", Normal, "rule.try", "send the test of the rule {rule}", "sent the test of the rule {rule}", &[]),
    a("PUT", "/alerts/destinations/{name}/everyone", Strict, "alert.destination_share", "say who may use {name} in their rules", "said who may use {name} in their rules", &["everyone"]),
    a("POST", "/actions/{rule}/dismiss", Normal, "rule.dismiss", "dismiss the notice of the rule {rule}", "dismissed the notice of the rule {rule}", &[]),
    quiet("POST", "/actions/preview"),
    a("PUT", "/catalogue/{offer}", Strict, "catalogue.change", "change the card {offer} of the catalogue", "changed the card {offer} of the catalogue", &["name", "template", "sizes.*.name", "sizes.*.cores", "sizes.*.memory_mib", "days", "zone"]),
    a("DELETE", "/catalogue/{offer}", Strict, "catalogue.delete", "take the card {offer} away from the catalogue", "took the card {offer} away from the catalogue", &[]),
    a("POST", "/requests", Strict, "request.create", "ask for the machine {name} in the project {project}", "asked for the machine {name} in the project {project}", &["offer", "project", "size", "name", "until", "why", "key?"]),
    a("POST", "/requests/longer", Strict, "request.longer", "ask to keep machine {vm} until {until}", "asked to keep machine {vm} until {until}", &["vm", "until", "why"]),
    quiet("POST", "/requests/price"),
    a("DELETE", "/requests/{request}", Normal, "request.withdraw", "take back the request {request}", "took back the request {request}", &[]),
    a("POST", "/requests/{request}/approve", Strict, "request.approve", "approve the request {request}", "approved the request {request} of {by} for {asked}", &["until"]),
    a("POST", "/requests/{request}/refuse", Strict, "request.refuse", "refuse the request {request}", "refused the request {request} of {by} for {asked}", &["why"]),
    a("POST", "/vms/{id}/snapshots", Normal, "snapshot.create", "create snapshot {name} of machine {vm}", "created snapshot {name} of machine {vm}", &["name"]),
    a("DELETE", "/vms/{id}/snapshots/{name}", Strict, "snapshot.delete", "delete snapshot {name} of machine {vm}", "deleted snapshot {name} of machine {vm}", &[]),
    a("PUT", "/snapshot-rule", Strict, "snapshot.rule", "change the automatic snapshots", "changed the automatic snapshots", &["every_hours", "keep"]),
    quiet("POST", "/snapshot-rule/preview"),
    a("PUT", "/vms/{id}/snapshot-rule", Strict, "snapshot.own_rule", "change the automatic snapshots of machine {vm}", "changed the automatic snapshots of machine {vm}", &["rule"]),
    quiet("POST", "/vms/{id}/snapshot-rule/preview"),
    a("POST", "/vms/{id}/snapshots/{name}/rollback", Strict, "snapshot.restore", "return machine {vm} to snapshot {name}", "returned machine {vm} to snapshot {name}", &[]),
    a("POST", "/vms/{id}/backups", Normal, "backup.create", "back up machine {vm}", "backed up machine {vm}", &[]),
    a("POST", "/vms/{id}/backups/cancel", Normal, "backup.cancel", "cancel the backup of machine {vm}", "cancelled the backup of machine {vm}", &[]),
    a("PUT", "/backups/policy", Strict, "backup.policy", "change the automatic backups", "changed the automatic backups", &["every_hours", "keep", "protect_days", "hours.from", "hours.until", "hours.missed"]),
    quiet("POST", "/backups/policy/preview"),
    quiet("POST", "/backups/hours/preview"),
    a("PUT", "/vms/{id}/backups/policy", Strict, "backup.own_rule", "change how long the backups of machine {vm} stay", "changed how long the backups of machine {vm} stay", &["rule"]),
    quiet("POST", "/vms/{id}/backups/policy/preview"),
    a("PUT", "/vms/{id}/replica", Strict, "replica.set", "copy machine {vm} to the other site, at most {max_lag_minutes} minutes behind", "set that machine {vm} is copied to the other site, at most {max_lag_minutes} minutes behind", &["max_lag_minutes"]),
    a("POST", "/vms/{id}/start-anyway", Strict, "vm.start_anyway", "start machine {vm} without asking the other site", "started machine {vm} without asking the other site", &[]),
    a("PUT", "/sites/{name}/key", Strict, "site.open", "open the copies of site {name}", "opened the copies of site {name}", &[]),
    a("DELETE", "/sites/{name}/key", Strict, "site.close", "close the copies of site {name}", "closed the copies of site {name}", &[]),
    a("POST", "/sites/{name}/machines/{identity}/give-back", Strict, "site.give_back", "give a machine back to site {name}", "gave a machine back to site {name}", &[]),
    a("PUT", "/plans/{name}", Strict, "plan.set", "change the plan {name}", "changed the plan {name}", &["site", "steps", "networks", "here"]),
    a("DELETE", "/plans/{name}", Strict, "plan.delete", "delete the plan {name}", "deleted the plan {name}", &[]),
    a("POST", "/plans/{name}/run", Strict, "plan.run", "carry out the plan {name} ({way})", "carried out the plan {name} ({way})", &["way", "other_is_off"]),
    a("POST", "/plans/{name}/cancel", Strict, "plan.cancel", "cancel the plan {name}", "cancelled the plan {name}", &[]),
    a("DELETE", "/vms/{id}/replica", Strict, "replica.stop", "stop copying machine {vm} to the other site", "stopped copying machine {vm} to the other site", &[]),
    a("PUT", "/backups/{backup}/protection", Strict, "backup.protect", "protect backup {backup} for {days} days", "protected backup {backup} for {days} days", &["days"]),
    a("GET", "/backups/{backup}/files", Watched, "backup.look", "", "looked inside backup {backup}", &[]),
    a("GET", "/backups/{backup}/files/{volume}", Watched, "backup.folder", "", "looked at the files of backup {backup}", &[]),
    a("GET", "/backups/{backup}/files/{volume}/{node}", Watched, "backup.file", "", "downloaded files of backup {backup}", &[]),
    a("GET", "/backups/{backup}/files/{volume}/zip", Watched, "backup.folder_zip", "", "downloaded folders of backup {backup}", &[]),
    a("POST", "/backups/{backup}/run", Normal, "backup.run", "start a machine from backup {backup}", "started machine {new} from backup {backup}", &["id", "new_address", "locations", "isolated"]),
    a("POST", "/vms/{id}/looks", Normal, "backup.compare", "look for signs of an attack in the backups of machine {vm}", "looked for signs of an attack in the backups of machine {vm}", &[]),
    a("POST", "/vms/{id}/looks/accept", Strict, "backup.accept", "let the rule delete backups of machine {vm} again", "let the rule delete backups of machine {vm} again", &[]),
    a("POST", "/vms/{id}/backups/claim", Strict, "backup.claim", "say that the backups of unknown origin are of machine {vm}", "said that the backups of unknown origin are of machine {vm}", &[]),
    a("POST", "/vms/{id}/connect", Strict, "vm.connect", "connect the isolated machine {vm} to its networks", "connected the isolated machine {vm} to its networks", &[]),
    a("POST", "/backups/{backup}/put-back", Strict, "backup.put_back", "restore backup {backup} over its machine", "restored backup {backup} over its machine", &["disks", "start"]),
    a("DELETE", "/vms/{id}/had", Strict, "vm.had_seen", "stop showing what the original of machine {vm} had", "stopped showing what the original of machine {vm} had", &[]),
    a("POST", "/vms/{id}/restored/keep", Strict, "vm.restored_keep", "keep machine {vm} as it was restored, and delete what it had", "kept machine {vm} as it was restored, and deleted what it had", &[]),
    a("POST", "/vms/{id}/restored/back", Strict, "vm.restored_back", "take machine {vm} back to before it was restored", "took machine {vm} back to before it was restored", &[]),
    a("DELETE", "/backups/{backup}/earlier", Strict, "backup.delete_earlier", "delete the backups of the deleted machine that backup {backup} is of", "deleted the backups of the deleted machine that backup {backup} was of", &[]),
    a("DELETE", "/backups/{backup}", Strict, "backup.delete", "delete backup {backup}", "deleted backup {backup}", &[]),
    a("POST", "/backups/{backup}/verify", Normal, "backup.verify", "verify backup {backup}", "verified backup {backup}", &[]),
    a("POST", "/backups/{backup}/restore", Normal, "backup.restore", "restore backup {backup}", "restored backup {backup} as machine {new}", &["id", "new_address", "locations"]),
    a("POST", "/backups/{backup}/trial", Normal, "backup.trial", "test backup {backup}", "tested backup {backup}", &[]),
    a("POST", "/backups/{backup}/trial/cancel", Normal, "backup.trial_cancel", "cancel the test of backup {backup}", "cancelled the test of backup {backup}", &[]),
    a("GET", "/backups/{backup}/trial/screen", Watched, "backup.trial_screen", "", "looked at the screen of the test of backup {backup}", &[]),
    a("PUT", "/backups/trials", Normal, "backup.trials", "change the automatic test restores", "changed the automatic test restores", &["every_days"]),
    a("POST", "/backups/previous", Normal, "backup.previous", "bring the backups of the previous repository", "brought the backups of the previous repository", &[]),
    a("DELETE", "/backups/previous", Normal, "backup.leave_previous", "leave the previous repository", "left the previous repository", &[]),
    a("POST", "/backups/copy", Normal, "copy.create", "copy the backups to the second repository", "copied the backups to the second repository", &[]),
    a("POST", "/backups/copy/cancel", Normal, "copy.cancel", "cancel the copies", "cancelled the copies", &[]),
    a("PUT", "/backups/copy/place", Strict, "copy.place", "choose where the backups are copied", "chose where the backups are copied", &["url", "bucket", "folder", "limit#", "limit_back#", "keep"]),
    a("DELETE", "/backups/copy/place", Strict, "copy.leave", "stop copying the backups far away", "stopped copying the backups far away", &[]),
    a("POST", "/backups/received", Strict, "received.add", "accept the backups of another server", "accepted the backups of another server", &["name", "deletes", "most_gib", "address", "port"]),
    a("DELETE", "/backups/received/{name}", Strict, "received.remove", "stop accepting the backups of key {name}", "stopped accepting the backups of key {name}", &[]),
    a("DELETE", "/backups/copy/{backup}", Strict, "copy.delete", "delete the second copy {backup}", "deleted the second copy {backup}", &[]),
    a("POST", "/backups/copy/{backup}/verify", Normal, "copy.verify", "verify the second copy {backup}", "verified the second copy {backup}", &[]),
    a("POST", "/backups/copy/{backup}/restore", Normal, "copy.restore", "restore the second copy {backup}", "restored the second copy {backup} as machine {new}", &["id", "new_address", "locations"]),
    a("POST", "/backups/key/{place}", Strict, "key.offer", "see a new recovery key for the backups ({place})", "saw a new recovery key for the backups ({place})", &["again"]),
    a("PUT", "/backups/key/{place}", Strict, "key.create", "create an encrypted repository ({place})", "created an encrypted repository ({place})", &["again"]),
    a("POST", "/encryption", Strict, "disks.begin", "choose how this node opens its encrypted disks", "chose how this node opens its encrypted disks ({opens.by})", &["opens.by"]),
    a("POST", "/encryption/open", Strict, "disks.open", "open the encrypted disks of this node", "opened the encrypted disks of this node", &[]),
    a("PUT", "/encryption/opening", Strict, "disks.change", "change how this node opens its encrypted disks", "changed how this node opens its encrypted disks ({by})", &["by"]),
    a("POST", "/encryption/recovery", Strict, "disks.offer", "see a new recovery key for the encrypted disks", "saw a new recovery key for the encrypted disks", &[]),
    a("PUT", "/encryption/recovery", Strict, "disks.renew", "change the recovery key of the encrypted disks", "changed the recovery key of the encrypted disks", &[]),
    a("POST", "/encryption/recovery/try", Strict, "disks.try", "try the recovery key of the encrypted disks", "tried the recovery key of the encrypted disks", &[]),
    a("POST", "/encryption/learn", Strict, "disks.learn", "open the disks that another node encrypted in {location}", "opened the disks that another node encrypted in {location}", &["location"]),
    a("GET", "/vms/{id}/screen", Watched, "console.view", "", "looked at the console of machine {vm}", &[]),
    a("GET", "/vms/{id}/console", Watched, "console.open", "", "opened the console of machine {vm}", &[]),
    a("GET", "/vms/{id}/serial", Watched, "console.text", "", "opened the text console of machine {vm}", &[]),
    a("POST", "/vms/{id}/input", Watched, "console.input", "", "used the keyboard or mouse of machine {vm}", &[]),
    a("POST", "/containers", Normal, "container.create", "create container {settings.name}", "created container {new} {settings.name}", &["settings.name", "settings.cpu", "settings.memory_mib", "settings.disk_gib", "settings.protocols", "settings.connection_limit#", "image", "tags"]),
    // Never the variables: some are secret.
    a("PUT", "/containers/{id}", Normal, "container.update", "configure container {vm}", "configured container {vm}", &["name", "cpu", "memory_mib", "disk_gib", "tasks", "networks.*.mode", "networks.*.network", "mounts.*.volume", "autostart?", "restart#", "protocols", "connection_limit#"]),
    a("PUT", "/containers/{id}/tags", Normal, "container.tags", "change the tags of container {vm}", "changed the tags of container {vm}", &["tags"]),
    a("DELETE", "/containers/{id}", Strict, "container.delete", "delete container {vm}", "deleted container {vm}", &[]),
    a("POST", "/containers/{id}/power/{action}", Normal, "container.power", "send “{action}” to container {vm}", "sent “{action}” to container {vm}", &[]),
    a("GET", "/containers/{id}/logs", Watched, "container.logs", "", "looked at the output of container {vm}", &[]),
    a("POST", "/containers/{id}/terminal", Normal, "container.terminal", "open a terminal in container {vm}", "opened a terminal in container {vm}", &[]),
    a("GET", "/containers/{id}/terminal/{term}", Watched, "container.terminal_view", "", "looked at a terminal of container {vm}", &[]),
    a("POST", "/containers/{id}/terminal/{term}", Watched, "container.terminal_input", "", "typed in a terminal of container {vm}", &[]),
    quiet("PUT", "/containers/{id}/terminal/{term}"),
    quiet("DELETE", "/containers/{id}/terminal/{term}"),
    a("POST", "/containers/{id}/snapshots", Normal, "container.snapshot", "create snapshot {name} of container {vm}", "created snapshot {name} of container {vm}", &["name"]),
    a("DELETE", "/containers/{id}/snapshots/{name}", Strict, "container.snapshot_delete", "delete snapshot {name} of container {vm}", "deleted snapshot {name} of container {vm}", &[]),
    a("POST", "/containers/{id}/snapshots/{name}/rollback", Strict, "container.snapshot_restore", "return container {vm} to snapshot {name}", "returned container {vm} to snapshot {name}", &[]),
    a("POST", "/containers/{id}/connect", Strict, "container.connect", "connect the restored container {vm} to its networks", "connected the restored container {vm} to its networks", &[]),
    a("POST", "/containers/{id}/copy", Normal, "container.copy", "copy container {vm} to {name}", "copied container {vm} to {new} {name}", &["name"]),
    a("POST", "/containers/{id}/backups", Normal, "container.backup", "back up container {vm}", "backed up container {vm}", &[]),
    a("POST", "/containers/{id}/backups/cancel", Normal, "container.backup_cancel", "cancel the backup of container {vm}", "cancelled the backup of container {vm}", &[]),
    // Not the name as it was typed, which could have a password. The task has the one that was understood.
    a("POST", "/containers/images", Normal, "container.image_download", "download a container image", "downloaded a container image", &["user?"]),
    a("POST", "/containers/images/cancel", Normal, "container.image_cancel", "cancel the download of a container image", "cancelled the download of a container image", &[]),
    a("DELETE", "/containers/images/{image}", Strict, "container.image_delete", "delete the container image {image}", "deleted the container image {image}", &[]),
    a("POST", "/containers/volumes", Normal, "container.volume_create", "create the volume {name}", "created the volume {name}", &["name", "size_gib", "tags"]),
    a("DELETE", "/containers/volumes/{name}", Strict, "container.volume_delete", "delete the volume {name}", "deleted the volume {name}", &[]),
    a("POST", "/containers/volumes/{name}/resize", Normal, "container.volume_grow", "grow the volume {name}", "grew the volume {name} to {size_gib} GiB", &["size_gib"]),
    a("PUT", "/containers/volumes/{name}/tags", Normal, "container.volume_tags", "change the tags of the volume {name}", "changed the tags of the volume {name}", &["tags"]),
    // The address may have a key in it: only the server is noted, once it is accepted.
    a("POST", "/downloads", Normal, "image.download", "download the image {name}", "downloaded the image {name}", &["name", "unchecked"]),
    quiet("POST", "/downloads/look"),
    quiet("POST", "/imports/look"),
    quiet("POST", "/origins/{origin}/room"),
    a("PUT", "/downloads/inside", Strict, "image.inside", "change the places inside from which images may be downloaded", "changed the places inside from which images may be downloaded", &["places"]),
    a("POST", "/downloads/{name}/resume", Normal, "image.resume", "go on with the download of {name}", "went on with the download of {name}", &[]),
    a("DELETE", "/downloads/{name}", Strict, "image.forget", "remove {name} from the downloads", "removed {name} from the downloads", &[]),
    a("PUT", "/isos/{name}", Normal, "iso.upload", "upload the ISO {name}", "uploaded the ISO {name}", &[]),
    a("DELETE", "/isos/{name}", Strict, "iso.delete", "delete the ISO {name}", "deleted the ISO {name}", &[]),
    a("PUT", "/setup/definition", Strict, "setup.define", "change how the node should be", "changed how the node should be", &["ntp", "dns", "ksm"]),
    a("PUT", "/setup/kept/{point}", Strict, "setup.keep", "keep {point} as it is", "kept {point} as it is", &[]),
    a("DELETE", "/setup/kept/{point}", Strict, "setup.unkeep", "stop keeping {point} as it is", "stopped keeping {point} as it is", &[]),
    quiet("POST", "/setup/show"),
    a("POST", "/setup/make", Strict, "setup.make", "change the system of the node ({points}) {zone}", "changed the system of the node ({points}) {zone}", &["thing=time|names|ssh|updates|kernel|services|users|firewall|way", "points", "zone"]),
    a("POST", "/setup/confirm", Strict, "setup.confirm", "confirm a change of the system of the node", "confirmed a change of the system of the node", &[]),
    a("POST", "/setup/drop", Strict, "setup.drop", "undo a change of the system of the node that waited", "undid a change of the system of the node that waited", &[]),
    quiet("POST", "/setup/back/show"),
    a("POST", "/setup/back", Strict, "setup.back", "put back what Oxhive changed in the system of the node ({thing})", "put back what Oxhive had changed in the system of the node ({thing})", &["thing=time|names|ssh|updates|kernel|services|users|firewall|way"]),
    a("POST", "/setup/power", Strict, "node.power", "tell the node to go: {how}", "told the node to go: {how}", &["how=restart|off", "anyway#"]),
    a("POST", "/setup/parts", Strict, "node.part", "turn {to} the {part} of the node", "turned {to} the {part} of the node", &["part=networks|containers", "to=on|off"]),
    a("POST", "/drives/mirror/put", Strict, "mirror.put", "erase drive {id} and put it in the mirror of the system", "put drive {id} in the mirror of the system", &["id", "old"]),
    a("POST", "/drives/mirror/out", Strict, "mirror.out", "stop using drive {id} of the mirror of the system", "stopped using drive {id} of the mirror of the system", &["id"]),
    a("POST", "/drives/mirror/check", Normal, "mirror.check", "compare the drives of the system", "asked to compare the drives of the system, or to leave it", &["on#"]),
    a("POST", "/drives/mirror/even", Strict, "mirror.even", "make the drives of the system the same", "made the drives of the system the same", &[]),
    a("POST", "/drives/mirror/pace", Normal, "mirror.pace", "change how fast the mirror of the system works", "changed how fast the mirror of the system works", &["fast#"]),
    quiet("POST", "/drives/mirror/blink"),
    a("PUT", "/ups/watch", Strict, "ups.change", "change the UPS of the node", "changed the UPS of the node", &["watch.host", "watch.port", "watch.name", "watch.minutes", "watch.off"]),
    a("DELETE", "/ups", Strict, "ups.remove", "stop using the UPS of the node", "stopped using the UPS of the node", &[]),
    a("PUT", "/updates/package", Normal, "update.upload", "upload a version of Oxhive", "uploaded version {version} of Oxhive", &[]),
    a("DELETE", "/updates/package", Strict, "update.drop", "discard the version that was uploaded", "discarded the version that was uploaded", &[]),
    a("POST", "/updates/start", Strict, "update.start", "update this node to version {version}", "began to update this node to version {version}", &["version", "no_return"]),
    a("POST", "/updates/back", Strict, "update.back", "return this node to version {version}", "began to return this node to version {version}", &["version"]),
    a("POST", "/updates/nodes", Strict, "update.nodes", "update several nodes to version {version}", "began to update several nodes to version {version}", &["version", "nodes", "maintenance"]),
    a("DELETE", "/updates/nodes", Normal, "update.nodes_stop", "stop updating the nodes that are left", "asked to stop updating the nodes that are left", &[]),
    a("GET", "/logs/report", Normal, "log.report", "make a report with the logs", "made a report with the logs", &[]),
    a("PUT", "/audit/away", Strict, "audit.away", "send the audit log to {host}", "sent the audit log to {host} from then on", &["host", "port", "ca?"]),
    a("DELETE", "/audit/away", Strict, "audit.here", "stop sending the audit log to another computer", "stopped sending the audit log to another computer", &[]),
    a("GET", "/audit/export", Normal, "audit.export", "export the audit log", "exported the audit log", &[]),
];

/// Reads that show nothing worth a record. A new one goes here only after thinking about it.
pub const READS: &[&str] = &[
    "/audit/away", "/cluster/nodes/{id}/removal", "/balance", "/processors", "/me", "/account/passkeys", "/account/devices", "/vpn", "/account/tokens", "/account/sign-ins", "/users", "/sign-in", "/access", "/projects", "/actions", "/catalogue", "/requests", "/vms/{id}/actions", "/node", "/history", "/metrics", "/networks/captures", "/node/metrics", "/vms/{id}/metrics", "/openapi.json", "/cluster", "/cluster/vote", "/ha", "/networks", "/networks/shared", "/networks/drawing", "/networks/past", "/networks/seen", "/networks/talks", "/networks/services", "/modules", "/drives", "/drives/mirror", "/devices", "/encryption", "/setup", "/setup/power", "/setup/parts", "/ups", "/logs", "/updates", "/https", "/alerts", "/advice", "/advice/costs", "/advice/report", "/vms", "/vms/{id}", "/vms/{id}/folders", "/vms/{id}/export", "/nodes", "/networks/map", "/networks/map/machines",
    "/vms/{id}/links", "/vms/{id}/looks", "/imports", "/origins/{origin}", "/origins/{origin}/machines/{machine}", "/vms/{id}/snapshots", "/snapshot-rule", "/vms/{id}/snapshot-rule", "/vms/{id}/memory", "/backups", "/backups/{backup}/earlier", "/backups/copy", "/backups/received", "/sites", "/isos", "/systems", "/isos/{name}/upload", "/imports/{name}/upload", "/downloads", "/tasks", "/tasks/{id}", "/audit", "/audit/verify", "/oidc", "/directory", "/storage", "/shares", "/storage/pools", "/storage/replicated", "/storage/replicated/{name}/disks/{volume}/aside", "/fleet",
    "/containers", "/containers/status", "/containers/images", "/containers/systems", "/containers/volumes", "/containers/{id}", "/containers/{id}/metrics",
];

/// Whatever is asked of another node. It is told by the line above of what is asked, and that node
/// has its own record of it: this one says who asked from here.
pub const ELSEWHERE: &str = "/at/{node}/{*path}";
pub const ASK: &str = "node.ask";
/// A task that nobody asked for.
pub const TASK: &str = "system.task";
/// The end of a protected machine that this node could no longer be sure of having alone.
pub const DEADLINE: &str = "ha.deadline";
pub const TAKEN: &str = "ha.taken";
/// What another node of the cluster had accepted.
pub const TAGS_CAME: &str = "vm.tags_came";
/// What the cluster knew of a machine that this node started was no use, or was not what there was.
pub const ACCESS_LOST: &str = "ha.access_lost";
/// The groups of the networks that it was in, as the cluster knew them.
pub const GROUPS_CAME: &str = "ha.groups_came";
pub const COPY_CHANGED: &str = "ha.copy_changed";
/// Access taken off while the cluster could not be told: on the node that did it, and on the one that has the machine.
pub const OFF_SAID: &str = "ha.off_said";
pub const OFF_HEARD: &str = "ha.off_heard";
/// Something refused that has no line of its own above.
pub const REFUSED: &str = "request";
pub const LOGIN: &str = "session.login";
pub const COMPANY_CODE: &str = "session.company_code";
pub const COMPANY_LINK: &str = "account.company_link";
pub const BY_RULE: &str = "user.create_by_rule";
pub const ACCESS_BY_RULE: &str = "user.access_by_rule";
pub const FORGET: &str = "vm.forget_access";
pub const LEFT: &str = "vm.left_groups";
pub const TIDIED: &str = "network.share_left_groups";

/// What does not come from a route.
const OTHERS: &[(&str, &str, &str)] = &[
    (LOGIN, "log in {by}", "logged in {by}"),
    ("console.clipboard", "", "copied {bytes} bytes of text through the console of machine {vm} to {to}"),
    ("console.taken", "", "took the file {name} out of machine {vm} through its console"),
    ("console.file", "", "sent the file {name}, {bytes} bytes, to machine {vm} through its console"),
    ("console.give", "", "gave the keyboard of machine {vm} to whoever asked for it"),
    ("session.code", "", "gave the right password and was asked for the code"),
    (COMPANY_CODE, "", "was recognised by the company account and was asked for the code"),
    (COMPANY_LINK, "link their user to a company account", "linked their user to a company account"),
    (BY_RULE, "create user {name} for a company account", "created user {name} as {access.role} for a company account"),
    (ACCESS_BY_RULE, "change the access of user {name} by the groups of the company account", "changed the access of user {name} by the groups of the company account"),
    (FORGET, "withdraw the access given to machine {vm}", "withdrew the access given to machine {vm}, because its number can be used again"),
    (LEFT, "", "took machine {vm} out of these groups of the firewall, because it is not on this node any more: {groups}"),
    (TIDIED, "", "took these cards out of the groups of the network between nodes {name}, because no machine has them any more: {cards}. The groups: {groups}"),
    (REFUSED, "ask for {route}", "asked for {route}"),
    (ASK, "ask node {at} for something", "asked node {at} for something"),
    (TASK, "do “{task}” {vm}", "did “{task}” {vm}"),
    ("rule.start", "start machine {vm} by the rule {rule} of {owner}", "started machine {vm} by the rule {rule} of {owner}"),
    ("rule.stop", "shut down machine {vm} by the rule {rule} of {owner}", "shut down machine {vm} by the rule {rule} of {owner}"),
    ("rule.restart", "restart machine {vm} by the rule {rule} of {owner}", "restarted machine {vm} by the rule {rule} of {owner}"),
    ("rule.snapshot", "take the snapshot {name} of machine {vm} by the rule {rule} of {owner}", "took the snapshot {name} of machine {vm} by the rule {rule} of {owner}"),
    ("rule.tell", "tell {to} what the rule {rule} of {owner} says", "told {to} what the rule {rule} of {owner} says"),
    ("rule.halt", "", "paused the rule {rule} of {owner}: {why}"),
    ("rule.left", "do with machine {vm} what the rule {rule} of {owner} says: {why}", "left machine {vm} as it was: {why}"),
    ("rule.missed", "do what the rule {rule} of {owner} says: {why}", "left the rule {rule} without doing: {why}"),
    (DEADLINE, "", "ended machine {vm}: this node could no longer be sure that no other one would start it"),
    (TAKEN, "", "removed the old description of machine {vm}, which runs on {by} now"),
    (TAGS_CAME, "", "kept the access that the tags of machine {vm}, which came from {by}, had there: {tags}"),
    (ACCESS_LOST, "", "started machine {vm} of {by} without the access that its tags gave there, {tags}, because {why}: somebody has to accept them here"),
    (GROUPS_CAME, "", "looked for the groups of the networks where machine {vm} was on {by}: {said}"),
    (COPY_CHANGED, "", "started machine {vm} with a configuration that is not the one that {by} told the cluster: somebody changed it in the shared location, {by} wrote it while it was cut off, or {by} could not write there its last changes"),
    (OFF_SAID, "", "told the cluster what was taken off of machine {vm} here while this node was cut off: {what}"),
    (OFF_HEARD, "", "took off of machine {vm} what had been taken off on {by} while it was cut off: {what}"),
    ("cli.passwd", "change the password of {name}", "changed the password of {name}"),
    ("server.start", "", "started, version {version}"),
    ("server.stop", "", "stopped"),
    ("node.battery", "switch the node off, because the current went: {why}", "told the node to go off, because the current went: {why}"),
    ("audit.prune", "", "deleted the oldest part of this log, up to record {until}, to make room"),
    ("audit.gap", "", "could not record {count} things before this"),
    ("audit.omitted", "", "left out {count} more like the previous ones, from {origin}"),
    ("audit.damaged", "", "found that this log had been changed or cut"),
];

/// Tasks of the system, by the name they have in the list of tasks.
const TASKS: &[(&str, &str, &str)] = &[
    ("automatic start", "start machine {vm} automatically", "started machine {vm} automatically"),
    ("automatic backup", "back up machine {vm} automatically", "backed up machine {vm} automatically"),
    ("check backup", "check the last backup of machine {vm}", "checked the last backup of machine {vm}"),
    ("automatic test restore", "test the backup of machine {vm}", "tested the backup of machine {vm}"),
    ("copy backups to the second repository", "copy the backups to the second repository", "copied the backups to the second repository"),
    ("go on with a plan that was cut", "go on with a plan that was cut", "went on with a plan that was cut"),
    ("receive machine", "receive machine {vm} from another node", "received machine {vm} from another node"),
    ("start by high availability", "start machine {vm}", "started machine {vm}"),
    ("stop by high availability", "stop machine {vm}", "stopped machine {vm}"),
    ("shut down by high availability", "shut down machine {vm}", "asked machine {vm} to shut down"),
    ("move by high availability", "move machine {vm} to another node", "moved machine {vm} to another node"),
    // As earlier versions called it.
    ("move for maintenance", "move machine {vm} to empty this node", "moved machine {vm} to empty this node"),
    ("shut down with the node", "shut down machine {vm} with the node", "shut down machine {vm} with the node"),
    ("settle migration", "finish the migration of machine {vm}", "finished the migration of machine {vm}"),
];

pub fn find(method: &str, path: &str, action: Option<&str>) -> Option<&'static Action> {
    let of = |p: &str| ACTIONS.iter().find(|a| a.method == method && a.path == p);
    action.and_then(|v| of(&path.replace("{action}", v))).or_else(|| of(path))
}

/// Every id with what it means, to choose from.
pub fn all() -> impl Iterator<Item = (&'static str, &'static str)> {
    let routes = ACTIONS.iter().filter(|a| a.class != Quiet).map(|a| (a.id, a.done));
    routes.chain(OTHERS.iter().map(|(id, _, done)| (*id, *done)))
}

fn show(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        Value::Array(l) => l.iter().map(show).collect::<Vec<_>>().join(", "),
        v => v.to_string(),
    }
}

fn fill(text: &str, e: &Entry) -> String {
    let mut out = String::new();
    for (i, part) in text.split(['{', '}']).enumerate() {
        match part {
            text if i % 2 == 0 => out += text,
            "vm" => out += &e.vm.as_ref().map(|m| format!("{} {}", m.id, m.name.as_deref().unwrap_or_default())).unwrap_or_default(),
            key => out += &e.fields.get(key).map(show).unwrap_or_default(),
        }
    }
    // What is not known leaves a gap.
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

impl Entry {
    /// "ana deleted machine 102 web-01".
    pub fn text(&self) -> String {
        let who = self.actor.as_ref().map_or("Somebody".into(), |a| a.label());
        if let Some(there) = self.elsewhere(&who) {
            return there;
        }
        let route = ACTIONS.iter().find(|a| a.id == self.action).map(|a| (a.todo, a.done));
        let other = || OTHERS.iter().find(|o| o.0 == self.action).map(|o| (o.1, o.2));
        let task = || TASKS.iter().find(|t| self.action == TASK && self.fields.get("task").is_some_and(|v| v == t.0)).map(|t| (t.1, t.2));
        // Of another version of Oxhive.
        let (todo, done) = task().or(route).or_else(other).unwrap_or(("", ""));
        if done.is_empty() {
            return format!("{who}: {}", clean(&self.action));
        }
        let (todo, done) = (fill(todo, self), fill(done, self));
        match self.result {
            _ if todo.is_empty() => format!("{who} {done}"),
            "ok" => format!("{who} {done}"),
            "refused" => format!("{who} was not allowed to {todo}"),
            "failed" => format!("{who} could not {todo}"),
            "running" => format!("{who} asked to {todo}"),
            _ => format!("{who} asked to {todo}, and it is not known how it ended"),
        }
    }

    /// "ana asked node madrid to delete machine 102 web-01".
    fn elsewhere(&self, who: &str) -> Option<String> {
        let field = |k: &str| self.fields.get(k).and_then(Value::as_str);
        let asked = ACTIONS.iter().find(|a| self.action == ASK && Some(a.id) == field("asked"))?;
        // Its number is of that node: it is not in `vm`, which is about the machines of this one.
        let id = self.fields.get("machine").and_then(Value::as_u64);
        let there = Self { vm: id.map(|id| Machine { id: id as u32, name: field("machine_name").map(Into::into) }), ..self.clone() };
        let (todo, done, node) = (fill(asked.todo, &there), fill(asked.done, &there), field("at")?);
        Some(match self.result {
            _ if todo.is_empty() => format!("{who} {done} on node {node}"),
            "ok" | "running" => format!("{who} asked node {node} to {todo}"),
            "refused" => format!("{who} was not allowed to {todo} on node {node}"),
            "failed" => format!("{who} could not {todo} on node {node}"),
            _ => format!("{who} asked node {node} to {todo}, and it is not known how it ended"),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::users_api::RULES;

    #[test]
    fn every_route_is_in_the_catalogue() {
        let known = |m: &str, p: &str| ACTIONS.iter().any(|a| a.method == m && a.path == p) || m == "GET" && READS.contains(&p);
        for (method, path, _) in RULES {
            assert!(known(method, path) || *path == ELSEWHERE, "{method} {path} has no line in ACTIONS or, if it changes nothing and shows nothing delicate, in READS");
        }
        for a in ACTIONS {
            let rule = if a.path.contains("/power/") { "/vms/{id}/power/{action}" } else { a.path };
            assert!(RULES.iter().any(|(m, p, _)| *m == a.method && *p == rule), "{} {} does not exist", a.method, a.path);
            assert_eq!(a.class == Quiet, a.id.is_empty(), "{}", a.path);
            assert!(a.class == Quiet || !a.done.is_empty() && (a.class == Watched || !a.todo.is_empty()), "{}", a.path);
        }
        for p in READS {
            assert!(RULES.iter().any(|(m, r, _)| *m == "GET" && r == p), "GET {p} does not exist");
        }
        let mut ids: Vec<_> = all().map(|a| a.0).collect();
        ids.sort();
        let count = ids.len();
        ids.dedup();
        assert_eq!(ids.len(), count, "an id is repeated");
    }

    #[test]
    fn a_list_is_read_as_a_person_writes_it() {
        assert_eq!(show(&serde_json::json!(["db", "web", 7])), "db, web, 7");
        assert_eq!(show(&serde_json::json!([])), "");
    }

    /// Only what cannot be undone or gives power to somebody stops when there is no record.
    #[test]
    fn what_destroys_or_gives_access_is_strict() {
        for a in ACTIONS.iter().filter(|a| a.method == "DELETE" || a.path.starts_with("/users") || a.path.starts_with("/access/") && a.class != Quiet || ["/oidc", "/directory"].contains(&a.path) || a.path.starts_with("/storage") || a.path.starts_with("/nodes")) {
            // Stopping an update halfway has to be possible with a full disk too.
            // The one of the terminal closes a window, and what runs in the container goes on. A request is of whoever made it, before anything is made. A move that is cancelled leaves the machine where it is.
            let harmless = ["/alerts/silences/{id}", "/backups/previous", "/advice/{key}/dismiss", "/updates/nodes", "/containers/{id}/terminal/{term}", "/requests/{request}", "/ha/machines/{id}/move"].contains(&a.path);
            assert_eq!(a.class == Strict, !harmless, "{} {}", a.method, a.path);
        }
    }

    #[test]
    fn nothing_secret_is_asked_of_a_body() {
        for f in ACTIONS.iter().filter(|a| a.id.starts_with("ha.")).flat_map(|a| a.body) {
            assert!(f.ends_with('#'), "{f} would keep any text");
        }
        for f in ACTIONS.iter().flat_map(|a| a.body).filter(|f| !f.ends_with('?')).map(|f| f.split('=').next().unwrap()) {
            for word in ["password", "code", "recovery", "guest", "key", "secret", "reason", "user", "intent"] {
                assert!(!f.split('.').any(|p| p.contains(word)), "{f}");
            }
        }
    }
}
