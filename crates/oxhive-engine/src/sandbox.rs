// Own
// Spec: docs/engine-specs/command-line.md
//! `-sandbox`: what this program never asks of the system, it cannot ask any more once its files are open. Whoever gets out of a guest does not get it either.
use crate::line::Values;
use libc as l;
use seccompiler::{BpfProgram, SeccompAction, SeccompCmpArgLen, SeccompCmpOp, SeccompCondition, SeccompFilter, SeccompRule, apply_filter_all_threads};
use std::collections::BTreeMap;

type Calls = &'static [l::c_long];
/// Of the whole computer, or of other programs.
const NEVER: Calls = &[
    l::SYS_reboot, l::SYS_swapon, l::SYS_swapoff, l::SYS_syslog, l::SYS_mount, l::SYS_umount2, l::SYS_pivot_root, l::SYS_chroot, l::SYS_open_tree, l::SYS_move_mount, l::SYS_fsopen, l::SYS_fsconfig, l::SYS_fsmount,
    l::SYS_fspick, l::SYS_mount_setattr, l::SYS_kexec_load, l::SYS_init_module, l::SYS_finit_module, l::SYS_delete_module, l::SYS_settimeofday, l::SYS_clock_settime, l::SYS_adjtimex, l::SYS_clock_adjtime,
    l::SYS_acct, l::SYS_bpf, l::SYS_ptrace, l::SYS_process_vm_readv, l::SYS_process_vm_writev, l::SYS_perf_event_open, l::SYS_unshare, l::SYS_setns,
    l::SYS_vhangup, l::SYS_quotactl, l::SYS_open_by_handle_at, l::SYS_sethostname, l::SYS_setdomainname, l::SYS_personality,
];
/// The keys of the kernel: an order may ask for one (`secret_keyring`), and those of the command line are read before.
const KEYS: Calls = &[l::SYS_add_key, l::SYS_request_key, l::SYS_keyctl];
/// Of old programs.
#[cfg(target_arch = "x86_64")]
const OLD: Calls = &[
    l::SYS__sysctl, l::SYS_uselib, l::SYS_ustat, l::SYS_sysfs, l::SYS_modify_ldt, l::SYS_remap_file_pages, l::SYS_nfsservctl, l::SYS_iopl, l::SYS_ioperm,
];
#[cfg(not(target_arch = "x86_64"))]
const OLD: Calls = &[l::SYS_remap_file_pages, l::SYS_nfsservctl];
/// To be another user, or to be able to do more.
const RISE: Calls = &[l::SYS_setuid, l::SYS_setgid, l::SYS_setreuid, l::SYS_setregid, l::SYS_setresuid, l::SYS_setresgid, l::SYS_setfsuid, l::SYS_setfsgid, l::SYS_setgroups, l::SYS_capset];
const SPAWN: Calls = &[l::SYS_execve, l::SYS_execveat];
/// To take more of the processors than what it was given.
const SHARE: Calls = &[l::SYS_setpriority, l::SYS_ioprio_set, l::SYS_sched_setparam, l::SYS_sched_setscheduler, l::SYS_sched_setattr, l::SYS_sched_setaffinity];

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Sandbox {
    old: bool,
    rise: bool,
    spawn: bool,
    share: bool,
}

impl Sandbox {
    /// `None` if it was not wanted.
    pub fn read(text: &str) -> Result<Option<Sandbox>, String> {
        let v = Values::of(text, Some("enable"));
        v.of_group("sandbox")?;
        // True if it is allowed.
        let may = |key: &str, usual: bool, more: &[&str]| match v.get(key) {
            None => Ok(usual),
            Some("allow") => Ok(true),
            Some("deny") => Ok(false),
            // The others that it would start could not either: nobody can here, once this is on.
            Some(other) if more.contains(&other) => Ok(true),
            Some(other) => Err(format!("invalid argument for {key}: {other}")),
        };
        let all = Sandbox { old: may("obsolete", false, &[])?, rise: may("elevateprivileges", true, &["children"])?, spawn: may("spawn", true, &[])?, share: may("resourcecontrol", true, &[])? };
        Ok((v.yes("enable")? == Some(true)).then_some(all))
    }

    /// From now on, and for every thread. There is no way back.
    pub fn shut(self) -> Result<(), String> {
        self.filters()?.iter().try_for_each(|f| apply_filter_all_threads(f)).map_err(|e| format!("failed to install seccomp syscall filter in the kernel: {e}"))
    }

    fn filters(self) -> Result<Vec<BpfProgram>, String> {
        let text = |e: seccompiler::BackendError| e.to_string();
        let make = |rules: BTreeMap<i64, Vec<SeccompRule>>, how| {
            let arch = std::env::consts::ARCH.try_into().map_err(text)?;
            SeccompFilter::new(rules, SeccompAction::Allow, how, arch).and_then(BpfProgram::try_from).map_err(text)
        };
        let of = |lists: &[(bool, Calls)]| lists.iter().filter(|(allowed, _)| !allowed).flat_map(|(_, c)| *c).flat_map(|c| [*c, *c | OTHER_WAY]).map(|c| (c, Vec::new())).collect::<BTreeMap<i64, _>>();
        // Nothing of this program does these, so whoever does is somebody else.
        let mut worst = of(&[(false, NEVER), (self.old, OLD), (self.rise, RISE)]);
        worst.extend(LATER.iter().map(|c| (c | OTHER_WAY, Vec::new())));
        let mut out = vec![make(worst, SeccompAction::KillProcess)?];
        // An order may ask for these, and then it fails and the machine goes on.
        let mut refused = of(&[(false, KEYS), (self.spawn, SPAWN), (self.share, SHARE)]);
        if !self.spawn {
            // What is not a thread is a program.
            let thread = l::CLONE_THREAD as u64;
            let not = SeccompCondition::new(0, SeccompCmpArgLen::Qword, SeccompCmpOp::MaskedEq(thread), 0).and_then(|c| SeccompRule::new(vec![c])).map_err(text)?;
            refused.insert(l::SYS_clone, vec![not.clone()]);
            refused.insert(l::SYS_clone | OTHER_WAY, vec![not]);
            #[cfg(target_arch = "x86_64")]
            refused.extend([l::SYS_fork, l::SYS_vfork].into_iter().flat_map(|c| [c, c | OTHER_WAY]).map(|c| (c, Vec::new())));
            // Its flags cannot be seen from a filter. Whoever finds that it is not there uses the one above.
            out.push(make([(l::SYS_clone3, Vec::new()), (l::SYS_clone3 | OTHER_WAY, Vec::new())].into(), SeccompAction::Errno(l::ENOSYS as u32))?);
        }
        out.push(make(refused, SeccompAction::Errno(l::EPERM as u32))?);
        Ok(out)
    }
}

/// A PC has the same calls again with this bit, for programs with short addresses.
#[cfg(target_arch = "x86_64")]
const OTHER_WAY: i64 = 0x4000_0000;
#[cfg(not(target_arch = "x86_64"))]
const OTHER_WAY: i64 = 0;
/// And some that have there a number of their own: execve, ptrace, kexec_load, process_vm_readv, process_vm_writev and execveat.
#[cfg(target_arch = "x86_64")]
const LATER: Calls = &[520, 521, 528, 539, 540, 545];
#[cfg(not(target_arch = "x86_64"))]
const LATER: Calls = &[];

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::process::ExitStatusExt;
    use std::process::Command;

    #[test]
    fn what_is_asked() {
        let all = Sandbox { old: false, rise: true, spawn: true, share: true };
        assert_eq!(Sandbox::read("on"), Ok(Some(all)));
        assert_eq!(Sandbox::read("off"), Ok(None));
        assert_eq!(Sandbox::read("on,obsolete=allow,elevateprivileges=deny,spawn=deny,resourcecontrol=deny"), Ok(Some(Sandbox { old: true, rise: false, spawn: false, share: false })));
        for bad in ["on,spawn=x", "on,spawn=children", "maybe", "on,x=1"] {
            assert!(Sandbox::read(bad).is_err(), "{bad}");
        }
    }

    const ME: &str = "OXHIVE_TEST_SHUT";

    /// Each one in a program of its own: there is no way back.
    #[test]
    fn what_it_cannot_do_any_more() {
        if let Ok(what) = std::env::var(ME) {
            Sandbox::read("on,obsolete=deny,elevateprivileges=deny,spawn=deny,resourcecontrol=deny").unwrap().unwrap().shut().unwrap();
            match what.as_str() {
                "threads" => assert_eq!(std::thread::spawn(|| 7).join().unwrap(), 7),
                "program" => assert_eq!(Command::new("/bin/true").status().unwrap_err().raw_os_error(), Some(l::EPERM)),
                "root" => drop(std::os::unix::fs::chroot("/")),
                _ => unreachable!(),
            }
            return;
        }
        for (what, killed) in [("threads", None), ("program", None), ("root", Some(l::SIGSYS))] {
            let out = Command::new(std::env::current_exe().unwrap()).args(["--exact", "sandbox::tests::what_it_cannot_do_any_more"]).env(ME, what).output().unwrap();
            assert_eq!((out.status.success(), out.status.signal()), (killed.is_none(), killed), "{what}: {}", String::from_utf8_lossy(&out.stdout));
        }
    }
}
