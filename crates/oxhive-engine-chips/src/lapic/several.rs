// Own
//! Many of the same, of which a call changes one or two: only those are copied after it.
use oxhive_engine_base::state::Bytes;
use oxhive_engine_base::{Refused, Value};

#[derive(Debug)]
pub struct Several<T> {
    all: Vec<T>,
    /// From, to: those that may have changed since they were kept.
    changed: (usize, usize),
}

impl<T> Several<T> {
    pub fn new(all: Vec<T>) -> Self {
        Several { all, changed: (0, 0) }
    }
    pub fn all(&self) -> &[T] {
        &self.all
    }
    /// One of those that there are.
    pub fn get(&self, n: usize) -> &T {
        &self.all[n]
    }
    pub fn change(&mut self, n: usize) -> &mut T {
        let (from, to) = self.changed;
        self.changed = if from == to { (n, n + 1) } else { (from.min(n), to.max(n + 1)) };
        &mut self.all[n]
    }
}
impl<T: Clone> Clone for Several<T> {
    fn clone(&self) -> Self {
        Several::new(self.all.clone())
    }
}
impl<T: PartialEq> PartialEq for Several<T> {
    fn eq(&self, other: &Self) -> bool {
        self.all == other.all
    }
}
impl<T: Value> Value for Several<T> {
    fn kind(out: &mut String) {
        Vec::<T>::kind(out);
    }
    fn put(&self, out: &mut Vec<u8>) {
        self.all.put(out);
    }
    fn get(from: &mut Bytes<'_>) -> Result<Self, Refused> {
        Ok(Several::new(<Vec<T> as Value>::get(from)?))
    }
    fn keep(&mut self, kept: &mut Self) {
        let (from, to) = std::mem::take(&mut self.changed);
        if self.all.len() == kept.all.len() {
            kept.all[from..to].clone_from_slice(&self.all[from..to]);
        } else {
            kept.all.clone_from(&self.all);
        }
    }
}
