//! What reads `access.json` in the versions that do not know of the file beside it, copied from them as it was.
//! **Not to be brought up to date**: it is here to know that they still read what this version writes.

use crate::projects::ProjectLimits;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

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
    VmMigrate,
    VmPriority,
    VmCreate,
    VmRestore,
    NetworkUse,
    StorageUse,
    NodeView,
    AlertsHandle,
    BackupsCopy,
    BackupsManage,
    ImagesManage,
    StorageManage,
    NetworksManage,
    AvailabilityManage,
    LogsView,
    AuditView,
}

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

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Given {
    /// `viewer`, `operator`, `administrator`, `user` (of networks and storage locations) or one of one's own.
    pub role: String,
    pub on: Over,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GroupOfPeople {
    pub members: BTreeSet<String>,
    pub grants: Vec<Given>,
}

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
}
