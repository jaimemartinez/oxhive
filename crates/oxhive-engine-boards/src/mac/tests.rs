// Own
use super::*;
use crate::board::Wanted;
use crate::said::says;

fn wanted(program: &'static str) -> Wanted {
    Wanted { program, memory: 128 << 20, held: true, ..Wanted::default() }
}

#[test]
fn it_answers_as_the_original() {
    let via = |program, via: &str| Wanted { options: Options(vec![("via".into(), via.into())]), ..wanted(program) };
    says(&G3BEIGE, &wanted("ppc"), include_str!("said/g3beige.txt"));
    says(&MAC99, &wanted("ppc"), include_str!("said/mac99-cuda.txt"));
    says(&MAC99, &via("ppc", "pmu"), include_str!("said/mac99-pmu.txt"));
    says(&MAC99, &via("ppc64", "cuda"), include_str!("said/mac99-u3-cuda.txt"));
    says(&MAC99, &via("ppc64", "pmu"), include_str!("said/mac99-u3-pmu.txt"));
    says(&MAC99, &via("ppc64", "pmu-adb"), include_str!("said/mac99-u3-pmu-adb.txt"));
}

fn item(made: &board::Made, key: u16, len: usize) -> Vec<u8> {
    let mut door = made.machine.door();
    door.write(Space::MEMORY, FILES, &key.to_be_bytes());
    let mut one = [0];
    (0..len)
        .map(|_| {
            door.read(Space::MEMORY, FILES + 2, &mut one);
            one[0]
        })
        .collect()
}

#[test]
fn what_it_starts_from() {
    let turns = |order: Option<&str>, once: Option<&str>| Turns { order: order.map(String::from), once: once.map(String::from), ..Turns::default() };
    for (order, once, first, then) in [(None, None, b'c', b'c'), (Some("dc"), None, b'd', b'd'), (None, Some("d"), b'd', b'c'), (Some("d"), Some("c"), b'c', b'd'), (Some("ad"), None, b'd', b'd')] {
        let boot = turns(order, once);
        let made = G3BEIGE.made(&Wanted { boot: boot.clone(), ..wanted("ppc") }).unwrap();
        made.machine.reset_all(Reset::On);
        assert_eq!(item(&made, key::BOOT_DEVICE, 3), [first, 0, 0], "{order:?} {once:?}");
        boot.began.store(true, Ordering::SeqCst);
        made.machine.reset_all(Reset::Machine);
        assert_eq!(item(&made, key::BOOT_DEVICE, 2), [then, 0], "{order:?} {once:?}");
    }
    let refused = |board: &Board, order| board.made(&Wanted { boot: turns(Some(order), None), ..wanted("ppc") }).err().unwrap().to_string();
    assert_eq!(refused(&G3BEIGE, "an"), "No valid boot device for G3 Beige machine");
    assert_eq!(refused(&MAC99, "n"), "No valid boot device for Mac99 machine");
    // Only the new ones have the letters after d.
    assert!(MAC99.made(&Wanted { boot: turns(Some("f"), None), ..wanted("ppc") }).is_ok());
    assert!(G3BEIGE.made(&Wanted { boot: turns(Some("f"), None), ..wanted("ppc") }).is_err());
}

#[test]
fn what_is_refused() {
    let why = |board: &Board, w: Wanted| board.made(&w).err().unwrap().to_string();
    assert_eq!(why(&G3BEIGE, Wanted { memory: 2048 << 20, ..wanted("ppc") }), "Too much memory for this machine: 2048 MB, maximum 2047 MB");
    assert_eq!(why(&MAC99, Wanted { memory: 2049 << 20, ..wanted("ppc") }), "RAM size more than 2 GiB is not supported");
    assert_eq!(why(&G3BEIGE, Wanted { cpu: Some("970fx".into()), ..wanted("ppc64") }), "Bus model not supported on OldWorld Mac machine");
    assert_eq!(why(&MAC99, Wanted { cpu: Some("power9".into()), ..wanted("ppc64") }), "Bus model not supported on mac99 machine");
    assert!(why(&MAC99, Wanted { options: Options(vec![("via".into(), "x".into())]), ..wanted("ppc") }).starts_with("Invalid via value"));
    // With a clock that goes by itself it is to run, and there is nothing to run.
    assert!(why(&MAC99, Wanted { held: false, ..wanted("ppc") }).starts_with("could not load PowerPC bios"));
}

/// A program of 32 bits with one piece.
fn elf(at: u32, bytes: &[u8], len: u32) -> Vec<u8> {
    let mut f = vec![0; 0x54];
    f[..7].copy_from_slice(&[0x7f, b'E', b'L', b'F', 1, 2, 1]);
    let mut put = |to: usize, n: u32| f[to..to + 4].copy_from_slice(&n.to_be_bytes());
    put(16, 2 << 16 | u32::from(PPC));
    put(20, 1);
    put(24, at);
    put(28, 0x34);
    put(40, 0x34 << 16 | 32);
    put(44, 1 << 16);
    for (n, word) in [1, 0x54, at, at, bytes.len() as u32, len, 7, 4].into_iter().enumerate() {
        put(0x34 + 4 * n, word);
    }
    f.extend_from_slice(bytes);
    f
}

#[test]
fn the_firmware_as_a_program_or_as_it_is() {
    let made = |board: &Board, file: Vec<u8>| board.made(&Wanted { firmware: Firmware::Given(Arc::new(file)), ..wanted("ppc") });
    let read = |m: &board::Made, at: u64| {
        let mut b = [0; 4];
        m.machine.door().read(Space::MEMORY, at, &mut b);
        b
    };
    let m = made(&G3BEIGE, elf(0xfff0_0000, b"ABCD", 4)).unwrap();
    m.machine.reset_all(Reset::On);
    assert_eq!((read(&m, 0xfff0_0000), read(&m, 0xffc0_0000)), (*b"ABCD", [0; 4]));
    let m = made(&G3BEIGE, b"ABCD".to_vec()).unwrap();
    m.machine.reset_all(Reset::On);
    // The guest cannot write there.
    m.machine.door().write(Space::MEMORY, 0xffc0_0000, b"1234");
    assert_eq!(read(&m, 0xffc0_0000), *b"ABCD");
    // One that is not where the firmware goes, or that does not fit.
    assert!(made(&MAC99, elf(0xffc0_0000, b"ABCD", 4)).is_err());
    assert!(made(&MAC99, elf(0xffff_fffe, b"ABCD", 4)).is_err());
    assert!(made(&MAC99, vec![0; (1 << 20) + 1]).is_err());
}

#[test]
fn a_kernel_with_its_disk_and_its_line() {
    let given = |kernel: Vec<u8>, disk: Option<Vec<u8>>| Kernel { kernel: Arc::new(kernel), disk: disk.map(|d| Arc::new(d) as _), line: "a=b".into(), tree: None, shim: None };
    let made = MAC99.made(&Wanted { kernel: Some(given(elf(0xc000_2000, b"kernel", 0x3000), Some(b"disk".to_vec()))), ..wanted("ppc") }).unwrap();
    made.machine.reset_all(Reset::On);
    let number = |key| u32::from_le_bytes(item(&made, key, 4).try_into().unwrap());
    // From its lowest address: 0x3000 bytes, the room between them, and a page for the disk.
    assert_eq!((number(key::KERNEL_ADDR), number(key::KERNEL_SIZE)), (0x100_0000, 0x3000));
    assert_eq!((number(key::INITRD_ADDR), number(key::INITRD_SIZE), number(key::KERNEL_CMDLINE)), (0x110_3000, 4, 0x110_4000));
    assert_eq!(item(&made, key::BOOT_DEVICE, 2), b"m\0");
    let begins: Vec<(u64, &[u8])> = made.begins.iter().map(|(at, b)| (*at, &b[..])).collect();
    assert_eq!(begins, [(0x100_2000, &b"kernel"[..]), (0x110_3000, b"disk"), (0x110_4000, b"a=b\0")]);
    let refused = |kernel: Vec<u8>, memory: u64| MAC99.made(&Wanted { memory, kernel: Some(given(kernel, None)), ..wanted("ppc") }).is_err();
    // It has no room, or it ends after everything.
    assert!(refused(vec![0; 4], 16 << 20) && refused(vec![0; 2 << 20], 17 << 20) && refused(elf(0x0fff_f000, b"x", 0xffff_ffff), 128 << 20));
    assert!(refused(vec![0, 0x86, 1, 0xb, 0, 0, 0, 0], 128 << 20));
}
