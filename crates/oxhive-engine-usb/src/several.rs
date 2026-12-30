// Own
//! A row of things of a state, of which only those that were touched are copied after each call.
use oxhive_engine_base::state::{Bytes, Value};
use oxhive_engine_base::Refused;

/// Up to 64 of them. How many there are never changes: whoever has it says in `check` how many it wants.
#[derive(Clone, Debug)]
pub struct Several<T> {
    all: Vec<T>,
    touched: u64,
}

impl<T: Value> Several<T> {
    /// Those after the 64th are left out.
    pub fn new(count: usize, one: T) -> Self {
        Several { all: vec![one; count.min(64)], touched: u64::MAX }
    }
    pub fn len(&self) -> usize {
        self.all.len()
    }
    pub fn is_empty(&self) -> bool {
        self.all.is_empty()
    }
    pub fn iter(&self) -> impl Iterator<Item = &T> {
        self.all.iter()
    }
    pub fn get(&self, n: usize) -> Option<&T> {
        self.all.get(n)
    }
    /// To change it.
    pub fn at(&mut self, n: usize) -> Option<&mut T> {
        let one = self.all.get_mut(n)?;
        self.touched |= 1 << n;
        Some(one)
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
        let all = Vec::get(from)?;
        if all.len() > 64 {
            return Err(Refused::new("there are more than 64"));
        }
        Ok(Several { all, touched: u64::MAX })
    }
    #[inline]
    fn keep(&mut self, kept: &mut Self) {
        let mut touched = std::mem::take(&mut self.touched);
        if self.all.len() != kept.all.len() {
            kept.all.clone_from(&self.all);
            return;
        }
        while touched != 0 {
            let n = touched.trailing_zeros() as usize;
            touched &= touched - 1;
            if let (Some(now), Some(kept)) = (self.all.get_mut(n), kept.all.get_mut(n)) {
                now.keep(kept);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_was_touched_is_copied() {
        let mut s = Several::new(3, 0u32);
        let mut kept = s.clone();
        s.keep(&mut kept);
        *s.at(2).unwrap() = 7;
        assert!(s.at(3).is_none() && s != kept);
        s.keep(&mut kept);
        assert_eq!(s, kept);
    }
}
