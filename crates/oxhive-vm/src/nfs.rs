//! Who this node is for the servers of NFS 4. Its locks are of that name, and they only have what the kernel tells them: the host
//! name, and another text if somebody wrote it. Two nodes that say the same are one for the server, and each takes away the locks of
//! the other: both can open the disk of a running machine, and the first one can no longer write.

use crate::manager::storage::mount_of;
use serde::{Deserialize, Serialize};
use std::path::Path;

const FILE: &str = "/sys/fs/nfs/net/nfs_client/identifier";

/// Two nodes with the same one must not use the same drive. If they differ, that is only certain for what was mounted after it was
/// written.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Identity {
    pub host: String,
    /// Besides the host name.
    pub own: Option<String>,
}

/// Whether it is in a drive of NFS 4, whoever mounted it. The drive is not asked, so links in the path are not followed.
pub fn is_on_nfs(path: &Path) -> bool {
    std::fs::read_to_string("/proc/self/mountinfo").is_ok_and(|m| mount_of(&m, path).is_some_and(|(kind, _)| kind == "nfs4"))
}

/// Nothing if this node has not used NFS.
pub fn identity() -> Option<Identity> {
    let own = std::fs::read_to_string(FILE).ok()?;
    Some(understood(&sysinfo::System::host_name()?, &own))
}

fn understood(host: &str, own: &str) -> Identity {
    Identity { host: host.trim().into(), own: Some(own.trim()).filter(|t| !t.is_empty() && *t != "(null)").map(String::from) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_when_two_nodes_are_the_same_one() {
        assert_eq!(understood("debian\n", "(null)\n"), understood("debian", ""));
        assert_eq!(understood("debian", "(null)\n").own, None);
        assert_ne!(understood("debian", "one\n"), understood("debian", "two\n"));
        assert_ne!(understood("debian", "one"), understood("debian", "(null)"));
        assert_ne!(understood("a", "(null)"), understood("b", "(null)"));
        assert!(!is_on_nfs(&std::env::temp_dir()));
    }
}
