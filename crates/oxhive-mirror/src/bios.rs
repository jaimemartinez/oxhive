//! What a computer with BIOS starts with: the first sector of the drive, and the loader in a partition without a file system.
//!
//! There are two places in that partition. The new one is written in the one that is not in use and read again; only then
//! the first sector is told of it, in one write of one sector. A cut in the middle leaves the one of before.

const SECTOR: usize = 512;
/// Of the first sector, what is code. After it come the number of the drive and the partitions, which are not ours.
const CODE: usize = 440;
const WHERE: usize = 0x5c;
const CHECK: usize = 0x66;
/// In the first sector of the loader: where the rest of it is.
const REST: usize = 0x1f4;
/// Of the partition of 1 MiB, in sectors.
pub const PLACES: [u64; 2] = [0, 1024];
pub const MOST: usize = 1024 * SECTOR;

fn number(b: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(b.get(at..at + 8)?.try_into().ok()?))
}

/// The loader as it goes in the sector `at` of the drive, whole sectors.
pub fn core(image: &[u8], at: u64) -> Result<Vec<u8>, String> {
    if image.len() <= SECTOR || image.len() > MOST {
        return Err(format!("a loader of {} bytes is not one that fits", image.len()));
    }
    let mut out = image.to_vec();
    out.resize(image.len().div_ceil(SECTOR) * SECTOR, 0);
    out[REST..REST + 8].copy_from_slice(&(at + 1).to_le_bytes());
    Ok(out)
}

/// The first sector of the drive with the code of `boot`, which looks for the loader in the sector `at`.
pub fn first(now: &[u8], boot: &[u8], at: u64) -> Result<Vec<u8>, String> {
    if now.len() != SECTOR || boot.len() != SECTOR || boot[510..] != [0x55, 0xaa] {
        return Err("the first sector of the loader is not understood".into());
    }
    let mut out = now.to_vec();
    out[..CODE].copy_from_slice(&boot[..CODE]);
    out[WHERE..WHERE + 8].copy_from_slice(&at.to_le_bytes());
    // Some BIOS say another number of drive: the usual loader trusts it too, when it is not a diskette.
    out[CHECK..CHECK + 2].copy_from_slice(&[0x90, 0x90]);
    out[510..].copy_from_slice(&[0x55, 0xaa]);
    Ok(out)
}

/// In which of the places of the partition that begins in `begins` the first sector looks for the loader.
pub fn place(first: &[u8], begins: u64) -> Option<usize> {
    let at = number(first, WHERE)?;
    PLACES.iter().position(|p| begins + p == at)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_sector_keeps_the_partitions() {
        let mut now = vec![7u8; 512];
        now[510..].copy_from_slice(&[0x55, 0xaa]);
        let mut boot = vec![1u8; 512];
        boot[510..].copy_from_slice(&[0x55, 0xaa]);
        for (n, p) in PLACES.iter().enumerate() {
            let out = first(&now, &boot, 2048 + p).unwrap();
            assert_eq!((&out[440..510], &out[..0x5c]), (&now[440..510], &boot[..0x5c]));
            assert_eq!((place(&out, 2048), place(&out, 4096)), (Some(n), None));
        }
        assert!(first(&now, &[0; 512], 1).is_err());
        assert!(first(&now[1..], &boot, 1).is_err());
    }

    #[test]
    fn the_loader_knows_where_its_rest_is() {
        let c = core(&[3; 1300], 2048).unwrap();
        assert_eq!((c.len(), number(&c, REST)), (1536, Some(2049)));
        assert!(core(&[3; 512], 1).is_err() && core(&vec![0; MOST + 1], 1).is_err());
    }
}
