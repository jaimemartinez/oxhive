// Own
//! What a card writes in the memory of its guest in one call, all at the end of it.
//!
//! A call of a device that ends in a panic is done again, and only what it wrote in the memory stays from the first time. If it read a descriptor there, the second time it would find another one. So first it reads, then it decides, and
//! what it writes goes last, in its order. A guest that puts its descriptors over its packets sees them change all at once, which is as good an answer as any.
use oxhive_engine_base::{Beyond, Memory};
use oxhive_engine_pci::Cx;
use std::sync::Arc;

enum What {
    Part(Arc<[u8]>, u32, u32),
    Small([u8; 32], u8),
    /// Whole, after all that is before it: whoever sees it sees the rest.
    Byte(u8),
    Long(u32),
}

/// It is of the device and not of its state: between two calls there is nothing in it.
#[derive(Default)]
pub struct Later {
    all: Vec<(Option<u16>, u64, What)>,
    who: Option<u16>,
}

impl Later {
    /// At the beginning of each call: one that ended badly may have left something.
    pub fn begin(&mut self) {
        self.all.clear();
        self.who = None;
    }
    /// What comes after this is written by that virtual function, and only if its bus is open. `None` is the card itself.
    pub fn of(&mut self, who: Option<u16>) {
        self.who = who;
    }
    fn push(&mut self, at: u64, what: What) {
        self.all.push((self.who, at, what));
    }
    pub fn part(&mut self, at: u64, bytes: &Arc<[u8]>, from: usize, to: usize) {
        self.push(at, What::Part(bytes.clone(), from as u32, to as u32));
    }
    /// Up to 32 bytes.
    pub fn small(&mut self, at: u64, bytes: &[u8]) {
        let mut all = [0; 32];
        let n = bytes.len().min(32);
        all[..n].copy_from_slice(&bytes[..n]);
        self.push(at, What::Small(all, n as u8));
    }
    pub fn byte(&mut self, at: u64, value: u8) {
        self.push(at, What::Byte(value));
    }
    /// At a multiple of 4.
    pub fn long(&mut self, at: u64, value: u32) {
        self.push(at, What::Long(value));
    }
    /// The last thing of a call. What is of no memory is lost, as in a bus where nobody answers.
    pub fn end(&mut self, cx: &mut Cx<'_, '_>) {
        for its in self.all.chunk_by(|a, b| a.0 == b.0) {
            let memory = match its[0].0 {
                None => cx.memory(),
                Some(n) => cx.virtual_memory(n),
            };
            let Ok(memory) = memory else { continue };
            for (_, at, what) in its {
                let _ = write(memory, *at, what);
            }
        }
        self.all.clear();
    }
}

fn write(memory: &Memory, at: u64, what: &What) -> Result<(), Beyond> {
    match what {
        What::Part(bytes, from, to) => memory.write(at, bytes.get(*from as usize..*to as usize).unwrap_or(&[])),
        What::Small(bytes, n) => memory.write(at, &bytes[..usize::from(*n)]),
        What::Byte(b) => memory.store_u8(at, *b),
        What::Long(n) => memory.store_u32(at, *n),
    }
}
