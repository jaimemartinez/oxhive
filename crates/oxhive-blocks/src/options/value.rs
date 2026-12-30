// Own
//! A tree of values, as JSON has them.

use super::order::{FAULTS, PLACES};
use std::collections::HashMap;

/// A text with a zero inside is only a text here: nothing ends at it.
#[derive(Clone, Debug, PartialEq, Default)]
pub enum Value {
    #[default]
    Null,
    Bool(bool),
    Int(i64),
    /// Only what does not fit in `Int`.
    Uint(u64),
    Double(f64),
    Text(String),
    List(Vec<Value>),
    Object(Object),
}

impl Value {
    pub fn text(&self) -> Option<&str> {
        if let Self::Text(t) = self { Some(t) } else { None }
    }
    pub fn object(&self) -> Option<&Object> {
        if let Self::Object(o) = self { Some(o) } else { None }
    }
    /// The member of an object.
    pub fn get(&self, key: &str) -> Option<&Value> {
        self.object()?.get(key)
    }
    pub fn list(&self) -> Option<&[Value]> {
        if let Self::List(l) = self { Some(l) } else { None }
    }
}

macro_rules! from {
    ($($t:ty => $e:expr),* $(,)?) => { $(impl From<$t> for Value { fn from(v: $t) -> Self { $e(v) } })* };
}
from! {
    bool => Value::Bool, i32 => |v| Value::Int(i64::from(v)), u32 => |v| Value::Int(i64::from(v)), i64 => Value::Int, f64 => Value::Double,
    u64 => |v| i64::try_from(v).map_or(Value::Uint(v), Value::Int),
    String => Value::Text, &str => |v: &str| Value::Text(v.to_string()), Vec<Value> => Value::List, Object => Value::Object,
}

/// Its members, in the order in which they were set.
#[derive(Clone, Debug, Default)]
pub struct Object {
    members: Vec<(Box<str>, Value)>,
    /// Where each one is, once there are many of them.
    places: Option<Box<Places>>,
}

/// Up to here it is faster to look at them one by one.
const FEW: usize = 16;

/// Apart, so that an object with few members, which is almost any, takes little room.
#[derive(Clone, Debug)]
struct Places(HashMap<Box<str>, u32>);

impl Places {
    fn of(members: &[(Box<str>, Value)]) -> Self {
        Self(members.iter().enumerate().map(|(i, (k, _))| (k.clone(), i as u32)).collect())
    }
}

impl Object {
    pub fn new() -> Self {
        Self::default()
    }

    /// To write down an object in one go.
    pub fn with(mut self, key: &str, value: impl Into<Value>) -> Self {
        self.set(key, value.into());
        self
    }

    fn find(&self, key: &str) -> Option<usize> {
        match &self.places {
            Some(p) => p.0.get(key).map(|&i| i as usize),
            None => self.members.iter().position(|(k, _)| **k == *key),
        }
    }

    pub fn len(&self) -> usize {
        self.members.len()
    }
    pub fn is_empty(&self) -> bool {
        self.members.is_empty()
    }
    pub fn has(&self, key: &str) -> bool {
        self.find(key).is_some()
    }
    pub fn get(&self, key: &str) -> Option<&Value> {
        self.find(key).map(|i| &self.members[i].1)
    }
    /// With the key as it is kept here.
    pub(super) fn member(&self, key: &str) -> Option<(&str, &Value)> {
        self.find(key).map(|i| (&*self.members[i].0, &self.members[i].1))
    }
    pub fn get_mut(&mut self, key: &str) -> Option<&mut Value> {
        self.find(key).map(|i| &mut self.members[i].1)
    }

    /// Sets it, and gives back what it was. A name that was there keeps its turn.
    pub fn set(&mut self, key: &str, value: Value) -> Option<Value> {
        if let Some(i) = self.find(key) {
            return Some(std::mem::replace(&mut self.members[i].1, value));
        }
        let at = self.members.len();
        self.members.push((key.into(), value));
        match &mut self.places {
            Some(p) => {
                p.0.insert(key.into(), at as u32);
            }
            None if at == FEW => self.places = Some(Box::new(Places::of(&self.members))),
            None => {}
        }
        None
    }

    pub fn take(&mut self, key: &str) -> Option<Value> {
        let at = self.find(key)?;
        let value = self.members.remove(at).1;
        self.renumber();
        Some(value)
    }

    /// Takes out all that `which` says, in one pass.
    pub fn take_all(&mut self, mut which: impl FnMut(&str) -> bool) -> Vec<(Box<str>, Value)> {
        if !self.members.iter().any(|(k, _)| which(k)) {
            return Vec::new();
        }
        let (out, stay) = std::mem::take(&mut self.members).into_iter().partition(|(k, _)| which(k));
        self.members = stay;
        self.renumber();
        out
    }

    fn renumber(&mut self) {
        self.places = (self.members.len() > FEW).then(|| Box::new(Places::of(&self.members)));
    }

    /// As they were set.
    pub fn iter(&self) -> impl DoubleEndedIterator<Item = (&str, &Value)> {
        self.members.iter().map(|(k, v)| (&**k, v))
    }

    /// As they are printed: the known names by their place, and then the others by the alphabet.
    pub fn in_order(&self) -> Vec<(&str, &Value)> {
        let place = |k: &str| PLACES.binary_search_by(|(n, _)| (*n).cmp(k)).ok().map(|i| PLACES[i].1);
        let of_fault = |k: &str| FAULTS.iter().find(|(n, _)| *n == k || k.strip_prefix("inject-error.").and_then(|k| k.split_once('.')).is_some_and(|(_, k)| *n == k)).map(|f| f.1);
        let mut all: Vec<_> = self.iter().rev().map(|(k, v)| (place(k).or_else(|| of_fault(k)).unwrap_or(u16::MAX), k, v)).collect();
        // It keeps the order of those that are equal, which come with the last first.
        all.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| if a.0 == u16::MAX { a.1.cmp(b.1) } else { std::cmp::Ordering::Equal }));
        all.into_iter().map(|(_, k, v)| (k, v)).collect()
    }
}

impl PartialEq for Object {
    fn eq(&self, other: &Self) -> bool {
        self.len() == other.len() && self.iter().all(|(k, v)| other.get(k) == Some(v))
    }
}

impl<'a> FromIterator<(&'a str, Value)> for Object {
    fn from_iter<I: IntoIterator<Item = (&'a str, Value)>>(all: I) -> Self {
        let mut o = Self::new();
        for (k, v) in all {
            o.set(k, v);
        }
        o
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places() {
        assert!(PLACES.windows(2).all(|w| w[0].0 < w[1].0));
        let o = Object::new().with("zoo", 1).with("filename", "f").with("driver", "raw").with("abc", 1).with("actual-size", 0).with("format", "raw").with("virtual-size", 1);
        assert_eq!(o.in_order().iter().map(|(k, _)| *k).collect::<Vec<_>>(), ["driver", "virtual-size", "filename", "format", "actual-size", "abc", "zoo"]);
        // Those that share a place: the last one first.
        for (a, b) in [("format", "unmap_total_time_ns"), ("unmap_total_time_ns", "format")] {
            assert_eq!(Object::new().with(a, 1).with(b, 2).in_order()[0].0, b);
        }
    }

    #[test]
    fn faults() {
        let o = Object::new().with("driver", "blkdebug").with("inject-error.0.event", "e").with("inject-error.0.errno", 5).with("inject-error.0.sector", 7).with("set-state.0.event", "e").with("set-state.0.new_state", 2).with("image", 1);
        let names = ["set-state.0.event", "image", "driver", "set-state.0.new_state", "inject-error.0.errno", "inject-error.0.event", "inject-error.0.sector"];
        assert_eq!(o.in_order().iter().map(|(k, _)| *k).collect::<Vec<_>>(), names);
    }

    #[test]
    fn many() {
        let mut o = Object::new();
        for i in 0..1000 {
            assert_eq!(o.set(&i.to_string(), i.into()), None);
        }
        assert_eq!(o.set("7", 0.into()), Some(Value::Int(7)));
        assert_eq!(o.take("500"), Some(Value::Int(500)));
        assert_eq!((o.get("999"), o.get("500"), o.len()), (Some(&Value::Int(999)), None, 999));
        assert_eq!(o.take_all(|k| k.len() == 3).len(), 899);
        assert_eq!((o.len(), o.get("99"), o.has("100")), (100, Some(&Value::Int(99)), false));
        assert_eq!(o, o.iter().rev().map(|(k, v)| (k, v.clone())).collect());
    }
}
