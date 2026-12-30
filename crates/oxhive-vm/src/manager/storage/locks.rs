//! Whether the locks that another node holds in a shared folder are seen from this one. The options of a mount only say
//! what this computer does: a server that keeps no locks, or another node that keeps its own, is only noticed by trying.
//!
//! Each Oxhive holds a lock in its own folder of the location. If the other one says that it holds its lock and this one
//! can take it, two QEMU could write to the same disk.

use super::*;
use crate::nodes::Peer;

/// What another node says of its folder in a location.
#[derive(Debug, Serialize, Deserialize)]
pub(in crate::manager) struct Held {
    pub server: String,
    /// Nothing while its server does not answer. `false` also if it does not have that location.
    pub held: Option<bool>,
    /// Whether it sees the file that it was asked for. Nothing if it cannot tell.
    pub sees: Option<bool>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) enum Proof {
    /// Nor while the others do not have it connected.
    #[default]
    Untried,
    /// They are seen, or there is nobody to prove it with. With the folders of others that were there.
    Fine(Vec<String>),
    /// Who could not be asked, or why it cannot be looked at.
    Unknown(String),
    /// The names of the other nodes whose lock is there and is not seen.
    Unseen(String),
    /// Of the other node that has the same mark in another place.
    Copy(String),
}

/// Folders of others in that location.
fn others(path: &Path, server: &str) -> std::io::Result<Vec<String>> {
    let all = match std::fs::read_dir(path.join(FOLDER)) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
        all => all?.collect::<std::io::Result<Vec<_>>>()?,
    };
    let mut all: Vec<_> = all.into_iter().filter(|d| d.path().is_dir()).map(|d| d.file_name().to_string_lossy().into_owned()).filter(|n| n != server).collect();
    all.sort();
    Ok(all)
}

/// Whether the lock of that folder can be taken from here. It is let go at once. `None` if it is not there: that is another folder.
fn takes(path: &Path, server: &str) -> std::io::Result<Option<bool>> {
    let file = match File::options().write(true).open(path.join(FOLDER).join(server).join("lock")) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        f => f?,
    };
    match file.try_lock() {
        Ok(()) => file.unlock().map(|()| Some(true)),
        Err(std::fs::TryLockError::WouldBlock) => Ok(Some(false)),
        // SMB says it like this.
        Err(std::fs::TryLockError::Error(e)) if e.kind() == std::io::ErrorKind::PermissionDenied => Ok(Some(false)),
        Err(std::fs::TryLockError::Error(e)) => Err(e),
    }
}

impl Proof {
    pub(super) fn is_unseen(&self) -> bool {
        matches!(self, Self::Unseen(_) | Self::Copy(_))
    }

    pub(super) fn warning(&self) -> Option<String> {
        match self {
            Self::Untried | Self::Fine(_) => None,
            Self::Unknown(why) => Some(format!("It is not known whether this node sees the locks of the others here: {why}. Until it is, do not move machines between them without their disks")),
            Self::Unseen(who) => Some(format!("This node does not see the lock that {who} holds here, so nothing stops both from writing to a disk at once. {CURE}. Until then its machines cannot move to another node without their disks, nor start there if this one fails, unless they were already protected")),
            Self::Copy(who) => Some(format!("This and the one that {who} uses are not the same: one is a copy of the other, with the same mark. Until only one is left, its machines cannot move to another node without their disks, nor start there if this one fails, unless they were already protected. Do not delete anything: see \"A copy of a storage location\" in the documentation")),
        }
    }
}

const CURE: &str = "Either the server keeps no locks, or one of the nodes mounts it without them (nolock, local_lock or nobrl)";

impl Site {
    /// The others are not folders: who may use one is known in another way.
    pub(super) fn has_a_lock(&self) -> bool {
        !self.is_pool() && !self.is_replicated()
    }
}

impl Manager {
    /// For another node. It holds nothing if what it has does not answer, or is no longer that one.
    pub(in crate::manager) async fn held_here(&self, mark: &str, look: Option<String>) -> Held {
        let server = self.storage.server.clone();
        let Some(site) = self.storage.sites().into_iter().find(|s| s.name().is_some() && s.has_a_lock() && s.mark() == mark) else {
            return Held { server, held: Some(false), sees: None };
        };
        if site.stuck.load(Ordering::Relaxed) {
            return Held { server, held: None, sees: None };
        }
        // It becomes a path.
        let look = look.filter(|l| l.split_once('/').is_some_and(|(s, f)| is_safe_name(s, 64) && is_safe_name(f, 64)));
        let (this, root, own) = (site.clone(), site.root().to_path_buf(), server.clone());
        let there = aside(Duration::from_secs(5), move || {
            let same = std::fs::read(root.join(MARK)).ok().and_then(|b| serde_json::from_slice::<Mark>(&b).ok()).is_some_and(|m| m.id == this.spec.id);
            // Our server may have forgotten it. Then it is taken again before the other one tries.
            let held = if same { this.still_holds(&root.join(FOLDER).join(&own)) } else { Some(false) };
            (same, look.and_then(|l| root.join(FOLDER).join(l).try_exists().ok()), held)
        });
        let Some((same, sees, held)) = there.await else { return Held { server, held: None, sees: None } };
        self.note_lapse(&site);
        // Not while the machines that may have lost the locks of their disks are not marked where the other nodes see it.
        let held = held.filter(|_| !site.lapse.is_untold());
        Held { server, held, sees: sees.filter(|_| same) }
    }

    /// With the ones that are paired. Those that are not are told only by their folder, and nobody can say whether they are alive.
    /// Not again if it was `known` with the same ones.
    pub(super) async fn prove_locks(&self, path: &Path, mark: &str, known: &Proof) -> Proof {
        let (folder, server) = (path.to_path_buf(), self.storage.server.clone());
        let there = match aside(PATIENCE, move || others(&folder, &server)).await {
            Some(Ok(l)) => l,
            Some(Err(e)) => return Proof::Unknown(format!("the folders of the others cannot be read: {e}")),
            None => return Proof::Unknown("the folder does not answer".into()),
        };
        let fine = Proof::Fine(there.clone());
        if there.is_empty() || *known == fine {
            return fine;
        }
        // One without an address cannot be asked from here: it proves it from its side.
        let peers: Vec<_> = self.nodes.peers().into_iter().filter(|p| p.address.is_some()).collect();
        let asked = join_all(peers.iter().map(|p| async move { (p, self.held_there(p, mark, None).await) })).await;
        let (mut silent, mut unseen, mut idle) = (vec![], vec![], false);
        for (p, said) in asked {
            match said {
                Ok(h) if !there.contains(&h.server) => {}
                Ok(h) if h.held == Some(true) => match self.prove_with(path, mark, p, &h.server).await {
                    Ok(None) => {}
                    Ok(Some(false)) => return Proof::Copy(p.name.clone()),
                    Ok(Some(true)) => unseen.push(p.name.clone()),
                    Err(e) => return Proof::Unknown(format!("the lock of {} cannot be tried: {e:#}", p.name)),
                },
                Ok(h) if h.held.is_none() => silent.push(p.name.clone()),
                // Its folder is there. It may be adding it now too, so it is not over.
                Ok(_) => idle = true,
                Err(_) => silent.push(p.name.clone()),
            }
        }
        match (unseen.is_empty(), silent.is_empty()) {
            (false, _) => Proof::Unseen(unseen.join(", ")),
            // One of the folders may be of the one that does not answer.
            (_, false) => Proof::Unknown(format!("another Oxhive has its folder there, and {} did not say whether it holds its lock. It may be off, not be reached from here, or have an earlier version", silent.join(", "))),
            _ if idle => Proof::Untried,
            _ => fine,
        }
    }

    /// Nothing if its lock is seen. If not, whether both have the same folder. It is taken twice, and the other one says after each
    /// that it still had it: it may have just let it go.
    async fn prove_with(&self, path: &Path, mark: &str, peer: &Peer, server: &str) -> anyhow::Result<Option<bool>> {
        for _ in 0..2 {
            let (folder, server) = (path.to_path_buf(), server.to_string());
            match aside(PATIENCE, move || takes(&folder, &server)).await.context("the folder does not answer")?? {
                Some(true) if self.held_there(peer, mark, None).await?.held == Some(true) => {}
                _ => return Ok(None),
            }
        }
        // Like the one of a move, which is also cleaned if we die here.
        let name = format!("{}/move-{}", self.storage.server, crate::auth::random_hex(16)?);
        let file = path.join(FOLDER).join(&name);
        let made = file.clone();
        aside(PATIENCE, move || File::options().write(true).create_new(true).open(made)?.sync_all()).await.context("the folder does not answer")??;
        let mut sees = Ok(None);
        // What it has in memory of that folder may be old.
        for n in 0..4 {
            if n > 0 {
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
            sees = self.held_there(peer, mark, Some(name.clone())).await.map(|h| h.sees);
            if matches!(sees, Ok(Some(true)) | Err(_)) {
                break;
            }
        }
        aside(PATIENCE, move || drop(std::fs::remove_file(file))).await;
        Ok(Some(sees?.context("it does not say whether it has the same folder")?))
    }

    #[cfg(test)]
    pub(in crate::manager) fn forget_proofs(&self) {
        self.storage.sites().iter().for_each(|s| *s.proof.lock().unwrap() = Proof::Untried);
    }

    /// Those not known yet, those with somebody new, and those that were wrong: whoever repaired it does not have to say so.
    pub(in crate::manager) async fn prove_all_locks(&self) {
        for s in self.storage.sites().into_iter().filter(|s| s.name().is_some() && s.has_a_lock()) {
            self.prove_site(&s).await;
        }
    }

    async fn prove_site(&self, s: &Site) {
        // One that does not answer has a thread waiting already.
        if s.stuck.load(Ordering::Relaxed) || !s.lock.try_lock().is_ok_and(|l| l.is_some()) {
            return;
        }
        let known = s.proof.lock().unwrap().clone();
        let proof = self.prove_locks(s.root(), s.mark(), &known).await;
        // That the other one is off now does not cure it. With a copy, only one of the two is left.
        if !matches!((&known, &proof), (Proof::Unseen(_), Proof::Unknown(_))) {
            *s.proof.lock().unwrap() = proof;
        }
    }

    /// Before something starts there, or has its disks used from two nodes: two nodes that add it at once do not see each other until the next look.
    pub(in crate::manager) async fn settle_locks(&self, s: &Site, limit: Duration) {
        if s.name().is_some() && s.has_a_lock() && *s.proof.lock().unwrap() == Proof::Untried && tokio::time::timeout(limit, self.prove_site(s)).await.is_err() {
            // Only once: from here on it is asked again with the rest.
            *s.proof.lock().unwrap() = Proof::Unknown("the other nodes did not answer in time".into());
        }
    }
}

/// Why a folder that is being added is refused.
pub(super) fn refusal(proof: &Proof) -> Option<String> {
    match proof {
        Proof::Unseen(who) => Some(format!("This node does not see the lock that {who} holds in that folder, so nothing would stop both from writing to a disk at once. {CURE}")),
        Proof::Copy(who) => Some(format!("That folder is a copy of the one that {who} is using now, with the same mark. If the copy takes its place, turn off or disconnect the original first and add it again. If you want both, rename {MARK} in the copy, and only there, and add it again. Do not delete anything")),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::tests::Folder;

    #[test]
    fn a_lock_that_somebody_holds_is_not_taken() {
        let d = Folder(std::env::temp_dir().join(format!("oxhive-locks-{}", crate::auth::random_hex(6).unwrap())));
        assert_eq!(others(&d.0, "me").unwrap(), [""; 0]);
        let theirs = d.0.join(FOLDER).join("other");
        std::fs::create_dir_all(&theirs).unwrap();
        std::fs::create_dir_all(d.0.join(FOLDER).join("me")).unwrap();
        assert_eq!(others(&d.0, "me").unwrap(), ["other"]);
        assert_eq!(takes(&d.0, "other").unwrap(), None);
        let held = File::create(theirs.join("lock")).unwrap();
        assert_eq!(takes(&d.0, "other").unwrap(), Some(true));
        held.try_lock().unwrap();
        assert_eq!(takes(&d.0, "other").unwrap(), Some(false));
        // It let it go each time.
        held.unlock().unwrap();
        assert_eq!((takes(&d.0, "other").unwrap(), takes(&d.0, "other").unwrap()), (Some(true), Some(true)));
        held.try_lock().unwrap();
    }
}
