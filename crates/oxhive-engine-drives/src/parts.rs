// Own
//! What a controller has several of: ports, channels, queues. After a call only those that it touched are copied.
use oxhive_engine_base::state::Bytes;
use oxhive_engine_base::{Refused, Value};

/// Up to 64 of the same.
#[derive(Debug)]
pub struct Parts<T> {
    all: Vec<T>,
    touched: u64,
}

impl<T> Parts<T> {
    /// More than 64 are cut.
    pub fn new(mut all: Vec<T>) -> Self {
        all.truncate(64);
        // All of one that is new, since it may take the place of another one.
        Parts { all, touched: u64::MAX }
    }
    pub fn touch(&mut self, n: usize) -> Option<&mut T> {
        let part = self.all.get_mut(n)?;
        self.touched |= 1 << n;
        Some(part)
    }
}
impl<T> std::ops::Deref for Parts<T> {
    type Target = [T];
    fn deref(&self) -> &[T] {
        &self.all
    }
}
impl<T: Clone> Clone for Parts<T> {
    fn clone(&self) -> Self {
        Parts::new(self.all.clone())
    }
}
impl<T: PartialEq> PartialEq for Parts<T> {
    fn eq(&self, other: &Self) -> bool {
        self.all == other.all
    }
}
impl<T: Value> Value for Parts<T> {
    fn kind(out: &mut String) {
        Vec::<T>::kind(out);
    }
    fn put(&self, out: &mut Vec<u8>) {
        self.all.put(out);
    }
    fn get(from: &mut Bytes<'_>) -> Result<Self, Refused> {
        let all = Vec::<T>::get(from)?;
        if all.len() > 64 {
            return Err(Refused::new(format!("{} where there may be 64", all.len())));
        }
        Ok(Parts::new(all))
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
            let (Some(from), Some(to)) = (self.all.get_mut(n), kept.all.get_mut(n)) else { return };
            from.keep(to);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_was_touched_is_copied() {
        let mut live = Parts::new(vec![1u32, 2, 3]);
        let mut kept = live.clone();
        live.keep(&mut kept);
        *live.touch(1).unwrap() = 9;
        assert_eq!(live.touched, 2);
        live.keep(&mut kept);
        assert_eq!((live.touched, &kept[..]), (0, &[1, 9, 3][..]));
        assert!(live.touch(3).is_none());
    }
}
