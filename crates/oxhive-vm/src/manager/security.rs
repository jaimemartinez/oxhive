//! Secure Boot and TPM of the machines: what they need from the node, how they are changed and
//! what happens to their state with snapshots and copies.

use super::*;
use crate::tpm;

/// State of the TPM and UEFI variables, where there are any.
type Kept = (Option<Vec<u8>>, Option<Vec<u8>>);

/// Where the variables of before go: `efi-vars.old.fd`, then `efi-vars.old-2.fd` and so on, so the
/// oldest are always the ones without a number.
fn free_name(vars: &Path) -> PathBuf {
    let mut to = vars.with_extension("old.fd");
    for n in 2.. {
        if !to.exists() {
            break;
        }
        to = vars.with_extension(format!("old-{n}.fd"));
    }
    to
}

impl Manager {
    /// UEFI code and variables template that a machine needs.
    pub(super) fn firmware(&self, s: &Settings) -> Result<&(PathBuf, PathBuf)> {
        if s.secure_boot {
            return self.tools.secure.as_ref().ok_or_else(|| Error::bad(qemu::NO_SECURE_BOOT));
        }
        if s.arch().is_arm() {
            return self.tools.arm.firmware(s.arch()).ok_or_else(|| Error::bad(self.tools.arm.missing(s.arch()).unwrap_or_default()));
        }
        self.tools.uefi.as_ref().ok_or_else(|| Error::bad("Cannot find the QEMU UEFI firmware on this machine"))
    }

    /// The UEFI variables of a machine that has none yet.
    pub(super) fn new_vars(&self, s: &Settings) -> Result<Vec<u8>> {
        let mut vars = qemu::template(&self.firmware(s)?.1)?;
        // Without them it still starts all that was signed until 2026.
        if s.secure_boot && let Err(e) = secure_keys::add(&mut vars) {
            eprintln!("Warning: a new machine is left without the certificates of Secure Boot of 2023: {e:#}");
        }
        Ok(vars)
    }

    /// How a machine runs here, from what the node prefers to the last resort.
    pub(super) fn accel_of(&self, s: &Settings) -> Vec<String> {
        let mut accel = crate::arm::accel(s.arch(), &self.accel);
        // There a machine is told to be the processor of the node or another one, and QEMU cannot change that when it finds no KVM.
        if s.arch().is_arm() && accel.len() > 1 && accel[0] == "kvm" && !Path::new("/dev/kvm").exists() {
            accel.remove(0);
        }
        accel
    }

    /// Whether a machine for that processor is translated here, for which QEMU gives no guarantee that its guest stays in (docs/CONFINEMENT.md).
    pub(super) fn translates(&self, arch: Arch) -> bool {
        crate::arm::accel(arch, &self.accel).first().is_none_or(|a| a == "tcg" || a == "kvm" && !Path::new("/dev/kvm").exists())
    }

    /// Leaves the firmware ready for a machine that is about to start.
    pub(super) fn prepare_firmware(&self, s: &Settings, dir: &Path) -> Result<()> {
        if s.firmware != Firmware::Uefi {
            return Ok(());
        }
        let (code, _) = self.firmware(s)?;
        // Those of ARM have a memory for each, of a whole size.
        let join = cfg!(target_os = "linux") && s.arch() == Arch::X86_64;
        let vars = qemu::vars_path(dir);
        let old = match qemu::read_vars(dir) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            b => Some(b?),
        };
        let new = qemu::flash(old.clone(), &std::fs::read(code)?, &self.new_vars(s)?, join);
        if old.as_ref() != Some(&new) {
            write_atomic(&vars, &new)?;
        }
        Ok(())
    }

    /// Whoever creates, starts or receives a machine asks here through `check_security`.
    fn check_arch(&self, s: &Settings) -> Result<()> {
        let missing = match s.arch() {
            Arch::X86_64 => self.tools.missing(),
            a => self.tools.arm.missing(a),
        };
        missing.map_or(Ok(()), |why| Err(Error::bad(why)))
    }

    /// Says what is missing before there is a machine that cannot start.
    pub(super) fn check_security(&self, s: &Settings) -> Result<()> {
        self.check_arch(s)?;
        if s.secure_boot {
            self.firmware(s)?;
        }
        if s.tpm && self.tools.swtpm.is_none() {
            return Err(Error::bad(tpm::MISSING));
        }
        Ok(())
    }

    /// Why this node cannot provide each one, or null.
    pub(super) fn security_support(&self) -> Value {
        json!({
            "secure_boot_missing": self.tools.secure.is_none().then_some(qemu::NO_SECURE_BOOT),
            "tpm_missing": self.tools.swtpm.is_none().then_some(tpm::MISSING),
        })
    }

    /// Whether it has already started, so what is installed may depend on them.
    pub(super) fn security_fixed(&self, id: u32) -> bool {
        let dir = self.vm_dir(id);
        qemu::vars_path(&dir).exists() || self.entry(id).map_or_else(|_| tpm::state_path(&dir).exists(), |e| self.has_tpm_state(&e.vm()))
    }

    /// Whether what it trusts ends with the certificates of 2011. Null if it is not known, or without Secure Boot.
    pub(super) fn old_keys(&self, e: &Entry, vm: &Vm) -> Option<bool> {
        if !vm.settings.secure_boot {
            return None;
        }
        let dir = self.vm_dir(vm.id);
        let of = std::fs::metadata(qemu::vars_path(&dir)).and_then(|m| Ok((m.modified()?, m.len()))).ok()?;
        let mut seen = e.keys.lock().unwrap();
        // It is asked for each second, and it hardly ever changes.
        if seen.as_ref().is_none_or(|(at, _)| *at != of) {
            *seen = Some((of, secure_keys::is_old(&qemu::read_vars(&dir).ok()?)));
        }
        seen.as_ref().map(|s| s.1)
    }

    /// Adds the certificates of 2023 to a machine that already has its variables, and keeps the ones of before in a file.
    /// Only when a person asks for it: what the TPM measures changes, and BitLocker asks for its recovery key.
    pub async fn renew_keys(&self, id: u32) -> Result<()> {
        let e = self.entry(id)?;
        let _op = self.turn_of(&e).await?;
        e.require_stopped()?;
        self.require_free(&e)?;
        if !e.vm().settings.secure_boot {
            return Err(Error::bad("Secure Boot is off in this machine"));
        }
        let path = qemu::vars_path(&self.vm_dir(id));
        let old = qemu::vars_if_any(&self.vm_dir(id))?.ok_or_else(|| Error::conflict("This machine has not started yet: it will have the new certificates when it does"))?;
        let mut new = old.clone();
        if !secure_keys::add(&mut new).map_err(|e| Error::conflict(format!("The certificates were not added: {e:#}")))? {
            return Err(Error::conflict("This machine already has the certificates of 2023, or it does not trust those of Microsoft"));
        }
        write_atomic(&free_name(&path), &old)?;
        Ok(write_atomic(&path, &new)?)
    }

    /// The only way to change them after the first start. Nothing is destroyed: the TPM keeps its
    /// state for when it is turned on again, and the previous variables are set aside.
    pub async fn set_security(&self, id: u32, secure_boot: bool, tpm: bool) -> Result<()> {
        let e = self.entry(id)?;
        let _op = self.turn_of(&e).await?;
        e.require_stopped()?;
        self.require_free(&e)?;
        let vm = e.vm();
        let settings = Settings { secure_boot, tpm, ..vm.settings.clone() };
        settings.validate()?;
        self.check_security(&settings)?;
        settings.check_secure_memory(Some(&vm.settings))?;
        let vars = qemu::vars_path(&self.vm_dir(id));
        if secure_boot != vm.settings.secure_boot && vars.exists() {
            // Before saving: with Secure Boot on and variables without keys it would not protect.
            std::fs::rename(&vars, free_name(&vars))?;
        }
        self.save(&e, Vm { settings, next: vm.next.map(|n| Settings { secure_boot, tpm, ..n }), ..vm })
    }

    // ---- Snapshots ----
    //
    // What the guest encrypts with the TPM opens only with the TPM and the UEFI variables of the
    // same moment, so on machines with a TPM they go back together with the disks.

    fn kept(&self, id: u32, snapshot: &str) -> PathBuf {
        self.vm_dir(id).join("tpm-snapshots").join(snapshot)
    }

    /// Variables from before Secure Boot was turned on would turn it off without saying so.
    fn kept_vars(s: &Settings) -> &'static str {
        if s.secure_boot { "efi-vars-secure" } else { "efi-vars" }
    }

    pub(super) async fn keep_security(&self, vm: &Vm, snapshot: &str) -> Result<()> {
        self.write_security(vm, snapshot, &self.security_now(vm).await?)
    }

    /// What goes with a snapshot, by the name of its file.
    pub(super) async fn security_now(&self, vm: &Vm) -> Result<Vec<(&'static str, Vec<u8>)>> {
        let mut all = vec![];
        if vm.settings.tpm {
            let dir = self.vm_dir(vm.id);
            all.extend(self.tpm_state(vm).await?.map(|state| ("tpm", state)));
            all.extend(qemu::vars_if_any(&dir)?.map(|vars| (Self::kept_vars(&vm.settings), vars)));
        }
        Ok(all)
    }

    pub(super) fn write_security(&self, vm: &Vm, snapshot: &str, all: &[(&'static str, Vec<u8>)]) -> Result<()> {
        if !vm.settings.tpm {
            return Ok(());
        }
        let to = self.kept(vm.id, snapshot);
        std::fs::create_dir_all(&to)?;
        for (name, bytes) in all {
            write_atomic(&to.join(name), bytes)?;
        }
        Ok(())
    }

    pub(super) fn forget_security(&self, id: u32, snapshot: &str) {
        let _ = std::fs::remove_dir_all(self.kept(id, snapshot));
    }

    /// Read before touching the disks. Empty in snapshots from before there was a TPM.
    pub(super) fn kept_security(&self, vm: &Vm, snapshot: &str) -> Result<Kept> {
        let from = self.kept(vm.id, snapshot);
        let read = |name: &str| match std::fs::read(from.join(name)) {
            Ok(b) => Ok(Some(b)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        };
        if !vm.settings.tpm {
            return Ok((None, None));
        }
        Ok((read("tpm")?, read(Self::kept_vars(&vm.settings))?))
    }

    pub(super) async fn restore_security(&self, id: u32, (state, vars): Kept) -> Result<()> {
        let dir = self.vm_dir(id);
        if let Some(state) = state {
            tpm::settle(&dir).await;
            self.set_tpm_state(&self.entry(id)?.vm(), state).await?;
        }
        if let Some(vars) = vars {
            write_atomic(&qemu::vars_path(&dir), &vars)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::backup::tests::Lab;
    use super::*;

    #[test]
    fn what_a_machine_writes_is_read_up_to_a_size() {
        let dir = std::env::temp_dir().join(format!("oxhive-sizes-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("tpm")).unwrap();
        let grow = |file: &Path, size: u64| std::fs::File::create(file).unwrap().set_len(size).unwrap();
        let (vars, state, log) = (qemu::vars_path(&dir), tpm::state_path(&dir), dir.join("qemu.log"));
        assert!(qemu::vars_if_any(&dir).unwrap().is_none() && tpm::read(&dir).unwrap().is_none() && end_of(&log).is_empty());
        grow(&vars, qemu::MAX_VARS);
        grow(&state, tpm::LARGEST);
        assert_eq!(qemu::read_vars(&dir).unwrap().len() as u64, qemu::MAX_VARS);
        assert_eq!(tpm::read(&dir).unwrap().unwrap().len() as u64, tpm::LARGEST);
        // They take no room, and nobody has the memory for them.
        grow(&vars, 1 << 40);
        grow(&state, 1 << 40);
        assert_eq!(qemu::vars_if_any(&dir).unwrap_err().kind(), std::io::ErrorKind::InvalidData);
        assert!(tpm::read(&dir).is_err());
        let screen = reach::screen(&dir);
        std::fs::write(&screen, b"<html>").unwrap();
        assert!(reach::picture(&screen).is_err(), "it is not a picture");
        std::fs::write(&screen, b"\x89PNG\r\n\x1a\nrest").unwrap();
        assert_eq!(reach::picture(&screen).unwrap().len(), 12);
        grow(&screen, 1 << 40);
        assert!(reach::picture(&screen).is_err());
        // Of a log, the last lines that are whole.
        std::fs::write(&log, "short\n").unwrap();
        assert_eq!(end_of(&log), b"short\n");
        let line = format!("{}\n", "x".repeat(99));
        std::fs::write(&log, line.repeat(10_000) + "last\n").unwrap();
        let end = end_of(&log);
        assert!(end.len() <= 256 << 10 && end.starts_with(line.as_bytes()) && end.ends_with(b"x\nlast\n"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// The lab, with firmware and programs that exist even where the real ones do not.
    async fn lab(tools: impl FnOnce(&mut Tools)) -> Lab {
        let mut lab = Lab::new().await;
        lab.0 = Lab::open_with(&lab.1, |t| {
            t.secure = t.uefi.clone();
            t.swtpm = Some("swtpm".into());
            tools(t);
        });
        lab
    }

    /// As if it had been installed with everything on.
    fn install(lab: &Lab, state: &[u8], vars: &[u8]) {
        let e = lab.0.entry(100).unwrap();
        let mut vm = e.vm();
        (vm.settings.firmware, vm.settings.secure_boot, vm.settings.tpm) = (Firmware::Uefi, true, true);
        lab.0.save(&e, vm).unwrap();
        let dir = lab.0.vm_dir(100);
        tpm::write(&dir, state).unwrap();
        std::fs::write(qemu::vars_path(&dir), vars).unwrap();
    }

    fn files(lab: &Lab, id: u32) -> Kept {
        let dir = lab.0.vm_dir(id);
        (tpm::read(&dir).unwrap(), std::fs::read(qemu::vars_path(&dir)).ok())
    }

    fn pair(a: &str, b: &str) -> Kept {
        (Some(a.into()), Some(b.into()))
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn says_what_the_node_lacks_before_creating_anything() {
        let lab = lab(|t| (t.secure, t.swtpm) = (None, None)).await;
        let new = |v: Value| {
            let mut s = json!({ "name": "w", "cores": 1, "memory_mib": 64, "firmware": "uefi" });
            s.as_object_mut().unwrap().extend(v.as_object().unwrap().clone());
            serde_json::from_value::<Settings>(s).unwrap()
        };
        let e = lab.0.create(None, new(json!({ "tpm": true })), vec![]).await.unwrap_err().message;
        assert_eq!(e, tpm::MISSING);
        let e = lab.0.create(None, new(json!({ "secure_boot": true })), vec![]).await.unwrap_err().message;
        assert_eq!(e, qemu::NO_SECURE_BOOT);
        assert!(!lab.0.vm_dir(101).exists());
        let id = lab.0.create(None, new(json!({})), vec![]).await.unwrap();
        assert_eq!(lab.0.update(id, new(json!({ "tpm": true })), false).await.unwrap_err().message, tpm::MISSING);
        assert_eq!(lab.0.set_security(id, true, false).await.unwrap_err().message, qemu::NO_SECURE_BOOT);
        // One that came from another node says it when it is started.
        install(&lab, b"t", b"v");
        assert!(lab.0.start(100).await.is_err());
        assert!(lab.0.entry(100).unwrap().runtime().is_none());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn are_not_changed_by_accident_once_installed() {
        let lab = lab(|_| ()).await;
        let e = lab.0.entry(100).unwrap();
        // Before the first start they are settings like any other.
        let on = Settings { firmware: Firmware::Uefi, secure_boot: true, tpm: true, memory_mib: 128, ..e.vm().settings };
        assert!(lab.0.update(100, Settings { memory_mib: 96, ..on.clone() }, false).await.unwrap_err().message.contains("at least 128 MiB"));
        lab.0.update(100, on.clone(), false).await.unwrap();
        lab.0.update(100, Settings { tpm: false, ..on.clone() }, false).await.unwrap();
        install(&lab, b"identity", b"keys");
        // As sent by a client that does not know about them.
        for s in [Settings { tpm: false, ..on.clone() }, Settings { secure_boot: false, ..on.clone() }] {
            assert!(lab.0.update(100, s, false).await.unwrap_err().message.contains("already started"));
        }
        lab.0.update(100, Settings { cores: 2, ..on }, false).await.unwrap();

        lab.0.set_security(100, true, false).await.unwrap();
        assert_eq!(files(&lab, 100), pair("identity", "keys"), "it is still there if it is turned on again");
        lab.0.set_security(100, false, true).await.unwrap();
        assert_eq!(files(&lab, 100), (Some(b"identity".to_vec()), None));
        assert_eq!(std::fs::read(lab.0.vm_dir(100).join("efi-vars.old.fd")).unwrap(), b"keys");
        assert_eq!((e.vm().settings.secure_boot, e.vm().settings.tpm), (false, true));
        // Each change sets its own aside, and those of before stay as they were.
        for (on, now) in [(true, b"plain"), (false, b"later")] {
            std::fs::write(qemu::vars_path(&lab.0.vm_dir(100)), now).unwrap();
            lab.0.set_security(100, on, true).await.unwrap();
        }
        let aside = ["old", "old-2", "old-3"].map(|n| std::fs::read_to_string(lab.0.vm_dir(100).join(format!("efi-vars.{n}.fd"))).unwrap());
        assert_eq!(aside, ["keys", "plain", "later"]);
    }

    /// Needs the firmware with the keys of Microsoft (package ovmf).
    #[tokio::test(flavor = "multi_thread")]
    async fn the_certificates_of_2023_are_in_a_new_machine_and_in_an_old_one_only_if_asked() {
        let lab = lab(|t| t.secure = Tools::find(None).unwrap().secure).await;
        let (m, e) = (&lab.0, lab.0.entry(100).unwrap());
        let Some((_, template)) = m.tools.secure.clone() else { return };
        let on = Settings { firmware: Firmware::Uefi, secure_boot: true, memory_mib: 128, ..e.vm().settings };
        m.update(100, on.clone(), false).await.unwrap();
        assert_eq!(m.view(100).unwrap().old_keys, None, "it has no variables yet");
        assert!(m.renew_keys(100).await.unwrap_err().message.contains("has not started yet"));
        assert!(!secure_keys::is_old(&m.new_vars(&on).unwrap()));

        // One of before. Its start changes nothing of what it trusts.
        let old = std::fs::read(&template).unwrap();
        if !secure_keys::is_old(&old) {
            return;
        }
        let (dir, path) = (m.vm_dir(100), qemu::vars_path(&m.vm_dir(100)));
        std::fs::write(&path, &old).unwrap();
        m.prepare_firmware(&on, &dir).unwrap();
        let ready = std::fs::read(&path).unwrap();
        assert!(ready.starts_with(&old) && m.view(100).unwrap().old_keys == Some(true));

        m.renew_keys(100).await.unwrap();
        let new = std::fs::read(&path).unwrap();
        assert_eq!((new.len(), &new[old.len()..], m.view(100).unwrap().old_keys), (ready.len(), &ready[old.len()..], Some(false)));
        assert_eq!(std::fs::read(dir.join("efi-vars.old.fd")).unwrap(), ready);
        assert!(m.renew_keys(100).await.unwrap_err().message.contains("already has the certificates"));
        m.set_security(100, false, false).await.unwrap();
        assert!(m.renew_keys(100).await.unwrap_err().message.contains("Secure Boot is off") && m.view(100).unwrap().old_keys.is_none());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_restored_machine_keeps_its_tpm_and_a_copy_does_not() {
        let lab = lab(|_| ()).await;
        install(&lab, b"identity", b"keys");
        lab.0.backup(100, false).await.unwrap();
        let b = lab.newest().await;
        assert_eq!((&b["tpm"], &b["size"]), (&json!(true), &json!(2u64 << 30)), "only the disks count");
        let id = lab.0.restore_backup(b["id"].as_str().unwrap().into(), None, false, vec![]).await.unwrap();
        assert_eq!(files(&lab, id), pair("identity", "keys"));

        let new = serde_json::from_value(json!({ "name": "copy" })).unwrap();
        let id = lab.0.clone_vm(100, new).await.unwrap();
        assert_eq!(files(&lab, id), (None, Some(b"keys".to_vec())), "a new identity on its first start");
        assert!(lab.0.entry(id).unwrap().vm().settings.tpm);

        // Turned off, its state stays here and does not go anywhere else.
        lab.0.set_security(100, true, false).await.unwrap();
        lab.0.backup(100, false).await.unwrap();
        assert_eq!(lab.newest().await["tpm"], false);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn snapshots_go_back_together_with_the_tpm() {
        let lab = lab(|_| ()).await;
        lab.0.snapshot_create(100, "before").await.unwrap();
        install(&lab, b"one", b"vars one");
        lab.0.snapshot_create(100, "with").await.unwrap();
        install(&lab, b"two", b"vars two");
        lab.0.snapshot_rollback(100, "with").await.unwrap();
        assert_eq!(files(&lab, 100), pair("one", "vars one"));
        install(&lab, b"three", b"vars three");
        lab.0.snapshot_rollback(100, "before").await.unwrap();
        assert_eq!(files(&lab, 100), pair("three", "vars three"), "there was nothing to go back to");

        // Its variables belong to the time without Secure Boot.
        lab.0.set_security(100, false, true).await.unwrap();
        std::fs::write(qemu::vars_path(&lab.0.vm_dir(100)), b"open").unwrap();
        lab.0.snapshot_rollback(100, "with").await.unwrap();
        assert_eq!(files(&lab, 100), pair("one", "open"));
        lab.0.snapshot_delete(100, "with").await.unwrap();
        assert!(!lab.0.kept(100, "with").exists());
    }

    /// Needs the packages swtpm and ovmf (or edk2-ovmf).
    #[cfg(target_os = "linux")]
    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "needs swtpm and the UEFI firmware with the keys of Microsoft"]
    async fn a_real_tpm_lives_and_dies_with_its_machine() {
        let lab = Lab::new().await;
        assert!(lab.0.tools.swtpm.is_some() && lab.0.tools.secure.is_some(), "install swtpm and ovmf");
        let e = lab.0.entry(100).unwrap();
        let on = Settings { firmware: Firmware::Uefi, secure_boot: true, tpm: true, memory_mib: 256, ..e.vm().settings };
        lab.0.update(100, on, false).await.unwrap();
        let dir = lab.0.vm_dir(100);
        lab.0.start(100).await.unwrap();
        assert!(tpm::alive(&dir));
        let models = e.qmp("query-tpm", None).await.unwrap();
        assert_eq!(models[0]["model"], "tpm-crb", "{models}");
        // The firmware talks to it while it starts, and only then is there a state.
        for _ in 0..200 {
            if tpm::read(&dir).unwrap().is_some() { break }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert!(tpm::read(&dir).unwrap().is_some(), "the TPM has a state");
        lab.0.backup(100, false).await.unwrap();
        assert_eq!(lab.newest().await["tpm"], true);

        // It outlives the server, and the next one finds it.
        lab.0.disconnect().await;
        let second = Lab::open(&lab.1);
        second.adopt().await;
        assert!(tpm::alive(&dir) && second.entry(100).unwrap().runtime().is_some());
        second.stop(100).await.unwrap();
        assert!(!tpm::alive(&dir), "it ends with the machine");
        // The first server finds out by itself.
        while e.runtime().is_some() {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(tpm::read(&dir).unwrap().is_some_and(|s| !s.is_empty()));

        // One that is lost is noticed and does not take the machine with it.
        lab.0.start(100).await.unwrap();
        let pid = std::fs::read_to_string(dir.join("tpm.pid")).unwrap();
        std::process::Command::new("kill").args(["-9", pid.trim()]).status().unwrap();
        tokio::time::sleep(Duration::from_millis(500)).await;
        lab.0.refresh(&e).await;
        let v = serde_json::to_value(lab.0.view(100).unwrap()).unwrap();
        assert_eq!((&v["tpm_lost"], &v["status"]), (&json!(true), &json!("running")));
        lab.0.stop(100).await.unwrap();

        // Nobody connects to this one.
        let alone = tpm::start(lab.0.tools.swtpm.as_ref().unwrap(), &dir, lab.0.tools.confine, None).await.unwrap();
        assert!(tpm::alive(&dir));
        drop(alone);
        tpm::settle(&dir).await;
        assert!(!tpm::alive(&dir));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_tpm_that_does_not_start_stops_nothing_else() {
        let lab = lab(|t| t.swtpm = Some("does-not-exist".into())).await;
        install(&lab, b"identity", b"keys");
        let e = lab.0.start(100).await.unwrap_err().message;
        assert!(e.contains("swtpm"), "{e}");
        assert!(lab.0.entry(100).unwrap().runtime().is_none());
        assert_eq!(files(&lab, 100).0.unwrap(), b"identity");
    }
}
