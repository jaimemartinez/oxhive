// From: hw/i386/x86-common.c
// Public: Documentation/arch/x86/boot.rst of Linux (the boot protocol, 2.15)
//
// Copyright (c) 2003-2004 Fabrice Bellard
// Copyright (c) 2019, 2024 Red Hat, Inc.
//
// Permission is hereby granted, free of charge, to any person obtaining a copy
// of this software and associated documentation files (the "Software"), to deal
// in the Software without restriction, including without limitation the rights
// to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
// copies of the Software, and to permit persons to whom the Software is
// furnished to do so, subject to the following conditions:
//
// The above copyright notice and this permission notice shall be included in
// all copies or substantial portions of the Software.
//
// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
// IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
// FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL
// THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
// LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
// OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN
// THE SOFTWARE.
//! A Linux kernel for a machine that starts with firmware: it is not put in the memory, but in what the firmware reads (`fw_cfg`), with the header already filled in. OVMF takes it from there by itself; SeaBIOS needs a ROM that
//! does it, which is not here.
//!
//! A kernel that is ELF (PVH) or multiboot is refused: that is not there yet.
use crate::fw_cfg::{Item, Setup, key};
use crate::linux::Source;
use oxhive_engine_base::Refused;
use std::io;
use std::sync::Arc;

pub type Shared = Arc<dyn Source + Send + Sync>;

/// What a person gave.
#[derive(Clone)]
pub struct Kernel {
    pub kernel: Shared,
    pub disk: Option<Shared>,
    pub line: String,
    /// The description of the hardware as a tree, for those that want one.
    pub tree: Option<Shared>,
    /// The first program of a start with Secure Boot, that looks at the kernel.
    pub shim: Option<Shared>,
}

/// Several, one after another, as if they were one. Each one with where it begins in its own.
struct Chain(Vec<(Shared, u64, u64)>);
impl Source for Chain {
    fn len(&self) -> io::Result<u64> {
        Ok(self.0.iter().map(|p| p.2).sum())
    }
    fn read(&self, mut at: u64, mut out: &mut [u8]) -> io::Result<()> {
        for (from, first, len) in &self.0 {
            if at >= *len {
                at -= len;
                continue;
            }
            let (now, rest) = out.split_at_mut((len - at).min(out.len() as u64) as usize);
            from.read(first + at, now)?;
            (at, out) = (0, rest);
            if out.is_empty() {
                break;
            }
        }
        if out.is_empty() { Ok(()) } else { Err(io::ErrorKind::UnexpectedEof.into()) }
    }
}

const HEADER: usize = 8192;
/// It is a description of the hardware as a tree.
const TREE: u32 = 2;
/// The kernel takes its first disk at any address.
const ANYWHERE: u16 = 2;

fn no(why: impl std::fmt::Display) -> Refused {
    Refused::new(format!("that kernel cannot be started: {why}"))
}

/// What `vga=` says, as the header wants it.
fn screen(line: &str) -> Result<Option<u16>, Refused> {
    let Some((_, said)) = line.split_once("vga=") else { return Ok(None) };
    for (name, mode) in [("normal", 0xffff), ("ext", 0xfffe), ("ask", 0xfffd)] {
        if said.starts_with(name) {
            return Ok(Some(mode));
        }
    }
    let said = said.split(' ').next().unwrap_or_default();
    let (digits, base) = match said.strip_prefix("0x").or_else(|| said.strip_prefix("0X")) {
        Some(d) => (d, 16),
        None if said.len() > 1 && said.starts_with('0') => (&said[1..], 8),
        None => (said, 10),
    };
    let bad = || no("invalid 'vga=' kernel parameter");
    if digits.starts_with('+') {
        return Err(bad());
    }
    u32::from_str_radix(digits, base).map(|n| Some(n as u16)).map_err(|_| bad())
}

/// Puts it among what the firmware reads. `top` is where the memory below 4 GiB ends, without what the firmware keeps for its tables.
pub fn give(to: &mut Setup, given: &Kernel, top: u32) -> Result<(), Refused> {
    let whole = given.kernel.len().map_err(no)?;
    if whole == 0 || whole >= 1 << 31 {
        return Err(no(format!("it has {whole} bytes")));
    }
    let mut h = [0; HEADER];
    let there = whole.min(HEADER as u64) as usize;
    given.kernel.read(0, &mut h[..there]).map_err(no)?;
    let two = |h: &[u8; HEADER], at: usize| u16::from_le_bytes([h[at], h[at + 1]]);
    let version = if h[0x202..0x206] == *b"HdrS" {
        two(&h, 0x206)
    } else if h[..4] == *b"\x7fELF" || h.as_chunks::<4>().0.contains(&0x1bad_b002u32.to_le_bytes()) {
        return Err(no("one that is ELF or multiboot is not there yet"));
    } else {
        0
    };
    let line = [given.line.as_bytes(), &[0]].concat();
    if given.line.contains('\0') || line.len() > 0x1_0000 {
        return Err(no("its line is too long, or has a zero in it"));
    }
    let room = (given.line.len() as u32 + 16) & !15;
    let low = 0x9_a000u32.checked_sub(room);
    let (real, line_at, main) = if version < 0x200 || h[0x211] & 1 == 0 {
        (0x9_0000, low, 0x1_0000)
    } else if version < 0x202 {
        (0x9_0000, low, 0x10_0000)
    } else {
        (0x1_0000, Some(0x2_0000), 0x10_0000u32)
    };
    let line_at = line_at.filter(|at| *at >= real + 0x200).ok_or_else(|| no("its line is too long"))?;
    let mut put = |at: usize, bytes: &[u8]| h[at..at + bytes.len()].copy_from_slice(bytes);
    if version >= 0x202 {
        put(0x228, &line_at.to_le_bytes());
    } else {
        put(0x20, &0xa33fu16.to_le_bytes());
        put(0x22, &((line_at - real) as u16).to_le_bytes());
    }
    if let Some(mode) = screen(&given.line)? {
        put(0x1fa, &mode.to_le_bytes());
    }
    if version >= 0x200 {
        // The number of whoever loads it: that of QEMU, that is who it is taken for.
        put(0x210, &[0xb0]);
    }
    if version >= 0x201 {
        put(0x224, &((line_at - real - 0x200) as u16).to_le_bytes());
        h[0x211] |= 0x80;
    }
    let four = |n: u32| n.to_le_bytes();
    if let Some(disk) = &given.disk {
        if version < 0x200 {
            return Err(no("linux kernel too old to load a ram disk"));
        }
        let most = if version >= 0x20c && two(&h, 0x236) & ANYWHERE != 0 {
            u32::MAX
        } else if version >= 0x203 {
            u32::from_le_bytes([h[0x22c], h[0x22d], h[0x22e], h[0x22f]])
        } else {
            0x37ff_ffff
        };
        let most = most.min(top.saturating_sub(1));
        let len = disk.len().map_err(no)?;
        let Some(len) = u32::try_from(len).ok().filter(|l| *l < most) else {
            return Err(no(format!("initrd is too large, cannot support.(max: {most}, need {len})")));
        };
        let at = (most - len) & !0xfff;
        to.number(key::INITRD_ADDR, four(at));
        to.number(key::INITRD_SIZE, four(len));
        to.items.insert(key::INITRD_DATA, Item::Fixed(disk.clone()));
        h[0x218..0x21c].copy_from_slice(&four(at));
        h[0x21c..0x220].copy_from_slice(&four(len));
    }

    let sectors = if h[0x1f1] == 0 { 4 } else { u64::from(h[0x1f1]) };
    let first = (sectors + 1) * 512;
    if first > whole {
        return Err(no("invalid kernel header"));
    }
    let mut parts = vec![(given.kernel.clone(), 0, whole)];
    if let Some(tree) = &given.tree {
        if version < 0x209 {
            return Err(no("Linux kernel too old to load a dtb"));
        }
        let len = tree.len().ok().and_then(|l| u32::try_from(l).ok()).filter(|l| *l > 0 && *l < 1 << 28).ok_or_else(|| no("its tree of hardware is empty, or too big"))?;
        let at = whole.next_multiple_of(16);
        h[0x250..0x258].copy_from_slice(&(u64::from(main) + at).to_le_bytes());
        // Before it: that there is no other one after it, what it is, and its length.
        let mut before = vec![0; (at - whole) as usize + 8];
        before.extend(four(TREE));
        before.extend(four(len));
        let size = before.len() as u64;
        parts.push((Arc::new(before), 0, size));
        parts.push((tree.clone(), 0, len.into()));
    }
    let all: Shared = if parts.len() == 1 { given.kernel.clone() } else { Arc::new(Chain(parts)) };
    let size = all.len().map_err(no)?;

    let mut head = vec![0; first as usize];
    given.kernel.read(0, &mut head).map_err(no)?;
    if version > 0 {
        let n = head.len().min(HEADER);
        head[..n].copy_from_slice(&h[..n]);
    }
    to.number(key::CMDLINE_ADDR, four(line_at));
    to.number(key::CMDLINE_SIZE, four(line.len() as u32));
    to.number(key::CMDLINE_DATA, line);
    to.number(key::KERNEL_ADDR, four(main));
    to.number(key::KERNEL_SIZE, four((size - first) as u32));
    to.items.insert(key::KERNEL_DATA, Item::Fixed(Arc::new(Chain(vec![(all.clone(), first, size - first)]))));
    to.number(key::SETUP_ADDR, four(real));
    to.number(key::SETUP_SIZE, four(first as u32));
    to.number(key::SETUP_DATA, head);
    // As it is, for whoever looks at its signature.
    to.files.insert("etc/boot/kernel".into(), Item::Fixed(all));
    if let Some(shim) = &given.shim {
        to.files.insert("etc/boot/shim".into(), Item::Fixed(shim.clone()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kernel(version: u16, high: u8) -> Vec<u8> {
        let mut k: Vec<u8> = (0..0x2345).map(|n| (n % 251) as u8).collect();
        k[0x1f1] = 3;
        k[0x202..0x206].copy_from_slice(b"HdrS");
        k[0x206..0x208].copy_from_slice(&version.to_le_bytes());
        k[0x211] = high;
        k[0x22c..0x230].copy_from_slice(&0x7fff_ffffu32.to_le_bytes());
        k[0x236..0x238].copy_from_slice(&[0; 2]);
        k
    }
    fn asked(k: Vec<u8>, line: &str) -> Kernel {
        Kernel { kernel: Arc::new(k), disk: None, line: line.into(), tree: None, shim: None }
    }
    const TOP: u32 = (512 << 20) - 0x2_8000;
    fn all(i: &Item) -> Vec<u8> {
        let Item::Fixed(s) = i else { panic!() };
        let mut out = vec![0; s.len().unwrap() as usize];
        s.read(0, &mut out).unwrap();
        out
    }
    fn number(s: &Setup, key: u16) -> u32 {
        u32::from_le_bytes(all(&s.items[&key]).try_into().unwrap())
    }

    #[test]
    fn a_kernel_of_today() {
        let mut s = Setup::default();
        let k = kernel(0x20f, 1);
        let disk = vec![5u8; 0x1801];
        give(&mut s, &Kernel { disk: Some(Arc::new(disk.clone())), ..asked(k.clone(), "quiet vga=0x317 x") }, TOP).unwrap();
        assert_eq!([key::KERNEL_ADDR, key::SETUP_ADDR, key::CMDLINE_ADDR].map(|n| number(&s, n)), [0x10_0000, 0x1_0000, 0x2_0000]);
        assert_eq!([key::SETUP_SIZE, key::KERNEL_SIZE, key::CMDLINE_SIZE].map(|n| number(&s, n)), [0x800, 0x2345 - 0x800, 18]);
        assert_eq!(all(&s.items[&key::KERNEL_DATA]), k[0x800..]);
        assert_eq!(all(&s.items[&key::CMDLINE_DATA]), b"quiet vga=0x317 x\0");
        assert_eq!((all(&s.items[&key::INITRD_DATA]), number(&s, key::INITRD_ADDR)), (disk, (TOP - 1 - 0x1801) & !0xfff));
        let h = all(&s.items[&key::SETUP_DATA]);
        assert_eq!((h.len(), h[0x210], h[0x211], &h[0x1fa..0x1fc], &h[0x224..0x226]), (0x800, 0xb0, 0x81, &[0x17, 3][..], &[0, 0xfe][..]));
        assert_eq!((&h[0x218..0x21c], &h[0x228..0x22c]), (&number(&s, key::INITRD_ADDR).to_le_bytes()[..], &[0, 0, 2, 0][..]));
        assert_eq!(all(&s.files["etc/boot/kernel"]), k, "whoever looks at its signature sees it as it was");
    }

    #[test]
    fn a_tree_goes_after_it() {
        let mut s = Setup::default();
        let k = kernel(0x20f, 1);
        give(&mut s, &Kernel { tree: Some(Arc::new(b"tree".to_vec())), ..asked(k.clone(), "") }, TOP).unwrap();
        let data = all(&s.files["etc/boot/kernel"]);
        assert_eq!((&data[..0x2345], &data[0x2345..0x2350]), (&k[..], &[0; 11][..]));
        assert_eq!(&data[0x2350..], b"\0\0\0\0\0\0\0\0\x02\0\0\0\x04\0\0\0tree");
        assert_eq!(all(&s.items[&key::SETUP_DATA])[0x250..0x258], (0x10_0000u64 + 0x2350).to_le_bytes());
        // Pieces that go over from one to the next.
        let Item::Fixed(f) = &s.files["etc/boot/kernel"] else { panic!() };
        for at in 0x2340..data.len() {
            let mut two = [0; 2];
            assert_eq!(f.read(at as u64, &mut two).is_ok(), at + 2 <= data.len());
            assert!(at + 2 > data.len() || two == data[at..at + 2]);
        }
    }

    #[test]
    fn old_ones_and_those_that_cannot_be() {
        let go = |k: Vec<u8>, line: &str| {
            let mut s = Setup::default();
            give(&mut s, &asked(k, line), TOP).ok().map(|()| [key::KERNEL_ADDR, key::SETUP_ADDR, key::CMDLINE_ADDR].map(|n| number(&s, n)))
        };
        assert_eq!(go(kernel(0x20f, 0), "x"), Some([0x1_0000, 0x9_0000, 0x9_9ff0]));
        assert_eq!(go(kernel(0x201, 1), "x"), Some([0x10_0000, 0x9_0000, 0x9_9ff0]));
        let mut old = kernel(0, 0);
        old[0x202] = 0;
        assert_eq!(go(old, "x"), Some([0x1_0000, 0x9_0000, 0x9_9ff0]));
        assert!(go(vec![], "").is_none() && go(vec![0; 100], "").is_none() && go(kernel(0x201, 1), &"x".repeat(0xa000)).is_none());
        assert!(go([&b"\x7fELF"[..], &[0; 9000]].concat(), "").is_none());
        for (line, good) in [("vga=ask", true), ("vga=791", true), ("vga=0x", false), ("vga=", false), ("vga=1x", false), ("vga=010 a", true)] {
            assert_eq!(go(kernel(0x20f, 1), line).is_some(), good, "{line}");
        }
        let mut s = Setup::default();
        let big = Kernel { disk: Some(Arc::new(vec![0u8; 1 << 20])), ..asked(kernel(0x20f, 1), "") };
        assert!(give(&mut s, &big, 1 << 20).is_err() && give(&mut s, &big, 0).is_err());
    }
}
