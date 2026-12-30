// Own
//! What a controller has several of: ports, channels, queues. After a call only those that it touched are copied.
use oxhive_engine_base::state::Bytes;
use oxhive_engine_base::{Refused, Value};

/// Up to 65536 of the same.
#[derive(Debug)]
pub struct Parts<T> {
    all: Vec<T>,
    touched: Touched,
}
#[derive(Debug, PartialEq)]
enum Touched {
    /// Of one that is new, since it may take the place of another one; or so many that it is no use to know which.
    All,
    These(Vec<u32>),
}
/// The most that are looked through each time that one is touched.
const FEW: usize = 32;
const MOST: usize = 1 << 16;

impl<T> Parts<T> {
    /// More than 65536 are cut.
    pub fn new(mut all: Vec<T>) -> Self {
        all.truncate(MOST);
        Parts { all, touched: Touched::All }
    }
    pub fn touch(&mut self, n: usize) -> Option<&mut T> {
        let part = self.all.get_mut(n)?;
        if let Touched::These(list) = &mut self.touched
            && !list.contains(&(n as u32))
        {
            if list.len() < FEW { list.push(n as u32) } else { self.touched = Touched::All }
        }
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
        if all.len() > MOST {
            return Err(Refused::new(format!("{} where there may be {MOST}", all.len())));
        }
        Ok(Parts::new(all))
    }
    #[inline]
    fn keep(&mut self, kept: &mut Self) {
        if self.touched == Touched::All || self.all.len() != kept.all.len() {
            if self.all.len() == kept.all.len() {
                self.all.iter_mut().zip(&mut kept.all).for_each(|(from, to)| from.keep(to));
            } else {
                kept.all.clone_from(&self.all);
            }
            self.touched = Touched::These(Vec::new());
            return;
        }
        let Touched::These(list) = &mut self.touched else { return };
        for n in list.drain(..) {
            if let (Some(from), Some(to)) = (self.all.get_mut(n as usize), kept.all.get_mut(n as usize)) {
                from.keep(to);
            }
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
        assert_eq!(live.touched, Touched::These(vec![1]));
        live.keep(&mut kept);
        assert_eq!((&live.touched, &kept[..]), (&Touched::These(vec![]), &[1, 9, 3][..]));
        assert!(live.touch(3).is_none());
    }
}
