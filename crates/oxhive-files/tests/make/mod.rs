//! Makes a backup of Proxmox VE as its description says, for the tests of whoever reads them.

use oxhive_files::vma::{CLUSTER, md5};

const ID: [u8; 16] = *b"one backup of it";

pub fn sealed(mut b: Vec<u8>, at: usize) -> Vec<u8> {
    b[at..at + 16].fill(0);
    let sum = md5(&b);
    b[at..at + 16].copy_from_slice(&sum);
    b
}

pub fn vma(config: &str, disks: &[(&str, &[u8])]) -> Vec<u8> {
    let mut texts = vec![0u8; 1];
    let mut text = |t: &[u8]| {
        let at = texts.len() as u32;
        texts.extend((t.len() as u16).to_be_bytes());
        texts.extend(t);
        at.to_be_bytes()
    };
    let mut h = vec![0u8; 12288];
    h[..8].copy_from_slice(b"VMA\0\0\0\0\x01");
    h[8..24].copy_from_slice(&ID);
    h[2044..2048].copy_from_slice(&text(b"qemu-server.conf\0"));
    h[3068..3072].copy_from_slice(&text(config.as_bytes()));
    for (i, (name, data)) in disks.iter().enumerate() {
        let at = 4096 + (i + 1) * 32;
        h[at..at + 4].copy_from_slice(&text(&[name.as_bytes(), b"\0"].concat()));
        h[at + 8..at + 16].copy_from_slice(&(data.len() as u64).to_be_bytes());
    }
    texts.resize(texts.len().next_multiple_of(512), 0);
    for (at, v) in [(48, 12288), (52, texts.len()), (56, 12288 + texts.len())] {
        h[at..at + 4].copy_from_slice(&(v as u32).to_be_bytes());
    }
    let mut out = sealed([h, texts].concat(), 32);
    // From the last to the first: their order says nothing.
    let mut all: Vec<_> = disks.iter().enumerate().flat_map(|(i, (_, d))| d.chunks(CLUSTER).enumerate().map(move |(n, c)| (i as u8 + 1, n as u32, c))).collect();
    all.reverse();
    for part in all.chunks(59) {
        let mut e = vec![0u8; 512];
        e[..4].copy_from_slice(b"VMAE");
        e[8..24].copy_from_slice(&ID);
        let (mut data, mut blocks) = (vec![], 0u16);
        for (i, (disk, n, cluster)) in part.iter().enumerate() {
            let mut mask = 0u16;
            for (b, block) in cluster.chunks(4096).enumerate().filter(|(_, b)| b.iter().any(|x| *x != 0)) {
                mask |= 1 << b;
                blocks += 1;
                data.extend(block);
                data.resize(data.len().next_multiple_of(4096), 0);
            }
            let at = 40 + i * 8;
            e[at..at + 2].copy_from_slice(&mask.to_be_bytes());
            e[at + 3] = *disk;
            e[at + 4..at + 8].copy_from_slice(&n.to_be_bytes());
        }
        e[6..8].copy_from_slice(&blocks.to_be_bytes());
        out.extend(sealed(e, 24));
        out.extend(data);
    }
    out
}
