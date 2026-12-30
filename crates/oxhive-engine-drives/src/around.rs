// Own
//! What a controller sees around it, whether it is in the PCI bus or not, and what it writes in the memory of the guest at the end of a call.
use oxhive_engine_base::{Ask, Beyond, Memory, Request, Tell};

pub trait Around {
    fn memory(&mut self) -> Result<&Memory, Beyond>;
    fn ask(&mut self, ask: Ask, what: Request);
    fn forget(&mut self, ask: Ask);
    fn tell(&mut self, what: Tell);
}

impl Around for oxhive_engine_pci::Cx<'_, '_> {
    fn memory(&mut self) -> Result<&Memory, Beyond> {
        oxhive_engine_pci::Cx::memory(self)
    }
    fn ask(&mut self, ask: Ask, what: Request) {
        oxhive_engine_pci::Cx::ask(self, ask, what);
    }
    fn forget(&mut self, ask: Ask) {
        oxhive_engine_pci::Cx::forget(self, ask);
    }
    fn tell(&mut self, what: Tell) {
        oxhive_engine_pci::Cx::tell(self, what);
    }
}
impl Around for oxhive_engine_base::Cx<'_> {
    fn memory(&mut self) -> Result<&Memory, Beyond> {
        Ok(oxhive_engine_base::Cx::memory(self))
    }
    fn ask(&mut self, ask: Ask, what: Request) {
        oxhive_engine_base::Cx::ask(self, ask, what);
    }
    fn forget(&mut self, ask: Ask) {
        oxhive_engine_base::Cx::forget(self, ask);
    }
    fn tell(&mut self, what: Tell) {
        oxhive_engine_base::Cx::tell(self, what);
    }
}

/// The bytes of all those pieces.
pub fn gather(memory: &Memory, pieces: &[(u64, u32)]) -> Result<Vec<u8>, Beyond> {
    let mut all = Vec::with_capacity(pieces.iter().map(|p| p.1 as usize).sum());
    for (at, len) in pieces {
        let begins = all.len();
        all.resize(begins + *len as usize, 0);
        memory.read(*at, &mut all[begins..])?;
    }
    Ok(all)
}

/// What one call writes in the memory of the guest. All of it is written at its end, after the last thing that is read there: a call that panics is done again, and it has to read the same as the first time.
#[derive(Default)]
pub struct Writes(Vec<(u64, Vec<u8>)>);

impl Writes {
    pub fn add(&mut self, at: u64, bytes: impl Into<Vec<u8>>) {
        self.0.push((at, bytes.into()));
    }
    /// What fits of `bytes` in those pieces, from so far of their beginning on.
    pub fn spread(&mut self, pieces: &[(u64, u32)], mut from: u64, mut bytes: &[u8]) {
        for (at, len) in pieces {
            let len = u64::from(*len);
            if from >= len {
                from -= len;
                continue;
            }
            let (now, rest) = bytes.split_at(bytes.len().min((len - from) as usize));
            if now.is_empty() {
                return;
            }
            self.add(at.wrapping_add(from), now);
            (from, bytes) = (0, rest);
        }
    }
    /// The last thing of a call. What is of no memory is lost, as in the bus.
    pub fn done(self, cx: &mut impl Around) {
        if self.0.is_empty() {
            return;
        }
        if let Ok(memory) = cx.memory() {
            for (at, bytes) in self.0 {
                let _ = memory.write(at, &bytes);
            }
        }
    }
}
