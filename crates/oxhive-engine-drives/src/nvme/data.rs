// Public: NVM Express Base Specification 1.4, NVM Express, sections 4.3 (pages) and 4.4 (SGL)
//! Where the data of a command are in the memory of the guest.
use super::{Work, code};
use oxhive_engine_base::{Beyond, Memory};

/// More than these in one command are refused.
const MOST: usize = 1024;

pub(super) struct Sqe(pub [u8; 64]);

impl Sqe {
    pub fn word(&self, n: usize) -> u32 {
        u32::from_le_bytes([self.0[n * 4], self.0[n * 4 + 1], self.0[n * 4 + 2], self.0[n * 4 + 3]])
    }
    pub fn double(&self, n: usize) -> u64 {
        u64::from(self.word(n)) | u64::from(self.word(n + 1)) << 32
    }
    pub fn code(&self) -> u8 {
        self.0[0]
    }
    pub fn cid(&self) -> u16 {
        u16::from_le_bytes([self.0[2], self.0[3]])
    }
    pub fn space(&self) -> u32 {
        self.word(1)
    }
    fn by_list(&self) -> bool {
        self.0[1] >> 6 != 0
    }
}

struct List(Vec<(u64, u32)>);
impl List {
    fn add(&mut self, at: u64, len: u64) -> Result<(), u16> {
        match self.0.last_mut() {
            Some(last) if last.0.wrapping_add(last.1.into()) == at && u64::from(last.1) + len <= u32::MAX.into() => last.1 += len as u32,
            _ if self.0.len() == MOST => return Err(code::INTERNAL),
            _ => self.0.push((at, u32::try_from(len).map_err(|_| code::FIELD)?)),
        }
        Ok(())
    }
}

impl Work<'_, '_, '_> {
    /// The pieces with `len` bytes, each one in memory. `to_write`: the guest is to read them.
    pub(super) fn pieces(&mut self, sqe: &Sqe, len: u64, to_write: bool) -> Result<Vec<(u64, u32)>, u16> {
        let page = self.page();
        let admin = self.s.config & 1 == 0;
        debug_assert!(!admin || len == 0);
        let memory = self.cx.memory().map_err(|_| code::TRANSFER)?;
        let list = if sqe.by_list() { by_list(memory, sqe, len)? } else { by_pages(memory, page, (sqe.double(6), sqe.double(8)), len)? };
        if list.iter().all(|(at, len)| memory.inside(*at, (*len).into(), to_write)) { Ok(list) } else { Err(code::TRANSFER) }
    }
    /// Bytes for the guest.
    pub(super) fn give(&mut self, sqe: &Sqe, bytes: &[u8]) -> Result<(), u16> {
        let list = self.pieces(sqe, bytes.len() as u64, true)?;
        self.writes.spread(&list, 0, bytes);
        Ok(())
    }
    /// Bytes of the guest.
    pub(super) fn take(&mut self, sqe: &Sqe, len: u64) -> Result<Vec<u8>, u16> {
        let list = self.pieces(sqe, len, false)?;
        self.gather(&list)
    }
    pub(super) fn gather(&mut self, list: &[(u64, u32)]) -> Result<Vec<u8>, u16> {
        let memory = self.cx.memory().map_err(|_| code::TRANSFER)?;
        crate::around::gather(memory, list).map_err(|_| code::TRANSFER)
    }
}

fn by_pages(memory: &Memory, page: u64, (first, second): (u64, u64), mut len: u64) -> Result<Vec<(u64, u32)>, u16> {
    let mut list = List(Vec::new());
    if len == 0 {
        return Ok(list.0);
    }
    if !first.is_multiple_of(4) {
        return Err(code::OFFSET);
    }
    let now = len.min(page - first % page);
    list.add(first, now)?;
    len -= now;
    if len == 0 {
        return Ok(list.0);
    }
    if len <= page {
        if !second.is_multiple_of(page) {
            return Err(code::OFFSET);
        }
        list.add(second, len)?;
        return Ok(list.0);
    }
    if !second.is_multiple_of(8) {
        return Err(code::OFFSET);
    }
    let mut at = second;
    let mut bytes = Vec::new();
    while len > 0 {
        // The last one of a page of the list says where the next page is, if not all fit.
        let room = (page - at % page) / 8;
        let left = len.div_ceil(page);
        let now = left.min(room);
        bytes.resize(now as usize * 8, 0);
        memory.read(at, &mut bytes).map_err(|Beyond| code::TRANSFER)?;
        let all = bytes.as_chunks::<8>().0.iter().map(|b| u64::from_le_bytes(*b));
        for (n, entry) in (0..).zip(all) {
            if !entry.is_multiple_of(page) {
                return Err(code::OFFSET);
            }
            if left > room && n == room - 1 {
                // A list of one place that points to another one of one place would never end.
                if room == 1 && at % page != page - 8 {
                    return Err(code::OFFSET);
                }
                at = entry;
                break;
            }
            let now = len.min(page);
            list.add(entry, now)?;
            len -= now;
        }
    }
    Ok(list.0)
}

fn by_list(memory: &Memory, sqe: &Sqe, len: u64) -> Result<Vec<(u64, u32)>, u16> {
    const DATA: u8 = 0;
    const SEGMENT: u8 = 2;
    const LAST: u8 = 3;
    let read = |b: &[u8; 16]| {
        let at = u64::from_le_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]]);
        (at, u64::from(u32::from_le_bytes([b[8], b[9], b[10], b[11]])), b[15] >> 4, b[15] & 0xf)
    };
    let mut first = [0; 16];
    first.copy_from_slice(&sqe.0[24..40]);
    let mut list = List(Vec::new());
    let mut left = len;
    let mut now = vec![first];
    // Each segment has one more descriptor, and there are not more of those than pieces.
    for turn in 0..=MOST {
        let mut next = None;
        let count = now.len();
        for (n, d) in now.iter().enumerate() {
            let (at, size, kind, more) = read(d);
            if more != 0 {
                return Err(code::SGL_KIND);
            }
            match kind {
                DATA if left == 0 && size > 0 => return Err(code::SGL_SHORT),
                DATA if size > left => return Err(code::SGL_SHORT),
                DATA if size == 0 => {}
                DATA => {
                    list.add(at, size)?;
                    left -= size;
                }
                SEGMENT | LAST if n + 1 == count => {
                    if size == 0 || !size.is_multiple_of(16) || size > MOST as u64 * 16 {
                        return Err(code::SEGMENT);
                    }
                    next = Some((at, size, kind));
                }
                SEGMENT | LAST => return Err(code::DESCRIPTORS),
                _ => return Err(code::SGL_KIND),
            }
        }
        let Some((at, size, kind)) = next else { break };
        if turn == MOST {
            return Err(code::INTERNAL);
        }
        let mut bytes = vec![0; size as usize];
        memory.read(at, &mut bytes).map_err(|Beyond| code::TRANSFER)?;
        now = bytes.as_chunks::<16>().0.to_vec();
        if kind == LAST && now.iter().any(|d| matches!(d[15] >> 4, SEGMENT | LAST)) {
            return Err(code::DESCRIPTORS);
        }
    }
    if left > 0 { Err(code::SGL_SHORT) } else { Ok(list.0) }
}
