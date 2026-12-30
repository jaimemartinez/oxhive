//! Linux for ARM on a node with an Intel or AMD processor, without translating all of it: a machine of the node's own kind, whose
//! system is made for ARM in its first start by `guest-arm.sh`. The design and what it gives are in docs/ARM.md.

use crate::api::{Accepted, App};
use crate::error::{Error, Result};
use crate::manager::{Manager, NewImport, door};
use crate::model::{Bus, Card};
use crate::seed::{NewGuest, Programs};
use crate::users_api::me;
use axum::extract::State;
use axum::routing::post;
use axum::{Json, Router};
use serde::Deserialize;
use std::sync::Arc;

/// Where both systems and all the packages fit for the while that they are together.
const LEAST_GIB: u64 = 10;
const LEAST_MIB: u64 = 1024;

#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
enum ArmSystem {
    #[serde(rename = "debian-13")]
    Debian13,
    #[serde(rename = "ubuntu-24.04")]
    Ubuntu2404,
}

/// Those that this node can make: none if it is ARM itself, where any system for ARM runs as it is.
pub fn systems() -> &'static [&'static str] {
    if cfg!(target_arch = "aarch64") { &[] } else { &["debian-13", "ubuntu-24.04"] }
}

impl ArmSystem {
    /// The name that its image has here, its address, and the list of sums that its authors publish beside it.
    fn image(self) -> (&'static str, String, String) {
        let (name, at, file, sums) = match self {
            Self::Debian13 => ("debian-13-for-arm.qcow2", "https://cloud.debian.org/images/cloud/trixie/latest", "debian-13-generic-amd64.qcow2", "SHA512SUMS"),
            Self::Ubuntu2404 => ("ubuntu-24.04-for-arm.img", "https://cloud-images.ubuntu.com/releases/24.04/release", "ubuntu-24.04-server-cloudimg-amd64.img", "SHA256SUMS"),
        };
        (name, format!("{at}/{file}"), format!("{at}/{sums}"))
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NewLinux {
    #[serde(default)]
    id: Option<u32>,
    name: String,
    system: ArmSystem,
    /// `arm64`, or `armhf` for programs of 32 bits.
    programs: Programs,
    /// C and C++ compilers of the node's own kind, which write the same programs for ARM without being translated.
    #[serde(default)]
    compiler: bool,
    cores: u32,
    memory_mib: u64,
    disk_gib: u64,
    #[serde(default)]
    location: Option<String>,
    #[serde(default)]
    encrypted: Option<bool>,
    /// Its system is made with packages from the Internet: it needs a way out in its first start. Absent, one card by NAT.
    #[serde(default)]
    networks: Option<Vec<Card>>,
    guest: NewGuest,
    /// It is made for ARM in its first start.
    #[serde(default)]
    start: bool,
}

/// To be merged with the routes that need a session.
pub fn bridge() -> Router<App> {
    Router::new().route("/arm/linux", post(make))
}

async fn make(State(app): State<App>, Json(b): Json<NewLinux>) -> Result<Accepted> {
    if cfg!(target_arch = "aarch64") {
        return Err(Error::bad("This node is ARM itself: install the system for ARM as in any machine, and it runs at full speed"));
    }
    if b.disk_gib < LEAST_GIB || b.memory_mib < LEAST_MIB {
        return Err(Error::bad(format!("To make the system for ARM it needs {LEAST_GIB} GiB of disk and {LEAST_MIB} MiB of memory at least")));
    }
    b.guest.validate()?;
    let (tasks, user) = (app.tasks.clone(), me().user.clone());
    Ok(app.run("create Linux for ARM", b.id, |m| async move { m.make_linux(b, &tasks, &user).await.map(door::made) }))
}

impl Manager {
    async fn make_linux(self: &Arc<Self>, b: NewLinux, tasks: &Arc<crate::tasks::Tasks>, user: &str) -> Result<u32> {
        let (name, url, sums) = b.system.image();
        self.official_image(tasks, name, &url, &sums, user).await?;
        let new = NewImport {
            id: b.id, name: Some(b.name), cores: Some(b.cores), memory_mib: Some(b.memory_mib), bus: Some(Bus::Virtio),
            guest: Some(b.guest.with_programs(b.programs, b.compiler)), locations: vec![b.location], encrypted: b.encrypted, ..Default::default()
        };
        // The image stays, for the next one: what it brings is replaced by newer packages anyway.
        let id = self.import_kept(name.into(), new).await?;
        let rest = async {
            self.resize_disk(id, 0, b.disk_gib).await?;
            if let Some(networks) = b.networks {
                let mut settings = self.view(id)?.settings().clone();
                settings.networks = networks;
                door::settings(None, &mut settings)?;
                settings.validate()?;
                self.update(id, settings, false).await?;
            }
            Ok(())
        };
        if let Err(e) = rest.await {
            // Half of what was asked for is not a machine that somebody wants.
            let _ = self.delete(id).await;
            return Err(e);
        }
        if b.start {
            self.start(id).await?;
        }
        Ok(id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// With the flag C, QEMU runs as the user of the program's file and obeys the variables of whoever calls it: anybody would be root.
    #[test]
    fn who_translates_never_has_the_rights_of_another() {
        let rules: Vec<_> = include_str!("guest-arm.sh").lines().filter(|l| l.contains("echo \"$rule")).collect();
        assert!(rules.len() == 2 && rules.iter().all(|r| r.contains(":OPF\"")), "{rules:?}");
    }

    #[test]
    fn it_asks_for_what_it_knows() {
        let ask = |more: &str| serde_json::from_str::<NewLinux>(&format!(r#"{{"name":"a","system":"debian-13","programs":"arm64","cores":2,"memory_mib":2048,"disk_gib":20,"guest":{{"hostname":"a","user":"ana"}}{more}}}"#));
        let b = ask("").unwrap();
        assert!(b.system == ArmSystem::Debian13 && b.programs == Programs::Arm64 && !b.start && b.networks.is_none());
        assert!(ask(r#","system":"fedora-43""#).is_err() && ask(r#","image":"x""#).is_err());
        for s in [ArmSystem::Debian13, ArmSystem::Ubuntu2404] {
            let (name, url, sums) = s.image();
            crate::manager::check_image_name(name).unwrap();
            assert!(url.starts_with("https://") && sums.starts_with("https://") && url.contains("amd64"));
        }
    }
}
