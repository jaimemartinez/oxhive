//! Which of the locations could have the third vote of a cluster of two nodes. The vote itself is of `oxhive-cluster`,
//! which does not know what a location is: it is told from here.

use super::*;

/// For the cluster module, as its `Place`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct VotePlace {
    pub mark: String,
    pub name: String,
    pub path: PathBuf,
    pub why_not: Option<String>,
}

const WITNESS: &str = "Use a witness instead";

/// By the kind of its file system. The vote needs that what a node writes, and the server confirms, is what the other
/// one reads next.
fn no_vote(mounted: Option<(String, String)>) -> Option<String> {
    let Some((kind, options)) = mounted else { return Some(format!("it is not known what file system it has. {WITNESS}")) };
    let has = |o: &str| options.split(',').any(|x| x == o);
    match kind.as_str() {
        "nfs4" if private_locks(&kind, &options) => Some("it is mounted with nolock or local_lock, as if no other node used it".into()),
        "nfs4" if has("vers=4.0") || has("vers=4.1") || has("vers=4.2") || has("vers=4") => None,
        "nfs" | "nfs4" => Some("it is mounted with NFS 3: mount it with NFS 4".into()),
        "cifs" | "smb3" => Some(format!("it is a drive of Windows or Samba, and the third vote was never tried on one. {WITNESS}")),
        "ocfs2" => Some(format!("with the nodes cut from one another, ocfs2 stops one of them by itself. {WITNESS}")),
        "gfs2" | "ceph" | "fuse.glusterfs" => Some(format!("the third vote was never tried on {kind}. {WITNESS}")),
        _ => Some(format!("it has {kind}, which only one node can use at a time. Use one of NFS 4, or a witness")),
    }
}

impl Manager {
    pub(crate) async fn vote_places(&self) -> Vec<VotePlace> {
        let mut all = vec![];
        for s in self.storage.common() {
            let Some(name) = s.name() else { continue };
            let why_not = if s.is_replicated() {
                Some(format!("the nodes themselves keep it. {WITNESS}"))
            } else if s.stuck.load(Ordering::Relaxed) {
                Some("its drive does not answer".into())
            } else if s.proof.lock().unwrap().is_unseen() {
                Some("the locks of the other node are not seen there, or it is a copy".into())
            } else {
                let (path, id) = (s.root().to_path_buf(), s.mark().to_string());
                let look = move || {
                    // Without its drive, what is seen is the folder of the node where it should be mounted.
                    let mark = std::fs::read(path.join(MARK)).ok().and_then(|b| serde_json::from_slice::<Mark>(&b).ok());
                    if mark.is_none_or(|m| m.id != id) {
                        return Some("its drive is not connected now".into());
                    }
                    let real = std::fs::canonicalize(&path).ok();
                    no_vote(real.and_then(|real| mount_of(&std::fs::read_to_string("/proc/self/mountinfo").ok()?, &real)))
                };
                aside(PATIENCE, look).await.unwrap_or_else(|| Some("its drive does not answer".into()))
            };
            all.push(VotePlace { mark: s.mark().into(), name: name.into(), path: s.root().into(), why_not });
        }
        all
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_was_tried_can_have_the_vote() {
        let of = |line: &str| no_vote(mount_of(&format!("36 35 98:0 / /mnt/nas rw - {line}"), Path::new("/mnt/nas/x")));
        assert_eq!(of("nfs4 nas:/m rw,vers=4.2,hard,proto=tcp,local_lock=none"), None);
        assert_eq!(of("nfs4 nas:/m rw,vers=4.1,soft"), None);
        for (line, why) in [
            ("nfs nas:/m rw,vers=3,local_lock=none", "NFS 3"),
            ("nfs4 nas:/m rw,vers=4.2,local_lock=all", "local_lock"),
            ("cifs //nas/m rw,vers=3.1.1", "Samba"),
            ("ocfs2 /dev/sdb rw", "stops one"),
            ("gfs2 /dev/sdb rw", "never tried"),
            ("ext4 /dev/sdb rw", "only one node"),
        ] {
            assert!(of(line).is_some_and(|e| e.contains(why)), "{line}");
        }
        assert!(no_vote(None).is_some());
    }
}
