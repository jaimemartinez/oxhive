//! Users, what each one may do, and the file that keeps them.

use crate::error::{Error, Result};
use crate::model::is_safe_name;
use anyhow::{Context, anyhow, ensure};
use argon2::password_hash::PasswordHash;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

/// The first administrator.
pub const FIRST: &str = "admin";
/// What Oxhive does on its own is logged under this name.
const RESERVED: &str = "oxhive";

/// Each role includes the ones before it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    Viewer,
    Operator,
    Administrator,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Access {
    pub role: Role,
    /// Null means every machine and the node itself. It has to be written out: forgetting it
    /// must not grant everything.
    #[serde(deserialize_with = "Option::deserialize")]
    pub vms: Option<BTreeSet<u32>>,
}

impl Access {
    pub fn nothing() -> Self {
        Self { role: Role::Viewer, vms: Some(BTreeSet::new()) }
    }

    pub fn sees(&self, vm: u32) -> bool {
        self.vms.as_ref().is_none_or(|l| l.contains(&vm))
    }

    pub fn everywhere(&self) -> bool {
        self.vms.is_none()
    }

    /// What both allow.
    pub fn and(&self, other: &Access) -> Access {
        let vms = match (&self.vms, &other.vms) {
            (Some(a), Some(b)) => Some(a & b),
            (a, b) => a.clone().or_else(|| b.clone()),
        };
        Access { role: self.role.min(other.role), vms }
    }

    pub fn forget(&mut self, vm: u32) {
        self.vms.as_mut().map(|l| l.remove(&vm));
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Totp {
    /// In base32. It cannot be stored hashed: codes are computed from it.
    pub secret: String,
    /// Step of the last code used.
    pub last: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Token {
    pub id: String,
    pub name: String,
    pub hash: String,
    pub created: u64,
    pub expires: Option<u64>,
    /// An upper limit: it never exceeds what its owner may do at each moment.
    pub access: Access,
}

/// Who somebody is for the company provider. The address and the name may be given to another
/// person one day; the issuer and the subject never.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Company {
    pub issuer: String,
    pub subject: String,
    /// Only to show it.
    pub label: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct User {
    /// Empty for those who only come from the company provider.
    pub hash: String,
    pub access: Access,
    #[serde(default)]
    pub disabled: bool,
    #[serde(default)]
    pub totp: Option<Totp>,
    /// Hashes of the recovery codes left.
    #[serde(default)]
    pub recovery: Vec<String>,
    #[serde(default)]
    pub tokens: Vec<Token>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub company: Option<Company>,
}

impl User {
    pub fn new(hash: String, access: Access) -> Self {
        Self { hash, access, disabled: false, totp: None, recovery: vec![], tokens: vec![], company: None }
    }

    /// Without a password here: the provider says who they are and what they may do.
    pub fn managed(&self) -> bool {
        self.hash.is_empty()
    }

    /// Whoever knew the password could have left these behind to come back.
    pub fn revoke(&mut self) {
        self.tokens.clear();
        if !self.managed() {
            self.company = None;
        }
    }

    /// One that depends on the provider does not count: the day it fails, nobody could get in.
    fn rules(&self) -> bool {
        !self.disabled && !self.managed() && self.access.role == Role::Administrator && self.access.everywhere()
    }
}

pub type Users = BTreeMap<String, User>;

pub fn first(hash: String) -> Users {
    [(FIRST.into(), User::new(hash, Access { role: Role::Administrator, vms: None }))].into()
}

/// Lowercase only, so that `Admin` cannot pass for `admin`.
pub fn check_name(name: &str) -> Result<()> {
    if is_safe_name(name, 32) && !name.bytes().any(|b| b.is_ascii_uppercase()) && name != RESERVED {
        return Ok(());
    }
    Err(Error::bad("Invalid user name: up to 32 lowercase letters, digits, '.', '-' or '_'"))
}

pub fn file(data: &Path) -> PathBuf {
    data.join("users.json")
}

/// What is given apart, to groups or over everything, does not count: it lives in another file.
pub fn check_left(users: &Users) -> Result<()> {
    if users.values().any(User::rules) {
        return Ok(());
    }
    Err(Error::conflict("At least one enabled administrator of everything, with a password here, must remain"))
}

/// Every change goes through here, so nobody can lock everyone out.
pub fn save(file: &Path, users: &Users) -> Result<()> {
    check_left(users)?;
    Ok(crate::manager::write_atomic(file, &serde_json::to_vec_pretty(users)?)?)
}

/// `None` on first start. A damaged file is an error, never a fresh start.
pub fn load(data: &Path) -> anyhow::Result<Option<Users>> {
    let (file, old) = (file(data), data.join("admin.hash"));
    let users: Users = match std::fs::read(&file) {
        Ok(b) => serde_json::from_slice(&b).context("users.json is damaged")?,
        Err(e) if e.kind() == ErrorKind::NotFound => {
            // Versions with a single user kept only its password.
            let hash = match std::fs::read_to_string(&old) {
                Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
                hash => hash.context("could not read admin.hash")?,
            };
            PasswordHash::new(&hash).map_err(|e| anyhow!("admin.hash is damaged: {e}"))?;
            let users = first(hash);
            // It is done again the next time.
            if let Err(e) = save(&file, &users) {
                eprintln!("Warning: users.json could not be written, and admin.hash counts until then: {}", e.message);
            }
            users
        }
        Err(e) => return Err(e).context("could not read users.json"),
    };
    for (name, u) in &users {
        if u.managed() && u.company.is_some() {
            continue;
        }
        PasswordHash::new(&u.hash).map_err(|e| anyhow!("users.json is damaged: password of {name}: {e}"))?;
    }
    ensure!(users.values().any(User::rules), "users.json has no enabled administrator with a password");
    // A forgotten old password must not come back if users.json is ever lost.
    let _ = std::fs::remove_file(old);
    Ok(Some(users))
}

pub fn forget_vm(users: &mut Users, vm: u32) {
    for u in users.values_mut() {
        u.access.forget(vm);
        u.tokens.iter_mut().for_each(|t| t.access.forget(vm));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn access(role: Role, vms: Option<&[u32]>) -> Access {
        Access { role, vms: vms.map(|v| v.iter().copied().collect()) }
    }

    #[test]
    fn combining_access_only_ever_narrows_it() {
        use Role::*;
        let all = access(Administrator, None);
        let some = access(Operator, Some(&[100, 101]));
        assert_eq!(all.and(&some), some);
        assert_eq!(some.and(&all), some);
        assert_eq!(some.and(&access(Viewer, Some(&[101, 102]))), access(Viewer, Some(&[101])));
        assert_eq!(some.and(&access(Operator, Some(&[200]))), access(Operator, Some(&[])));
        assert!(!access(Viewer, Some(&[])).sees(100), "an empty list is not everything");
    }

    #[test]
    fn leaving_out_the_list_of_machines_is_an_error() {
        assert!(serde_json::from_str::<Access>(r#"{"role":"viewer"}"#).is_err());
        assert!(serde_json::from_str::<Access>(r#"{"role":"viewer","vms":null}"#).unwrap().everywhere());
        assert!(serde_json::from_str::<Access>(r#"{"role":"root","vms":null}"#).is_err());
    }

    #[test]
    fn names_that_could_mislead_are_refused() {
        for good in ["ana", "ci-bot.2"] {
            check_name(good).unwrap();
        }
        for bad in ["", "Admin", "oxhive", "../x", "a b", "-a", "ádmin", &"a".repeat(33)] {
            assert!(check_name(bad).is_err(), "{bad}");
        }
    }
}
