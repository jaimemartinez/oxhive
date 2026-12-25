//! A machine whose guest leaves a value in its TPM and does not stop looking at what it has there.
//! See tests/tools/tpm-guest.S. They need swtpm and the UEFI firmware, and pass without them.

use super::*;

const PROGRAM: &[u8] = include_bytes!("../../../../tests/tools/tpm-guest.bin");

/// The smallest that the firmware starts: one section with everything.
fn program() -> Vec<u8> {
    let mut b = vec![0; 1024 + PROGRAM.len().next_multiple_of(512)];
    let size = (b.len() - 1024) as u32;
    let mut put = |at: usize, bytes: &[u8]| b[at..at + bytes.len()].copy_from_slice(bytes);
    put(0, b"MZ");
    put(0x3c, &64u32.to_le_bytes());
    put(64, b"PE\0\0\x64\x86\x01\0");
    // The size of what follows, and what it is: a 64 bit program.
    put(84, &[240, 0, 0x22, 0]);
    let o = 88;
    put(o, &[0x0b, 2]);
    for (at, n) in [(4, size), (16, 0x1000), (20, 0x1000), (32, 0x1000), (36, 512), (56, 0x2000), (60, 1024), (108, 16)] {
        put(o + at, &n.to_le_bytes());
    }
    // For the firmware.
    put(o + 68, &[10, 0]);
    let s = o + 240;
    put(s, b".text");
    for (at, n) in [(8, PROGRAM.len() as u32), (12, 0x1000), (16, size), (20, 1024), (36, 0x6000_0020)] {
        put(s + at, &n.to_le_bytes());
    }
    put(1024, PROGRAM);
    b
}

/// A disk with it where the firmware looks for one: FAT12, with a sector in each cluster.
fn disk() -> Vec<u8> {
    const FIRST: usize = 8;
    let program = program();
    let mut b = vec![0; 2048 * 512];
    b[..3].copy_from_slice(&[0xeb, 0x3c, 0x90]);
    b[3..11].copy_from_slice(b"OXHIVE  ");
    // 512 bytes, 1 sector, 1 reserved, 1 table of 6 sectors, 16 entries, 2048 sectors.
    b[11..24].copy_from_slice(&[0, 2, 1, 1, 0, 1, 16, 0, 0, 8, 0xf8, 6, 0]);
    b[24..28].copy_from_slice(&[32, 0, 2, 0]);
    b[38] = 0x29;
    b[43..62].copy_from_slice(b"OXHIVE     FAT12   ");
    b[510..512].copy_from_slice(&[0x55, 0xaa]);
    let last = 4 + program.len() / 512 - 1;
    let mut link = |n: usize, to: usize| {
        let at = 512 + n * 3 / 2;
        let (shift, mask) = if n % 2 == 1 { (4, 0x000f) } else { (0, 0xf000) };
        let v = u16::from_le_bytes([b[at], b[at + 1]]) & mask | (to as u16) << shift;
        b[at..at + 2].copy_from_slice(&v.to_le_bytes());
    };
    for (n, to) in [(0, 0xff8), (1, 0xfff), (2, 0xfff), (3, 0xfff)] {
        link(n, to);
    }
    (4..=last).for_each(|n| link(n, if n == last { 0xfff } else { n + 1 }));
    let mut entry = |sector: usize, i: usize, name: &[u8; 11], folder: bool, cluster: u8, size: usize| {
        let e = &mut b[sector * 512 + i * 32..][..32];
        e[..11].copy_from_slice(name);
        e[11] = if folder { 0x10 } else { 0x20 };
        e[26] = cluster;
        e[28..].copy_from_slice(&(size as u32).to_le_bytes());
    };
    entry(FIRST - 1, 0, b"EFI        ", true, 2, 0);
    for (sector, parent) in [(FIRST, 0), (FIRST + 1, 2)] {
        entry(sector, 0, b".          ", true, (sector - FIRST) as u8 + 2, 0);
        entry(sector, 1, b"..         ", true, parent, 0);
    }
    entry(FIRST, 2, b"BOOT       ", true, 3, 0);
    entry(FIRST + 1, 2, b"BOOTX64 EFI", false, 4, program.len());
    b[(FIRST + 2) * 512..][..program.len()].copy_from_slice(&program);
    b
}

/// None if this computer lacks something for it.
fn lab() -> Option<Lab> {
    let mut lab = Lab::new();
    let tools = &lab.a.m().tools;
    if tools.swtpm.is_none() || tools.uefi.is_none() {
        assert!(std::env::var_os("OXHIVE_TEST_TPM").is_none(), "install swtpm and ovmf");
        println!("without swtpm or the UEFI firmware");
        return None;
    }
    let raw = lab.a.data.join("boot.raw");
    std::fs::write(&raw, disk()).unwrap();
    std::fs::File::options().write(true).open(&raw).unwrap().set_len(1 << 30).unwrap();
    std::fs::remove_file(disk_path(&lab.a.dir(), 0)).unwrap();
    lab.a.run(convert(lab.a.m(), &raw, "raw", &disk_path(&lab.a.dir(), 0), "qcow2"));
    std::fs::remove_file(raw).unwrap();
    let s = Settings { firmware: Firmware::Uefi, tpm: true, memory_mib: 128, ..lab.a.m().entry(VM).unwrap().vm().settings };
    lab.a.run(lab.a.m().update(VM, s, false)).unwrap();
    lab.keys = true;
    Some(lab)
}

fn word(side: &Side, at: u32) -> u32 {
    side.run(async {
        let v = side.m().entry(VM).unwrap().qmp("human-monitor-command", Some(json!({ "command-line": format!("xp /1wx {at:#x}") }))).await.unwrap();
        u32::from_str_radix(v.as_str().unwrap().split("0x").last().unwrap().trim(), 16).unwrap()
    })
}

/// The guest goes on, always with the same in its TPM, and after switching it off and on again
/// what it left there is still there.
pub(super) fn check_keys(side: &Side, at_least: u32) {
    let n = side.number();
    assert!(n >= at_least, "the machine went back from {at_least} to {n}");
    until("the guest goes on", || side.number() > n + 20);
    assert_eq!(word(side, 0x8008), 0, "its TPM changed");
    side.run(side.m().stop(VM)).unwrap();
    check_kept(side);
}

/// Starts it: what it left in its TPM the first time is there.
fn check_kept(side: &Side) {
    side.run(side.m().start(VM)).unwrap();
    until("the guest looks at its TPM", || side.number() > 20);
    assert_eq!(word(side, 0x8004), 2, "the value is not there");
}

/// The swtpm that are left of a side.
fn processes(side: &Side) -> usize {
    let of = |p: PathBuf| {
        std::fs::read_to_string(p.join("comm")).is_ok_and(|c| c.starts_with("swtpm")) && std::fs::read_link(p.join("cwd")).is_ok_and(|d| d.starts_with(&side.data))
    };
    std::fs::read_dir("/proc").unwrap().flatten().filter(|p| of(p.path())).count()
}

#[test]
fn the_keys_travel_with_a_running_machine() {
    let Some(lab) = lab() else { return };
    lab.start();
    assert_eq!(word(&lab.a, 0x8004), 1, "it is the first time");
    let before = lab.a.number();
    let (state, text) = lab.result(lab.launch(lab.fast_trip()));
    println!("{text}");
    assert_eq!(state, State::Ok, "{text}");
    assert!(std::ptr::eq(lab.settled(), &lab.b));
    until("the TPM of the source ends", || processes(&lab.a) == 0);
    assert_eq!(processes(&lab.b), 1);
    lab.check_clean(&lab.b);
    check_keys(&lab.b, before);
    let record = std::fs::read_to_string(lab.a.data.join("tasks.jsonl")).unwrap_or_default();
    assert!(!record.contains("tpm"), "{record}");
}

#[test]
fn the_keys_travel_with_a_stopped_machine() {
    let Some(lab) = lab() else { return };
    lab.start();
    lab.a.run(lab.a.m().stop(VM)).unwrap();
    let state = crate::tpm::read(&lab.a.dir()).unwrap().unwrap();
    let (end, text) = lab.result(lab.launch(lab.trip()));
    assert_eq!((end, text.as_str()), (State::Ok, "Now on b"));
    assert!(std::ptr::eq(lab.settled(), &lab.b));
    assert!(crate::tpm::read(&lab.b.dir()).unwrap().unwrap() == state, "it is not the same state");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(lab.b.dir().join("tpm")).unwrap().permissions().mode() & 0o777, 0o700);
    }
    assert_eq!(processes(&lab.a) + processes(&lab.b), 0);
    check_kept(&lab.b);
}

/// Nothing is lost if the other node cannot open them, and it is known before copying anything.
#[test]
fn keys_that_the_other_node_cannot_open_stay() {
    let Some(lab) = lab() else { return };
    lab.start();
    lab.a.run(lab.a.m().stop(VM)).unwrap();
    let state = crate::tpm::read(&lab.a.dir()).unwrap().unwrap();
    crate::tpm::write(&lab.a.dir(), b"of another time").unwrap();
    let (end, text) = lab.result(lab.launch(lab.trip()));
    assert!(end == State::Error && text.contains("cannot open its state"), "{text}");
    assert!(std::ptr::eq(lab.settled(), &lab.a));
    crate::tpm::write(&lab.a.dir(), &state).unwrap();
    check_kept(&lab.a);
}

#[test]
fn a_move_with_keys_that_is_cut_leaves_one_owner_with_all_of_them() {
    for (point, what, expect) in [
        ("source copying", KillSource, Source), ("source ready", KillSource, Source), ("source handed", KillSource, Target),
        ("target arriving*", KillTarget, Source), ("target received", KillTarget, Source), ("target owned", KillTarget, Target),
        ("source copied*", KillTargetQemu, Source), ("source ready*", Cut, Target), ("source stopped", Cut, Source),
        ("source handed*", KillServers, Target), ("target armed*", PowerTarget, Source), ("source handed", AllDown, SourceOff),
    ] {
        let Some(point) = chosen(point) else { continue };
        let Some(mut lab) = lab() else { return };
        fault_in(&mut lab, false, point, what, expect);
        let one = lab.settled();
        let other = if std::ptr::eq(one, &lab.a) { &lab.b } else { &lab.a };
        until("no TPM is left behind", || processes(other) == 0);
        if matches!(expect, SourceOff) {
            until("the guest looks at its TPM", || one.number() > 20);
            assert_eq!(word(one, 0x8004), 2, "the value is not there");
        }
    }
}

#[test]
fn a_stopped_machine_with_keys_survives_dead_servers() {
    for (point, at_source, there) in [("source copying", true, false), ("source handed", true, true), ("target arriving", false, false), ("target owned", false, true)] {
        println!("stopped, dies at {point}");
        let Some(mut lab) = lab() else { return };
        lab.start();
        lab.a.run(lab.a.m().stop(VM)).unwrap();
        let state = crate::tpm::read(&lab.a.dir()).unwrap().unwrap();
        let gate = if at_source { lab.a.gate(point) } else { lab.b.gate(point) };
        let id = lab.launch(lab.trip());
        lab.reaches(&gate, id);
        let side = if at_source { &mut lab.a } else { &mut lab.b };
        side.kill();
        std::thread::sleep(Duration::from_secs(1));
        side.open();
        let has = lab.settled();
        assert_eq!(std::ptr::eq(has, &lab.b), there, "{point}");
        assert!(crate::tpm::read(&has.dir()).unwrap().unwrap() == state, "{point}: it is not the same state");
        check_kept(has);
    }
}

#[test]
#[ignore = "only measures"]
fn what_a_tpm_adds_to_the_pause() {
    let mut all = [vec![], vec![]];
    for i in 0..2 * std::env::var("OXHIVE_TEST_TURNS").map_or(5, |n| n.parse().unwrap()) {
        let Some(lab) = lab() else { return };
        let with = i % 2 == 1;
        if with {
            lab.start();
        } else {
            let s = Settings { tpm: false, ..lab.a.m().entry(VM).unwrap().vm().settings };
            lab.a.run(lab.a.m().update(VM, s, false)).unwrap();
            lab.a.run(lab.a.m().start(VM)).unwrap();
            // Its program waits for a TPM that is not there, once the firmware is done.
            std::thread::sleep(Duration::from_secs(20));
        }
        let (_, text) = lab.result(lab.launch(lab.fast_trip()));
        let ms: u32 = text.split("stopped for ").nth(1).and_then(|t| t.split(' ').next()).and_then(|n| n.parse().ok()).unwrap_or_else(|| panic!("{text}"));
        all[with as usize].push(ms);
    }
    println!("without a TPM {:?} ms, with it {:?} ms", all[0], all[1]);
}
