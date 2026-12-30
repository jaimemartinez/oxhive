// Own
//! The state of a device: plain data with a name, a version, and its fields with their names and kinds.
//!
//! ```
//! oxhive_engine_base::state! {
//!     /// What a guest can notice of a lamp.
//!     pub struct LampState: "lamp", version 2 {
//!         pub on: bool,
//!         /// A lamp of version 1 had none, and was white.
//!         pub colour: u8 => since 2 else 7,
//!     }
//! }
//! ```
//!
//! In bytes: the name, the version, how many fields, and each one with its name, its kind, how long it is and its value, the lowest byte first.
//! Whoever reads refuses what it does not know, before anything changes.
use crate::words::{Ask, Fifo, Ns, Refused};
use std::fmt::Debug;
use std::sync::Arc;

/// Something that a state may have.
pub trait Value: Clone + PartialEq + Debug + Send + 'static {
    fn kind(out: &mut String);
    fn put(&self, out: &mut Vec<u8>);
    fn get(from: &mut Bytes<'_>) -> Result<Self, Refused>;
    /// Makes `kept` the same as this. It is done after every call to a device, so what is big (`Buffer`) copies only what changed.
    #[inline]
    fn keep(&mut self, kept: &mut Self) {
        kept.clone_from(self);
    }
}

/// The whole state of a device. `state!` makes them.
pub trait State: Value {
    const NAME: &'static str;
    const VERSION: u32;

    fn to_bytes(&self) -> Vec<u8> {
        let mut out = Vec::new();
        self.put(&mut out);
        out
    }
    fn from_bytes(bytes: &[u8]) -> Result<Self, Refused> {
        let mut from = Bytes(bytes);
        let state = Self::get(&mut from)?;
        from.end()?;
        Ok(state)
    }
}

/// Bytes that are being read, and that nobody trusts.
pub struct Bytes<'a>(pub(crate) &'a [u8]);

impl<'a> Bytes<'a> {
    pub fn take(&mut self, n: usize) -> Result<&'a [u8], Refused> {
        let (first, rest) = self.0.split_at_checked(n).ok_or_else(|| Refused::new("the state ends before it should"))?;
        self.0 = rest;
        Ok(first)
    }
    fn array<const N: usize>(&mut self) -> Result<[u8; N], Refused> {
        let mut out = [0; N];
        out.copy_from_slice(self.take(N)?);
        Ok(out)
    }
    fn word(&mut self) -> Result<&'a str, Refused> {
        let n = u16::from_le_bytes(self.array()?);
        std::str::from_utf8(self.take(n.into())?).map_err(|_| Refused::new("a name of the state is not text"))
    }
    fn end(&self) -> Result<(), Refused> {
        if self.0.is_empty() { Ok(()) } else { Err(Refused::new("the state goes on after its end")) }
    }
}

fn put_word(out: &mut Vec<u8>, word: &str) {
    // The names and kinds are of the program, and none is so long.
    let n = word.len().min(u16::MAX.into());
    out.extend((n as u16).to_le_bytes());
    out.extend(&word.as_bytes()[..n]);
}

/// For `state!`: writes one state.
pub struct Writing<'a> {
    out: &'a mut Vec<u8>,
    count_at: usize,
    count: u16,
}

impl<'a> Writing<'a> {
    pub fn new(out: &'a mut Vec<u8>, name: &str, version: u32) -> Self {
        put_word(out, name);
        out.extend(version.to_le_bytes());
        let count_at = out.len();
        out.extend([0; 2]);
        Writing { out, count_at, count: 0 }
    }
    pub fn field<T: Value>(&mut self, name: &str, value: &T) {
        put_word(self.out, name);
        let mut kind = String::new();
        T::kind(&mut kind);
        put_word(self.out, &kind);
        let at = self.out.len();
        self.out.extend([0; 4]);
        value.put(self.out);
        let len = (self.out.len() - at - 4) as u32;
        self.out[at..at + 4].copy_from_slice(&len.to_le_bytes());
        self.count += 1;
        self.out[self.count_at..self.count_at + 2].copy_from_slice(&self.count.to_le_bytes());
    }
}

/// For `state!`: reads one state.
pub struct Reading<'a, 'b> {
    from: &'b mut Bytes<'a>,
    name: &'static str,
    version: u32,
    left: u16,
}

impl<'a, 'b> Reading<'a, 'b> {
    pub fn new(from: &'b mut Bytes<'a>, name: &'static str, newest: u32) -> Result<Self, Refused> {
        let found = from.word()?;
        if found != name {
            return Err(Refused::new(format!("it is the state of {found:?}, and not of {name:?}")));
        }
        let version = u32::from_le_bytes(from.array()?);
        if version == 0 || version > newest {
            return Err(Refused::new(format!("the state of {name} is of version {version}, and this engine knows up to {newest}")));
        }
        let left = u16::from_le_bytes(from.array()?);
        Ok(Reading { from, name, version, left })
    }
    /// `old` is the version in which the field came, and what those before had in its place.
    pub fn field<T: Value>(&mut self, name: &str, old: Option<(u32, T)>) -> Result<T, Refused> {
        if let Some((since, value)) = old
            && self.version < since
        {
            return Ok(value);
        }
        let bad = |what: String| Refused::new(format!("the state of {}: {what}", self.name));
        self.left = self.left.checked_sub(1).ok_or_else(|| bad(format!("{name} is missing")))?;
        let found = self.from.word()?;
        if found != name {
            return Err(bad(format!("{found:?} is where {name} should be")));
        }
        let mut kind = String::new();
        T::kind(&mut kind);
        let found = self.from.word()?;
        if found != kind {
            return Err(bad(format!("{name} is {found:?}, and not {kind}")));
        }
        let len = u32::from_le_bytes(self.from.array()?);
        let mut inside = Bytes(self.from.take(len as usize)?);
        let value = T::get(&mut inside).map_err(|e| bad(format!("{name}: {e}")))?;
        inside.end().map_err(|e| bad(format!("{name}: {e}")))?;
        Ok(value)
    }
    pub fn end(self) -> Result<(), Refused> {
        if self.left == 0 { Ok(()) } else { Err(Refused::new(format!("the state of {} has {} fields that are not known", self.name, self.left))) }
    }
}

/// Makes a state: see the beginning of [this module](crate::state).
#[macro_export]
macro_rules! state {
    ($(#[$m:meta])* $v:vis struct $S:ident: $name:literal, version $version:literal {
        $( $(#[$fm:meta])* $fv:vis $f:ident: $t:ty $(=> since $since:literal else $old:expr)? ),* $(,)?
    }) => {
        $(#[$m])*
        #[derive(Clone, PartialEq, Debug)]
        $v struct $S { $( $(#[$fm])* $fv $f: $t ),* }

        impl $crate::state::Value for $S {
            fn kind(out: &mut String) {
                out.push_str($name);
            }
            fn put(&self, out: &mut Vec<u8>) {
                let mut to = $crate::state::Writing::new(out, $name, $version);
                $( to.field(stringify!($f), &self.$f); )*
            }
            fn get(from: &mut $crate::state::Bytes<'_>) -> Result<Self, $crate::Refused> {
                let mut from = $crate::state::Reading::new(from, $name, $version)?;
                let state = $S { $( $f: from.field(stringify!($f), $crate::state!(@old $($since, $old)?))? ),* };
                from.end()?;
                Ok(state)
            }
            #[inline]
            fn keep(&mut self, kept: &mut Self) {
                $( $crate::state::Value::keep(&mut self.$f, &mut kept.$f); )*
            }
        }
        impl $crate::state::State for $S {
            const NAME: &'static str = $name;
            const VERSION: u32 = $version;
        }
    };
    (@old) => { None };
    (@old $since:literal, $old:expr) => { Some(($since, $old)) };
}

/// One of a few things, for a field of a state. The numbers are those of its bytes, and never change:
/// `choice! { pub enum Phase { Idle = 0, Busy = 1 } }`
#[macro_export]
macro_rules! choice {
    ($(#[$m:meta])* $v:vis enum $E:ident { $( $(#[$vm:meta])* $c:ident = $n:literal ),* $(,)? }) => {
        $(#[$m])*
        #[derive(Clone, Copy, PartialEq, Eq, Debug)]
        $v enum $E { $( $(#[$vm])* $c = $n ),* }

        impl $crate::state::Value for $E {
            fn kind(out: &mut String) {
                out.push_str("choice");
            }
            fn put(&self, out: &mut Vec<u8>) {
                out.push(*self as u8);
            }
            fn get(from: &mut $crate::state::Bytes<'_>) -> Result<Self, $crate::Refused> {
                match <u8 as $crate::state::Value>::get(from)? {
                    $( $n => Ok($E::$c), )*
                    n => Err($crate::Refused::new(format!("{n} is not one of the {} that there are", stringify!($E)))),
                }
            }
        }
    };
}

macro_rules! numbers {
    ($($t:ident)*) => { $(
        impl Value for $t {
            fn kind(out: &mut String) {
                out.push_str(stringify!($t));
            }
            fn put(&self, out: &mut Vec<u8>) {
                out.extend(self.to_le_bytes());
            }
            fn get(from: &mut Bytes<'_>) -> Result<Self, Refused> {
                Ok($t::from_le_bytes(from.array()?))
            }
        }
    )* };
}
numbers!(u8 u16 u32 u64 u128 i8 i16 i32 i64);

impl Value for bool {
    fn kind(out: &mut String) {
        out.push_str("bool");
    }
    fn put(&self, out: &mut Vec<u8>) {
        out.push((*self).into());
    }
    fn get(from: &mut Bytes<'_>) -> Result<Self, Refused> {
        match u8::get(from)? {
            0 => Ok(false),
            1 => Ok(true),
            n => Err(Refused::new(format!("{n} is neither yes nor no"))),
        }
    }
}

macro_rules! wrapped {
    ($($t:ident $kind:literal)*) => { $(
        impl Value for $t {
            fn kind(out: &mut String) {
                out.push_str($kind);
            }
            fn put(&self, out: &mut Vec<u8>) {
                self.0.put(out);
            }
            fn get(from: &mut Bytes<'_>) -> Result<Self, Refused> {
                Ok($t(u64::get(from)?))
            }
        }
    )* };
}
wrapped!(Ns "ns" Ask "ask");

impl<T: Value> Value for Option<T> {
    fn kind(out: &mut String) {
        out.push_str("maybe ");
        T::kind(out);
    }
    fn put(&self, out: &mut Vec<u8>) {
        self.is_some().put(out);
        if let Some(v) = self {
            v.put(out);
        }
    }
    fn get(from: &mut Bytes<'_>) -> Result<Self, Refused> {
        Ok(if bool::get(from)? { Some(T::get(from)?) } else { None })
    }
}

impl<A: Value, B: Value> Value for (A, B) {
    fn kind(out: &mut String) {
        A::kind(out);
        out.push_str(" with ");
        B::kind(out);
    }
    fn put(&self, out: &mut Vec<u8>) {
        self.0.put(out);
        self.1.put(out);
    }
    fn get(from: &mut Bytes<'_>) -> Result<Self, Refused> {
        Ok((A::get(from)?, B::get(from)?))
    }
}

impl<T: Value, const N: usize> Value for [T; N] {
    fn kind(out: &mut String) {
        out.push_str(&format!("{N} of "));
        T::kind(out);
    }
    fn put(&self, out: &mut Vec<u8>) {
        for v in self {
            v.put(out);
        }
    }
    fn get(from: &mut Bytes<'_>) -> Result<Self, Refused> {
        let all = (0..N).map(|_| T::get(from)).collect::<Result<Vec<T>, Refused>>()?;
        all.try_into().map_err(|_| Refused::new("there are not as many as there should be"))
    }
}

/// Its device says in `check` how many it may have.
impl<T: Value> Value for Vec<T> {
    fn kind(out: &mut String) {
        out.push_str("list of ");
        T::kind(out);
    }
    fn put(&self, out: &mut Vec<u8>) {
        (self.len() as u32).put(out);
        for v in self {
            v.put(out);
        }
    }
    fn get(from: &mut Bytes<'_>) -> Result<Self, Refused> {
        let n = u32::get(from)? as usize;
        // Everything takes at least a byte: whoever says more than there is gets no memory for it.
        if n > from.0.len() {
            return Err(Refused::new("a list says that it has more than it has"));
        }
        (0..n).map(|_| T::get(from)).collect()
    }
}

impl<const N: usize> Value for Fifo<N> {
    fn kind(out: &mut String) {
        out.push_str("letters");
    }
    fn put(&self, out: &mut Vec<u8>) {
        (self.len() as u32).put(out);
        out.extend(self.as_slice());
    }
    fn get(from: &mut Bytes<'_>) -> Result<Self, Refused> {
        let n = u32::get(from)? as usize;
        if n > N {
            return Err(Refused::new(format!("{n} letters where {N} fit")));
        }
        Ok(Fifo::of(from.take(n)?))
    }
}

/// Bytes that do not change. Its device says in `check` how many it may have.
impl Value for Arc<[u8]> {
    fn kind(out: &mut String) {
        out.push_str("fixed bytes");
    }
    fn put(&self, out: &mut Vec<u8>) {
        (self.len() as u32).put(out);
        out.extend(&self[..]);
    }
    fn get(from: &mut Bytes<'_>) -> Result<Self, Refused> {
        let n = u32::get(from)? as usize;
        Ok(from.take(n)?.into())
    }
}

/// Bytes of a device that are many, as the sectors of a drive: only what changed is copied after each call.
#[derive(Debug)]
pub struct Buffer {
    bytes: Box<[u8]>,
    /// What changed since it was kept: from, to. All of one that is new, since it may take the place of another one.
    changed: (usize, usize),
}

impl Buffer {
    pub fn new(len: usize) -> Buffer {
        Buffer { bytes: vec![0; len].into(), changed: (0, len) }
    }
    pub fn as_slice(&self) -> &[u8] {
        &self.bytes
    }
    /// A piece to write in. `None` if it goes out of it.
    pub fn piece(&mut self, at: usize, len: usize) -> Option<&mut [u8]> {
        let end = at.checked_add(len)?;
        let piece = self.bytes.get_mut(at..end)?;
        if len > 0 {
            self.changed = if self.changed.0 == self.changed.1 { (at, end) } else { (self.changed.0.min(at), self.changed.1.max(end)) };
        }
        Some(piece)
    }
}
impl Clone for Buffer {
    fn clone(&self) -> Self {
        Buffer { bytes: self.bytes.clone(), changed: (0, self.bytes.len()) }
    }
}
impl PartialEq for Buffer {
    fn eq(&self, other: &Self) -> bool {
        self.bytes == other.bytes
    }
}
impl Value for Buffer {
    fn kind(out: &mut String) {
        out.push_str("bytes");
    }
    fn put(&self, out: &mut Vec<u8>) {
        (self.bytes.len() as u32).put(out);
        out.extend(&self.bytes);
    }
    fn get(from: &mut Bytes<'_>) -> Result<Self, Refused> {
        let n = u32::get(from)? as usize;
        Ok(Buffer { bytes: from.take(n)?.into(), changed: (0, n) })
    }
    fn keep(&mut self, kept: &mut Self) {
        let (from, to) = std::mem::take(&mut self.changed);
        if self.bytes.len() == kept.bytes.len() {
            kept.bytes[from..to].copy_from_slice(&self.bytes[from..to]);
        } else {
            kept.bytes.clone_from(&self.bytes);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    choice! { enum Way { Up = 0, Down = 3 } }
    mod first {
        crate::state! { pub struct Lamp: "lamp", version 1 { pub on: bool, pub used: Vec<u16> } }
    }
    state! {
        struct Lamp: "lamp", version 2 {
            on: bool,
            way: Way => since 2 else Way::Down,
            used: Vec<u16>,
            big: Buffer => since 2 else Buffer::new(3),
            at: Option<Ns> => since 2 else None,
        }
    }
    fn lamp() -> Lamp {
        Lamp { on: true, way: Way::Up, used: vec![1, 700], big: Buffer::new(40), at: Some(Ns(9)) }
    }

    #[test]
    fn there_and_back() {
        assert_eq!(Lamp::from_bytes(&lamp().to_bytes()).unwrap(), lamp());
    }

    #[test]
    fn an_older_one_is_read_and_a_newer_one_refused() {
        let old = first::Lamp { on: true, used: vec![4] }.to_bytes();
        let now = Lamp::from_bytes(&old).unwrap();
        assert_eq!((now.on, now.way, now.used, now.big.as_slice().len(), now.at), (true, Way::Down, vec![4], 3, None));
        assert!(first::Lamp::from_bytes(&lamp().to_bytes()).unwrap_err().0.contains("version 2"));
    }

    #[test]
    fn what_is_not_a_state_is_refused() {
        let good = lamp().to_bytes();
        for n in 0..good.len() {
            assert!(Lamp::from_bytes(&good[..n]).is_err(), "cut at {n}");
        }
        let mut more = good.clone();
        more.push(0);
        assert!(Lamp::from_bytes(&more).is_err());
        // Changed in any byte, it is refused or it is another state; it never ends the program nor asks for a memory that is not there.
        for n in 0..good.len() {
            for with in [0, 1, 0x7f, 0xff] {
                let mut bad = good.clone();
                bad[n] = with;
                if let Ok(s) = Lamp::from_bytes(&bad) {
                    assert_eq!(s.to_bytes().len(), bad.len());
                }
            }
        }
    }

    #[test]
    fn what_is_big_is_kept_by_pieces() {
        let mut live = Buffer::new(100);
        let mut kept = live.clone();
        for (at, len) in [(3, 5), (90, 10), (0, 0), (50, 1)] {
            live.piece(at, len).unwrap().fill(at as u8 + 1);
            live.keep(&mut kept);
            assert_eq!(live, kept);
        }
        live.piece(1, 1).unwrap()[0] = 1;
        live.piece(98, 1).unwrap()[0] = 1;
        live.keep(&mut kept);
        assert_eq!(live, kept);
        assert!(live.piece(99, 2).is_none() && live.piece(usize::MAX, 2).is_none());
    }
}
