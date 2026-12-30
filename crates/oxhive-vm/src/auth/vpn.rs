//! The devices of the users: they are worth what their owner is worth at each moment.

use super::*;
use crate::manager::careful::still;
use crate::access::{Permission::VmReach, What};
use crate::vpn::{DeviceOwner, Gate, Kin, PersonalDevice, RemoteAccess, Wanted, ask};
use tokio::sync::Notify;

/// Whoever has no password here proves who they are by having just signed in.
const JUST_NOW: u64 = 900;

/// Who a user is, for what has to end if it becomes another one or its password changes.
fn mark(u: &User) -> String {
    let who = u.company.as_ref().filter(|_| u.managed()).map(|c| (&c.issuer, &c.subject));
    digest(&json!([u.hash, who]).to_string())
}

fn kin(u: &User) -> Kin {
    match u.company.as_ref().filter(|_| u.managed()) {
        None => Kin::Local,
        Some(c) if from_directory(c) => Kin::Directory,
        Some(_) => Kin::Provider,
    }
}

impl State {
    /// Those of a user that are still of the same one, and why they wait if they do.
    fn devices_of(&self, name: &str) -> Option<(&User, &DeviceOwner, Option<String>)> {
        let u = self.users.get(name)?;
        let o = self.devices.file.people.get(name).filter(|o| o.mark == mark(u))?;
        let why = if u.disabled { Some("Its owner is disabled".into()) } else { o.waits(kin(u), now()) };
        Some((u, o, why))
    }

    /// Those from the directory that have some, to go on asking about them without a session.
    pub(super) fn in_directory(&self) -> impl Iterator<Item = &String> {
        self.devices.file.people.keys().filter(|n| self.devices_of(n).is_some_and(|(u, _, _)| kin(u) == Kin::Directory))
    }

    /// The settings of whoever answers for these have changed: they wait until it answers again.
    pub(super) fn doubt(&mut self, of: Kin) {
        let names: Vec<_> = self.devices.file.people.keys().filter(|n| self.users.get(*n).is_some_and(|u| kin(u) == of)).cloned().collect();
        for n in names {
            self.devices.touch(&n, |o| if of == Kin::Directory { o.confirmed = 0 } else { o.entered = 0 });
        }
    }

    fn reachable(&self, name: &str, u: &User, ids: &[u32]) -> BTreeSet<u32> {
        let rights = self.rights(name, u);
        ids.iter().copied().filter(|id| rights.may(VmReach, What::Machine(*id))).collect()
    }
}

fn view(d: &PersonalDevice, why: &Option<String>) -> Value {
    json!({ "id": d.id, "name": d.name, "key": d.key, "address": d.address, "created": d.created, "networks": d.networks, "waits": why })
}

impl Auth {
    pub fn gate(&self) -> &Gate {
        &self.gate
    }

    /// Told each time that somebody may have more or less than before.
    pub fn devices_changed(&self) -> Arc<Notify> {
        self.state().devices.changed.clone()
    }

    pub fn remote_access(&self) -> RemoteAccess {
        self.state().devices.file.settings.clone()
    }

    pub fn set_remote_access(&self, to: RemoteAccess) -> Result<()> {
        self.state().devices.edit(|f| {
            still(&f.settings)?;
            f.set(to)
        })
    }

    /// What has to be let in now. Nothing if it was never turned on: then the module is not even asked.
    pub fn let_in(&self, ids: &[u32]) -> Option<Value> {
        let s = self.state();
        let f = &s.devices.file;
        if *f == Default::default() {
            return None;
        }
        let good = f.people.keys().filter_map(|n| Some((n, s.devices_of(n)?))).filter(|(_, (_, _, why))| why.is_none());
        let all: Vec<_> = good.flat_map(|(n, (u, o, _))| {
            let machines = s.reachable(n, u, ids);
            o.devices.iter().map(move |d| (d, machines.clone()))
        }).collect();
        Some(ask(&f.settings, &all))
    }

    pub fn may_reach(&self, name: &str, ids: &[u32]) -> BTreeSet<u32> {
        let s = self.state();
        s.users.get(name).filter(|u| !u.disabled).map(|u| s.reachable(name, u, ids)).unwrap_or_default()
    }

    /// Whether they sign in with a provider, which cannot be asked about them afterwards.
    pub fn by_provider(&self, name: &str) -> bool {
        self.state().users.get(name).is_some_and(|u| kin(u) == Kin::Provider)
    }

    pub fn own_devices(&self, name: &str) -> Vec<Value> {
        let s = self.state();
        s.devices_of(name).map(|(_, o, why)| o.devices.iter().map(|d| view(d, &why)).collect()).unwrap_or_default()
    }

    /// Of everybody, for whoever manages the users.
    pub fn every_device(&self) -> Vec<Value> {
        let s = self.state();
        let all = s.devices.file.people.keys().filter_map(|n| Some((n, s.devices_of(n)?)));
        all.flat_map(|(n, (_, o, why))| o.devices.iter().map(move |d| {
            let mut v = view(d, &why);
            (v["user"], v["entered"]) = (json!(n), json!(o.entered));
            v
        }).collect::<Vec<_>>()).collect()
    }

    /// A session left open is not enough to leave a way in of one's own.
    pub fn add_device(&self, ip: IpAddr, who: &Identity, password: &str, second: &Second, wanted: Wanted) -> Result<PersonalDevice> {
        crate::vpn::read_key(wanted.key)?;
        let hash = self.prove_somehow(ip, who, password, second)?;
        let mut s = self.state();
        let u = s.users.get(&who.user).filter(|u| !u.disabled && u.hash == hash).ok_or_else(|| Error::conflict("Start again: your user has changed"))?;
        let (mark, id) = (mark(u), random_hex(6)?);
        if !s.devices.file.settings.on {
            return Err(Error::conflict("Remote access is off on this node"));
        }
        s.devices.edit(|f| f.add(&who.user, &mark, id, wanted))
    }

    /// Somebody with a company account has no password here: they must have signed in just now. Returns the hash of the one there is.
    fn prove_somehow(&self, ip: IpAddr, who: &Identity, password: &str, second: &Second) -> Result<String> {
        let mut s = self.state();
        if !user(&mut s.users, &who.user)?.managed() {
            drop(s);
            return self.prove(ip, who, password, second);
        }
        if !who.session.as_ref().and_then(|k| s.sessions.get(k)).is_some_and(|x| now() < x.began + JUST_NOW) {
            return Err(forbidden("Log out, sign in again with the company account and repeat this within 15 minutes: that proves that it is you"));
        }
        Ok(String::new())
    }

    /// For what cannot be undone.
    pub fn prove_again(&self, ip: IpAddr, who: &Identity, password: &str, second: &Second) -> Result<()> {
        self.prove_somehow(ip, who, password, second).map(|_| ())
    }

    /// Without the password: whoever has lost a phone is in a hurry. Returns its name.
    pub fn remove_device(&self, owner: &str, id: &str) -> Result<String> {
        self.state().devices.edit(|f| f.remove(owner, id))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::Engine;

    const DAY: u64 = 86400;

    fn lab() -> (Auth, PathBuf) {
        let data = std::env::temp_dir().join(format!("oxhive-devices-{}", random_hex(6).unwrap()));
        std::fs::create_dir_all(&data).unwrap();
        (Auth::load(&data).unwrap().0, data)
    }

    fn who(name: &str, session: Option<&str>, auth: &Auth) -> Identity {
        let s = auth.state();
        Identity { user: name.into(), access: s.rights(name, &s.users[name]), session: session.map(Into::into), token: None }
    }

    /// Lets in `name`, who signs in with an account of the company, from a session that is `age` seconds old.
    fn enter(auth: &Auth, name: &str, issuer: &str, age: u64) -> String {
        let mut s = auth.state();
        let company = Company { issuer: issuer.into(), subject: name.into(), label: name.into() };
        s.users.insert(name.into(), User { company: Some(company), ..User::new(String::new(), Access { role: users::Role::Viewer, vms: None }) });
        s.sessions.insert(name.into(), Session { user: name.into(), expires: now() + 999, by: Some(By::Company), confirmed: now(), began: now() - age, used: now(), touched: now(), going: Default::default() });
        name.into()
    }

    fn add(auth: &Auth, name: &str, n: u8) -> Result<PersonalDevice> {
        let key = base64::engine::general_purpose::STANDARD.encode([n; 32]);
        auth.add_device([127, 0, 0, 1].into(), &who(name, Some(name), auth), "", &Second { code: String::new(), passkey: None, at: None, browser: None }, Wanted { name: "phone", key: &key, networks: Default::default() })
    }

    fn count(auth: &Auth) -> usize {
        auth.let_in(&[100]).unwrap()["devices"].as_array().unwrap().len()
    }

    #[test]
    fn those_of_the_company_are_worth_what_it_says_of_their_owner() {
        let (auth, data) = lab();
        assert!(auth.let_in(&[100]).is_none(), "nothing is asked of the network if this was never used");
        auth.set_remote_access(RemoteAccess { on: true, address: "vpn.example.com".into(), ..Default::default() }).unwrap();
        enter(&auth, "ana", "https://id.example.com", 901);
        assert!(add(&auth, "ana", 1).unwrap_err().message.contains("sign in again"), "the session is too old to prove anything");
        enter(&auth, "ana", "https://id.example.com", 60);
        add(&auth, "ana", 1).unwrap();
        enter(&auth, "eva", &format!("{}example", crate::directory::ISSUER), 0);
        add(&auth, "eva", 2).unwrap();
        assert_eq!(count(&auth), 2);
        assert_eq!(auth.state().in_directory().cloned().collect::<Vec<_>>(), ["eva"]);

        // The directory does not answer; then it does.
        auth.state().devices.touch("eva", |o| o.confirmed -= 3600);
        assert_eq!(count(&auth), 1);
        assert!(auth.own_devices("eva")[0]["waits"].as_str().unwrap().contains("directory"));
        auth.state().devices.touch("eva", |o| o.confirmed = now());
        assert_eq!(count(&auth), 2);
        // Another directory answers for nobody until it has done so.
        auth.state().doubt(Kin::Directory);
        assert_eq!(count(&auth), 1);

        // A provider cannot be asked: they have to come.
        auth.state().devices.touch("ana", |o| o.entered -= 7 * DAY);
        assert_eq!(count(&auth), 0);
        Auth::open_session(&mut auth.state(), "ana", 60, Some(By::Company)).unwrap();
        assert_eq!(count(&auth), 1);

        // Somebody else with the same name.
        enter(&auth, "ana", "https://other.example.com", 0);
        assert_eq!((count(&auth), auth.own_devices("ana").len(), auth.every_device().len()), (0, 0, 1));

        // It is all still there after a restart.
        auth.state().devices.touch("eva", |o| o.confirmed = now());
        let file = crate::vpn::Devices::load(&data).unwrap().file;
        assert_eq!(file, auth.state().devices.file);
        let _ = std::fs::remove_dir_all(data);
    }
}
