// Spec: docs/engine-specs/virtio-small.md
// Public: Virtual I/O Device (VIRTIO) Version 1.3, OASIS, "Memory Device"
//! Memory that the guest takes and leaves by blocks. A person says how much it should have (`message`), and the guest asks for the blocks one by one or many at once. What it leaves goes back to the node before the guest is told, and it is of zeros when it takes it again. Who makes the machine puts the memory in its place.
mod bits;
#[cfg(test)]
mod tests;

use crate::agree::{Agreed, Config, Cx, Virtio};
use crate::bytes::front;
use crate::queue::{Chain, Fault, MOST_PIECES, Tag, bytes_of};
use crate::{Look, Mmio, pci};
use bits::Bits;
use oxhive_engine_base::{Answer, Ask, Kind, Opt, Options, Pieces, Refused, Request, Tell, state};

pub static KIND: Kind = Kind::of::<Mmio<Mem>>();
pub static PCI: [Kind; 1] = pci::kind::<Mem>();

const MIB: u64 = 1 << 20;
/// What can be asked for beyond what a person wants, so that a guest that cannot use a block tries another one.
const BEYOND: u64 = 256 * MIB;
/// The most blocks: their map has to go with the machine.
const MOST: u64 = 1 << 24;
const REQUEST: u64 = 24;
const ANSWER: u64 = 10;

mod feature {
    pub const NODE: u64 = 1;
    pub const NOT_READ: u64 = 1 << 1;
    pub const SLEEP: u64 = 1 << 2;
}
mod kind {
    pub const TAKE: u16 = 0;
    pub const LEAVE: u16 = 1;
    pub const LEAVE_ALL: u16 = 2;
    pub const STATE: u16 = 3;
}
mod how {
    pub const DONE: u16 = 0;
    pub const TOO_MUCH: u16 = 1;
    pub const BUSY: u16 = 2;
    pub const WRONG: u16 = 3;
}

state! {
    /// Blocks that go back to the node. Meanwhile nothing else is done: one that was taken again would lose what the guest wrote in it.
    pub struct Leaves: "virtio-mem-leaves", version 1 {
        ask: Ask,
        first: u64,
        count: u64,
        /// Who asked for it, and where it is told. Nobody if the machine began again, or if the guest took its queue away; then `waits` says that the queue is not free yet.
        tag: Option<(Tag, Pieces)>,
        waits: bool,
    }
}
state! {
    pub struct MemState: "virtio-mem", version 1 {
        /// How much a person wants it to have, and how far the guest can ask for blocks.
        wanted: u64,
        usable: u64,
        blocks: Bits,
        leaves: Option<Leaves>,
    }
}

#[derive(Clone, Debug)]
pub struct Setup {
    pub at: u64,
    pub size: u64,
    pub block: u64,
    pub node: Option<u16>,
    pub wanted: u64,
    /// The guest is told that what it has not taken cannot be read.
    pub not_read: bool,
    /// The guest may sleep, and finds its memory when it wakes up.
    pub sleeps: bool,
}
impl Default for Setup {
    fn default() -> Self {
        Setup { at: 0, size: 0, block: 2 * MIB, node: None, wanted: 0, not_read: true, sleeps: false }
    }
}
impl Setup {
    fn usable(&self, wanted: u64) -> u64 {
        if wanted == 0 { 0 } else { wanted.saturating_add(BEYOND).checked_next_multiple_of(self.block).unwrap_or(self.size).min(self.size) }
    }
    fn blocks(&self) -> u64 {
        self.size / self.block
    }
}

pub struct Mem {
    setup: Setup,
    s: MemState,
}

impl Mem {
    fn taken(&self) -> u64 {
        self.s.blocks.count() * self.setup.block
    }
    fn say(&self, cx: &mut Cx<'_>) {
        cx.tell(Tell::Left(self.taken()));
    }
    /// The blocks of an order, if they are some that can be asked for.
    fn blocks(&self, at: u64, count: u16) -> Option<(u64, u64)> {
        let (block, from) = (self.setup.block, at.checked_sub(self.setup.at)?);
        let len = u64::from(count).checked_mul(block)?;
        let there = count > 0 && from.is_multiple_of(block) && from.checked_add(len)? <= self.s.usable;
        there.then_some((from / block, count.into()))
    }
    fn request(setup: &Setup, first: u64, count: u64) -> Request {
        // The length of a piece has 32 bits.
        const LONGEST: u64 = 1 << 31;
        let (mut at, end) = (setup.at + first * setup.block, setup.at + (first + count) * setup.block);
        let mut pages = Vec::new();
        while at < end {
            let now = LONGEST.min(end - at);
            pages.push((at, now as u32));
            at += now;
        }
        Request::Leave { pages: pages.into() }
    }
    fn leave(&mut self, first: u64, count: u64, tag: Option<(Tag, Pieces)>, cx: &mut Cx<'_>) {
        let ask = cx.alone();
        self.s.leaves = Some(Leaves { ask, first, count, tag, waits: false });
        cx.ask(ask, Mem::request(&self.setup, first, count));
    }
    fn answer(tag: Tag, to: &[(u64, u32)], how: u16, state: u16, cx: &mut Cx<'_>) {
        let mut b = [0; ANSWER as usize];
        b[..2].copy_from_slice(&how.to_le_bytes());
        b[8..].copy_from_slice(&state.to_le_bytes());
        let n = cx.write(to, &b);
        cx.give(tag, n);
    }
    /// One order. What it answers, unless that comes when the node has the blocks.
    fn order(&mut self, b: &[u8; REQUEST as usize], chain: &Chain, cx: &mut Cx<'_>) -> Result<Option<(u16, u16)>, Fault> {
        let at = b[8..].first_chunk().map_or(0, |b| u64::from_le_bytes(*b));
        let which = self.blocks(at, u16::from_le_bytes([b[16], b[17]]));
        let who = || Some((chain.tag, Pieces::from(chain.into.clone())));
        let how = match (u16::from_le_bytes([b[0], b[1]]), which) {
            (kind::LEAVE_ALL, _) if self.s.blocks.count() > 0 => {
                self.leave(0, self.setup.blocks(), who(), cx);
                return Ok(None);
            }
            (kind::LEAVE_ALL, _) => {
                self.all_left(cx);
                how::DONE
            }
            (kind::TAKE | kind::LEAVE | kind::STATE, None) => how::WRONG,
            (kind::TAKE, Some((_, count))) if self.taken() + count * self.setup.block > self.s.wanted => how::TOO_MUCH,
            (kind::TAKE, Some((first, count))) if self.s.blocks.among(first, count) > 0 => how::WRONG,
            (kind::TAKE, Some((first, count))) => {
                self.s.blocks.set(first, count, true);
                self.say(cx);
                how::DONE
            }
            (kind::LEAVE, Some((first, count))) if self.s.blocks.among(first, count) == count => {
                self.leave(first, count, who(), cx);
                return Ok(None);
            }
            (kind::LEAVE, _) => how::WRONG,
            (kind::STATE, Some((first, count))) => {
                let state = match self.s.blocks.among(first, count) {
                    0 => 1,
                    n if n == count => 0,
                    _ => 2,
                };
                return Ok(Some((how::DONE, state)));
            }
            _ => return Err(Fault::Device("virtio-mem protocol violation: unknown request type")),
        };
        Ok(Some((how, 0)))
    }
    /// It has none, so what can be asked for may be less than it was.
    fn all_left(&mut self, cx: &mut Cx<'_>) {
        let usable = self.setup.usable(self.s.wanted);
        if std::mem::replace(&mut self.s.usable, usable) != usable {
            cx.config_changed();
        }
    }
}

impl Virtio for Mem {
    const NAME: &'static str = "virtio-mem";
    const ID: u32 = 24;
    const PCI: Look = Look { names: ["virtio-mem-pci", "", ""], old: None, class: 0x00_ff_00 };
    /// How many bytes the guest should have.
    const LINES: u16 = 1;
    type Setup = Setup;
    type State = MemState;

    const OPTIONS: &'static [Opt] = &[
        Opt { name: "memaddr", kind: "size", about: "where its memory is" },
        Opt { name: "size", kind: "size", about: "how much it can have" },
        Opt { name: "block-size", kind: "size", about: "what is taken and left at once: a power of 2 from 1 MiB on" },
        Opt { name: "requested-size", kind: "size", about: "how much the guest should have" },
        Opt { name: "node", kind: "number", about: "of which node of the guest it is" },
        Opt { name: "unplugged-inaccessible", kind: "yes", about: "the guest is told that it may not read what it has not taken" },
        Opt { name: "sleeps", kind: "yes", about: "the guest may sleep and find it as it was" },
    ];
    fn setup(o: &Options) -> Result<Setup, Refused> {
        let own = Setup::default();
        let size = |name: &str, or: u64| Ok::<u64, Refused>(o.number(name)?.unwrap_or(or));
        Ok(Setup {
            at: size("memaddr", own.at)?,
            size: size("size", own.size)?,
            block: size("block-size", own.block)?,
            node: o.fitting("node")?,
            wanted: size("requested-size", own.wanted)?,
            not_read: o.yes("unplugged-inaccessible")?.unwrap_or(own.not_read),
            sleeps: o.yes("sleeps")?.unwrap_or(own.sleeps),
        })
    }
    fn new(setup: Setup) -> Result<Self, Refused> {
        let block = setup.block;
        if !block.is_power_of_two() {
            return Err(Refused::new("'block-size' property has to be a power of two"));
        }
        if block < MIB {
            return Err(Refused::new(format!("'block-size' property has to be at least {MIB:#x}")));
        }
        for (name, n) in [("requested-size", setup.wanted), ("memaddr", setup.at), ("size", setup.size)] {
            if !n.is_multiple_of(block) {
                return Err(Refused::new(format!("'{name}' property has to be multiples of 'block-size' ({block:#x})")));
            }
        }
        if setup.wanted > setup.size {
            return Err(Refused::new(format!("'requested-size' cannot exceed the memory backend size({:#x})", setup.size)));
        }
        if setup.at.checked_add(setup.size).is_none() || setup.blocks() > MOST {
            return Err(Refused::new(format!("the memory of virtio-mem has at most {MOST} blocks, and ends before the last address")));
        }
        let s = MemState { wanted: setup.wanted, usable: setup.usable(setup.wanted), blocks: Bits::new(setup.blocks()), leaves: None };
        Ok(Mem { setup, s })
    }
    fn queues(&self) -> Vec<u16> {
        vec![128]
    }
    fn offers(&self, _modern: bool) -> u64 {
        let s = &self.setup;
        [(s.node.is_some(), feature::NODE), (s.not_read, feature::NOT_READ), (s.sleeps, feature::SLEEP)].iter().filter(|(on, _)| *on).fold(0, |all, (_, bit)| all | bit)
    }
    /// One that would read what is not there is not let in.
    fn fits(&self, agreed: Agreed) -> bool {
        !self.setup.not_read || agreed.has(feature::NOT_READ)
    }
    fn state(&mut self) -> &mut MemState {
        &mut self.s
    }
    fn check(&self, s: &MemState, _next: u64) -> Result<(), Refused> {
        let (block, all) = (self.setup.block, self.setup.blocks());
        let leaves = |l: &Leaves| {
            let tag = l.tag.as_ref().is_none_or(|(tag, to)| tag.queue == 0 && to.len() <= MOST_PIECES && to.len_all() >= ANSWER);
            l.count > 0 && l.first.checked_add(l.count).is_some_and(|end| end <= all) && tag && !(l.waits && l.tag.is_some())
        };
        let sizes = [s.wanted, s.usable].iter().all(|n| *n <= self.setup.size && n.is_multiple_of(block));
        if sizes && s.blocks.good(all) && s.leaves.as_ref().is_none_or(leaves) { Ok(()) } else { Err(Refused::new("the blocks of a memory cannot be")) }
    }

    fn config(&self, _: Agreed) -> Config {
        let s = &self.setup;
        let c = Config::new(56).with(0, &s.block.to_le_bytes()).with(8, &s.node.unwrap_or(0).to_le_bytes());
        [s.at, s.size, self.s.usable, self.taken(), self.s.wanted].iter().enumerate().fold(c, |c, (n, w)| c.with(16 + 8 * n, &w.to_le_bytes()))
    }

    fn rung(&mut self, queue: u16, chain: &mut Chain, cx: &mut Cx<'_>) -> Result<(), Fault> {
        while self.s.leaves.is_none() && cx.take(queue, chain)? {
            if bytes_of(&chain.out) < REQUEST {
                return Err(Fault::Device("virtio-mem protocol violation: invalid request size"));
            }
            if bytes_of(&chain.into) < ANSWER {
                return Err(Fault::Device("virtio-mem protocol violation: not enough space for response"));
            }
            let mut b = [0; REQUEST as usize];
            front(cx.memory()?, &mut chain.out, &mut b)?;
            if let Some((how, state)) = self.order(&b, chain, cx)? {
                Mem::answer(chain.tag, &chain.into, how, state, cx);
            }
        }
        Ok(())
    }
    fn answered(&mut self, ask: Ask, answer: &Answer, cx: &mut Cx<'_>) -> Result<(), Fault> {
        let Some(l) = self.s.leaves.take_if(|l| l.ask == ask) else { return Ok(()) };
        let done = matches!(answer, Answer::Done);
        // If the node could not have them the guest still has them, but for those of before the machine began again.
        if done || l.tag.is_none() && !l.waits {
            self.s.blocks.set(l.first, l.count, false);
            self.say(cx);
            if self.s.blocks.count() == 0 && l.count == self.setup.blocks() {
                self.all_left(cx);
            }
        }
        if let Some((tag, to)) = l.tag {
            Mem::answer(tag, &to, if done { how::DONE } else { how::BUSY }, 0, cx);
        }
        if l.waits {
            cx.left(0);
        }
        // What waited meanwhile.
        cx.again();
        Ok(())
    }
    fn message(&mut self, _line: u16, _at: u64, data: u64, cx: &mut Cx<'_>) -> Result<(), Fault> {
        let wanted = data.min(self.setup.size) / self.setup.block * self.setup.block;
        if std::mem::replace(&mut self.s.wanted, wanted) != wanted {
            // It does not get smaller while the guest has something there.
            let usable = self.setup.usable(wanted);
            self.s.usable = if self.s.blocks.count() == 0 { usable } else { self.s.usable.max(usable) };
            cx.config_changed();
        }
        Ok(())
    }

    fn stop(&mut self, queue: Option<u16>, wait: bool, cx: &mut Cx<'_>) {
        if queue.is_some_and(|q| q != 0) {
            return;
        }
        if !wait {
            if let Some(l) = self.s.leaves.take() {
                cx.forget(l.ask);
            }
        } else if let Some(l) = &mut self.s.leaves
            && l.tag.take().is_some()
        {
            l.waits = true;
            cx.leaves(0);
        }
    }
    fn reset(&mut self, whole: bool, cx: &mut Cx<'_>) {
        // A guest that only begins again with the device finds its blocks as they were.
        if !whole {
            return;
        }
        // What a person wants stays as it was said last.
        self.s.usable = self.setup.usable(self.s.wanted);
        if self.s.blocks.count() > 0 {
            self.leave(0, self.setup.blocks(), None, cx);
            self.s.blocks.set(0, self.setup.blocks(), false);
            self.say(cx);
        }
    }
    fn resume(&mut self, cx: &mut Cx<'_>) {
        if let Some(l) = &self.s.leaves {
            // The guest does not use them until it is told, so twice does no harm.
            cx.ask(l.ask, Mem::request(&self.setup, l.first, l.count));
        }
        self.say(cx);
    }
}
