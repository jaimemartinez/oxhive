// Own
// Spec: docs/engine-specs/qmp.md
//! What each order takes and gives, as `build.rs` writes it from the tables of `orders/`. There is no address in any of it, so it stays in the file of the program, and all the machines of a node share it.
use crate::json::Json;
use std::fmt;
use std::hash::{Hash, Hasher};
use std::marker::PhantomData;
use std::ops::Deref;

/// A name: where it is in the text that has them all, and how long it is.
#[derive(Clone, Copy)]
pub struct Name(u32);

impl Name {
    const fn new(at: u32, len: u32) -> Name {
        assert!(at < 1 << 24 && len < 1 << 8);
        Name((at << 8) | len)
    }
    pub fn text(self) -> &'static str {
        let at = (self.0 >> 8) as usize;
        &NAMES[at..at + (self.0 & 0xff) as usize]
    }
}
impl Deref for Name {
    type Target = str;
    fn deref(&self) -> &str {
        self.text()
    }
}
impl PartialEq<str> for Name {
    fn eq(&self, other: &str) -> bool {
        self.text() == other
    }
}
impl PartialEq<&str> for Name {
    fn eq(&self, other: &&str) -> bool {
        self.text() == *other
    }
}
impl PartialEq for Name {
    fn eq(&self, other: &Name) -> bool {
        self.text() == other.text()
    }
}
impl Eq for Name {}
impl Hash for Name {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.text().hash(state);
    }
}
impl fmt::Display for Name {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(self.text())
    }
}
impl fmt::Debug for Name {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        self.text().fmt(f)
    }
}
impl From<Name> for Json {
    fn from(name: Name) -> Json {
        name.text().into()
    }
}

/// Some of those that are in a table, one after another.
pub struct List<T>(u16, u16, PhantomData<fn() -> T>);

impl<T> List<T> {
    const fn new(at: usize, len: usize) -> Self {
        assert!(at + len <= u16::MAX as usize);
        List(at as u16, len as u16, PhantomData)
    }
}
impl<T: Kept> List<T> {
    pub fn all(self) -> &'static [T] {
        &T::table()[self.0.into()..][..self.1.into()]
    }
}
impl<T> Clone for List<T> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<T> Copy for List<T> {}
impl<T> PartialEq for List<T> {
    fn eq(&self, other: &Self) -> bool {
        (self.0, self.1) == (other.0, other.1)
    }
}
impl<T> Eq for List<T> {}
impl<T> Hash for List<T> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        (self.0, self.1).hash(state);
    }
}
impl<T: Kept> Deref for List<T> {
    type Target = [T];
    fn deref(&self) -> &[T] {
        self.all()
    }
}
impl<T: Kept + fmt::Debug> fmt::Debug for List<T> {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        self.all().fmt(f)
    }
}

/// What has a table.
pub trait Kept: Sized + 'static {
    fn table() -> &'static [Self];
}
macro_rules! kept {
    ($($of:ty: $table:ident),*) => { $(impl Kept for $of {
        fn table() -> &'static [Self] {
            &$table
        }
    })* };
}
kept!(Name: MARKS, Word: WORDS, Kind: KINDS, Member: MEMBERS, (Name, Fields): CASES, Shape: SHAPES);

/// What an argument or an answer is. Two that are equal are the same place of the tables.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Text,
    Yes,
    /// Of 64 bits with a sign.
    Int,
    I16,
    I32,
    U8,
    U16,
    U32,
    /// Of 64 bits without a sign, also for a size.
    Size,
    Number,
    Null,
    Any,
    /// One of these words.
    Word(List<Word>),
    List(One),
    Object(Fields),
    /// The one that fits with what comes, and what is said that was expected if none does.
    Either(Name, List<Kind>),
}

/// What each one of a list is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct One(List<Kind>);

impl One {
    pub fn kind(self) -> Kind {
        self.0.all()[0]
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Word {
    pub name: Name,
    pub is: Marks,
}

/// `deprecated`, `unstable`, or what it can do.
pub type Marks = List<Name>;

/// An object, by its place.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Fields(u16);

impl Fields {
    /// One that has nothing.
    pub const EMPTY: Fields = Fields(0);

    pub fn has(self) -> &'static Has {
        &OBJECTS[usize::from(self.0)]
    }
}
impl Deref for Fields {
    type Target = Has;
    fn deref(&self) -> &Has {
        self.has()
    }
}
/// Only its number: some have themselves inside.
impl fmt::Debug for Fields {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "object {}", self.0)
    }
}

/// What an object has.
#[derive(Clone, Copy, Debug)]
pub struct Has {
    pub members: List<Member>,
    /// The member that chooses, and what else there is with each of its words. One that is not here adds nothing.
    pub by: Option<(Name, List<(Name, Fields)>)>,
    pub is: Marks,
}

#[derive(Clone, Copy, Debug)]
pub struct Member {
    pub name: Name,
    pub kind: Kind,
    pub optional: bool,
    pub is: Marks,
}

/// All that is said of an order.
#[derive(Clone, Copy, Debug)]
pub struct Shape {
    pub name: Name,
    pub takes: Kind,
    pub gives: Kind,
    /// It may be given with `exec-oob`: then it does not wait for those before it, and nothing in it may wait.
    pub at_once: bool,
    /// It may be given before the machine is made.
    pub early: bool,
    /// What it takes besides is not in the schema, and whoever carries it out looks at it.
    pub more: bool,
    pub is: Marks,
    /// The architectures that have it. If it is empty, all.
    pub only: Marks,
}

/// An event, and what it says.
#[derive(Clone, Copy, Debug)]
pub struct Event {
    pub name: Name,
    pub has: Kind,
}

#[cfg(not(test))]
include!(concat!(env!("OUT_DIR"), "/orders.rs"));
#[cfg(test)]
include!(concat!(env!("OUT_DIR"), "/orders-of-tests.rs"));

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_place_is_there() {
        fn look(k: Kind) {
            match k {
                Kind::Word(all) => assert!(all.iter().all(|w| !w.name.is_empty() && w.is.iter().all(|m| !m.is_empty()))),
                Kind::List(of) => look(of.kind()),
                Kind::Either(name, all) => assert!(!name.is_empty() && all.len() > 1),
                _ => {}
            }
        }
        KINDS.iter().copied().for_each(look);
        for m in &MEMBERS {
            assert!(!m.name.is_empty());
            look(m.kind);
        }
        for o in &OBJECTS {
            assert!(o.members.iter().count() == o.members.len());
            for (word, more) in o.by.iter().flat_map(|(_, all)| all.iter()) {
                assert!(!word.is_empty() && more.members.len() < 100);
            }
        }
        assert!(Fields::EMPTY.members.is_empty() && Fields::EMPTY.by.is_none());
        assert!(orders::ALL.iter().all(|o| !o.is_empty() && o.iter().all(|s| s.name == o[0].name)));
        assert_eq!(orders::QUERY_STATUS[0].name, "query-status");
        assert_eq!(events::STOP.name, "STOP");
    }
}
