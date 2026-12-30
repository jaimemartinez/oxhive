//! What somebody may do and over what: roles of one's own, groups of people, and what is given over
//! machines, tags, networks and storage locations. The design is in `docs/ACCESS.md`.
//!
//! Here there are no routes and no files. `Rights` is everything somebody has at one moment, and
//! `Rights::find` the only place where it is decided: `authorize`, the handlers, the page that
//! explains it and the preview of a change all ask it.

use crate::error::{Error, Result};
use crate::model::{is_safe_name, is_tag};
use crate::projects::ProjectLimits;
use crate::users::{Access, Role::{self, *}, Users};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

mod preview;
pub use preview::preview;

const MAX_NAMES: usize = 200;
const MAX_GRANTS: usize = 100;

// ---- Permissions ----

/// One thing that a role may include.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Permission {
    VmView,
    VmConsole,
    VmReach,
    VmTerminal,
    VmPower,
    VmSnapshot,
    VmBackup,
    VmConfigure,
    VmDelete,
    VmDeleteBackups,
    VmFiles,
    VmPutBack,
    VmReplicate,
    VmStartAnyway,
    VmClone,
    VmExport,
    VmAsk,
    VmApprove,
    VmMigrate,
    VmPriority,
    FolderShare,
    VmCreate,
    VmRestore,
    NetworkUse,
    StorageUse,
    DevicesUse,
    NodeView,
    AlertsHandle,
    BackupsCopy,
    BackupsManage,
    ImagesManage,
    StorageManage,
    NetworksManage,
    AvailabilityManage,
    TrafficCapture,
    TrafficHistory,
    LogsView,
    AuditView,
}
use Permission::*;

/// Those of the first format of `access.json`. **It never grows**: a version that does not know one of a role does not
/// read the file, and then nobody has their groups. All the others go by themselves to the file beside it.
const FIRST: [Permission; 31] = [
    VmView, VmConsole, VmReach, VmTerminal, VmPower, VmSnapshot, VmBackup, VmConfigure, VmDelete, VmDeleteBackups, VmFiles, VmPutBack, VmReplicate,
    VmStartAnyway, VmClone, VmMigrate, VmPriority, VmCreate, VmRestore, NetworkUse, StorageUse, NodeView, AlertsHandle, BackupsCopy, BackupsManage,
    ImagesManage, StorageManage, NetworksManage, AvailabilityManage, LogsView, AuditView,
];

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Of {
    /// Given over machines or tags, or over everything.
    Machine,
    /// Only counts over everything.
    Node,
    Network,
    Location,
}

pub struct About {
    pub permission: Permission,
    pub of: Of,
    /// The first of the built-in roles that has it.
    pub least: Role,
    pub text: &'static str,
    pub routes: &'static [(&'static str, &'static str)],
}

/// Every permission and the routes it opens. A route that is not here takes one of the built-in
/// roles: what nobody declared is not given by a role of one's own.
pub const CATALOGUE: &[About] = &[
    About { permission: VmView, of: Of::Machine, least: Viewer, text: "See machines, containers and their backups", routes: &[
        ("GET", "/node"), ("GET", "/history"), ("GET", "/metrics"), ("GET", "/vms"), ("GET", "/vms/{id}"), ("GET", "/vms/{id}/metrics"), ("GET", "/vms/{id}/links"),
        ("GET", "/vms/{id}/snapshots"), ("GET", "/vms/{id}/snapshot-rule"), ("GET", "/vms/{id}/memory"), ("GET", "/snapshot-rule"), ("GET", "/backups"), ("GET", "/storage"), ("GET", "/networks"), ("GET", "/networks/map"), ("GET", "/networks/map/machines"), ("GET", "/networks/drawing"), ("POST", "/networks/drawing"), ("POST", "/networks/drawing/check"), ("GET", "/isos"), ("GET", "/systems"), ("GET", "/containers"), ("GET", "/containers/{id}"), ("GET", "/containers/{id}/metrics"), ("GET", "/tasks"), ("GET", "/tasks/{id}"), ("GET", "/projects"), ("GET", "/actions"), ("GET", "/vms/{id}/actions"), ("GET", "/catalogue"), ("GET", "/requests"),
    ] },
    About { permission: VmConsole, of: Of::Machine, least: Operator, text: "Use the console, and read what containers write", routes: &[
        ("GET", "/vms/{id}/screen"), ("GET", "/vms/{id}/console"), ("GET", "/vms/{id}/serial"), ("POST", "/vms/{id}/input"), ("GET", "/backups/{backup}/trial/screen"), ("GET", "/containers/{id}/logs"),
    ] },
    // Only through the networks that were opened, with remote access turned on. The machine still asks who it is.
    About { permission: VmReach, of: Of::Machine, least: Viewer, text: "Connect to machines from their own phone or laptop, over the VPN", routes: &[] },
    // Apart from the console, where a machine asks who it is: here they are its administrator at once.
    About { permission: VmTerminal, of: Of::Machine, least: Operator, text: "Open a terminal inside containers, without a password", routes: &[
        ("POST", "/containers/{id}/terminal"), ("GET", "/containers/{id}/terminal/{term}"), ("POST", "/containers/{id}/terminal/{term}"), ("PUT", "/containers/{id}/terminal/{term}"), ("DELETE", "/containers/{id}/terminal/{term}"),
    ] },
    About { permission: VmPower, of: Of::Machine, least: Operator, text: "Start, stop and pause", routes: &[
        ("POST", "/vms/{id}/power/{action}"), ("DELETE", "/vms/{id}/memory"), ("POST", "/vms/{id}/trim"), ("POST", "/containers/{id}/power/{action}"),
        // The same, at an hour.
        ("POST", "/actions"), ("POST", "/actions/preview"), ("PUT", "/actions/{rule}"), ("DELETE", "/actions/{rule}"), ("POST", "/actions/{rule}/pause"), ("POST", "/actions/{rule}/skip"), ("POST", "/actions/{rule}/dismiss"), ("POST", "/actions/{rule}/try"),
    ] },
    About { permission: VmSnapshot, of: Of::Machine, least: Operator, text: "Make, restore and delete snapshots", routes: &[
        ("POST", "/vms/{id}/snapshots"), ("DELETE", "/vms/{id}/snapshots/{name}"), ("POST", "/vms/{id}/snapshots/{name}/rollback"),
        ("POST", "/containers/{id}/snapshots"), ("DELETE", "/containers/{id}/snapshots/{name}"), ("POST", "/containers/{id}/snapshots/{name}/rollback"),
    ] },
    About { permission: VmBackup, of: Of::Machine, least: Operator, text: "Back up, verify and look for signs of an attack", routes: &[
        ("POST", "/vms/{id}/backups"), ("POST", "/vms/{id}/backups/cancel"), ("POST", "/backups/{backup}/verify"), ("GET", "/vms/{id}/looks"), ("POST", "/vms/{id}/looks"),
        ("POST", "/containers/{id}/backups"), ("POST", "/containers/{id}/backups/cancel"),
    ] },
    // Apart from backing up: whoever takes care of the backups does not have to read what is in them.
    About { permission: VmFiles, of: Of::Machine, least: Operator, text: "Read and download the files inside the backups", routes: &[
        ("GET", "/backups/{backup}/files"), ("GET", "/backups/{backup}/files/{volume}"), ("GET", "/backups/{backup}/files/{volume}/{node}"), ("GET", "/backups/{backup}/files/{volume}/zip"),
    ] },
    About { permission: VmConfigure, of: Of::Machine, least: Administrator, text: "Change settings and disks", routes: &[
        ("PUT", "/vms/{id}"), ("PUT", "/vms/{id}/template"), ("PUT", "/vms/{id}/guest"), ("PUT", "/vms/{id}/security"), ("POST", "/vms/{id}/disks"), ("POST", "/vms/{id}/repair"), ("PUT", "/vms/{id}/snapshot-rule"), ("POST", "/vms/{id}/snapshot-rule/preview"),
        ("POST", "/vms/{id}/disks/{index}/resize"), ("POST", "/vms/{id}/disks/{index}/move"), ("POST", "/vms/{id}/disks/{index}/bus"), ("POST", "/vms/{id}/disks/{index}/detach"),
        ("POST", "/vms/{id}/detached/{index}/attach"), ("DELETE", "/vms/{id}/detached/{index}"), ("POST", "/vms/{id}/changes/check"), ("PUT", "/vms/{id}/disc"),
        ("POST", "/vms/{id}/move/cancel"), ("POST", "/vms/{id}/devices"), ("PUT", "/vms/{id}/devices/{slot}"), ("DELETE", "/vms/{id}/devices/{slot}"), ("POST", "/vms/{id}/connect"), ("POST", "/containers/{id}/connect"), ("POST", "/vms/{id}/separate"), ("DELETE", "/vms/{id}/had"), ("PUT", "/containers/{id}"), ("PUT", "/containers/{id}/tags"),
    ] },
    About { permission: VmDelete, of: Of::Machine, least: Administrator, text: "Delete machines and containers", routes: &[("DELETE", "/vms/{id}"), ("DELETE", "/containers/{id}")] },
    About { permission: VmDeleteBackups, of: Of::Machine, least: Administrator, text: "Delete backups, protect them and decide how long they stay", routes: &[
        ("DELETE", "/backups/{backup}"), ("PUT", "/backups/{backup}/protection"), ("PUT", "/vms/{id}/backups/policy"), ("POST", "/vms/{id}/backups/policy/preview"), ("POST", "/vms/{id}/looks/accept"),
    ] },
    About { permission: VmPutBack, of: Of::Machine, least: Administrator, text: "Restore a backup over its machine, and undo it", routes: &[
        ("POST", "/backups/{backup}/put-back"), ("POST", "/vms/{id}/restored/keep"), ("POST", "/vms/{id}/restored/back"),
    ] },
    About { permission: VmReplicate, of: Of::Machine, least: Administrator, text: "Copy a machine to the other site all the time, or stop", routes: &[("PUT", "/vms/{id}/replica"), ("DELETE", "/vms/{id}/replica")] },
    // Not with the power: with two of them running, one loses its data.
    About { permission: VmStartAnyway, of: Of::Machine, least: Administrator, text: "Start a machine that another site could be running", routes: &[("POST", "/vms/{id}/start-anyway")] },
    // Not with changing it: this takes everything that is in it out of here.
    About { permission: VmExport, of: Of::Machine, least: Administrator, text: "Download machines and their disks", routes: &[
        ("GET", "/vms/{id}/export"), ("POST", "/vms/{id}/export"), ("GET", "/vms/{id}/export/file"), ("POST", "/vms/{id}/export/cancel"),
    ] },
    // Over the tag of a project: what they get is what a card of the catalogue says, and nothing else.
    About { permission: VmAsk, of: Of::Machine, least: Operator, text: "Ask for machines of the catalogue in a project, and to keep them longer", routes: &[
        ("POST", "/requests"), ("POST", "/requests/price"), ("POST", "/requests/longer"), ("DELETE", "/requests/{request}"),
    ] },
    About { permission: VmApprove, of: Of::Machine, least: Administrator, text: "Approve or refuse what others ask for in a project", routes: &[
        ("POST", "/requests/{request}/approve"), ("POST", "/requests/{request}/refuse"),
    ] },
    About { permission: VmClone, of: Of::Node, least: Administrator, text: "Copy machines and containers", routes: &[("POST", "/vms/{id}/clone"), ("POST", "/vms/{id}/clone/cancel"), ("POST", "/vms/{id}/copies"), ("POST", "/vms/{id}/copies/separate"), ("POST", "/containers/{id}/copy")] },
    About { permission: VmMigrate, of: Of::Node, least: Administrator, text: "Move machines to other nodes", routes: &[
        ("POST", "/vms/{id}/migrate"), ("POST", "/vms/{id}/migrate/check"), ("POST", "/vms/{id}/migrate/cancel"), ("POST", "/vms/{id}/migrate/pause"), ("POST", "/moves/{id}/decide"),
    ] },
    // What one machine gets, the others do not: it is not up to whoever has only that one.
    About { permission: VmPriority, of: Of::Node, least: Administrator, text: "Decide what each machine gets of the node: its importance, its guarantees and its limits", routes: &[] },
    // Whoever has the machine reads what is in them, so it is up to whoever has the node.
    About { permission: FolderShare, of: Of::Node, least: Administrator, text: "Share folders of the node with machines", routes: &[("GET", "/vms/{id}/folders"), ("PUT", "/vms/{id}/folders")] },
    About { permission: VmCreate, of: Of::Node, least: Administrator, text: "Create machines and containers, and import machines", routes: &[("POST", "/vms"), ("POST", "/imports/{name}"), ("POST", "/arm/linux"), ("POST", "/containers")] },
    About { permission: VmRestore, of: Of::Node, least: Operator, text: "Restore backups as new machines, and test them", routes: &[
        ("POST", "/backups/{backup}/restore"), ("POST", "/backups/{backup}/run"), ("POST", "/backups/{backup}/trial"), ("POST", "/backups/{backup}/trial/cancel"), ("POST", "/backups/copy/{backup}/restore"),
    ] },
    About { permission: NetworkUse, of: Of::Network, least: Administrator, text: "Connect machines to a network", routes: &[] },
    About { permission: StorageUse, of: Of::Location, least: Administrator, text: "Put disks in a storage location", routes: &[] },
    // With one goes what is in it, and the node loses it: not for whoever only has some machines.
    About { permission: DevicesUse, of: Of::Node, least: Administrator, text: "Give devices of the node to machines", routes: &[("GET", "/devices")] },
    About { permission: NodeView, of: Of::Node, least: Viewer, text: "See the node, its alerts, its costs and every machine", routes: &[
        ("GET", "/node/metrics"), ("GET", "/cluster"), ("GET", "/ha"), ("GET", "/balance"), ("GET", "/processors"), ("POST", "/networks/explain"), ("POST", "/networks/follow"), ("GET", "/networks/talks"), ("GET", "/networks/services"), ("GET", "/networks/shared"), ("GET", "/storage/replicated"), ("GET", "/modules"), ("GET", "/drives"), ("GET", "/alerts"),
        ("GET", "/containers/status"), ("GET", "/containers/images"), ("GET", "/containers/volumes"), ("GET", "/nodes"), ("GET", "/backups/copy"), ("GET", "/advice"), ("GET", "/advice/costs"), ("GET", "/advice/report"), ("POST", "/advice/what-if"),
    ] },
    About { permission: AlertsHandle, of: Of::Node, least: Operator, text: "Accept and silence alerts, and put away advice", routes: &[
        ("POST", "/alerts/silences"), ("DELETE", "/alerts/silences/{id}"), ("POST", "/alerts/{key}/accept"), ("POST", "/advice/refresh"), ("POST", "/advice/{key}/dismiss"),
        ("DELETE", "/advice/{key}/dismiss"),
    ] },
    About { permission: BackupsCopy, of: Of::Node, least: Operator, text: "Make and verify second copies", routes: &[("POST", "/backups/copy"), ("POST", "/backups/copy/cancel"), ("POST", "/backups/copy/{backup}/verify")] },
    About { permission: BackupsManage, of: Of::Node, least: Administrator, text: "Decide when backups and snapshots are made and how long they are kept", routes: &[
        ("PUT", "/snapshot-rule"), ("POST", "/snapshot-rule/preview"), ("PUT", "/backups/policy"), ("POST", "/backups/policy/preview"), ("POST", "/backups/hours/preview"), ("POST", "/vms/{id}/backups/claim"), ("GET", "/backups/{backup}/earlier"), ("DELETE", "/backups/{backup}/earlier"), ("PUT", "/backups/trials"), ("POST", "/backups/previous"), ("DELETE", "/backups/previous"), ("DELETE", "/backups/copy/{backup}"),
    ] },
    About { permission: ImagesManage, of: Of::Node, least: Administrator, text: "Upload, download and delete images", routes: &[
        ("PUT", "/isos/{name}"), ("GET", "/isos/{name}/upload"), ("DELETE", "/isos/{name}"), ("GET", "/imports"), ("POST", "/imports/look"), ("PUT", "/imports/{name}"), ("GET", "/imports/{name}/upload"), ("DELETE", "/imports/{name}"), ("POST", "/imports/{name}/cancel"),
        ("GET", "/downloads"), ("POST", "/downloads"), ("POST", "/downloads/look"), ("DELETE", "/downloads/{name}"), ("POST", "/downloads/{name}/resume"),
        ("GET", "/containers/systems"), ("POST", "/containers/images"), ("POST", "/containers/images/cancel"), ("DELETE", "/containers/images/{image}"),
    ] },
    About { permission: StorageManage, of: Of::Node, least: Administrator, text: "Add and remove storage locations, and volumes of containers", routes: &[
        ("POST", "/storage"), ("GET", "/storage/pools"), ("DELETE", "/storage/{name}"), ("DELETE", "/storage/{name}/unused/{volume}"), ("PUT", "/storage/{name}/safe-writes"), ("PUT", "/storage/{name}/write-safely"),
        ("GET", "/shares"), ("POST", "/shares"), ("POST", "/shares/examine"), ("DELETE", "/shares/{name}"),
        ("POST", "/containers/volumes"), ("DELETE", "/containers/volumes/{name}"), ("POST", "/containers/volumes/{name}/resize"), ("PUT", "/containers/volumes/{name}/tags"),
    ] },
    About { permission: NetworksManage, of: Of::Node, least: Administrator, text: "Change networks and the firewall", routes: &[
        ("GET", "/networks/past"),
        ("PUT", "/networks"), ("POST", "/networks/preview"), ("POST", "/networks/confirm"), ("POST", "/networks/revert"), ("POST", "/networks/try"), ("POST", "/networks/groups/{id}/forget"), ("POST", "/networks/shared"), ("PUT", "/networks/shared/{id}"),
        ("DELETE", "/networks/shared/{id}"), ("POST", "/networks/shared/{id}/accept"), ("POST", "/networks/shared/{id}/resolve"),
    ] },
    About { permission: AvailabilityManage, of: Of::Node, least: Administrator, text: "High availability and maintenance", routes: &[
        ("PUT", "/cluster/nodes/{id}/maintenance"), ("GET", "/cluster/nodes/{id}/removal"), ("POST", "/cluster/leave/plan"), ("GET", "/cluster/vote"), ("PUT", "/cluster/vote"), ("DELETE", "/cluster/vote"), ("PUT", "/ha/machines/{id}"), ("DELETE", "/ha/machines/{id}"), ("POST", "/ha/machines/{id}/places"), ("POST", "/ha/machines/{id}/move"), ("DELETE", "/ha/machines/{id}/move"), ("POST", "/ha/machines/{id}/start-elsewhere"), ("POST", "/ha/plan"), ("POST", "/ha/maintenance"), ("DELETE", "/ha/maintenance/{node}"),
        ("POST", "/ha/maintenance/{node}/restart"), ("PUT", "/balance/rules"), ("POST", "/balance/rules/check"), ("PUT", "/balance/settings"), ("PUT", "/balance/way"), ("POST", "/balance/dismiss"), ("POST", "/balance/restore"),
    ] },
    // Over everything only: what goes by the card of a machine is also what others say to it.
    About { permission: TrafficCapture, of: Of::Node, least: Administrator, text: "Capture what goes by the cards of machines, which can hold passwords and what other people say", routes: &[
        ("GET", "/networks/captures"), ("POST", "/networks/captures"), ("POST", "/networks/captures/{capture}/stop"), ("GET", "/networks/captures/{capture}"), ("DELETE", "/networks/captures/{capture}"),
    ] },
    // Over everything only: weeks of who calls whom say much more than what goes by now.
    About { permission: TrafficHistory, of: Of::Node, least: Administrator, text: "Turn on, read and delete what is kept for weeks of who calls whom", routes: &[
        ("GET", "/networks/seen"), ("GET", "/networks/seen/{network}"), ("PUT", "/networks/seen/{network}"), ("DELETE", "/networks/seen/{network}"),
        ("GET", "/networks/drafts/{rule}"), ("PUT", "/networks/drafts/{rule}"), ("DELETE", "/networks/drafts/{rule}"),
    ] },
    // Over everything only: a line names machines, people and addresses, whoever it is about.
    About { permission: LogsView, of: Of::Node, least: Administrator, text: "Read the logs of the node, its services and every machine", routes: &[("GET", "/logs"), ("GET", "/logs/report")] },
    About { permission: AuditView, of: Of::Node, least: Administrator, text: "Read the audit log", routes: &[("GET", "/audit"), ("GET", "/audit/verify"), ("GET", "/audit/export"), ("GET", "/audit/away")] },
];

impl Permission {
    /// Whether the version that wrote the first `access.json` did not know it.
    pub fn is_later(self) -> bool {
        !FIRST.contains(&self)
    }

    /// As it is written down.
    pub fn word(self) -> String {
        serde_json::to_value(self).ok().and_then(|v| v.as_str().map(String::from)).expect("it is a word")
    }

    pub fn about(self) -> &'static About {
        CATALOGUE.iter().find(|a| a.permission == self).expect("every permission is in the catalogue")
    }

    /// The one that opens a route.
    pub fn of(method: &str, path: &str) -> Option<Self> {
        CATALOGUE.iter().find(|a| a.routes.contains(&(method, path))).map(|a| a.permission)
    }
}

// ---- What is written down ----

/// Lets use networks and storage locations, and nothing else.
pub const USER: &str = "user";
const BUILT_IN: &[(&str, Role)] = &[("viewer", Viewer), ("operator", Operator), ("administrator", Administrator)];

/// What a role is given over.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase", deny_unknown_fields)]
pub enum Over {
    /// Every machine and the node itself.
    All {},
    Machines { machines: BTreeSet<u32> },
    /// The machines with that tag, once somebody who gives access has accepted each one.
    Tag { tag: String },
    Network { network: String },
    Location {
        /// Null for the data folder. It has to be written out.
        #[serde(deserialize_with = "Option::deserialize")]
        location: Option<String>,
    },
}

/// A role over something.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Given {
    /// `viewer`, `operator`, `administrator`, `user` (of networks and storage locations) or one of one's own.
    pub role: String,
    pub on: Over,
}

/// People who are given the same.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GroupOfPeople {
    pub members: BTreeSet<String>,
    pub grants: Vec<Given>,
}

/// Everything that is given besides the access that each user has in `users.json`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Table {
    pub roles: BTreeMap<String, BTreeSet<Permission>>,
    pub groups: BTreeMap<String, GroupOfPeople>,
    pub people: BTreeMap<String, Vec<Given>>,
    /// The machines accepted for each tag that gives access. A tag on a machine is not enough:
    /// whoever configures a machine, a copy of it or one that comes from another node could bring it.
    pub tags: BTreeMap<String, BTreeSet<u32>>,
    /// The tags that are projects, with the most that their machines have together.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub projects: BTreeMap<String, ProjectLimits>,
    /// The same as `tags`, for the volumes of containers. They give nothing by themselves: they count.
    /// Containers are in `tags`, and both go to the file beside, which an older version does not read.
    #[serde(skip)]
    pub volumes: BTreeMap<String, BTreeSet<VolumeId>>,
    /// The most snapshots that each container of a project keeps, where it is not `SNAPSHOTS`.
    #[serde(skip)]
    pub snapshots: BTreeMap<String, u32>,
    /// What the file beside says that is not in the roles.
    #[serde(skip)]
    pub apart: Apart,
}

/// Each snapshot of a container is a whole copy, and it is not counted as disk of its project: this is
/// what keeps somebody from filling the node with them.
pub const SNAPSHOTS: u32 = 8;
const MOST_SNAPSHOTS: u32 = 1000;

/// Its name and when it was made: another one with its name is another one.
pub type VolumeId = (String, u64);

/// Permissions of roles that nobody has now, as words: this version may not know them.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Apart {
    /// Of a later version. They are kept while the role is not changed.
    pub unknown: BTreeMap<String, BTreeSet<String>>,
    /// Not given, because `access.json` was changed without the file beside.
    pub lost: BTreeMap<String, BTreeSet<String>>,
    /// The file beside could not be read, so it is not known which ones.
    pub damaged: bool,
}

impl Apart {
    /// A person says now what that role gives.
    fn decided(&mut self, role: &str) {
        self.unknown.remove(role);
        self.lost.remove(role);
        self.damaged = false;
    }
}

/// The machines, containers and volumes that have each tag now.
#[derive(Clone, Debug, Default)]
pub struct Tagged {
    pub vms: BTreeMap<String, BTreeSet<u32>>,
    pub volumes: BTreeMap<String, BTreeSet<VolumeId>>,
}

impl<const N: usize> From<[(String, BTreeSet<u32>); N]> for Tagged {
    fn from(vms: [(String, BTreeSet<u32>); N]) -> Self {
        Self { vms: vms.into(), ..Self::default() }
    }
}

fn name_is_good(what: &str, name: &str) -> Result<()> {
    if is_safe_name(name, 40) && !name.bytes().any(|b| b.is_ascii_uppercase()) {
        return Ok(());
    }
    Err(Error::bad(format!("Invalid name of a {what}: up to 40 lowercase letters, digits, '.', '-' or '_'")))
}

impl Table {
    fn power(&self, role: &str) -> Option<Power> {
        let built = BUILT_IN.iter().find(|(n, _)| *n == role).map(|(_, r)| Power::Role(*r));
        built.or_else(|| (role == USER).then(|| Power::Own(USE.into()))).or_else(|| self.roles.get(role).cloned().map(Power::Own))
    }

    fn grants(&self) -> impl Iterator<Item = (String, &Given)> {
        let groups = self.groups.iter().flat_map(|(n, g)| g.grants.iter().map(move |x| (format!("group {n}"), x)));
        groups.chain(self.people.iter().flat_map(|(n, g)| g.iter().map(move |x| (n.clone(), x))))
    }

    fn check(&self, grants: &[Given]) -> Result<()> {
        if grants.len() > MAX_GRANTS {
            return Err(Error::bad(format!("At most {MAX_GRANTS} roles for each person or group")));
        }
        for (i, g) in grants.iter().enumerate() {
            let power = self.power(&g.role).ok_or_else(|| Error::bad(format!("There is no role called {}", g.role)))?;
            let (good, where_) = match &g.on {
                Over::All {} => (true, ""),
                Over::Machines { .. } | Over::Tag { .. } => (CATALOGUE.iter().any(|a| a.of == Of::Machine && power.has(a.permission)), "over machines"),
                Over::Network { .. } => (power.has(NetworkUse), "over a network"),
                Over::Location { .. } => (power.has(StorageUse), "over a storage location"),
            };
            if !good {
                return Err(Error::bad(format!("The role {} gives nothing {where_}", g.role)));
            }
            let named = match &g.on {
                Over::Tag { tag } => is_tag(tag),
                Over::Network { network: n } | Over::Location { location: Some(n) } => is_safe_name(n, 64),
                _ => true,
            };
            if !named {
                return Err(Error::bad("That name is not valid"));
            }
            if grants[..i].contains(g) {
                return Err(Error::bad(format!("The role {} is given twice over the same", g.role)));
            }
        }
        Ok(())
    }

    /// `None` deletes it.
    pub fn set_role(&mut self, name: &str, to: Option<BTreeSet<Permission>>) -> Result<()> {
        let Some(mut permissions) = to else {
            let used: BTreeSet<_> = self.grants().filter(|(_, g)| g.role == name).map(|(who, _)| who).collect();
            if !used.is_empty() {
                return Err(Error::conflict(format!("This role is still given to {}", used.into_iter().collect::<Vec<_>>().join(", "))));
            }
            self.roles.remove(name).ok_or_else(|| Error::not_found("That role does not exist"))?;
            self.apart.decided(name);
            return Ok(());
        };
        name_is_good("role", name)?;
        if name == USER || BUILT_IN.iter().any(|(n, _)| *n == name) {
            return Err(Error::conflict("The built-in roles cannot be changed"));
        }
        if permissions.is_empty() {
            return Err(Error::bad("Choose at least one permission"));
        }
        // Nothing can be done with what is not seen.
        if permissions.iter().any(|p| p.about().of == Of::Node && !matches!(p, VmCreate)) {
            permissions.insert(NodeView);
        }
        if permissions.iter().any(|p| !USE.contains(p)) {
            permissions.insert(VmView);
        }
        self.roles.insert(name.into(), permissions);
        self.apart.decided(name);
        if self.roles.len() > MAX_NAMES {
            return Err(Error::conflict(format!("At most {MAX_NAMES} roles")));
        }
        // It may no longer give anything where it was given.
        let given = self.groups.values().map(|g| &g.grants).chain(self.people.values());
        given.into_iter().try_for_each(|g| self.check(g))
    }

    pub fn set_group(&mut self, name: &str, to: Option<GroupOfPeople>, users: &Users) -> Result<()> {
        let Some(group) = to else {
            return self.groups.remove(name).map(drop).ok_or_else(|| Error::not_found("That group does not exist"));
        };
        name_is_good("group", name)?;
        if let Some(who) = group.members.iter().find(|m| !users.contains_key(*m)) {
            return Err(Error::bad(format!("The user {who} does not exist")));
        }
        self.check(&group.grants)?;
        self.groups.insert(name.into(), group);
        if self.groups.len() > MAX_NAMES {
            return Err(Error::conflict(format!("At most {MAX_NAMES} groups")));
        }
        Ok(())
    }

    pub fn set_person(&mut self, name: &str, grants: Vec<Given>, users: &Users) -> Result<()> {
        if !users.contains_key(name) {
            return Err(Error::not_found("That user does not exist"));
        }
        self.check(&grants)?;
        let _ = if grants.is_empty() { self.people.remove(name) } else { self.people.insert(name.into(), grants) };
        Ok(())
    }

    /// Those of each container of a project.
    pub fn set_snapshots(&mut self, tag: &str, most: u32) -> Result<()> {
        if most > MOST_SNAPSHOTS {
            return Err(Error::bad(format!("At most {MOST_SNAPSHOTS} snapshots for each container")));
        }
        let _ = if most == SNAPSHOTS { self.snapshots.remove(tag) } else { self.snapshots.insert(tag.into(), most) };
        Ok(())
    }

    /// `None` takes the limits away, and with them creating machines there.
    pub fn set_project(&mut self, tag: &str, to: Option<ProjectLimits>) -> Result<()> {
        let Some(limits) = to else {
            return self.projects.remove(tag).map(drop).ok_or_else(|| Error::not_found("That project does not exist"));
        };
        if !is_tag(tag) {
            return Err(Error::bad("That tag is not valid"));
        }
        if limits.is_empty() {
            return Err(Error::bad("Set at least one limit"));
        }
        self.projects.insert(tag.into(), limits);
        if self.projects.len() > MAX_NAMES {
            return Err(Error::conflict(format!("At most {MAX_NAMES} projects")));
        }
        Ok(())
    }

    /// A tag that begins to give access, or to have limits, does it over the machines that have it at that moment.
    pub fn settle_tags(&mut self, tagged: &Tagged) {
        let used: BTreeSet<String> = self.grants().filter_map(|(_, g)| match &g.on { Over::Tag { tag } => Some(tag.clone()), _ => None }).chain(self.projects.keys().cloned()).collect();
        self.tags.retain(|t, _| used.contains(t));
        self.volumes.retain(|t, _| used.contains(t));
        self.snapshots.retain(|t, _| self.projects.contains_key(t));
        for t in used {
            if self.tags.contains_key(&t) {
                continue;
            }
            self.tags.insert(t.clone(), tagged.vms.get(&t).cloned().unwrap_or_default());
            if let Some(l) = tagged.volumes.get(&t).filter(|l| !l.is_empty()) {
                self.volumes.insert(t, l.clone());
            }
        }
    }

    /// Accepts a volume for the tags of these that give access or are projects.
    pub fn accept_volume(&mut self, id: &VolumeId, tags: &[String]) {
        for t in tags.iter().filter(|t| self.tags.contains_key(*t)) {
            self.volumes.entry(t.clone()).or_default().insert(id.clone());
        }
    }

    /// The same as `untag`, for a volume.
    pub fn untag_volume(&mut self, id: &VolumeId, left: &[String]) {
        self.volumes.retain(|t, l| {
            if !left.contains(t) {
                l.remove(id);
            }
            !l.is_empty()
        });
    }

    /// What a machine that no longer has its other tags stops giving. True if there was something.
    pub fn untag(&mut self, vm: u32, left: &[String]) -> bool {
        self.tags.iter_mut().filter(|(t, _)| !left.contains(t)).fold(false, |any, (_, l)| l.remove(&vm) || any)
    }

    /// Accepts a machine for the tags of these that give access.
    pub fn accept(&mut self, vm: u32, tags: &[String]) -> bool {
        self.tags.iter_mut().filter(|(t, _)| tags.contains(t)).fold(false, |any, (_, l)| l.insert(vm) || any)
    }

    /// The people and groups that have something over this machine by its number or by a tag.
    pub fn who_names_vm(&self, vm: u32) -> BTreeSet<String> {
        let names = |o: &Over| match o {
            Over::Machines { machines } => machines.contains(&vm),
            Over::Tag { tag } => self.tags.get(tag).is_some_and(|l| l.contains(&vm)),
            _ => false,
        };
        self.grants().filter(|(_, g)| names(&g.on)).map(|(who, _)| who).collect()
    }

    pub fn names_vm(&self, vm: u32) -> bool {
        self.tags.values().any(|l| l.contains(&vm)) || !self.who_names_vm(vm).is_empty()
    }

    pub fn forget_vm(&mut self, vm: u32) {
        for l in self.tags.values_mut() {
            l.remove(&vm);
        }
        for g in self.groups.values_mut().flat_map(|g| &mut g.grants).chain(self.people.values_mut().flatten()) {
            if let Over::Machines { machines } = &mut g.on {
                machines.remove(&vm);
            }
        }
    }

    pub fn names_person(&self, name: &str) -> bool {
        self.people.contains_key(name) || self.groups.values().any(|g| g.members.contains(name))
    }

    pub fn forget_person(&mut self, name: &str) {
        self.people.remove(name);
        for g in self.groups.values_mut() {
            g.members.remove(name);
        }
    }

    /// Everything somebody has: their own access, the roles given to them and those of their groups.
    pub fn rights(&self, name: &str, access: &Access) -> Rights {
        let mut out = Rights::from(access);
        let own = self.people.get(name).into_iter().flatten().map(|g| (None, g));
        let groups = self.groups.iter().filter(|(_, g)| g.members.contains(name)).flat_map(|(n, g)| g.grants.iter().map(move |x| (Some(n.clone()), x)));
        for (group, g) in own.chain(groups) {
            let Some(power) = self.power(&g.role) else { continue };
            let over = match &g.on {
                Over::All {} => Reach::All,
                Over::Machines { machines } => Reach::Machines(machines.clone()),
                Over::Tag { tag } => Reach::Tag(tag.clone(), self.tags.get(tag).cloned().unwrap_or_default()),
                Over::Network { network } => Reach::Network(network.clone()),
                Over::Location { location } => Reach::Location(location.clone()),
            };
            let from = Source { role: g.role.clone(), group };
            // Only where there is a limit.
            if let Reach::Tag(t, _) = &over
                && self.projects.contains_key(t)
                && power.has(VmCreate)
            {
                out.0.push(Right { power: Power::Own([VmCreate].into()), over: Reach::Project(t.clone()), from: from.clone() });
            }
            out.0.push(Right { power, over, from });
        }
        out
    }

    /// The roles there are, with what each one includes.
    pub fn roles_view(&self) -> Vec<Value> {
        let list = |p: &Power| CATALOGUE.iter().map(|a| a.permission).filter(|x| p.has(*x)).collect::<Vec<_>>();
        let names = BUILT_IN.iter().map(|(n, _)| (*n, true)).chain([(USER, true)]).chain(self.roles.keys().map(|n| (n.as_str(), false)));
        names.map(|(n, built_in)| json!({ "name": n, "built_in": built_in, "permissions": self.power(n).map(|p| list(&p)) })).collect()
    }
}

// ---- What somebody has now ----

const USE: [Permission; 2] = [NetworkUse, StorageUse];

#[derive(Clone, Debug, PartialEq)]
enum Power {
    /// One of the built-in ones. It includes the routes that no permission names.
    Role(Role),
    Own(BTreeSet<Permission>),
}

impl Power {
    fn has(&self, p: Permission) -> bool {
        self.gives(p.about().least, Some(p))
    }

    fn gives(&self, least: Role, p: Option<Permission>) -> bool {
        match self {
            Self::Role(r) => *r >= least,
            Self::Own(all) => p.is_some_and(|p| all.contains(&p)),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Reach {
    All,
    Machines(BTreeSet<u32>),
    /// With the machines accepted for it.
    Tag(String, BTreeSet<u32>),
    /// New machines with that tag, up to its limits.
    Project(String),
    Network(String),
    Location(Option<String>),
}

/// What is asked about.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum What<'a> {
    /// The node itself, and every machine.
    Node,
    Machine(u32),
    Network(&'a str),
    Location(Option<&'a str>),
    /// Machines that do not exist yet, with that tag.
    Project(&'a str),
    /// Anything at all: the handler shows only what they see.
    Something,
}

impl Reach {
    fn covers(&self, what: What) -> bool {
        match (self, what) {
            (Self::All, _) | (_, What::Something) => true,
            (Self::Machines(l) | Self::Tag(_, l), What::Machine(id)) => l.contains(&id),
            (Self::Network(a), What::Network(b)) | (Self::Project(a), What::Project(b)) => a == b,
            (Self::Location(a), What::Location(b)) => a.as_deref() == b,
            _ => false,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
struct Source {
    role: String,
    /// None if it was given to the person.
    group: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
struct Right {
    power: Power,
    over: Reach,
    from: Source,
}

/// Everything that somebody may do at one moment, and whether they are told the names of the networks
/// and storage locations that they may not use.
#[derive(Clone, Debug, PartialEq)]
pub struct Rights(Vec<Right>, bool);

/// Only the use of networks and locations is left of what was given: it is not the role it came from.
fn user_of(group: Option<String>) -> Source {
    Source { role: USER.into(), group }
}

fn role_name(r: Role) -> String {
    BUILT_IN[r as usize].0.into()
}

/// The access of `users.json`. An administrator of only some machines may connect them to any network
/// and use any storage location, and whoever has some machines is told which there are, as it was
/// before those could be given apart. Without machines there is nothing to connect.
impl From<&Access> for Rights {
    fn from(a: &Access) -> Self {
        let from = Source { role: role_name(a.role), group: None };
        let right = |power, over| Right { power, over, from: from.clone() };
        let Some(l) = &a.vms else { return Self(vec![right(Power::Role(a.role), Reach::All)], true) };
        let mut all = vec![right(Power::Role(a.role), Reach::Machines(l.clone()))];
        if a.role == Administrator && !l.is_empty() {
            all.push(Right { power: Power::Own(USE.into()), over: Reach::All, from: user_of(None) });
        }
        Self(all, !l.is_empty())
    }
}

impl From<Access> for Rights {
    fn from(a: Access) -> Self {
        (&a).into()
    }
}

impl Rights {
    /// A role of one's own over everything, for the tests.
    #[cfg(test)]
    pub(crate) fn only(all: &[Permission]) -> Self {
        Self(vec![Right { power: Power::Own(all.iter().copied().collect()), over: Reach::All, from: Source { role: "own".into(), group: None } }], false)
    }

    /// The decision. `least` is the built-in role that is enough, and `p` the permission that is
    /// enough for a role of one's own.
    fn find(&self, least: Role, p: Option<Permission>, what: What) -> impl Iterator<Item = &Right> {
        // What comes out of these goes anywhere on the node.
        let makes = move |r: &Right| p.is_some_and(|p| USE.contains(&p)) && r.over == Reach::All && [VmCreate, VmClone, VmRestore].iter().any(|m| r.power.has(*m));
        self.0.iter().filter(move |r| r.over.covers(what) && (r.power.gives(least, p) || makes(r)))
    }

    pub fn pass(&self, least: Role, p: Option<Permission>, what: What) -> bool {
        self.find(least, p, what).next().is_some()
    }

    pub fn may(&self, p: Permission, what: What) -> bool {
        self.pass(p.about().least, Some(p), what)
    }

    /// The node itself and every machine.
    pub fn everywhere(&self) -> bool {
        self.may(NodeView, What::Node)
    }

    /// Where they may create machines without having the whole node.
    pub fn projects(&self) -> impl Iterator<Item = &str> {
        self.0.iter().filter(|r| r.power.has(VmCreate)).filter_map(|r| if let Reach::Project(t) = &r.over { Some(t.as_str()) } else { None })
    }

    /// Whether they may know what the machines of a project have together.
    pub fn in_project(&self, tag: &str) -> bool {
        self.everywhere() || self.0.iter().any(|r| matches!(&r.over, Reach::Tag(t, _) if t == tag) && r.power.has(VmView))
    }

    /// Over everything, or over the tag itself: whoever has only some of its machines has nothing to say of the project.
    pub fn over_project(&self, p: Permission, tag: &str) -> bool {
        self.0.iter().any(|r| (r.over == Reach::All || matches!(&r.over, Reach::Tag(t, _) if t == tag)) && r.power.has(p))
    }

    pub fn sees(&self, vm: u32) -> bool {
        self.may(VmView, What::Machine(vm)) || self.everywhere()
    }

    /// The highest of the built-in roles over everything: the only thing that other nodes understand.
    pub fn role_everywhere(&self) -> Option<Role> {
        self.0.iter().filter(|r| r.over == Reach::All).filter_map(|r| if let Power::Role(r) = r.power { Some(r) } else { None }).max()
    }

    /// Who decides what others may do. No role of one's own gives it.
    pub fn rules(&self) -> bool {
        self.role_everywhere() == Some(Administrator)
    }

    /// Whether there is anything, even on one machine, that they may do and an operator may not.
    pub fn administers(&self) -> bool {
        self.highest(What::Something) == Some(Administrator)
    }

    /// The first built-in role that has the most of what they may do there.
    fn highest(&self, what: What) -> Option<Role> {
        let of = |p: &Power| match p {
            Power::Role(r) => Some(*r),
            Power::Own(all) => all.iter().filter(|p| !USE.contains(p)).map(|p| p.about().least).max(),
        };
        self.0.iter().filter(|r| r.over.covers(what)).filter_map(|r| of(&r.power)).max()
    }

    /// Whether a token with that limit is not more than its owner. What it can do is always `within`.
    pub fn reaches(&self, limit: &Access) -> bool {
        let enough = |what| self.highest(what).is_some_and(|r| r >= limit.role);
        match &limit.vms {
            None => self.everywhere() && enough(What::Node),
            Some(l) => enough(What::Something) && l.iter().all(|id| self.sees(*id) && enough(What::Machine(*id))),
        }
    }

    /// What both allow.
    pub fn within(self, limit: &Access) -> Self {
        let mut out = vec![];
        for r in self.0 {
            let power = match r.power {
                Power::Role(x) => Power::Role(x.min(limit.role)),
                Power::Own(all) => Power::Own(all.into_iter().filter(|p| p.about().least <= limit.role).collect()),
            };
            let over = match (r.over, &limit.vms) {
                (over, None) => over,
                (Reach::All, Some(l)) => {
                    // The machines of the token may be connected as those of its owner.
                    let uses: BTreeSet<_> = USE.into_iter().filter(|p| power.has(*p)).collect();
                    if !uses.is_empty() {
                        out.push(Right { power: Power::Own(uses), over: Reach::All, from: user_of(r.from.group.clone()) });
                    }
                    Reach::Machines(l.clone())
                }
                (Reach::Machines(own) | Reach::Tag(_, own), Some(l)) => Reach::Machines(&own & l),
                // The machines of the token are the ones it says, and a new one is not among them.
                (Reach::Project(_), Some(_)) => continue,
                (over, Some(_)) => over,
            };
            out.push(Right { power, over, from: r.from });
        }
        Self(out, self.1)
    }

    /// Whether they may know that there is that network or location.
    pub fn told(&self, p: Permission, what: What) -> bool {
        self.1 || self.may(p, what)
    }

    /// The short form that every page understands: the most they may do somewhere, and whether they
    /// see everything.
    pub fn summary(&self) -> Access {
        let some = || self.0.iter().filter_map(|r| match &r.over { Reach::Machines(l) | Reach::Tag(_, l) if r.power.has(VmView) => Some(l), _ => None }).flatten().copied().collect();
        Access { role: self.highest(What::Something).unwrap_or(Viewer), vms: if self.everywhere() { None } else { Some(some()) } }
    }

    fn reasons(&self, p: Permission, what: What) -> Vec<Value> {
        self.find(p.about().least, Some(p), what).map(Right::view).collect()
    }

    pub fn view(&self) -> Vec<Value> {
        self.0.iter().map(|r| {
            let mut v = r.view();
            v["permissions"] = CATALOGUE.iter().map(|a| a.permission).filter(|p| r.power.has(*p)).map(|p| json!(p)).collect();
            v
        }).collect()
    }
}

impl Right {
    fn view(&self) -> Value {
        let on = match &self.over {
            Reach::All => json!({ "kind": "all" }),
            Reach::Machines(l) => json!({ "kind": "machines", "machines": l }),
            Reach::Tag(t, l) => json!({ "kind": "tag", "tag": t, "machines": l }),
            Reach::Project(t) => json!({ "kind": "project", "tag": t }),
            Reach::Network(n) => json!({ "kind": "network", "network": n }),
            Reach::Location(l) => json!({ "kind": "location", "location": l }),
        };
        json!({ "role": self.from.role, "group": self.from.group, "on": on })
    }
}

/// Why somebody can or cannot do each thing there, and which roles would let them.
pub fn explain(table: &Table, rights: &Rights, what: What) -> Vec<Value> {
    let fits = |of: Of| match what {
        What::Node | What::Something => true,
        What::Machine(_) => of == Of::Machine,
        What::Network(_) => of == Of::Network,
        What::Location(_) => of == Of::Location,
        What::Project(_) => false,
    };
    let roles = table.roles_view();
    CATALOGUE.iter().filter(|a| fits(a.of) || matches!(what, What::Project(_)) && a.permission == VmCreate).map(|a| {
        let because = rights.reasons(a.permission, what);
        let with: Vec<_> = roles.iter().filter(|r| r["permissions"].as_array().is_some_and(|l| l.contains(&json!(a.permission)))).map(|r| r["name"].clone()).collect();
        let elsewhere = because.is_empty() && rights.may(a.permission, What::Something);
        json!({ "permission": a.permission, "text": a.text, "allowed": !because.is_empty(), "because": because, "elsewhere": elsewhere, "roles": with })
    }).collect()
}

#[cfg(test)]
mod tests;
