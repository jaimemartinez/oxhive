//! What each half of the mirror says of itself and of the other one, read from the drive, and which of them is started with.
//!
//! It is chosen here, and not by `mdadm`, because of what goes wrong when it is not looked at: a drive that was away and
//! comes back looks as whole as the other one. docs/ISO.md says what the usual tools do then.

/// Where the superblock 1.2 of `mdraid` is, and what of it is read.
pub const AT: u64 = 4096;
pub const SIZE: usize = 4096;
const MAGIC: u32 = 0xa92b_4efc;
const HAS_BITMAP: u32 = 1;
const RECOVERING: u32 = 2;
const BAD_BLOCKS: u32 = 8;
const REPLACES: u32 = 16;
/// From this number on it is no place in the mirror: a spare, one that failed or a journal.
const NO_PLACE: u16 = 0xff00;

#[derive(Clone, Debug, PartialEq)]
pub struct Half {
    /// Of the mirror, the same in both.
    pub set: [u8; 16],
    /// Of this half and no other.
    pub own: [u8; 16],
    pub places: u32,
    pub number: usize,
    /// The place of each number, as this half last knew it.
    pub roles: Vec<u16>,
    pub events: u64,
    /// Unix seconds of the last change of its superblock.
    pub written: u64,
    /// It was being filled: only what is before is good.
    pub filled: Option<u64>,
    /// It was taking the place of another that was still there.
    pub replaces: bool,
    /// Of 512 bytes: where its data begin, and how much of it the mirror uses.
    pub begins: u64,
    pub size: u64,
    pub bitmap: bool,
    pub lost: bool,
}

pub fn hex(b: &[u8]) -> String {
    b.iter().map(|b| format!("{b:02x}")).collect()
}

/// As mdadm writes it: `aabbccdd:eeff0011:...`.
pub fn uuid(b: &[u8; 16]) -> String {
    b.chunks(4).map(hex).collect::<Vec<_>>().join(":")
}

pub fn from_uuid(t: &str) -> Option<[u8; 16]> {
    let t: String = t.chars().filter(|c| !matches!(c, ':' | '-')).collect();
    if t.len() != 32 || !t.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let mut out = [0; 16];
    for (n, o) in out.iter_mut().enumerate() {
        *o = u8::from_str_radix(&t[n * 2..n * 2 + 2], 16).ok()?;
    }
    Some(out)
}

fn sum(b: &[u8]) -> u32 {
    let mut all: u64 = b.as_chunks::<4>().0.iter().enumerate().filter(|(n, _)| *n != 216 / 4).map(|(_, w)| u32::from_le_bytes(*w) as u64).sum();
    if let [a, b] = b.as_chunks::<4>().1 {
        all += u16::from_le_bytes([*a, *b]) as u64;
    }
    ((all & 0xffff_ffff) + (all >> 32)) as u32
}

/// There is one there, whole or not.
pub fn begins_as_one(b: &[u8]) -> bool {
    b.starts_with(&MAGIC.to_le_bytes())
}

impl Half {
    /// None if there is none, or if it is not whole.
    pub fn read(b: &[u8]) -> Option<Self> {
        let b = b.get(..SIZE)?;
        let w = |at: usize| u32::from_le_bytes(b[at..at + 4].try_into().unwrap());
        let d = |at: usize| u64::from_le_bytes(b[at..at + 8].try_into().unwrap());
        if w(0) != MAGIC || w(4) != 1 || w(72) != 1 {
            return None;
        }
        let (features, many) = (w(8), w(220) as usize);
        if many > (SIZE - 256) / 2 || sum(&b[..256 + many * 2]) != w(216) {
            return None;
        }
        Some(Self {
            set: b[16..32].try_into().unwrap(),
            own: b[168..184].try_into().unwrap(),
            places: w(92),
            number: w(160) as usize,
            roles: b[256..256 + many * 2].as_chunks::<2>().0.iter().map(|r| u16::from_le_bytes(*r)).collect(),
            events: d(200),
            written: d(192) & ((1 << 40) - 1),
            filled: (features & RECOVERING != 0).then(|| d(152)),
            replaces: features & REPLACES != 0,
            begins: d(128),
            size: d(80),
            bitmap: features & HAS_BITMAP != 0,
            lost: features & BAD_BLOCKS != 0,
        })
    }

    /// The place that it gives to a number, if it has one.
    fn place_of(&self, number: usize) -> Option<u16> {
        self.roles.get(number).copied().filter(|r| *r < NO_PLACE)
    }

    pub fn place(&self) -> Option<u16> {
        self.place_of(self.number)
    }

    /// It has all the data, or had them.
    pub fn whole(&self) -> bool {
        self.place().is_some() && self.filled.is_none()
    }

    /// It never knew of any time without the other one. So it was never written alone: it can be behind, and nothing worse.
    pub fn counts_on_all(&self) -> bool {
        (0..self.places as u16).all(|p| self.roles.contains(&p))
    }

    /// It went on after the other was no longer there.
    fn without(&self, other: &Self) -> bool {
        self.number != other.number && self.place_of(other.number).is_none()
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Choice {
    /// Those that are started with, the good one first. Empty: it cannot be started.
    pub with: Vec<usize>,
    /// Those that stay out, as they are, because they are behind.
    pub old: Vec<usize>,
    /// Those that were used without the other one, and it without them. They are never joined by themselves.
    pub apart: Vec<usize>,
    /// The good one counts on another that is not there. It may still come.
    pub misses: bool,
}

/// All are of the same mirror.
pub fn choose(all: &[Half]) -> Choice {
    let whole: Vec<usize> = (0..all.len()).filter(|n| all[*n].whole()).collect();
    let when = |n: usize| (all[n].written, all[n].events);
    // Whether `a` is to be believed before `b`.
    let before = |a: usize, b: usize| {
        let (x, y) = (&all[a], &all[b]);
        match (x.without(y), y.without(x)) {
            (true, false) => true,
            (false, true) => false,
            // Each one went on alone, so there is no right answer: the last that was in use.
            (true, true) => when(a) > when(b),
            (false, false) if x.number == y.number || x.place() == y.place() => when(a) > when(b),
            (false, false) => (x.events, a) > (y.events, b),
        }
    };
    let Some(&first) = whole.iter().find(|a| whole.iter().all(|b| *a == b || before(**a, *b))).or_else(|| whole.iter().max_by_key(|n| when(**n))) else {
        return Choice { misses: true, ..Choice::default() };
    };
    let good = &all[first];
    let mut out = Choice { with: vec![first], ..Choice::default() };
    let mut taken: Vec<(Option<u16>, bool)> = vec![(good.place(), false)];
    for (n, h) in all.iter().enumerate().filter(|(n, _)| *n != first) {
        let place = good.place_of(h.number);
        // The kernel lets one be behind by one step, as a cut leaves it.
        let same = place.is_some() && place == h.place() && !h.without(good) && h.number != good.number && good.events.abs_diff(h.events) <= 1;
        if same && !taken.contains(&(place, h.replaces)) {
            taken.push((place, h.replaces));
            out.with.push(n);
        } else if h.whole() && !h.counts_on_all() {
            out.apart.push(n);
        } else {
            out.old.push(n);
        }
    }
    out.misses = (0..good.roles.len()).any(|n| good.place_of(n).is_some() && !out.with.iter().any(|w| all[*w].number == n));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const GONE: u16 = 0xfffe;
    const FREE: u16 = 0xffff;

    fn half(number: usize, roles: &[u16], events: u64, written: u64) -> Half {
        Half { set: [1; 16], own: [number as u8; 16], places: 2, number, roles: roles.into(), events, written, filled: None, replaces: false, begins: 2048, size: 1 << 20, bitmap: true, lost: false }
    }

    fn chosen(all: &[Half]) -> (Vec<usize>, Vec<usize>, Vec<usize>, bool) {
        let c = choose(all);
        // The order in which the drives answer changes nothing.
        let back: Vec<Half> = all.iter().rev().cloned().collect();
        let r = choose(&back);
        let turn = |v: Vec<usize>| { let mut v: Vec<_> = v.into_iter().map(|n| all.len() - 1 - n).collect(); v.sort(); v };
        let sorted = |mut v: Vec<usize>| { v.sort(); v };
        assert_eq!((turn(r.with.clone()), turn(r.old), turn(r.apart), r.misses), (sorted(c.with.clone()), sorted(c.old.clone()), sorted(c.apart.clone()), c.misses));
        (c.with, c.old, c.apart, c.misses)
    }

    #[test]
    fn both_when_they_are_the_same() {
        let (a, b) = (half(0, &[0, 1], 20, 100), half(1, &[0, 1], 20, 100));
        assert_eq!(choose(&[a.clone(), b.clone()]).with.len(), 2);
        // A cut between one superblock and the other.
        let late = half(1, &[0, 1], 19, 99);
        assert_eq!(chosen(&[a.clone(), late]), (vec![0, 1], vec![], vec![], false));
        // One that is alone and counts on the other waits for it; one that knows that it is alone does not.
        assert!(choose(std::slice::from_ref(&a)).misses);
        assert!(!choose(&[half(0, &[0, GONE], 21, 100)]).misses);
        assert!(!choose(&[half(0, &[0, FREE], 21, 100)]).misses);
    }

    #[test]
    fn an_old_half_never_wins() {
        // Whatever its events and its clock say: it never knew of a time alone, and the other did.
        for (events, written) in [(10, 50), (30, 500)] {
            let (good, old) = (half(0, &[0, GONE], 25, 100), half(1, &[0, 1], events, written));
            assert_eq!(chosen(&[good.clone(), old.clone()]), (vec![0], vec![1], vec![], false));
            assert_eq!(chosen(&[old, good]), (vec![1], vec![0], vec![], false));
        }
        // It is behind, and the mirror was filled again since then with another drive, which has its same number.
        let (a, new, old) = (half(0, &[0, 1], 90, 900), half(1, &[0, 1], 90, 900), Half { own: [9; 16], ..half(1, &[0, 1], 10, 100) });
        let c = choose(&[old.clone(), a.clone(), new.clone()]);
        assert_eq!((c.with.len(), c.old, c.with.contains(&0)), (2, vec![0], false));
        assert_eq!(choose(&[old, new]).with, [1]);
    }

    #[test]
    fn used_apart_they_are_never_joined() {
        let (a, b) = (half(0, &[0, GONE], 30, 200), half(1, &[GONE, 1], 40, 300));
        // The last that was in use, and the other one is left as it is.
        assert_eq!(chosen(&[a.clone(), b.clone()]), (vec![1], vec![], vec![0], false));
        let a = half(0, &[0, FREE], 30, 400);
        assert_eq!(chosen(&[a, b]), (vec![0], vec![], vec![1], false));
    }

    #[test]
    fn one_that_was_being_filled_is_never_started_alone() {
        let good = half(0, &[0, FREE, 1], 50, 500);
        let new = Half { filled: Some(1000), ..half(2, &[0, FREE, 1], 50, 500) };
        assert_eq!(chosen(&[good, new.clone()]), (vec![0, 1], vec![], vec![], false));
        let c = choose(&[new]);
        assert!(c.with.is_empty() && c.misses);
    }

    #[test]
    fn one_that_takes_the_place_of_another_goes_on() {
        let roles = [0, 1, 1];
        let all = [half(0, &roles, 7, 70), half(1, &roles, 7, 70), Half { filled: Some(9), replaces: true, ..half(2, &roles, 7, 70) }];
        let c = choose(&all);
        assert_eq!((c.with.len(), c.old.len(), c.misses), (3, 0, false));
    }

    #[test]
    fn a_mirror_with_one_half_is_whole() {
        let one = Half { places: 1, ..half(0, &[0], 5, 50) };
        assert_eq!(chosen(&[one]), (vec![0], vec![], vec![], false));
    }

    #[test]
    fn a_superblock_is_read_and_its_sum_is_looked_at() {
        let mut b = vec![0u8; SIZE];
        let mut put = |at: usize, v: &[u8]| b[at..at + v.len()].copy_from_slice(v);
        put(0, &MAGIC.to_le_bytes());
        put(4, &1u32.to_le_bytes());
        put(8, &(HAS_BITMAP | RECOVERING).to_le_bytes());
        put(16, &[7; 16]);
        put(72, &1u32.to_le_bytes());
        put(80, &5000u64.to_le_bytes());
        put(92, &2u32.to_le_bytes());
        put(128, &2048u64.to_le_bytes());
        put(152, &77u64.to_le_bytes());
        put(160, &2u32.to_le_bytes());
        put(168, &[8; 16]);
        put(192, &(123u64 | 9 << 40).to_le_bytes());
        put(200, &44u64.to_le_bytes());
        put(220, &3u32.to_le_bytes());
        put(256, &[0, 0, 0xff, 0xff, 1, 0]);
        assert_eq!(Half::read(&b), None, "without its sum");
        let s = sum(&b[..262]);
        b[216..220].copy_from_slice(&s.to_le_bytes());
        let h = Half::read(&b).unwrap();
        assert_eq!((h.number, h.place(), h.filled, h.written, h.events, h.size, h.begins), (2, Some(1), Some(77), 123, 44, 5000, 2048));
        assert!(!h.whole() && h.counts_on_all() && h.bitmap);
        b[300] = 1;
        assert!(Half::read(&b).is_some(), "what is beyond is not of it");
        b[201] = 1;
        assert_eq!(Half::read(&b), None);
        assert_eq!(from_uuid(&uuid(&h.set)), Some(h.set));
        assert_eq!(from_uuid("07"), None);
    }
}
