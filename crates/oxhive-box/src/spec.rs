//! What the runtime is told to do, in the OCI format. This is the only place that decides what a
//! container may do, and nothing that comes from outside can loosen it.

use crate::config::{Config, RANGE};
use crate::proto::{Kind, Origin, Protocols, Result, Settings, refused};
use rustix::fs::{Mode, OFlags, ResolveFlags};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::fs::File;
use std::io::Read;
use std::path::Path;

/// Kept from everyone, besides what no user of a container could do anyway. Most tell of the node or of
/// other containers.
const MASKED: &[&str] = &[
    "/proc/acpi", "/proc/asound", "/proc/interrupts", "/proc/kallsyms", "/proc/kcore", "/proc/keys", "/proc/key-users", "/proc/kmsg", "/proc/latency_stats", "/proc/modules", "/proc/sched_debug",
    "/proc/scsi", "/proc/sysrq-trigger", "/proc/timer_list", "/proc/timer_stats", "/proc/vmallocinfo", "/proc/slabinfo", "/proc/pagetypeinfo", "/proc/sys/kernel/core_pattern",
    "/sys/firmware", "/sys/kernel", "/sys/module", "/sys/class", "/sys/block", "/sys/bus", "/sys/dev", "/sys/devices/virtual/powercap", "/sys/devices/virtual/dmi", "/sys/devices/virtual/block", "/sys/power", "/sys/hypervisor",
];
const READ_ONLY: &[&str] = &["/proc/bus", "/proc/fs", "/proc/irq", "/proc/sys"];

/// Over its own users and files, which are nobody outside.
const APP: &[&str] = &["CAP_CHOWN", "CAP_DAC_OVERRIDE", "CAP_FSETID", "CAP_FOWNER", "CAP_SETGID", "CAP_SETUID", "CAP_SETPCAP", "CAP_NET_BIND_SERVICE", "CAP_SYS_CHROOT", "CAP_KILL", "CAP_SETFCAP"];
/// A system also mounts folders for its services and switches itself off. Not the network: its
/// address is given from outside, and the firewall of the kernel is where most escapes were found.
const SYSTEM: &[&str] = &["CAP_SYS_ADMIN", "CAP_SYS_BOOT", "CAP_AUDIT_WRITE"];

/// Everything that is not here is refused.
const CALLS: &str = "accept accept4 access alarm arch_prctl bind brk capget capset chdir chmod chown clock_adjtime clock_getres clock_gettime clock_nanosleep close close_range connect copy_file_range creat dup dup2 dup3 \
epoll_create epoll_create1 epoll_ctl epoll_ctl_old epoll_pwait epoll_pwait2 epoll_wait epoll_wait_old eventfd eventfd2 execve execveat exit exit_group faccessat faccessat2 fadvise64 fallocate fanotify_mark \
fchdir fchmod fchmodat fchmodat2 fchown fchownat fcntl fdatasync fgetxattr flistxattr flock fork fremovexattr fsetxattr fstat fstatfs fsync ftruncate futex futex_requeue futex_wait futex_waitv futex_wake futimesat \
get_robust_list get_thread_area getcpu getcwd getdents getdents64 getegid geteuid getgid getgroups getitimer getpeername getpgid getpgrp getpid getppid getpriority getrandom getresgid getresuid getrlimit \
getrusage getsid getsockname getsockopt gettid gettimeofday getuid getxattr inotify_add_watch inotify_init inotify_init1 inotify_rm_watch io_cancel io_destroy io_getevents io_pgetevents io_setup io_submit \
ioctl ioprio_get ioprio_set kill landlock_add_rule landlock_create_ruleset landlock_restrict_self lchown lgetxattr link linkat listen listxattr llistxattr lremovexattr lseek lsetxattr lstat madvise map_shadow_stack membarrier \
memfd_create memfd_secret mincore mkdir mkdirat mknod mknodat mlock mlock2 mlockall mmap mprotect mq_getsetattr mq_notify mq_open mq_timedreceive mq_timedsend mq_unlink mremap mseal msgctl msgget msgrcv msgsnd \
msync munlock munlockall munmap name_to_handle_at nanosleep newfstatat open openat openat2 pause pidfd_getfd pidfd_open pidfd_send_signal pipe pipe2 pkey_alloc pkey_free pkey_mprotect poll ppoll prctl pread64 \
preadv preadv2 prlimit64 process_mrelease pselect6 pwrite64 pwritev pwritev2 read readahead readlink readlinkat readv recvfrom recvmmsg recvmsg remap_file_pages removexattr rename renameat renameat2 \
restart_syscall rmdir rseq rt_sigaction rt_sigpending rt_sigprocmask rt_sigqueueinfo rt_sigreturn rt_sigsuspend rt_sigtimedwait rt_tgsigqueueinfo sched_get_priority_max sched_get_priority_min \
sched_getaffinity sched_getattr sched_getparam sched_getscheduler sched_rr_get_interval sched_setaffinity sched_setattr sched_setparam sched_setscheduler sched_yield seccomp select semctl semget \
semop semtimedop sendfile sendmmsg sendmsg sendto set_robust_list set_thread_area set_tid_address setfsgid setfsuid setgid setgroups setitimer setpgid setpriority setregid setresgid setresuid setreuid \
setrlimit setsid setsockopt setuid setxattr shmat shmctl shmdt shmget shutdown sigaltstack signalfd signalfd4 socketpair splice stat statfs statx symlink symlinkat sync sync_file_range syncfs sysinfo tee \
tgkill time timer_create timer_delete timer_getoverrun timer_gettime timer_settime timerfd_create timerfd_gettime timerfd_settime times tkill truncate umask uname unlink unlinkat utime utimensat utimes \
vfork vmsplice wait4 waitid write writev chroot ptrace \
sync_file_range2 arm_fadvise64_64 cacheflush set_tls";
/// The same, with the names that they have for a program of 32 bits. `socketcall` is not one of them: how it opens a socket cannot be looked at.
const SMALL_CALLS: &str = "_llseek _newselect chown32 fadvise64_64 fchown32 fcntl64 fstat64 fstatat64 fstatfs64 ftruncate64 getegid32 geteuid32 getgid32 getgroups32 getresgid32 getresuid32 getuid32 ipc lchown32 lstat64 mmap2 nice \
recv send sendfile64 setfsgid32 setfsuid32 setgid32 setgroups32 setregid32 setresgid32 setresuid32 setreuid32 setuid32 sgetmask sigaction signal sigpending sigprocmask sigreturn sigsuspend ssetmask stat64 statfs64 truncate64 ugetrlimit waitpid \
clock_adjtime64 clock_getres_time64 clock_gettime64 clock_nanosleep_time64 futex_time64 io_pgetevents_time64 mq_timedreceive_time64 mq_timedsend_time64 ppoll_time64 pselect6_time64 recvmmsg_time64 rt_sigtimedwait_time64 \
sched_rr_get_interval_time64 semtimedop_time64 timer_gettime64 timer_settime64 timerfd_gettime64 timerfd_settime64 utimensat_time64";
const SYSTEM_CALLS: &str = "mount umount2 umount pivot_root sethostname setdomainname fsopen fsconfig fsmount fspick move_mount open_tree mount_setattr setns reboot fanotify_init quotactl_fd syslog";

const NEW_USERS: u64 = libc::CLONE_NEWUSER as u64;
const NAMESPACES: u64 = (libc::CLONE_NEWUSER | libc::CLONE_NEWNS | libc::CLONE_NEWNET | libc::CLONE_NEWPID | libc::CLONE_NEWIPC | libc::CLONE_NEWUTS | libc::CLONE_NEWCGROUP) as u64;

fn calls(kind: Kind, usual: bool, translated: bool) -> Value {
    let arches: &[&str] = match std::env::consts::ARCH {
        // A program of 32 bits opens them all with one call, whose arguments are in its memory and cannot be looked at.
        // One for ARM makes none by itself: they are all of who translates it, which is of 64 bits.
        "x86_64" if usual || translated => &["SCMP_ARCH_X86_64"],
        "x86_64" => &["SCMP_ARCH_X86_64", "SCMP_ARCH_X86"],
        "aarch64" => &["SCMP_ARCH_AARCH64", "SCMP_ARCH_ARM"],
        _ => &[],
    };
    let list = |t: &str| t.split_whitespace().map(str::to_owned).collect::<Vec<_>>();
    let mut names = list(CALLS);
    if arches.len() > 1 {
        names.extend(list(SMALL_CALLS));
    }
    // Users of their own inside give a process everything over them, and that is how many errors of the
    // kernel are reached.
    let mut barred = NAMESPACES;
    if kind == Kind::System {
        names.extend(list(SYSTEM_CALLS));
        barred = NEW_USERS;
    }
    let without = |name: &str| json!({ "names": [name], "action": "SCMP_ACT_ALLOW", "args": [{ "index": 0, "value": barred, "valueTwo": 0, "op": "SCMP_CMP_MASKED_EQ" }] });
    let mut rules = vec![
        json!({ "names": names, "action": "SCMP_ACT_ALLOW" }),
        without("clone"),
        without("unshare"),
        // Its flags cannot be looked at. With this answer, everyone falls back to `clone`.
        json!({ "names": ["clone3"], "action": "SCMP_ACT_ERRNO", "errnoRet": libc::ENOSYS }),
    ];
    // Local, internet and, for the list of cards, netlink. The rest reach parts of the kernel that nobody looks after.
    let internet = if usual { &[][..] } else { &[(libc::AF_INET, None), (libc::AF_INET6, None)] };
    for (family, protocol) in internet.iter().copied().chain([(libc::AF_UNIX, None), (libc::AF_NETLINK, Some(libc::NETLINK_ROUTE)), (libc::AF_NETLINK, Some(libc::NETLINK_KOBJECT_UEVENT)), (libc::AF_NETLINK, Some(libc::NETLINK_AUDIT))]) {
        let mut args = vec![json!({ "index": 0, "value": family, "op": "SCMP_CMP_EQ" })];
        args.extend(protocol.map(|p| json!({ "index": 2, "value": p, "op": "SCMP_CMP_EQ" })));
        rules.push(json!({ "names": ["socket"], "action": "SCMP_ACT_ALLOW", "args": args }));
    }
    if usual {
        // TCP, UDP and the question of `ping`, which are what programs use. Each other protocol is one more part of the kernel within reach.
        let equal = |index: u8, value: i32| json!({ "index": index, "value": value, "op": "SCMP_CMP_EQ" });
        for (family, ping) in [(libc::AF_INET, libc::IPPROTO_ICMP), (libc::AF_INET6, libc::IPPROTO_ICMPV6)] {
            for (kind, protocol) in [(libc::SOCK_STREAM, 0), (libc::SOCK_STREAM, libc::IPPROTO_TCP), (libc::SOCK_DGRAM, 0), (libc::SOCK_DGRAM, libc::IPPROTO_UDP), (libc::SOCK_DGRAM, ping)] {
                // The other bits of the kind only say how it is opened.
                rules.push(json!({ "names": ["socket"], "action": "SCMP_ACT_ALLOW", "args": [equal(0, family), { "index": 1, "value": 0xf, "valueTwo": kind, "op": "SCMP_CMP_MASKED_EQ" }, equal(2, protocol)] }));
            }
            // Whoever tries these first goes on with TCP when the system does not have them, and this is how it says so.
            for protocol in [libc::IPPROTO_MPTCP, libc::IPPROTO_SCTP] {
                rules.push(json!({ "names": ["socket"], "action": "SCMP_ACT_ERRNO", "errnoRet": libc::EPROTONOSUPPORT, "args": [equal(0, family), equal(2, protocol)] }));
            }
        }
    }
    // To know which kind of system this is, and nothing else.
    for v in [0u64, 8, 0x20000, 0x20008, 0xffff_ffff] {
        rules.push(json!({ "names": ["personality"], "action": "SCMP_ACT_ALLOW", "args": [{ "index": 0, "value": v, "op": "SCMP_CMP_EQ" }] }));
    }
    json!({ "defaultAction": "SCMP_ACT_ERRNO", "defaultErrnoRet": libc::EPERM, "architectures": arches, "syscalls": rules })
}

/// Of a file of the container, without leaving it whatever its links say.
fn read_inside(root: &Path, file: &str) -> String {
    let work = || -> std::io::Result<String> {
        let dir = File::open(root)?;
        let f = rustix::fs::openat2(&dir, file, OFlags::RDONLY | OFlags::NONBLOCK | OFlags::NOCTTY | OFlags::CLOEXEC, Mode::empty(), ResolveFlags::IN_ROOT | ResolveFlags::NO_MAGICLINKS)?;
        let f = File::from(f);
        let mut out = vec![];
        if f.metadata()?.is_file() {
            f.take(1 << 20).read_to_end(&mut out)?;
        }
        Ok(String::from_utf8_lossy(&out).into_owned())
    };
    work().unwrap_or_default()
}

#[derive(Debug, Default, PartialEq)]
struct Who {
    uid: u32,
    gid: u32,
    more: Vec<u32>,
    home: String,
}

/// `name`, `name:group`, `1000` or `1000:1000`.
fn who(user: &str, passwd: &str, group: &str) -> Result<Who> {
    let (name, wanted) = user.split_once(':').map_or((user, None), |(u, g)| (u, Some(g)));
    let name = if name.is_empty() { "0" } else { name };
    let rows = |t: &str| t.lines().map(|l| l.split(':').map(str::to_owned).collect::<Vec<_>>()).collect::<Vec<_>>();
    let known = rows(passwd).into_iter().find(|r| r.len() >= 6 && (r[0] == name || r[2] == name));
    let groups = rows(group);
    let id = |t: &str| t.parse::<u32>().ok().filter(|n| *n < RANGE);
    let absent = |what: &str| refused(format!("The image runs as {what}, which does not exist in it"));
    let uid = known.as_ref().and_then(|r| id(&r[2])).or_else(|| id(name)).ok_or_else(|| absent(name))?;
    let gid = match wanted {
        Some(g) => groups.iter().find(|r| r.len() >= 3 && r[0] == g).and_then(|r| id(&r[2])).or_else(|| id(g)).ok_or_else(|| absent(g))?,
        None => known.as_ref().and_then(|r| id(&r[3])).unwrap_or(0),
    };
    let own = known.as_ref().map(|r| r[0].as_str());
    let more = if wanted.is_some() { vec![] } else { groups.iter().filter(|r| r.len() >= 4 && own.is_some_and(|n| r[3].split(',').any(|m| m == n))).filter_map(|r| id(&r[2])).take(64).collect() };
    let home = known.map(|r| r[5].clone()).filter(|h| h.starts_with('/')).unwrap_or_else(|| "/".into());
    Ok(Who { uid, gid, more, home })
}

pub struct Given<'a> {
    pub id: u32,
    pub settings: &'a Settings,
    pub image: &'a Origin,
    /// Its whole disk, with its own users.
    pub root: &'a Path,
    /// Folder with `hosts`, `resolv.conf` and `hostname`.
    pub files: &'a Path,
    /// If its programs are for another processor, what makes that they are translated.
    pub translate: Option<Value>,
    /// Where each volume is on the node, in the order of the settings.
    pub volumes: &'a [std::path::PathBuf],
}

/// The service of systemd that holds the processes of a container.
pub fn slice(c: &Config) -> String {
    format!("{}box.slice", c.prefix)
}

pub fn build(c: &Config, g: &Given) -> Result<Value> {
    let (s, run) = (g.settings, &g.image.run);
    let system = g.image.kind == Kind::System;
    let who = if system { Who { home: "/root".into(), ..Default::default() } } else { who(&run.user, &read_inside(g.root, "etc/passwd"), &read_inside(g.root, "etc/group"))? };
    let args: Vec<String> = match (system, s.command.is_empty()) {
        (true, _) => vec!["/sbin/init".into()],
        (false, true) => run.entrypoint.iter().chain(&run.command).cloned().collect(),
        (false, false) => s.command.clone(),
    };
    if args.is_empty() {
        return Err(refused("The image does not say what to run: write a command"));
    }
    let mut env: BTreeMap<String, String> = BTreeMap::new();
    env.insert("PATH".into(), "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin".into());
    env.insert("HOME".into(), who.home.clone());
    env.insert("HOSTNAME".into(), s.name.clone());
    env.extend(run.env.iter().filter_map(|e| e.split_once('=')).map(|(k, v)| (k.to_string(), v.to_string())));
    env.extend(s.env.iter().filter_map(|e| Some((e.name.clone(), e.value.clone()?))));
    if system {
        env.insert("TERM".into(), "linux".into());
        // How its services know that there is no hardware here. The images are made for this one.
        env.insert("container".into(), "lxc".into());
    }
    let caps: Vec<&str> = APP.iter().chain(if system { SYSTEM } else { &[] }).copied().collect();
    // Another user than root has none, unless a file of the image gives it some.
    let now = if who.uid == 0 { json!(caps) } else { json!([]) };
    let memory = s.memory_mib << 20;
    // What is written there is memory of the container, and counts as such.
    let share = |part: u64| format!("size={}", (memory / part).max(1 << 20));

    let mount = |to: &str, kind: &str, from: &str, options: &[&str]| json!({ "destination": to, "type": kind, "source": from, "options": options });
    let mut mounts = vec![
        mount("/proc", "proc", "proc", &["nosuid", "noexec", "nodev"]),
        mount("/dev", "tmpfs", "tmpfs", &["nosuid", "strictatime", "mode=755", "size=65536k"]),
        mount("/dev/pts", "devpts", "devpts", &["nosuid", "noexec", "newinstance", "ptmxmode=0666", "mode=0620", "gid=5"]),
        mount("/dev/shm", "tmpfs", "shm", &["nosuid", "noexec", "nodev", "mode=1777", &share(4)]),
        mount("/dev/mqueue", "mqueue", "mqueue", &["nosuid", "noexec", "nodev"]),
        mount("/sys", "sysfs", "sysfs", &["nosuid", "noexec", "nodev", "ro"]),
        // It only sees itself in there. A system has to make groups for its services.
        mount("/sys/fs/cgroup", "cgroup", "cgroup", &["nosuid", "noexec", "nodev", "relatime", if system { "rw" } else { "ro" }]),
    ];
    if system {
        mounts.push(mount("/run", "tmpfs", "tmpfs", &["nosuid", "nodev", "mode=755", &share(4)]));
        mounts.push(mount("/tmp", "tmpfs", "tmpfs", &["nosuid", "nodev", "mode=1777", &share(2)]));
    }
    for f in ["resolv.conf", "hosts", "hostname"] {
        mounts.push(mount(&format!("/etc/{f}"), "bind", &g.files.join(f).to_string_lossy(), &["bind", "nosuid", "nodev", "noexec"]));
    }
    for (m, from) in s.mounts.iter().zip(g.volumes) {
        mounts.push(mount(&m.path, "bind", &from.to_string_lossy(), &["bind", "nosuid", "nodev", if m.read_only { "ro" } else { "rw" }]));
    }
    let users = json!([{ "containerID": 0, "hostID": c.owner(g.id), "size": RANGE }]);
    let namespaces: Vec<Value> = ["user", "mount", "pid", "ipc", "uts", "cgroup", "network"].iter().map(|t| json!({ "type": t })).collect();
    let folder = Some(run.folder.as_str()).filter(|f| f.starts_with('/') && !system).unwrap_or("/");
    let mut masked = MASKED.to_vec();
    if g.translate.is_some() {
        masked.push(crate::translate::PLACE);
    }
    let mut v = json!({
        "ociVersion": "1.0.2",
        "hostname": s.name,
        "root": { "path": g.root, "readonly": false },
        "process": {
            "terminal": system,
            "consoleSize": { "height": 50, "width": 160 },
            "user": { "uid": who.uid, "gid": who.gid, "additionalGids": who.more },
            "args": args,
            "env": env.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>(),
            "cwd": folder,
            "capabilities": { "bounding": caps, "effective": now, "permitted": now },
            "rlimits": [
                { "type": "RLIMIT_NOFILE", "hard": 65536, "soft": 65536 },
                { "type": "RLIMIT_CORE", "hard": 0, "soft": 0 },
                { "type": "RLIMIT_MEMLOCK", "hard": 8 << 20, "soft": 8 << 20 },
            ],
            // Before the machines and before the node itself, if memory ends.
            "oomScoreAdj": 500,
            // A system has programs that change user, such as su; that user is nobody outside too.
            "noNewPrivileges": !system,
        },
        "mounts": mounts,
        // When the node shuts down, the module goes first: it asks each one to end in its own way.
        "annotations": { "org.systemd.property.Before": "['oxhive-box.service']" },
        "linux": {
            "namespaces": namespaces,
            "uidMappings": users,
            "gidMappings": users,
            "cgroupsPath": format!("{}:{}:{}", slice(c), c.prefix, g.id),
            "resources": {
                "devices": [{ "allow": false, "access": "rwm" }],
                "memory": { "limit": memory, "swap": memory, "reservation": memory / 10 * 9 },
                "cpu": { "quota": u64::from(s.cpu) * 1000, "period": 100_000 },
                "pids": { "limit": s.tasks },
            },
            "sysctl": {
                "net.ipv4.ip_unprivileged_port_start": "0",
                "net.ipv4.ping_group_range": "0 65535",
                "net.ipv6.conf.all.disable_ipv6": "1",
                "net.ipv6.conf.default.disable_ipv6": "1",
            },
            "maskedPaths": masked,
            "readonlyPaths": READ_ONLY,
            "rootfsPropagation": "private",
            "seccomp": calls(g.image.kind, s.protocols == Some(Protocols::Usual), g.translate.is_some()),
        },
    });
    if let Some(h) = &g.translate {
        v["hooks"] = h.clone();
    }
    Ok(v)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proto::{FIRST_ID, Recipe};

    const PASSWD: &str = "root:x:0:0:root:/root:/bin/sh\nwww:x:33:34:www:/var/www:/bin/false\n";
    const GROUP: &str = "root:x:0:\nwww:x:34:\nssl:x:101:www,other\n";

    #[test]
    fn users_of_the_image() {
        let w = |t: &str| who(t, PASSWD, GROUP);
        assert_eq!(w("").unwrap(), Who { home: "/root".into(), ..Default::default() });
        assert_eq!(w("www").unwrap(), Who { uid: 33, gid: 34, more: vec![101], home: "/var/www".into() });
        assert_eq!(w("www:ssl").unwrap().gid, 101);
        assert_eq!(w("1000:1000").unwrap(), Who { uid: 1000, gid: 1000, more: vec![], home: "/".into() });
        assert!(w("nobody").is_err() && w("99999999").is_err() && w("www:none").is_err());
    }

    fn built(kind: Kind) -> Value {
        let c = Config::new("/d".into(), "/r".into(), 1, "/x".into());
        let settings: Settings = serde_json::from_value(json!({ "name": "a", "cpu": 150, "memory_mib": 256, "disk_gib": 1, "env": [{ "name": "A", "value": "2" }] })).unwrap();
        let image = Origin { kind, run: Recipe { entrypoint: vec!["/x".into()], env: vec!["A=1".into()], user: "33".into(), ..Default::default() }, ..Default::default() };
        build(&c, &Given { id: FIRST_ID, settings: &settings, image: &image, root: "/nowhere".as_ref(), files: "/f".as_ref(), volumes: &[], translate: None }).unwrap()
    }

    #[test]
    fn only_what_programs_use_of_the_network() {
        let allowed = |v: &Value, family: i32, kind: i32, protocol: i32| {
            v["syscalls"].as_array().unwrap().iter().filter(|r| r["names"] == json!(["socket"]) && r["action"] == "SCMP_ACT_ALLOW").any(|r| r["args"].as_array().unwrap().iter().all(|a| {
                let has = [family, kind, protocol][a["index"].as_u64().unwrap() as usize];
                let value = a["value"].as_i64().unwrap() as i32;
                if a["op"] == "SCMP_CMP_EQ" { has == value } else { has & value == a["valueTwo"].as_i64().unwrap() as i32 }
            }))
        };
        let (usual, any) = (calls(Kind::App, true, false), calls(Kind::App, false, false));
        let how = libc::SOCK_CLOEXEC | libc::SOCK_NONBLOCK;
        for (family, ping) in [(libc::AF_INET, libc::IPPROTO_ICMP), (libc::AF_INET6, libc::IPPROTO_ICMPV6)] {
            for (kind, protocol) in [(libc::SOCK_STREAM, 0), (libc::SOCK_STREAM, libc::IPPROTO_TCP), (libc::SOCK_DGRAM, 0), (libc::SOCK_DGRAM, libc::IPPROTO_UDP), (libc::SOCK_DGRAM, ping)] {
                assert!(allowed(&usual, family, kind, protocol) && allowed(&usual, family, kind | how, protocol) && allowed(&any, family, kind, protocol));
            }
            for (kind, protocol) in [(libc::SOCK_STREAM, libc::IPPROTO_SCTP), (libc::SOCK_SEQPACKET, libc::IPPROTO_SCTP), (libc::SOCK_SEQPACKET, 0), (libc::SOCK_STREAM, libc::IPPROTO_MPTCP), (libc::SOCK_DGRAM, libc::IPPROTO_UDPLITE), (libc::SOCK_DCCP, libc::IPPROTO_DCCP), (libc::SOCK_RAW, libc::IPPROTO_RAW), (libc::SOCK_RAW, ping), (libc::SOCK_RAW, 0)] {
                assert!(!allowed(&usual, family, kind, protocol) && allowed(&any, family, kind, protocol), "{family} {kind} {protocol}");
            }
        }
        assert!(allowed(&usual, libc::AF_UNIX, libc::SOCK_SEQPACKET, 0) && allowed(&usual, libc::AF_NETLINK, libc::SOCK_RAW, libc::NETLINK_ROUTE));
        assert!(!allowed(&any, libc::AF_PACKET, libc::SOCK_RAW, 0) && !allowed(&usual, libc::AF_VSOCK, libc::SOCK_STREAM, 0));
        assert_eq!((usual["architectures"].to_string().contains("SCMP_ARCH_X86\""), usual["architectures"].as_array().unwrap().is_empty()), (false, false));
        // Those of a program of 32 bits only with it, and never the one that opens every socket.
        assert!(any.to_string().contains("\"mmap2\"") && (cfg!(target_arch = "aarch64") || !usual.to_string().contains("\"mmap2\"")));
        assert!(!any.to_string().contains("socketcall"));
        // What is translated opens nothing more, whatever its protocols.
        if cfg!(target_arch = "x86_64") {
            assert_eq!(calls(Kind::App, true, true), usual);
            assert_eq!((calls(Kind::App, false, true)["architectures"].clone(), calls(Kind::App, false, true).to_string().contains("mmap2")), (json!(["SCMP_ARCH_X86_64"]), false));
        }
    }

    #[test]
    fn always_without_privileges() {
        for kind in [Kind::App, Kind::System] {
            let v = built(kind);
            assert!(v["linux"]["uidMappings"][0]["hostID"].as_u64().unwrap() > 1 << 31);
            let types: Vec<_> = v["linux"]["namespaces"].as_array().unwrap().iter().map(|n| n["type"].as_str().unwrap()).collect();
            assert_eq!(types.len(), 7);
            // None of them is joined: they are all made for it.
            assert!(v["linux"]["namespaces"].as_array().unwrap().iter().all(|n| n.get("path").is_none()));
            assert_eq!(v["linux"]["resources"]["devices"][0]["allow"], false);
            assert_eq!(v["linux"]["resources"]["memory"]["swap"], 256 << 20);
            assert_eq!(v["linux"]["resources"]["cpu"]["quota"], 150_000);
            assert_eq!(v["linux"]["seccomp"]["defaultAction"], "SCMP_ACT_ERRNO");
            let text = v.to_string();
            for bad in ["CAP_NET_ADMIN", "CAP_NET_RAW", "CAP_MKNOD", "CAP_SYS_MODULE", "CAP_SYS_PTRACE", "CAP_SYS_RAWIO", "CAP_BPF", "\"bpf\"", "\"keyctl\"", "\"kexec_load\"", "\"io_uring_setup\"", "\"open_by_handle_at\"", "\"perf_event_open\"", "\"userfaultfd\"", "\"init_module\"", "docker.sock"] {
                assert!(!text.contains(bad), "{bad} in {kind:?}");
            }
            assert!(v["process"]["env"].as_array().unwrap().contains(&json!("A=2")));
        }
        let app = built(Kind::App);
        assert_eq!((&app["process"]["noNewPrivileges"], &app["process"]["capabilities"]["effective"]), (&json!(true), &json!([])));
        assert!(!app.to_string().contains("CAP_SYS_ADMIN") && !app.to_string().contains("\"mount\"]") && !app["linux"]["seccomp"].to_string().contains("umount2"));
    }
}
