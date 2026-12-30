// Own
//! What a device has asked outside for its guest and has no answer yet. It is all in its state: with it another engine asks again for the same, without reading anything of the queues.
use crate::agree::Cx;
use crate::queue::Tag;
use oxhive_engine_base::state::Bytes;
use oxhive_engine_base::{Ask, Refused, Request, Value};

/// The place of each one is in the low bits of its number, so that its answer finds it without looking for it.
const PLACE: u32 = 20;

#[derive(Clone, PartialEq, Debug)]
struct Under<T> {
    ask: Ask,
    tag: Tag,
    /// The guest took its queue away. Its answer is waited for and nothing is told.
    gone: bool,
    what: T,
}

/// Up to as many as the queues have places. After each call only those that changed are copied.
#[derive(Debug)]
pub struct Work<T> {
    all: Vec<Option<Under<T>>>,
    /// All those before this one are taken. It comes out of `all`.
    free: usize,
    changed: Vec<u32>,
    /// It is new, and it may take the place of another one.
    new: bool,
}

impl<T> Default for Work<T> {
    fn default() -> Self {
        Work { all: Vec::new(), free: 0, changed: Vec::new(), new: true }
    }
}
impl<T: Clone> Clone for Work<T> {
    fn clone(&self) -> Self {
        Work { all: self.all.clone(), free: self.free, changed: Vec::new(), new: true }
    }
}
impl<T: PartialEq> PartialEq for Work<T> {
    fn eq(&self, other: &Self) -> bool {
        self.all == other.all
    }
}

impl<T: Value> Work<T> {
    /// Notes it and gives its number; `cx.ask` comes next.
    pub fn begin(&mut self, tag: Tag, what: T, cx: &mut Cx<'_>) -> Ask {
        while self.all.get(self.free).is_some_and(Option::is_some) {
            self.free += 1;
        }
        if self.free == self.all.len() {
            self.all.push(None);
        }
        let ask = Ask(cx.number() << PLACE | self.free as u64);
        self.all[self.free] = Some(Under { ask, tag, gone: false, what });
        self.changed.push(self.free as u32);
        ask
    }
    fn place(&self, ask: Ask) -> Option<usize> {
        let n = (ask.0 & ((1 << PLACE) - 1)) as usize;
        self.all.get(n)?.as_ref().filter(|u| u.ask == ask).map(|_| n)
    }
    /// It had its answer. `None` if the guest does not wait for it any more.
    pub fn end(&mut self, ask: Ask, cx: &mut Cx<'_>) -> Option<(Tag, T)> {
        let n = self.place(ask)?;
        let u = self.all[n].take()?;
        self.changed.push(n as u32);
        self.free = self.free.min(n);
        if u.gone {
            cx.left(u.tag.queue);
            return None;
        }
        Some((u.tag, u.what))
    }
    /// Another request for the same buffer, after the answer of the one before.
    pub fn next(&mut self, tag: Tag, what: T, cx: &mut Cx<'_>, request: impl FnOnce(&T) -> Request) {
        let request = request(&what);
        let ask = self.begin(tag, what, cx);
        cx.ask(ask, request);
    }
    pub fn len(&self) -> usize {
        self.all.iter().flatten().count()
    }
    pub fn is_empty(&self) -> bool {
        self.all.iter().all(Option::is_none)
    }
    pub fn each(&self) -> impl Iterator<Item = (Tag, &T)> {
        self.all.iter().flatten().map(|u| (u.tag, &u.what))
    }

    /// The guest takes a queue away, or all of them. With `wait`, those that are under way go on until their answer, because they may still touch the memory of the guest or the disk; without it nobody wants them.
    pub fn stop(&mut self, queue: Option<u16>, wait: bool, cx: &mut Cx<'_>) {
        for (n, place) in self.all.iter_mut().enumerate() {
            let Some(u) = place.as_mut().filter(|u| queue.is_none_or(|q| u.tag.queue == q)) else { continue };
            self.changed.push(n as u32);
            if !wait {
                cx.forget(u.ask);
                *place = None;
            } else if !u.gone {
                u.gone = true;
                cx.leaves(u.tag.queue);
            }
        }
        self.free = 0;
    }
    /// Says again all that is under way, in the order in which it was asked.
    pub fn resume(&self, cx: &mut Cx<'_>, request: impl Fn(&T) -> Request) {
        let mut all: Vec<&Under<T>> = self.all.iter().flatten().collect();
        all.sort_by_key(|u| u.ask);
        for u in all {
            cx.ask(u.ask, request(&u.what));
        }
    }
    /// The same, for what may not be done twice.
    pub fn unsure(&self, cx: &mut Cx<'_>) {
        let mut all: Vec<Ask> = self.all.iter().flatten().map(|u| u.ask).collect();
        all.sort();
        for ask in all {
            cx.unsure(ask);
        }
    }
    /// Whether it may be of a device with so many queues, whose next number is this.
    pub fn good(&self, queues: usize, next: u64, good: impl Fn(&T) -> bool) -> bool {
        let one = |(n, u): (usize, &Option<Under<T>>)| u.as_ref().is_none_or(|u| (u.ask.0 & ((1 << PLACE) - 1)) as usize == n && u.ask.0 >> PLACE < next && usize::from(u.tag.queue) < queues && good(&u.what));
        self.all.len() <= queues * usize::from(crate::queue::MOST_PLACES) && self.all.iter().enumerate().all(one)
    }
}

type AsBytes<T> = (Ask, ((u16, (u16, u16)), (bool, T)));

impl<T: Value> Value for Work<T> {
    fn kind(out: &mut String) {
        Vec::<Option<AsBytes<T>>>::kind(out);
    }
    fn put(&self, out: &mut Vec<u8>) {
        (self.all.len() as u32).put(out);
        for u in &self.all {
            u.is_some().put(out);
            if let Some(u) = u {
                (u.ask, ((u.tag.queue, (u.tag.head, u.tag.count)), u.gone)).put(out);
                u.what.put(out);
            }
        }
    }
    fn get(from: &mut Bytes<'_>) -> Result<Self, Refused> {
        let all = Vec::<Option<AsBytes<T>>>::get(from)?;
        let one = |(ask, ((queue, (head, count)), (gone, what))): AsBytes<T>| Under { ask, tag: Tag { queue, head, count }, gone, what };
        Ok(Work { all: all.into_iter().map(|u| u.map(one)).collect(), ..Work::default() })
    }
    #[inline]
    fn keep(&mut self, kept: &mut Self) {
        if std::mem::take(&mut self.new) {
            kept.all.clone_from(&self.all);
            self.changed.clear();
        }
        if kept.all.len() < self.all.len() {
            kept.all.resize_with(self.all.len(), || None);
        }
        for n in self.changed.drain(..) {
            kept.all[n as usize].clone_from(&self.all[n as usize]);
        }
        kept.free = self.free;
    }
}
