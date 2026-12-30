//! The certificates of Microsoft of 2023, in the memory of the UEFI firmware.
//!
//! Those of 2011 expired in 2026. What they signed goes on starting, because a firmware does not look at the date, but what is signed since
//! then is signed with the ones of 2023, and Debian 13 gives a memory that has only the old ones. The new ones are added beside them:
//! discs of before still need those. Each one goes only where the one that it follows is, so whoever took
//! those of Microsoft out does not get them back.
//!
//! A new machine has them from its first start. One that already has its memory only gets them when a person asks for it: the TPM
//! measures these variables, and whatever is encrypted with it, as BitLocker, asks for its recovery key.

use super::boot_entries::{ADDED, FIRST, GLOBAL, HEAD, KEEP, LEAVING, bounds, u32_at};
use anyhow::{Result, ensure};

/// EFI_IMAGE_SECURITY_DATABASE_GUID.
const IMAGES: [u8; 16] = [0xcb, 0xb2, 0x19, 0xd7, 0x3a, 0x3d, 0x96, 0x45, 0xa3, 0xbc, 0xda, 0xd0, 0x0e, 0x67, 0x65, 0x6f];
/// EFI_CERT_X509_GUID.
const X509: [u8; 16] = [0xa1, 0x59, 0xc0, 0xa5, 0xe4, 0x94, 0xa7, 0x4a, 0x87, 0xb5, 0xab, 0x15, 0x5c, 0x2b, 0xf0, 0x72];
/// The owner that Microsoft asks to write beside its certificates.
const MICROSOFT: [u8; 16] = [0xbd, 0x9a, 0xfa, 0x77, 0x59, 0x03, 0x32, 0x4d, 0xbd, 0x60, 0x28, 0xf4, 0xe7, 0x8f, 0x78, 0x4b];

/// Which variable, the name inside the certificate of 2011, and the one that follows it.
type New = (&'static str, [u8; 16], &'static [u8], &'static [u8]);
static NEW: [New; 4] = [
    ("KEK", GLOBAL, b"Microsoft Corporation KEK CA 2011", include_bytes!("../certs/microsoft-kek-2k-ca-2023.der")),
    ("db", IMAGES, b"Microsoft Windows Production PCA 2011", include_bytes!("../certs/windows-uefi-ca-2023.der")),
    ("db", IMAGES, b"Microsoft Corporation UEFI CA 2011", include_bytes!("../certs/microsoft-uefi-ca-2023.der")),
    ("db", IMAGES, b"Microsoft Corporation UEFI CA 2011", include_bytes!("../certs/microsoft-option-rom-uefi-ca-2023.der")),
];

struct Found {
    at: usize,
    data: std::ops::Range<usize>,
}

fn has(b: &[u8], what: &[u8]) -> bool {
    b.windows(what.len()).any(|w| w == what)
}

/// The one in force with that name, and where what is free begins and ends.
fn find(b: &[u8], name: &str, of: &[u8; 16]) -> Option<(Option<Found>, usize, usize)> {
    let end = bounds(b)?;
    let name: Vec<u8> = name.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect();
    let (mut at, mut found, mut leaving) = (FIRST, None, None);
    while at + HEAD <= end && b[at..at + 2] == [0xaa, 0x55] {
        let from = (at + HEAD).checked_add(u32_at(b, at + 36)?)?;
        let last = from.checked_add(u32_at(b, at + 40)?).filter(|e| *e <= end)?;
        if b[at + 44..at + HEAD] == *of && b.get(at + HEAD..from) == Some(&name[..]) {
            match b[at + 2] {
                ADDED => found = Some(Found { at, data: from..last }),
                // It is replaced by another one, which may not have been written.
                LEAVING => leaving = Some(Found { at, data: from..last }),
                _ => {}
            }
        }
        at = last.next_multiple_of(4);
    }
    Some((found.or(leaving), at, end))
}

/// Which ones it lacks. None if this is not a memory that is understood.
fn lacks(b: &[u8]) -> Option<Vec<usize>> {
    let mut out = vec![];
    for (i, (name, of, old, new)) in NEW.iter().enumerate() {
        let data = find(b, name, of)?.0.map_or(&[][..], |f| &b[f.data]);
        if has(data, old) && !has(data, new) {
            out.push(i);
        }
    }
    Some(out)
}

pub(super) fn is_old(b: &[u8]) -> bool {
    lacks(b).is_some_and(|l| !l.is_empty())
}

/// Adds the ones that it lacks. False if none was. If it fails, `b` is as it was.
pub(super) fn add(b: &mut [u8]) -> Result<bool> {
    let Some(missing) = lacks(b) else { anyhow::bail!("the UEFI variables are not laid out as expected") };
    let mut new = b.to_vec();
    for (name, of) in [("KEK", GLOBAL), ("db", IMAGES)] {
        let certs: Vec<&[u8]> = missing.iter().map(|i| &NEW[*i]).filter(|n| n.0 == name).map(|n| n.3).collect();
        if certs.is_empty() {
            continue;
        }
        let Some((Some(old), at, end)) = find(&new, name, &of) else { anyhow::bail!("the UEFI variable {name} is not there") };
        let mut data = new[old.data.clone()].to_vec();
        for c in certs {
            // A list with a single certificate: its kind, its length, nothing between, and that of each entry.
            data.extend(X509);
            [28 + 16 + c.len(), 0, 16 + c.len()].iter().for_each(|n| data.extend((*n as u32).to_le_bytes()));
            data.extend(MICROSOFT);
            data.extend(c);
        }
        let mut all = new[old.at..old.data.start].to_vec();
        all[2] = ADDED;
        all[40..44].copy_from_slice(&(data.len() as u32).to_le_bytes());
        all.extend(data);
        all.resize(all.len().next_multiple_of(4), 0xff);
        ensure!(at + all.len() + KEEP <= end && new[at..at + all.len()].iter().all(|b| *b == 0xff), "there is no room left in the UEFI variables");
        new[at..at + all.len()].copy_from_slice(&all);
        // As deleted: a bit less, which is all that this memory can do.
        new[old.at + 2] &= 0xfd;
    }
    b.copy_from_slice(&new);
    Ok(!missing.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with(vars: &[(&str, u8, &[u8; 16], &[u8])]) -> Vec<u8> {
        let mut b = crate::qemu::template(std::path::Path::new("/there/is/none")).unwrap();
        let mut at = FIRST;
        for (name, state, of, data) in vars {
            let name: Vec<u8> = name.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect();
            let mut v = vec![0xaa, 0x55, *state, 0, 0x27, 0, 0, 0];
            v.extend([7; 28]);
            v.extend((name.len() as u32).to_le_bytes());
            v.extend((data.len() as u32).to_le_bytes());
            v.extend(*of);
            v.extend(name);
            v.extend(*data);
            b[at..at + v.len()].copy_from_slice(&v);
            at = (at + v.len()).next_multiple_of(4);
        }
        b
    }

    const OLD: [(&str, u8, &[u8; 16], &[u8]); 3] = [
        ("PK", ADDED, &GLOBAL, b"of whoever made it"),
        ("KEK", ADDED, &GLOBAL, b"..Microsoft Corporation KEK CA 2011.."),
        ("db", ADDED, &IMAGES, b"..Microsoft Windows Production PCA 2011..Microsoft Corporation UEFI CA 2011.."),
    ];

    fn now(b: &[u8], name: &str) -> Vec<u8> {
        let of = if name == "db" { IMAGES } else { GLOBAL };
        b[find(b, name, &of).unwrap().0.unwrap().data].to_vec()
    }

    #[test]
    fn those_of_2023_go_beside_those_that_they_follow() {
        let mut b = with(&OLD);
        let before = b.clone();
        assert!(is_old(&b) && add(&mut b).unwrap() && !is_old(&b));
        assert_eq!(b.len(), before.len());
        assert_eq!(now(&b, "PK"), OLD[0].3);
        assert!(now(&b, "KEK").starts_with(OLD[1].3) && now(&b, "db").starts_with(OLD[2].3), "what they had stays");
        assert_eq!((now(&b, "KEK").len(), now(&b, "db").len()), (OLD[1].3.len() + 44 + NEW[0].3.len(), OLD[2].3.len() + NEW[1..].iter().map(|n| 44 + n.3.len()).sum::<usize>()));
        // Its attributes and its time are the ones that it had.
        let at = find(&b, "db", &IMAGES).unwrap().0.unwrap().at;
        assert_eq!((&b[at + 4..at + 8], &b[at + 8..at + 36]), (&[0x27, 0, 0, 0][..], &[7; 28][..]));
        // Only once.
        let after = b.clone();
        assert!(!add(&mut b).unwrap() && b == after);
    }

    #[test]
    fn whoever_took_out_those_of_microsoft_does_not_get_them() {
        let mut own = with(&[("KEK", ADDED, &GLOBAL, b"mine"), ("db", ADDED, &IMAGES, b"mine too")]);
        let before = own.clone();
        assert!(!is_old(&own) && !add(&mut own).unwrap() && own == before);
        let mut windows = with(&[OLD[1], ("db", ADDED, &IMAGES, b"Microsoft Windows Production PCA 2011")]);
        assert!(add(&mut windows).unwrap());
        assert!(has(&now(&windows, "db"), b"Windows UEFI CA 2023") && !has(&now(&windows, "db"), b"Microsoft UEFI CA 2023"));
        // Nothing at all, as with Secure Boot off.
        assert!(!add(&mut with(&[])).unwrap());
    }

    #[test]
    fn only_the_ones_in_force_count() {
        let mut b = with(&[("db", 0x3d, &IMAGES, NEW[1].3), ("db", LEAVING, &IMAGES, OLD[2].3), ("db", ADDED, &GLOBAL, b"of another")]);
        assert!(add(&mut b).unwrap() && now(&b, "db").starts_with(OLD[2].3));
    }

    #[test]
    fn what_is_not_understood_is_left_as_it_was() {
        let full = vec![1; 200 << 10];
        for mut b in [vec![], vec![0xff; 540_672], with(&OLD)[..300].to_vec(), with(&[&OLD[..], &[("Other", ADDED, &GLOBAL, &full[..])]].concat())] {
            let before = b.clone();
            assert!(add(&mut b).is_err() && b == before);
        }
        let (good, mut seed) = (with(&OLD), 7u64);
        for _ in 0..3_000 {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            let mut b = good.clone();
            b[0x28 + (seed >> 33) as usize % 400] = (seed >> 24) as u8;
            let _ = add(&mut b);
            assert_eq!(b.len(), good.len());
        }
    }

    /// With what Debian gives, if it is here.
    #[test]
    fn the_memory_of_this_system_ends_with_all_of_them() {
        for file in ["/usr/share/OVMF/OVMF_VARS_4M.ms.fd", "/usr/share/AAVMF/AAVMF_VARS.ms.fd"] {
            let Ok(mut b) = std::fs::read(file) else { continue };
            add(&mut b).unwrap();
            for (name, .., new) in &NEW {
                assert!(has(&now(&b, name), new), "{file}: {name}");
            }
        }
    }
}
