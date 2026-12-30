// Public: SCSI Primary Commands - 3 (SPC-3), T10/1416-D, and SCSI Block Commands - 3 (SBC-3), for the pages; SCSI Multi-Media Commands - 6 (MMC-6), T10/1836-D, for those of a CD
//! What a unit says of itself, and what of that a guest may change.
use super::commands::Unit;
use super::{Sense, Setup, why};

const CACHE: u8 = 8;
/// Of the page of the cache, that writes are kept in it.
const KEEPS: u8 = 4;

/// Text of a fixed length.
fn text(out: &mut Vec<u8>, text: &str, len: usize) {
    out.extend(text.bytes().chain(std::iter::repeat(b' ')).take(len));
}
/// What fits in 32 bits.
fn most(n: u64) -> u32 {
    n.min(u32::MAX.into()) as u32
}

impl Setup {
    fn blocks_of(&self, bytes: u64) -> u64 {
        bytes / u64::from(self.block)
    }
    /// INQUIRY, which says it to whoever asks for so many bytes.
    pub(super) fn inquiry(&self, asked: usize) -> Vec<u8> {
        let kind = if self.cd { 5 } else { 0 };
        let more = if asked > 36 { asked.min(256) - 5 } else { 31 };
        let mut b = vec![kind, u8::from(self.removable) << 7, self.scsi, 0x12, more as u8, 0, 0, 0x12];
        text(&mut b, &self.vendor, 8);
        text(&mut b, &self.product, 16);
        b.extend(self.version.bytes().chain(std::iter::repeat(0)).take(4));
        b
    }
    /// One of its pages of what it is.
    pub(super) fn vital(&self, page: u8) -> Option<Vec<u8>> {
        let mut b = vec![if self.cd { 5 } else { 0 }, page, 0, 0];
        match page {
            0x00 => {
                b.push(0);
                b.extend(self.serial.as_ref().map(|_| 0x80));
                b.push(0x83);
                if !self.cd {
                    b.extend([0xb0, 0xb1, 0xb2]);
                }
            }
            0x80 => b.extend(self.serial.as_ref()?.bytes()),
            0x83 => {
                if let Some(id) = self.id.as_ref().filter(|i| !i.is_empty()) {
                    b.extend([2, 0, 0, id.len().min(247) as u8]);
                    b.extend(id.bytes().take(247));
                }
                if self.wwn != 0 {
                    b.extend([0x61, 3, 0, 8]);
                    b.extend(self.wwn.to_be_bytes());
                }
                if self.port_wwn != 0 {
                    b.extend([0x61, 0x93, 0, 8]);
                    b.extend(self.port_wwn.to_be_bytes());
                }
                if self.port != 0 {
                    b.extend([0x61, 0x94, 0, 4, 0, 0]);
                    b.extend(self.port.to_be_bytes());
                }
            }
            0xb0 if !self.cd => {
                let moves = most(self.blocks_of(self.most));
                // An order to write the same in no blocks is refused, and not taken for one of the whole disk.
                b.extend([1, 0]);
                b.extend((self.blocks_of(self.least.into()) as u16).to_be_bytes());
                for n in [moves, most(self.blocks_of(self.best.into())), 0, most(self.blocks_of(self.most_back)), 255, most(self.blocks_of(self.grain.into())), 0, 0, moves] {
                    b.extend(n.to_be_bytes());
                }
                b.resize(64, 0);
            }
            0xb1 => {
                b.extend(self.rotation.to_be_bytes());
                b.resize(64, 0);
            }
            0xb2 => b.extend(if self.grain == 0 { [0, 0, 1, 0] } else { [0, 0xe0, 2, 0] }),
            _ => return None,
        }
        let len = (b.len() - 4) as u16;
        b[2..4].copy_from_slice(&len.to_be_bytes());
        Some(b)
    }
}

impl Unit<'_> {
    /// The pages that it has of how it works. All of them go in this order.
    fn pages(&self) -> &'static [u8] {
        if self.setup.cd { &[1, CACHE, 0x0e, 0x2a] } else { &[1, 4, 5, CACHE] }
    }
    /// One page: with its values, or with a 1 in each bit that the guest may change.
    fn page(&self, page: u8, changes: bool) -> Vec<u8> {
        let cd = self.setup.cd;
        let (cylinders, heads, track) = self.shape();
        let c = u32::from(cylinders).to_be_bytes();
        let body: Vec<u8> = match page {
            1 if cd => vec![0x80, if changes { 0 } else { 0x20 }, 0, 0, 0, 0, 0, 0, 0, 0],
            1 => vec![if changes { 0 } else { 0x80 }, 0, 0, 0, 0, 0, 0, 0, 0, 0],
            CACHE => {
                let mut b = vec![0; 18];
                b[0] = if changes || self.s.keeps_writes { KEEPS } else { 0 };
                b
            }
            4 if changes => vec![0; 22],
            4 => {
                let mut b = [&c[1..], &[heads], &c[1..], &c[1..], &[0, 200, 0xff, 0xff, 0xff, 0, 0, 0]].concat();
                b.extend(5400u16.to_be_bytes());
                b.extend([0, 0]);
                b
            }
            5 if changes => vec![0; 30],
            5 => {
                let mut b = [&5000u16.to_be_bytes()[..], &[heads, track], &(self.setup.block as u16).to_be_bytes(), &c[2..], &c[2..], &c[2..], &[0, 1, 1, 0, 1, 1, 1, 0, 0, 0, 0, 0, 0, 0]].concat();
                b.extend(5400u16.to_be_bytes());
                b.extend([0, 0]);
                b
            }
            0x0e => vec![0; 14],
            // It reads all kinds of discs, with a tray that can be locked and opened.
            _ if changes => vec![0; 20],
            _ => {
                let turns = if self.s.locked { 0x2f } else { 0x2d };
                vec![0x3b, 0, 0x7f, 0xff, turns, 0, 0x22, 0x60, 0, 2, 8, 0, 0x0b, 0, 0, 0, 0x0b, 0, 0x0b, 0]
            }
        };
        [&[page, body.len() as u8][..], &body].concat()
    }
    /// MODE SENSE. `long` is the one of 10 bytes, and `block` whether it says its blocks.
    pub(super) fn modes(&self, which: u8, long: bool, block: bool) -> Result<Vec<u8>, Sense> {
        let (kind, page) = (which >> 6, which & 0x3f);
        if kind == 3 {
            return Err(why::SAVED);
        }
        let pages: Vec<u8> = match page {
            0x3f => self.pages().to_vec(),
            one if self.pages().contains(&one) => vec![one],
            _ => return Err(why::FIELD),
        };
        let own = if self.setup.cd { 0 } else { u8::from(self.read_only()) << 7 | u8::from(self.setup.dpofua) << 4 };
        let mut b = if long { vec![0, 0, 0, own, 0, 0, 0, 0] } else { vec![0, 0, own, 0] };
        let blocks = self.blocks();
        if block && !self.setup.cd && blocks > 0 {
            if let Some(len) = b.last_mut() {
                *len = 8;
            }
            // Only 24 bits: one that has more says 0.
            b.extend(u32::try_from(blocks).ok().filter(|n| *n <= 0xff_ffff).unwrap_or(0).to_be_bytes());
            b.extend(self.setup.block.to_be_bytes());
        }
        for page in pages {
            b.extend(self.page(page, kind == 1));
        }
        if long {
            let len = (b.len() - 2) as u16;
            b[..2].copy_from_slice(&len.to_be_bytes());
        } else {
            b[0] = (b.len() - 1) as u8;
        }
        Ok(b)
    }
    /// MODE SELECT with these bytes. Nothing changes if any of it cannot be. It says whether what was written has to be made safe.
    pub(super) fn select(&mut self, b: &[u8], long: bool) -> Result<bool, Sense> {
        let head = if long { 8 } else { 4 };
        if b.is_empty() {
            return Ok(false);
        }
        if b.len() < head {
            return Err(why::LENGTH);
        }
        let block = if long { usize::from(b[6]) << 8 | usize::from(b[7]) } else { b[3].into() };
        if block != 0 && block != 8 {
            return Err(why::PARAMETER);
        }
        let mut rest = b.get(head + block..).ok_or(why::LENGTH)?;
        let mut keeps = self.s.keeps_writes;
        while !rest.is_empty() {
            let [page, len, ..] = *rest else { return Err(why::LENGTH) };
            // One with a page inside of another: there is none.
            if page & 0x40 != 0 || !self.pages().contains(&(page & 0x3f)) {
                return Err(why::PARAMETER);
            }
            let body = rest.get(2..2 + usize::from(len)).ok_or(why::LENGTH)?;
            let (now, may) = (self.page(page & 0x3f, false), self.page(page & 0x3f, true));
            if body.len() + 2 > now.len() || body.iter().zip(&now[2..]).zip(&may[2..]).any(|((new, now), may)| (new ^ now) & !may != 0) {
                return Err(why::PARAMETER);
            }
            // One may be shorter: the rest of it stays.
            if let (CACHE, Some(first)) = (page & 0x3f, body.first()) {
                keeps = first & KEEPS != 0;
            }
            rest = &rest[2 + body.len()..];
        }
        let was = std::mem::replace(&mut self.s.keeps_writes, keeps);
        Ok(was && !keeps)
    }
}
