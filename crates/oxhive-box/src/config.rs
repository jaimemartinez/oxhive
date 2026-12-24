//! What whoever starts this module decides. Nothing here can be asked for through the socket.

use crate::proto::{FIRST_ID, GIB};
use std::net::Ipv4Addr;
use std::path::PathBuf;

#[derive(Clone, Debug)]
pub struct Config {
    pub data: PathBuf,
    pub run: PathBuf,
    /// Three letters that begin the name of everything made in the kernel, to tell it from what is foreign.
    pub prefix: String,
    /// The user of the VM manager: nobody else is answered, besides root.
    pub uid: u32,
    /// First of the users of the node given to containers. By default above those that systemd
    /// takes for its own containers and those of `/etc/subuid`.
    pub base: u32,
    /// Of a /16, for the containers behind NAT.
    pub net: Ipv4Addr,
    /// Another place for the programs, before those of the system.
    pub tools: Option<PathBuf>,
    pub runtime: String,
    /// Registries of the local network without encryption, as `host:port`.
    pub plain: Vec<String>,
    /// Where the list of systems is.
    pub systems: String,
    /// This program: it runs itself for whatever is done without privileges.
    pub exe: PathBuf,
    /// With less than this free, the containers wait.
    pub reserve: u64,
}

pub const RANGE: u32 = 65536;
pub const BASE: u32 = 2_500_000_000;
pub const NET: Ipv4Addr = Ipv4Addr::new(10, 213, 0, 0);
pub const SYSTEMS: &str = "https://images.linuxcontainers.org";

impl Config {
    pub fn new(data: PathBuf, run: PathBuf, uid: u32, exe: PathBuf) -> Self {
        Self { data, run, prefix: "oxc".into(), uid, base: BASE, net: NET, tools: None, runtime: "runc".into(), plain: vec![], systems: SYSTEMS.into(), exe, reserve: GIB }
    }

    /// Root inside is this one outside. No two containers share any.
    pub fn owner(&self, id: u32) -> u32 {
        self.base + (id - FIRST_ID) * RANGE
    }

    /// Whoever downloads: a user that owns nothing, below those of the containers.
    pub fn fetcher(&self) -> u32 {
        self.base - 2
    }

    /// The address of the node towards a container, and that of the container.
    pub fn addresses(&self, id: u32) -> (Ipv4Addr, Ipv4Addr) {
        let of = u32::from(self.net) + (id - FIRST_ID) * 4;
        ((of + 1).into(), (of + 2).into())
    }

    /// Of a container in the kernel: its device, its service and its card.
    pub fn name(&self, id: u32) -> String {
        format!("{}-{id}", self.prefix)
    }

    pub fn volume(&self, name: &str) -> String {
        format!("{}-v-{name}", self.prefix)
    }

    pub fn dir(&self, id: u32) -> PathBuf {
        self.data.join("boxes").join(id.to_string())
    }

    /// Only root and the container itself get through this folder.
    pub fn cell(&self, id: u32) -> PathBuf {
        self.run.join("c").join(id.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proto::MOST;

    #[test]
    fn nobody_shares_users_nor_addresses() {
        let c = Config::new("/d".into(), "/r".into(), 1, "/x".into());
        let last = FIRST_ID + MOST - 1;
        assert_eq!(c.owner(FIRST_ID + 1) - c.owner(FIRST_ID), RANGE);
        assert!(c.owner(last).checked_add(RANGE).is_some() && c.fetcher() < c.owner(FIRST_ID));
        // Above what systemd-nspawn takes.
        assert!(c.fetcher() > 1_879_048_191);
        assert_eq!(c.addresses(FIRST_ID), ([10, 213, 0, 1].into(), [10, 213, 0, 2].into()));
        assert!(c.addresses(last).1.octets().starts_with(&[10, 213]));
    }
}
