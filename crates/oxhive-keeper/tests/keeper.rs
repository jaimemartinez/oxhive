//! The whole way: look, show, make, confirm and undo, in a folder with the tools of a node made up.
#![cfg(target_os = "linux")]

use oxhive_keeper::engine::Keeper;
use oxhive_keeper::host::Host;
use oxhive_keeper::proto::{Change, Ending, Fault, Part, Pending, Point, Power, Result, Step, Thing, Want};
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

const SSH: &str = "/etc/ssh/sshd_config.d/00-oxhive.conf";
const KEY: &str = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIExampleExampleExampleExampleExampleExampleEx ana\n";

struct Node {
    dir: PathBuf,
    k: Keeper,
}

impl Drop for Node {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// systemd, sshd and the rest, with their state in files next to them.
const SYSTEMCTL: &str = r#"
say() { echo "$*" >>"$D/calls"; }
f() { cat "$D/units/$1" 2>/dev/null; }
case $1 in
show) for u; do :; done; set -- $(f "$u"); [ -n "$1" ] || { echo LoadState=not-found; echo ActiveState=inactive; echo UnitFileState=; exit; }
  echo LoadState=loaded; echo ActiveState=$2; echo UnitFileState=$1 ;;
enable|disable) say "$1 $4"; set -- "$1" "$4" $(f "$4"); echo "${1}d $4" >"$D/units/$2" ;;
start|stop) say "$1 $3"; [ "$1" = start ] || [ ! -e "$D/made-meanwhile" ] || cp "$D/root/var/lib/oxhive-net/later" "$D/root/var/lib/oxhive-net/applied.json"; [ ! -e "$D/broken-$3" ] || { [ "$1" = stop ] || { echo "it does not start" >&2; exit 1; }; }
  v=inactive; [ "$1" = stop ] || v=active; set -- "$3" $(f "$3"); echo "$2 $v" >"$D/units/$1" ;;
--no-ask-password) [ ! -e "$D/held" ] || { echo "Operation inhibited by \"apt\"" >&2; exit 1; }; say "$2" ;;
reload|restart) say "$1 $3"; [ ! -e "$D/broken-$3" ] || { echo "it did not come back" >&2; exit 1; } ;;
esac
"#;
/// The first value counts: options, then the folder, then the file of the system.
const SSHD: &str = r#"
[ ! -e "$D/sshd-hangs" ] || exit 3
O=""; T=""; U=""
while [ $# -gt 0 ]; do case $1 in -t|-T) T=$1 ;; -o) O="$O$2
"; shift ;; -C) U=$2; shift ;; esac; shift; done
if [ "$T" = -t ]; then [ ! -e "$D/sshd-refuses" ] || { echo "line 1: bad" >&2; exit 1; }; exit 0; fi
{ printf %s "$O" | tr '=' ' '; cat "$D"/root/etc/ssh/sshd_config.d/*.conf "$D/root/etc/ssh/sshd_config" 2>/dev/null; echo "PasswordAuthentication yes
KbdInteractiveAuthentication no
PermitRootLogin prohibit-password
PubkeyAuthentication yes
StrictModes yes
AuthorizedKeysFile .ssh/authorized_keys"; } |
  grep -v '^#' | awk 'tolower($1) == "match" { exit } NF { k = tolower($1); if (!(k in s)) { s[k] = 1; $1 = k; print } }'
"#;
/// The table of ours is what was loaded last. `rules` are those of others.
const NFT: &str = r#"
ours() { sed -n 's/.* comment "\(.*\)"$/,{"rule":{"family":"inet","table":"oxhive_keeper","chain":"input","comment":"\1"}}/p' "$D/kernel" 2>/dev/null; }
case "$1 $2" in
"-c -f") [ ! -e "$D/nft-refuses" ] || { echo "syntax error" >&2; exit 1; } ;;
"-f "*) [ ! -e "$D/nft-fails" ] || { echo "no permission" >&2; exit 1; }; cp "$2" "$D/kernel" ;;
"-j list") echo "{\"nftables\":[{}"; ours; echo "]}" ;;
"-j -t") echo "{\"nftables\":[{}"; ours; cat "$D/rules" 2>/dev/null; echo "]}" ;;
esac
"#;
const SS: &str = r#"
while read -r kind at group; do echo "$kind LISTEN 0 9 $at *:* ino:1 sk:1 cgroup:$group <->"; done <"$D/open"
"#;
const TIMEDATECTL: &str = r#"
case "$1 $2" in
"show ") echo "Timezone=$(cat "$D/zone" 2>/dev/null || echo Etc/UTC)"; echo "NTPSynchronized=yes" ;;
"--no-ask-password set-timezone") echo "zone $3" >>"$D/calls"; [ ! -e "$D/zone-fails" ] || { echo "Failed to set time zone: Access denied" >&2; exit 1; }; echo "$3" >"$D/zone" ;;
*) exit 1 ;;
esac
"#;
const RESOLVECTL: &str = r#"
g=$(sed -n 's/^DNS=//p' "$D"/root/etc/systemd/resolved.conf.d/*.conf 2>/dev/null | tail -1)
case $1 in
dns) echo "Global: $g"; echo "Link 2 (eth0): 192.0.2.1" ;;
query) for n; do :; done; grep -qx "${g:-192.0.2.1} $n" "$D/finds" ;;
esac
"#;

impl Node {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("oxhive-keeper-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let n = Self { k: Keeper { host: Host { root: dir.join("root"), tools: Some(dir.join("tools")) }, dir: dir.join("data") }, dir };
        std::fs::create_dir_all(n.dir.join("units")).unwrap();
        std::fs::create_dir_all(n.dir.join("tools")).unwrap();
        for (tool, text) in [("systemctl", SYSTEMCTL), ("sshd", SSHD), ("resolvectl", RESOLVECTL), ("nft", NFT), ("ss", SS), ("timedatectl", TIMEDATECTL)] {
            let p = n.dir.join("tools").join(tool);
            std::fs::write(&p, format!("#!/bin/sh\nD='{}'\n{text}", n.dir.display())).unwrap();
            std::fs::set_permissions(&p, PermissionsExt::from_mode(0o755)).unwrap();
        }
        n.put("/etc/passwd", "root:x:0:0::/root:/bin/bash\noxhive:x:997:997::/var/lib/oxhive:/usr/sbin/nologin\nana:x:1000:1000::/home/ana:/bin/bash\n");
        n.put("/etc/shadow", "root:!:1::::::\nana:$y$a:1::::::\n");
        n.put("/etc/group", "sudo:x:27:ana\nana:x:1000:\n");
        n.put("/etc/sudoers", "%sudo ALL=(ALL:ALL) ALL\n");
        n.put("/usr/bin/sudo", "");
        n.put("/etc/ssh/sshd_config", "");
        n.open("");
        n.unit("ssh.service", "enabled active");
        n
    }

    fn put(&self, path: &str, text: &str) {
        let p = self.k.host.at(path);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, text).unwrap();
        for d in p.ancestors().take_while(|d| *d != self.dir) {
            std::fs::set_permissions(d, PermissionsExt::from_mode(if d.is_dir() { 0o755 } else { 0o644 })).unwrap();
        }
    }

    fn unit(&self, name: &str, state: &str) {
        std::fs::write(self.dir.join("units").join(name), state).unwrap();
    }

    /// `tcp *:80 web.service`: what answers to the network.
    fn open(&self, l: &str) {
        std::fs::write(self.dir.join("open"), l.lines().map(|l| l.rsplit_once(' ').map(|(a, u)| format!("{a} /system.slice/{u}\n")).unwrap()).collect::<String>()).unwrap();
    }

    fn flag(&self, name: &str) {
        std::fs::write(self.dir.join(name), "").unwrap();
    }

    fn calls(&self) -> String {
        std::fs::read_to_string(self.dir.join("calls")).unwrap_or_default()
    }

    fn key(&self) {
        self.put("/home/ana/.ssh/authorized_keys", KEY);
    }

    fn point(&self, id: &str, want: &Want) -> Point {
        let all = self.k.look(want).unwrap().points;
        all.iter().find(|p| p.id == id).unwrap_or_else(|| panic!("{id}: {all:?}")).clone()
    }

    fn show(&self, thing: Thing, points: &[&str], want: &Want) -> Result<Change> {
        self.k.show(thing, &points.iter().map(|p| p.to_string()).collect::<Vec<_>>(), want, &[], None)
    }

    fn make(&self, c: &Change, want: &Want) -> Result<Option<Pending>> {
        self.k.make_it(c.thing, &c.points, want, &[], None, &c.sum, 60, None, "ana", &|_| Ok(()))
    }

    fn back(&self, thing: Thing, c: &Change) -> Option<Pending> {
        self.k.back(thing, &c.sum, 60, None, "ana", &|_| Ok(())).unwrap()
    }

    fn file(&self, path: &str) -> Option<String> {
        self.k.host.read(path).unwrap()
    }

    /// As if the time had run out, or the node had restarted.
    fn journal(&self, key: &str, value: serde_json::Value) {
        let p = self.k.dir.join("journal.json");
        let mut j: serde_json::Value = serde_json::from_slice(&std::fs::read(&p).unwrap()).unwrap();
        j[key] = value;
        std::fs::write(&p, j.to_string()).unwrap();
    }
}

const NONE: Want = Want { ntp: vec![], dns: vec![], ksm: None, zone: None };

#[test]
fn passwords_are_not_turned_off_if_that_leaves_nobody() {
    let n = Node::new("keyless");
    let why = |n: &Node| n.point("ssh.password", &NONE).unfixed;
    assert!(why(&n).unwrap().contains("only ana can enter"));
    assert!(matches!(n.show(Thing::Ssh, &["ssh.password"], &NONE), Err(Fault::Refused(_))));
    // Each of these is a key that sshd would not take, or somebody who could do nothing with it.
    n.key();
    assert_eq!(why(&n), None);
    n.k.host.at("/home/ana/.ssh/authorized_keys").set_permissions_to(0o666);
    assert!(why(&n).is_some(), "others can write it");
    n.key();
    n.put("/etc/ssh/sshd_config", "AuthorizedKeysFile /etc/ssh/keys/%u\n");
    assert!(why(&n).is_some(), "it is not the file that is read");
    n.put("/etc/ssh/sshd_config", "AuthenticationMethods publickey,password password\n");
    assert!(why(&n).is_some(), "the key is not enough");
    n.put("/etc/ssh/sshd_config", "");
    n.put("/home/ana/.ssh/authorized_keys", &format!("command=\"rsync\" {KEY}"));
    assert!(why(&n).is_some(), "it opens no terminal");
    // Nobody enters now either, so nobody is left out.
    n.put("/etc/ssh/sshd_config", "AllowUsers bo\n");
    assert_eq!(why(&n), None);
    n.put("/etc/ssh/sshd_config", "Match Address 192.0.2.0/24\n  PasswordAuthentication yes\n");
    assert!(why(&n).unwrap().contains("exception"));
}

trait Mode {
    fn set_permissions_to(&self, mode: u32);
}
impl Mode for PathBuf {
    fn set_permissions_to(&self, mode: u32) {
        std::fs::set_permissions(self, PermissionsExt::from_mode(mode)).unwrap();
    }
}

#[test]
fn what_is_accepted_is_what_was_shown() {
    let n = Node::new("sum");
    n.key();
    let c = n.show(Thing::Ssh, &["ssh.password"], &NONE).unwrap();
    assert!(c.guarded);
    assert!(matches!(&c.steps[..], [Step::File { path, before: None, after: Some(t) }] if path == SSH && t.contains("\nPasswordAuthentication no\n") && !t.contains("PermitRootLogin")));
    assert_eq!(n.file(SSH), None, "to show it touches nothing");
    let other = Change { sum: "0".repeat(64), ..c.clone() };
    assert!(matches!(n.make(&other, &NONE), Err(Fault::Refused(_))));
    // Without the key of a moment ago it is another change.
    n.put("/root/.ssh/authorized_keys", KEY);
    assert!(matches!(n.make(&c, &NONE), Err(Fault::Refused(m)) if m.contains("Look at it again")));
    assert!(matches!(n.show(Thing::Ssh, &["ssh.password; id"], &NONE), Err(Fault::Refused(_))));
    assert!(matches!(n.show(Thing::Users, &["users.admins"], &NONE), Err(Fault::Refused(_))));
    assert_eq!((n.file(SSH), n.calls()), (None, String::new()));
}

#[test]
fn made_confirmed_and_undone() {
    let n = Node::new("whole");
    n.key();
    n.put("/etc/ssh/sshd_config", "PermitRootLogin yes\n");
    let c = n.show(Thing::Ssh, &["ssh.password"], &NONE).unwrap();
    let p = n.make(&c, &NONE).unwrap().unwrap();
    assert_eq!((n.calls().as_str(), p.by.as_str()), ("reload ssh.service\n", "ana"));
    assert!(n.k.look(&NONE).unwrap().pending.is_some());
    // Nothing on top of one that waits, and only that one can be confirmed.
    let root = n.show(Thing::Ssh, &["ssh.root"], &NONE).unwrap();
    assert!(matches!(n.make(&root, &NONE), Err(Fault::Refused(m)) if m.contains("waits")));
    assert!(n.k.confirm("0000", "bo").is_err());
    n.k.confirm(&p.id, "bo").unwrap();
    let last = &n.k.look(&NONE).unwrap().last[0];
    assert_eq!((last.how, last.by.as_str()), (Ending::Confirmed, "bo"));
    assert_eq!(n.point("ssh.password", &NONE).good, Some(true));
    // The second one keeps what the first one did, and both go back at once.
    let p = n.make(&root, &NONE).unwrap().unwrap();
    n.k.confirm(&p.id, "ana").unwrap();
    assert!(n.file(SSH).unwrap().contains("PasswordAuthentication no\nKbdInteractiveAuthentication no\nPermitRootLogin prohibit-password\n"));
    let back = n.k.show_back(Thing::Ssh).unwrap();
    assert!(matches!(&back.steps[..], [Step::File { before: Some(_), after: None, .. }]));
    n.back(Thing::Ssh, &back);
    assert_eq!(n.file(SSH), None);
    let s = n.k.look(&NONE).unwrap();
    assert!(s.undo.is_empty() && s.last[0].how == Ending::Returned && n.point("ssh.root", &NONE).good == Some(false));
}

#[test]
fn what_somebody_changed_later_is_not_undone() {
    let n = Node::new("theirs");
    n.key();
    let p = n.make(&n.show(Thing::Ssh, &["ssh.password"], &NONE).unwrap(), &NONE).unwrap().unwrap();
    n.k.confirm(&p.id, "ana").unwrap();
    let mine = n.file(SSH).unwrap() + "Port 2222\n";
    n.put(SSH, &mine);
    assert!(matches!(n.k.show_back(Thing::Ssh), Err(Fault::Refused(m)) if m.contains("somebody changed")));
    assert_eq!(n.file(SSH), Some(mine));
    // Nor a file that was there before with that name.
    let n = Node::new("before");
    n.key();
    n.put(SSH, "Port 2222\n");
    assert!(matches!(n.show(Thing::Ssh, &["ssh.password"], &NONE), Err(Fault::Refused(m)) if m.contains("somebody else")));
}

#[test]
fn if_nobody_confirms_it_is_undone() {
    let n = Node::new("silent");
    n.key();
    let c = n.show(Thing::Ssh, &["ssh.password"], &NONE).unwrap();
    let boot = std::fs::read_to_string("/proc/sys/kernel/random/boot_id").unwrap().trim().to_string();
    for (key, value) in [("until", serde_json::json!(1)), ("boot", serde_json::json!("another")), ("until", serde_json::Value::Null)] {
        let p = n.make(&c, &NONE).unwrap().unwrap();
        assert!(n.file(SSH).is_some());
        // The one that waits goes on after a restart of the service only.
        assert_eq!(n.k.recover().unwrap(), Some(p.id.clone()), "{boot}");
        n.journal(key, value);
        assert!(n.k.confirm(&p.id, "ana").is_err(), "it is late");
        assert_eq!(n.k.recover().unwrap(), None);
        assert_eq!(n.file(SSH), None);
        assert_eq!(n.k.look(&NONE).unwrap().last[0].how, Ending::Expired);
    }
    // The process apart does the same.
    let p = n.make(&c, &NONE).unwrap().unwrap();
    n.journal("until", serde_json::json!(1));
    n.k.watch(&p.id).unwrap();
    assert_eq!(n.file(SSH), None);
    assert!(n.calls().ends_with("reload ssh.service\n"));
}

#[test]
fn whatever_fails_leaves_all_as_it_was() {
    let n = Node::new("fails");
    n.key();
    let c = n.show(Thing::Ssh, &["ssh.password"], &NONE).unwrap();
    let nobody = n.k.make_it(c.thing, &c.points, &NONE, &[], None, &c.sum, 60, None, "ana", &|_| Err("no process".into()));
    assert!(matches!(nobody, Err(Fault::Failed(m)) if m.contains("nothing was changed")));
    // sshd does not take the file: it is not even told to read it.
    n.flag("sshd-refuses");
    assert!(matches!(n.make(&c, &NONE), Err(Fault::Failed(m)) if m.contains("bad") && m.contains("as it was")));
    assert_eq!(n.calls(), "reload ssh.service\n", "only to go back");
    std::fs::remove_file(n.dir.join("sshd-refuses")).unwrap();
    assert_eq!((n.file(SSH), n.k.look(&NONE).unwrap().pending), (None, None));
    // It does not come back: neither forth nor back. It stays written down, and is tried again.
    n.flag("broken-ssh.service");
    assert!(matches!(n.make(&c, &NONE), Err(Fault::Failed(m)) if m.contains("tried again")));
    std::fs::remove_file(n.dir.join("broken-ssh.service")).unwrap();
    assert_eq!(n.k.recover().unwrap(), None);
    assert_eq!(n.file(SSH), None);
    assert!(n.make(&c, &NONE).is_ok());
}

#[test]
fn servers_of_names_that_do_not_find_the_same_are_undone() {
    let n = Node::new("names");
    n.unit("systemd-resolved.service", "enabled active");
    n.put("/run/systemd/resolve/stub-resolv.conf", "nameserver 127.0.0.53\n");
    std::os::unix::fs::symlink("../run/systemd/resolve/stub-resolv.conf", n.k.host.at("/etc/resolv.conf")).unwrap();
    n.put("/etc/apt/sources.list.d/debian.sources", "Types: deb\nURIs: https://updates.example.com/debian\n");
    std::fs::write(n.dir.join("finds"), "192.0.2.1 updates.example.com\n198.51.100.2 updates.example.com\n").unwrap();
    let want = |a: &str| Want { dns: vec![a.parse().unwrap()], ..NONE };
    let bad = want("198.51.100.1");
    let c = n.show(Thing::Names, &["names.dns"], &bad).unwrap();
    assert!(c.guarded && c.names == ["updates.example.com"]);
    assert!(matches!(n.make(&c, &bad), Err(Fault::Failed(m)) if m.contains("updates.example.com was found before")));
    assert_eq!(n.file("/etc/systemd/resolved.conf.d/90-oxhive.conf"), None);
    let good = want("198.51.100.2");
    let p = n.make(&n.show(Thing::Names, &["names.dns"], &good).unwrap(), &good).unwrap().unwrap();
    n.k.confirm(&p.id, "ana").unwrap();
    assert_eq!(n.point("names.dns", &good).good, Some(true));
    // To undo it can cut the way too: if nobody confirms, what was confirmed stays.
    const FILE: &str = "/etc/systemd/resolved.conf.d/90-oxhive.conf";
    let how = || n.k.look(&good).unwrap().last[0].how;
    let c = n.k.show_back(Thing::Names).unwrap();
    n.back(Thing::Names, &c).expect("it waits");
    assert_eq!(n.file(FILE), None);
    n.journal("until", serde_json::json!(1));
    n.k.recover().unwrap();
    assert!(n.file(FILE).is_some() && how() == Ending::Expired);
    let p = n.back(Thing::Names, &n.k.show_back(Thing::Names).unwrap()).unwrap();
    n.k.confirm(&p.id, "ana").unwrap();
    assert_eq!((n.file(FILE), how()), (None, Ending::Returned));
    assert!(matches!(n.k.show_back(Thing::Names), Err(Fault::Refused(_))));
    // All of it is in the record of the keeper, with what there was.
    let log = n.k.log();
    let what: Vec<_> = log.lines().map(|l| serde_json::from_str::<serde_json::Value>(l).unwrap()).collect();
    let what: Vec<_> = what.iter().map(|l| (l["what"].as_str().unwrap(), l["by"].as_str().unwrap())).collect();
    assert_eq!(what, [("begun", "ana"), ("failed", "ana"), ("begun", "ana"), ("confirmed", "ana"), ("begun", "ana"), ("expired", ""), ("begun", "ana"), ("confirmed", "ana")]);
    assert!(log.contains("DNS=198.51.100.2"));
    // Without it, nothing is done.
    std::fs::remove_file(n.k.dir.join("log.jsonl")).unwrap();
    std::fs::create_dir(n.k.dir.join("log.jsonl")).unwrap();
    assert!(matches!(n.make(&n.show(Thing::Names, &["names.dns"], &good).unwrap(), &good), Err(Fault::Failed(m)) if m.contains("nothing was changed")));
    assert_eq!(n.file(FILE), None);
    // Without systemd-resolved it is not ours to write.
    std::fs::remove_file(n.k.host.at("/etc/resolv.conf")).unwrap();
    n.put("/etc/resolv.conf", "nameserver 192.0.2.1\n");
    assert!(!n.point("names.dns", &good).fix);
}

#[test]
fn a_time_zone_is_chosen_by_somebody() {
    let n = Node::new("zone");
    let of = |z: &str| Want { zone: Some(z.into()), ..NONE };
    let is = |w: &Want| { let p = n.point("time.zone", w); (p.is, p.good, p.fix) };
    assert_eq!(is(&NONE), ("UTC, chosen by nobody".into(), Some(false), false), "without the list there is nothing to choose from");
    for z in ["Etc/UTC", "America/Bogota", "Asia/Kolkata"] {
        n.put(&format!("/usr/share/zoneinfo/{z}"), "TZif2");
    }
    assert_eq!(is(&NONE), ("UTC, chosen by nobody".into(), Some(false), true));
    let show = |z: &str| n.show(Thing::Time, &["time.zone"], &of(z));
    assert!(matches!(n.show(Thing::Time, &["time.zone"], &NONE), Err(Fault::Refused(e)) if e.contains("nobody has chosen")));
    assert!(matches!(show("America/Nowhere"), Err(Fault::Refused(e)) if e.contains("does not know")));
    assert!(matches!(show("America"), Err(Fault::Refused(_))), "a folder is not one");
    assert!(show("../../../etc/passwd").is_err());

    // UTC is a choice too, and then there is nothing to undo.
    let c = show("UTC").unwrap();
    assert_eq!(n.make(&c, &of("UTC")).unwrap(), None);
    assert_eq!((is(&of("UTC")).1, n.k.look(&NONE).unwrap().undo), (Some(true), vec![]));

    let c = show("America/Bogota").unwrap();
    assert_eq!((c.steps.clone(), c.guarded, c.wake.len()), (vec![Step::Zone { before: "Etc/UTC".into(), after: "America/Bogota".into() }], false, 0));
    assert!(n.k.make_it(c.thing, &c.points, &of("Asia/Kolkata"), &[], None, &c.sum, 60, None, "ana", &|_| Ok(())).is_err(), "another one than the one that was shown");
    assert_eq!(n.make(&c, &of("America/Bogota")).unwrap(), None);
    assert_eq!(is(&of("America/Bogota")), ("America/Bogota".into(), Some(true), true));
    assert_eq!(is(&of("Asia/Kolkata")).1, Some(false), "somebody changed it from the console");
    // The oldest is the one that comes back.
    let c = show("Asia/Kolkata").unwrap();
    n.make(&c, &of("Asia/Kolkata")).unwrap();
    let back = n.k.show_back(Thing::Time).unwrap();
    assert_eq!(back.steps, [Step::Zone { before: "Asia/Kolkata".into(), after: "Etc/UTC".into() }]);
    assert_eq!(n.back(Thing::Time, &back), None);
    assert_eq!(is(&NONE).0, "UTC, chosen by nobody");

    n.flag("zone-fails");
    let c = show("Asia/Kolkata").unwrap();
    assert!(matches!(n.make(&c, &of("Asia/Kolkata")), Err(Fault::Failed(e)) if e.contains("all is as it was") && e.contains("Access denied")));
    assert_eq!(is(&NONE).0, "UTC, chosen by nobody");
}

#[test]
fn services_go_back_to_how_they_were() {
    let n = Node::new("services");
    for (u, s) in [("oxhive-machines.service", "enabled active"), ("oxhive-node.service", "disabled inactive"), ("oxhive-update.service", "masked inactive"), ("telnet.socket", "enabled active")] {
        n.unit(u, s);
    }
    assert!(!n.point("services.oxhive-update.service", &NONE).fix, "somebody masked it");
    let c = n.show(Thing::Services, &["services.oxhive-node.service", "services.telnet.socket"], &NONE).unwrap();
    assert!(!c.guarded);
    // One of the two does not start: the other one is put back too.
    n.flag("broken-oxhive-node.service");
    assert!(matches!(n.make(&c, &NONE), Err(Fault::Failed(m)) if m.contains("does not start")));
    let state = |u: &str| std::fs::read_to_string(n.dir.join("units").join(u)).unwrap().trim().to_string();
    assert_eq!((state("oxhive-node.service"), state("telnet.socket")), ("disabled inactive".into(), "enabled active".into()));
    std::fs::remove_file(n.dir.join("broken-oxhive-node.service")).unwrap();
    assert_eq!(n.make(&c, &NONE).unwrap(), None, "it cuts nothing, so nobody has to confirm it");
    assert_eq!((state("oxhive-node.service"), state("telnet.socket")), ("enabled active".into(), "disabled inactive".into()));
    n.back(Thing::Services, &n.k.show_back(Thing::Services).unwrap());
    assert_eq!((state("oxhive-node.service"), state("telnet.socket")), ("disabled inactive".into(), "enabled active".into()));
}

#[test]
fn users_are_told_without_their_secrets() {
    let n = Node::new("users");
    n.put("/etc/passwd", "root:x:0:0::/root:/bin/bash\ntoor:x:0:0::/root:/bin/sh\nana:x:1000:1000::/home/ana:/bin/bash\nbo:x:1001:1001::/home/bo:/bin/bash\n");
    n.put("/etc/shadow", "root:$y$secret:1::::::\nana:$y$a:1::::::\nbo::1::::::\n");
    let all = n.k.look(&NONE).unwrap();
    assert!(!serde_json::to_string(&all).unwrap().contains("$y$"));
    assert_eq!((n.point("users.root", &NONE).is.as_str(), n.point("users.open", &NONE).is.as_str(), n.point("users.admins", &NONE).is.as_str()), ("toor", "bo", "ana"));
    std::fs::remove_file(n.k.host.at("/etc/shadow")).unwrap();
    assert_eq!(n.point("users.open", &NONE).good, None, "what is not read is not known");
}

#[test]
fn only_the_fixes_of_this_version_of_debian_install_themselves() {
    let n = Node::new("updates");
    n.put("/etc/os-release", "NAME=x\nID=ubuntu\nID_LIKE=debian\n");
    assert!(n.point("updates.on", &NONE).unfixed.unwrap().contains("not Debian"));
    for id in ["debian", "oxhive"] {
        n.put("/etc/os-release", &format!("NAME=x\nID={id}\nID_LIKE=debian\nVERSION_CODENAME=trixie\n"));
        assert!(n.point("updates.on", &NONE).unfixed.unwrap().contains("apt install"), "{id}");
    }
    assert!(n.point("updates.on", &NONE).unfixed.unwrap().contains("unattended-upgrades"));
    n.put("/usr/bin/unattended-upgrade", "");
    let tool = n.dir.join("tools/apt-config");
    let ours = n.k.host.at("/etc/apt/apt.conf.d/99oxhive");
    // As apt says it. The file of ours is the last one that is read.
    let system = |origins: &[&str]| {
        let origins: String = origins.iter().map(|o| format!("echo 'Unattended-Upgrade::Origins-Pattern:: \"{o}\";'\n")).collect();
        std::fs::write(&tool, format!("#!/bin/sh\nf='{}'\n\
            if grep -qs Pattern \"$f\"; then grep -o '\"origin=[^\"]*\"' \"$f\" | sed 's/.*/Unattended-Upgrade::Origins-Pattern:: &;/'\nelse :\n{origins}fi\n\
            if grep -qs Periodic \"$f\"; then echo 'APT::Periodic::Update-Package-Lists \"1\";'; echo 'APT::Periodic::Unattended-Upgrade \"1\";'; fi\n", ours.display())).unwrap();
        tool.set_permissions_to(0o755);
    };
    n.unit("apt-daily.timer", "enabled active");
    n.unit("apt-daily-upgrade.timer", "disabled inactive");
    let is = |id| n.point(id, &NONE).good;
    let (security, same) = ("origin=Debian,codename=${distro_codename}-security,label=Debian-Security", "origin=Debian,codename=${distro_codename},label=Debian");
    for (origins, good) in [
        // What the package of Debian brings.
        (&[same, "origin=Debian,codename=${distro_codename},label=Debian-Security", security][..], true),
        (&["o=Debian,n=trixie,l=Debian", security], true),
        (&[], false),
        // The fixes of QEMU do not come by it.
        (&[security], false),
        (&[same], false),
        // Another version, now or one day.
        (&[same, security, "origin=Debian,codename=forky,label=Debian"], false),
        (&[same, security, "o=Debian,a=stable"], false),
        (&[same, security, "origin=Debian,codename=${distro_codename}-proposed-updates"], false),
        (&[same, security, "origin=*"], false),
        (&[same, security, "origin=Somebody,codename=trixie,label=Debian"], false),
    ] {
        system(origins);
        assert_eq!(is("updates.only"), Some(good), "{origins:?}");
    }
    assert_eq!((is("updates.on"), is("updates.restart")), (Some(false), Some(true)));
    let c = n.show(Thing::Updates, &["updates.on"], &NONE).unwrap();
    n.make(&c, &NONE).unwrap();
    assert_eq!((is("updates.on"), is("updates.only")), (Some(true), Some(false)));
    n.make(&n.show(Thing::Updates, &["updates.only"], &NONE).unwrap(), &NONE).unwrap();
    assert_eq!((is("updates.on"), is("updates.only")), (Some(true), Some(true)));
    let text = std::fs::read_to_string(&ours).unwrap();
    assert!(text.contains(same) && text.contains(security) && text.matches("origin=").count() == 2, "{text}");
    // The image is born with the same file, so what it changes is told, and undone, as if it had been made here.
    let image = include_str!("../../../packaging/iso/updates.conf");
    assert!(text.lines().all(|l| image.lines().any(|i| i == l)), "{text}");
    assert_eq!(image.lines().find(|l| !text.lines().any(|t| t == *l)), Some("Unattended-Upgrade::Automatic-Reboot \"false\";"));
}

const FIRE: &str = "/var/lib/oxhive-keeper/firewall.nft";

#[test]
fn what_nobody_needs_is_closed_and_nothing_else() {
    let n = Node::new("fire");
    let is = |id: &str| n.point(id, &NONE);
    assert_eq!(is("firewall.open").good, Some(true));
    let old = "tcp *:111 rpcbind.socket\nudp *:111 rpcbind.service\ntcp *:22 ssh.service\ntcp *:8006 oxhive.service\nudp *:51820 oxhive-net.service\nudp *:68 networking.service\ntcp *:80 web.service\n";
    n.open(old);
    let fire: Vec<_> = n.k.look(&NONE).unwrap().points.into_iter().filter(|p| p.id.starts_with("firewall.")).map(|p| p.id).collect();
    assert_eq!(fire, ["firewall.rpcbind", "firewall.web"], "neither SSH, nor ours, nor how the node gets its address");
    assert_eq!(is("firewall.rpcbind").is, "Open to the network: TCP 111, UDP 111");
    assert!(n.show(Thing::Firewall, &["firewall.oxhive"], &NONE).is_err());

    let c = n.show(Thing::Firewall, &["firewall.rpcbind"], &NONE).unwrap();
    assert!(c.guarded);
    let Step::File { after: Some(text), .. } = &c.steps[0] else { panic!() };
    assert!(text.contains("policy accept") && text.contains("ct state established,related accept") && text.contains("tcp dport 111 drop") && !text.contains(" 80 ") && !text.contains(" 22 "), "{text}");
    for bad in ["nft-refuses", "nft-fails"] {
        n.flag(bad);
        assert!(n.make(&c, &NONE).is_err());
        std::fs::remove_file(n.dir.join(bad)).unwrap();
        // What could not be put back is tried again.
        n.k.recover().unwrap();
        assert_eq!((n.file(FIRE), is("firewall.rpcbind").good), (None, Some(false)), "{bad}");
    }
    let p = n.make(&c, &NONE).unwrap().expect("it waits");
    assert_eq!((is("firewall.rpcbind").good, is("firewall.web").good), (Some(true), Some(false)));
    n.k.confirm(&p.id, "ana").unwrap();

    // Somebody empties the tables, and it comes back.
    assert_eq!(n.k.tend(), Ok(false));
    std::fs::remove_file(n.dir.join("kernel")).unwrap();
    assert_eq!((n.k.tend(), n.k.tend(), is("firewall.rpcbind").good), (Ok(true), Ok(false), Some(true)));

    // The port is of Oxhive now, or of anybody else: the closing was not for them.
    n.open("tcp *:111 oxhive.service\nudp *:111 rpcbind.service\n");
    assert_eq!(n.k.tend(), Ok(true));
    let kernel = || std::fs::read_to_string(n.dir.join("kernel")).unwrap();
    assert!(!kernel().contains("tcp dport 111") && kernel().contains("udp dport 111"));
    n.open(old);
    // With folders of NFS 3 it has to answer, and with those of NFS 4 it does not.
    n.put("/proc/mounts", "192.0.2.9:/a /mnt nfs4 rw 0 0\n");
    assert_eq!((n.k.tend(), n.k.tend(), is("firewall.rpcbind").good), (Ok(true), Ok(false), Some(true)));
    n.put("/proc/mounts", "192.0.2.9:/a /mnt nfs rw 0 0\n");
    assert_eq!(n.k.tend(), Ok(true));
    assert!(!kernel().contains("dport") && is("firewall.rpcbind").unfixed.unwrap().contains("NFS"));
    n.put("/proc/mounts", "");
    assert_eq!((n.k.tend(), is("firewall.rpcbind").good), (Ok(true), Some(true)));

    let c = n.show(Thing::Firewall, &["firewall.web"], &NONE).unwrap();
    let p = n.make(&c, &NONE).unwrap().unwrap();
    n.k.drop_it(&p.id, "ana").unwrap();
    assert_eq!((is("firewall.rpcbind").good, is("firewall.web").good), (Some(true), Some(false)), "only the last one is undone");
    let c = n.k.show_back(Thing::Firewall).unwrap();
    assert!(!kernel().is_empty());
    oxhive_keeper::things::release(&n.k.host).unwrap();
    assert!(!kernel().contains("dport") && n.file(FIRE).is_some(), "the service stops");
    assert_eq!((n.k.tend(), kernel().contains("dport")), (Ok(true), true), "and starts");
    n.back(Thing::Firewall, &c);
    assert_eq!((n.file(FIRE), is("firewall.rpcbind").good, kernel().contains("dport")), (None, Some(false), false));
}

#[test]
fn with_another_firewall_it_is_not_known() {
    let n = Node::new("fires");
    n.open("tcp *:80 web.service\n");
    std::fs::write(n.dir.join("rules"), r#",{"chain":{"family":"inet","table":"filter","name":"input","type":"filter","hook":"input","prio":0,"policy":"drop"}}"#).unwrap();
    let p = n.point("firewall.web", &NONE);
    assert!(p.good.is_none() && !p.fix && p.unfixed.unwrap().contains("(filter)"));
    assert!(n.show(Thing::Firewall, &["firewall.web"], &NONE).is_err());
}

#[test]
fn the_node_goes_unless_something_holds_it() {
    let n = Node::new("power");
    n.k.power(Power::Off, "ana").unwrap();
    n.k.power(Power::Restart, "ana").unwrap();
    assert_eq!(n.calls(), "poweroff\nreboot\n");
    n.flag("held");
    assert!(n.k.power(Power::Off, "ana").unwrap_err().to_string().contains("apt"));
}

/// With the programs of both parts, and with a service that answers for each one while it runs.
fn with_parts(name: &str) -> Node {
    let n = Node::new(name);
    for (unit, folder) in [("oxhive-net.service", "oxhive-net"), ("oxhive-box.service", "oxhive-box")] {
        n.unit(unit, "disabled inactive");
        let at = n.k.host.at("/run").join(folder);
        std::fs::create_dir_all(&at).unwrap();
        std::mem::forget(std::os::unix::net::UnixListener::bind(at.join("vm.sock")).unwrap());
    }
    for tool in ["ip", "runc", "xz", "dmsetup", "mkfs.ext4"] {
        n.tool(tool, "");
    }
    n.tool("journalctl", "echo Starting; echo 'Error: The address is taken'; echo Stopped");
    n
}

impl Node {
    fn tool(&self, name: &str, text: &str) {
        let p = self.dir.join("tools").join(name);
        std::fs::write(&p, format!("#!/bin/sh\n{text}\n")).unwrap();
        std::fs::set_permissions(&p, PermissionsExt::from_mode(0o755)).unwrap();
    }
}

fn refusal<T: std::fmt::Debug>(r: Result<T>) -> String {
    match r {
        Err(Fault::Refused(m)) => m,
        r => panic!("not refused: {r:?}"),
    }
}

#[test]
fn a_part_is_turned_on_and_off_and_nothing_else_is_touched() {
    let n = with_parts("parts");
    let off = |p: Vec<oxhive_keeper::proto::PartSeen>| p.iter().all(|p| !p.enabled && !p.active && p.missing.is_empty() && p.used.is_empty());
    assert!(off(n.k.parts().unwrap()));
    let on = n.k.turn(Part::Networks, true, "ana").unwrap();
    assert!(on.enabled && on.active && !n.k.parts().unwrap()[1].active);
    // Two people press at once.
    n.k.turn(Part::Networks, true, "bo").unwrap();
    n.k.turn(Part::Containers, true, "ana").unwrap();
    n.k.turn(Part::Containers, false, "ana").unwrap();
    n.k.turn(Part::Containers, false, "bo").unwrap();
    n.unit("oxhive-front.service", "static active");
    n.k.turn(Part::Networks, false, "ana").unwrap();
    assert!(off(n.k.parts().unwrap()));
    let ours = ["oxhive-net.service", "oxhive-box.service", "oxhive-front.service"];
    assert!(n.calls().lines().all(|l| l.split_once(' ').is_some_and(|(_, unit)| ours.contains(&unit))), "{}", n.calls());
    assert_eq!(std::fs::read_to_string(n.dir.join("units/oxhive-front.service")).unwrap().trim(), "static inactive");
    let log = n.k.log();
    assert_eq!(log.lines().count(), 4, "{log}");
    assert!(log.contains(r#""by":"ana""#) && !log.contains("bo") && log.contains(r#""part":"networks""#));
}

#[test]
fn a_part_that_is_used_is_not_turned_off() {
    let n = with_parts("used");
    n.k.turn(Part::Networks, true, "ana").unwrap();
    n.k.turn(Part::Containers, true, "ana").unwrap();
    n.put("/var/lib/oxhive-net/applied.json", r#"{"desired":{"nodes":[],"networks":[{"name":"office"}],"bonds":[{"name":"main"}]},"accept_risk":false}"#);
    n.put("/var/lib/oxhive-net/change.json", "{}");
    n.put("/sys/class/net/oxe12/carrier", "1\n");
    n.put("/sys/class/net/oxe13/carrier", "0\n");
    n.put("/var/lib/oxhive-box/boxes/100000/box.json", r#"{"settings":{"name":"web"}}"#);
    n.put("/var/lib/oxhive-box/boxes/100001/box.json", "not written well");
    n.put("/var/lib/oxhive-box/boxes/.gone-100002/box.json", "{}");
    let before = n.calls();
    let no = refusal(n.k.turn(Part::Networks, false, "ana"));
    assert!(["network office", "group of cards main", "not confirmed", "1 network card of machines"].iter().all(|w| no.contains(w)), "{no}");
    assert_eq!(refusal(n.k.turn(Part::Containers, false, "ana")), "it is in use: container web, container 100001");
    // It is not known what there is.
    n.put("/var/lib/oxhive-net/applied.json", "{");
    assert!(matches!(n.k.turn(Part::Networks, false, "ana"), Err(Fault::Failed(m)) if m.contains("damaged")));
    assert!(n.k.parts().unwrap()[0].used[0].contains("not known"));
    assert_eq!(n.calls(), before, "nothing was stopped");
    // Somebody made a network while it was being stopped.
    let n = with_parts("meanwhile");
    n.k.turn(Part::Networks, true, "ana").unwrap();
    n.put("/var/lib/oxhive-net/later", r#"{"desired":{"networks":[{"name":"new"}]}}"#);
    n.flag("made-meanwhile");
    assert!(refusal(n.k.turn(Part::Networks, false, "ana")).contains("network new"));
    let now = &n.k.parts().unwrap()[0];
    assert!(now.enabled && now.active);
}

#[test]
fn what_cannot_be_turned_on_says_why_and_leaves_all_as_it_was() {
    let n = with_parts("cannot");
    std::fs::remove_file(n.dir.join("tools/runc")).unwrap();
    std::fs::remove_file(n.dir.join("tools/xz")).unwrap();
    let no = refusal(n.k.turn(Part::Containers, true, "ana"));
    assert!(no.contains("lacks runc and xz-utils") && no.ends_with("apt install runc xz-utils"), "{no}");
    // Masked, or of a node without the package.
    n.unit("oxhive-net.service", "masked inactive");
    assert!(refusal(n.k.turn(Part::Networks, true, "ana")).contains("terminal"));
    std::fs::remove_file(n.dir.join("units/oxhive-net.service")).unwrap();
    assert!(refusal(n.k.turn(Part::Networks, true, "ana")).contains("does not have"));
    assert_eq!((n.calls(), n.k.log()), (String::new(), String::new()));
    n.unit("oxhive-net.service", "disabled inactive");
    n.flag("broken-oxhive-net.service");
    assert!(matches!(n.k.turn(Part::Networks, true, "ana"), Err(Fault::Failed(m)) if m.contains("does not start")));
    // It starts and falls: nobody answers.
    std::fs::remove_file(n.dir.join("broken-oxhive-net.service")).unwrap();
    std::fs::remove_file(n.k.host.at("/run/oxhive-net/vm.sock")).unwrap();
    assert!(matches!(n.k.turn(Part::Networks, true, "ana"), Err(Fault::Failed(m)) if m.contains("It said: The address is taken")));
    let now = &n.k.parts().unwrap()[0];
    assert!(!now.enabled && !now.active);
    assert!(n.k.log().contains("not turned on"));
}
