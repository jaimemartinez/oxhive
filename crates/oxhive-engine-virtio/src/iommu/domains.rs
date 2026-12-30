// Spec: docs/engine-specs/iommus.md
// Public: Virtual I/O Device (VIRTIO) Version 1.3, OASIS, "IOMMU device"
//! Which card is in which domain, and what the domain shows of the memory.
use oxhive_engine_base::Refused;
use oxhive_engine_base::state::{Bytes, Value};
use std::collections::BTreeMap;

/// How an order went, with the numbers of the standard.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Said {
    Ok = 0,
    Unknown = 2,
    Invalid = 4,
    Range = 5,
    NotThere = 6,
    NoRoom = 8,
}

pub const READ: u32 = 1;
pub const WRITE: u32 = 2;
const MMIO: u32 = 4;
/// What a guest can have mapped, in all its domains. Linux maps each piece of memory that a card uses apart.
pub const MOST: usize = 1 << 20;

/// A piece of the addresses of a domain, by where it begins.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Page {
    pub last: u64,
    pub to: u64,
    pub flags: u32,
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Domain {
    /// It shows all the memory as it is, and has no pages.
    pub bypass: bool,
    pages: BTreeMap<u64, Page>,
    /// How many cards are in it.
    cards: u32,
}

/// An order that changes something. It does the same again on an equal table.
#[derive(Clone, Copy, Debug)]
pub enum Order {
    Attach { card: u32, domain: u32, bypass: bool },
    Detach { card: u32, domain: u32 },
    Map { domain: u32, first: u64, page: Page },
    Unmap { domain: u32, first: u64, last: u64 },
}

/// Of a card that cannot do what it wants there: 1, it has no domain; 2, the domain does not show it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Why {
    NoDomain = 1,
    NotShown = 2,
}

#[derive(Debug, Default)]
pub struct Domains {
    all: BTreeMap<u32, Domain>,
    cards: BTreeMap<u32, u32>,
    /// How many pages there are in all of them.
    count: usize,
    /// What was done since it was kept, so that the copy does the same and nothing else is copied. `None`: all of it is new.
    done: Option<Vec<Order>>,
}

impl Domains {
    pub fn does(&mut self, order: Order) -> Said {
        let said = self.apply(order);
        if let Some(done) = &mut self.done {
            // An order that ends badly may have done something.
            done.push(order);
        }
        said
    }
    fn apply(&mut self, order: Order) -> Said {
        match order {
            Order::Attach { card, domain, bypass } => {
                if self.cards.get(&card) == Some(&domain) {
                    return if self.all.get(&domain).is_some_and(|d| d.bypass == bypass) { Said::Ok } else { Said::Invalid };
                }
                self.leaves(card);
                let d = self.all.entry(domain).or_insert_with(|| Domain { bypass, ..Domain::default() });
                if d.bypass != bypass {
                    return Said::Invalid;
                }
                d.cards += 1;
                self.cards.insert(card, domain);
                Said::Ok
            }
            Order::Detach { card, domain } => match self.cards.get(&card) {
                None => Said::NotThere,
                Some(is) if *is != domain => Said::Invalid,
                Some(_) => {
                    self.leaves(card);
                    Said::Ok
                }
            },
            Order::Map { domain, first, page } => {
                let Some(d) = self.all.get_mut(&domain) else { return Said::NotThere };
                if page.last < first || page.flags & !(READ | WRITE | MMIO) != 0 || d.bypass || d.pages.range(..=page.last).next_back().is_some_and(|(_, p)| p.last >= first) {
                    return Said::Invalid;
                }
                if self.count >= MOST {
                    return Said::NoRoom;
                }
                d.pages.insert(first, page);
                self.count += 1;
                Said::Ok
            }
            Order::Unmap { domain, first, last } => {
                let Some(d) = self.all.get_mut(&domain) else { return Said::NotThere };
                if last < first || d.bypass {
                    return Said::Invalid;
                }
                // One that began before and comes into it.
                if d.pages.range(..first).next_back().is_some_and(|(_, p)| p.last >= first) {
                    return Said::Range;
                }
                while let Some((at, end)) = d.pages.range(first..=last).next().map(|(at, p)| (*at, p.last)) {
                    // One that goes beyond the end stays, and those before it are gone.
                    if end > last {
                        return Said::Range;
                    }
                    d.pages.remove(&at);
                    self.count -= 1;
                }
                Said::Ok
            }
        }
    }
    /// A domain without cards goes with all that it has.
    fn leaves(&mut self, card: u32) {
        let Some(domain) = self.cards.remove(&card) else { return };
        let Some(d) = self.all.get_mut(&domain) else { return };
        d.cards -= 1;
        if d.cards == 0 {
            self.count -= d.pages.len();
            self.all.remove(&domain);
        }
    }

    /// Where a card gets to with an address, and how many bytes from there on are together. `None` if it has no domain.
    pub fn find(&self, card: u32, at: u64, write: bool) -> Option<Result<(u64, u64), Why>> {
        let domain = self.all.get(self.cards.get(&card)?)?;
        if domain.bypass {
            return Some(Ok((at, u64::MAX - at)));
        }
        let page = domain.pages.range(..=at).next_back().filter(|(_, p)| p.last >= at && p.flags & if write { WRITE } else { READ } != 0);
        Some(page.map(|(first, p)| (p.to.wrapping_add(at - first), p.last - at)).ok_or(Why::NotShown))
    }
    /// What the guest cannot have done.
    pub fn check(&self) -> Result<(), Refused> {
        if self.count > MOST || self.cards.keys().any(|c| *c > 0xffff) {
            return Err(Refused::new("its domains cannot be"));
        }
        Ok(())
    }
}
impl Clone for Domains {
    fn clone(&self) -> Self {
        Domains { all: self.all.clone(), cards: self.cards.clone(), count: self.count, done: None }
    }
}
impl PartialEq for Domains {
    fn eq(&self, other: &Self) -> bool {
        self.all == other.all && self.cards == other.cards
    }
}
impl Value for Domains {
    fn kind(out: &mut String) {
        out.push_str("domains");
    }
    fn put(&self, out: &mut Vec<u8>) {
        let all: Vec<_> = self.all.iter().map(|(n, d)| (*n, (d.bypass, d.pages.iter().map(|(first, p)| ((*first, p.last), (p.to, p.flags))).collect::<Vec<_>>()))).collect();
        all.put(out);
        self.cards.iter().map(|(card, domain)| (*card, *domain)).collect::<Vec<_>>().put(out);
    }
    fn get(from: &mut Bytes<'_>) -> Result<Self, Refused> {
        type One = (u32, (bool, Vec<((u64, u64), (u64, u32))>));
        let all = Vec::<One>::get(from)?;
        let cards = Vec::<(u32, u32)>::get(from)?;
        let mut out = Domains::default();
        let bad = || Refused::new("its domains cannot be");
        // The same way by which a guest makes them, so none is there that a guest could not have.
        let passes: BTreeMap<u32, bool> = all.iter().map(|(n, (bypass, _))| (*n, *bypass)).collect();
        for (card, domain) in &cards {
            let bypass = *passes.get(domain).ok_or_else(bad)?;
            if out.cards.contains_key(card) || out.apply(Order::Attach { card: *card, domain: *domain, bypass }) != Said::Ok {
                return Err(bad());
            }
        }
        for (n, (_, pages)) in all {
            for ((first, last), (to, flags)) in pages {
                if out.apply(Order::Map { domain: n, first, page: Page { last, to, flags } }) != Said::Ok {
                    return Err(bad());
                }
            }
        }
        if out.all.len() == passes.len() { Ok(out) } else { Err(bad()) }
    }
    fn keep(&mut self, kept: &mut Self) {
        match self.done.replace(Vec::new()) {
            Some(done) => done.into_iter().for_each(|order| _ = kept.apply(order)),
            None => kept.clone_from(self),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use oxhive_engine_base::State;

    fn map(d: &mut Domains, domain: u32, first: u64, last: u64) -> Said {
        d.does(Order::Map { domain, first, page: Page { last, to: first + 0x1000, flags: READ } })
    }
    fn unmap(d: &mut Domains, first: u64, last: u64) -> Said {
        d.does(Order::Unmap { domain: 1, first, last })
    }
    fn pages(d: &Domains) -> Vec<(u64, u64)> {
        d.all.values().flat_map(|d| d.pages.iter().map(|(first, p)| (*first, p.last))).collect()
    }

    #[test]
    fn ranges_go_whole_or_stay() {
        let mut d = Domains::default();
        assert_eq!(map(&mut d, 1, 0, 9), Said::NotThere);
        assert_eq!(d.does(Order::Attach { card: 8, domain: 1, bypass: false }), Said::Ok);
        for (first, last, said) in [(0, 9, Said::Ok), (9, 12, Said::Invalid), (10, 19, Said::Ok), (5, 4, Said::Invalid), (40, u64::MAX, Said::Ok), (30, 40, Said::Invalid), (20, 39, Said::Ok)] {
            assert_eq!(map(&mut d, 1, first, last), said, "{first} {last}");
        }
        // Nothing of it, and one that would be cut at its beginning.
        assert_eq!((unmap(&mut d, 5, 4), unmap(&mut d, 5, 9), unmap(&mut d, 5, 25)), (Said::Invalid, Said::Range, Said::Range));
        assert_eq!(pages(&d), [(0, 9), (10, 19), (20, 39), (40, u64::MAX)]);
        // Cut at its end: those before it are gone.
        assert_eq!(unmap(&mut d, 0, 25), Said::Range);
        assert_eq!(pages(&d), [(20, 39), (40, u64::MAX)]);
        assert_eq!((unmap(&mut d, 0, 19), unmap(&mut d, 20, 39), unmap(&mut d, 0, u64::MAX)), (Said::Ok, Said::Ok, Said::Ok));
        assert_eq!((pages(&d), d.count), (vec![], 0));
    }

    #[test]
    fn cards_come_and_go() {
        let mut d = Domains::default();
        let attach = |d: &mut Domains, card, domain, bypass| d.does(Order::Attach { card, domain, bypass });
        assert_eq!(d.does(Order::Detach { card: 8, domain: 1 }), Said::NotThere);
        assert_eq!((attach(&mut d, 8, 1, false), attach(&mut d, 9, 1, false), attach(&mut d, 8, 1, true)), (Said::Ok, Said::Ok, Said::Invalid));
        assert_eq!(map(&mut d, 1, 0x100, 0x1ff), Said::Ok);
        assert_eq!((d.find(8, 0x180, false), d.find(8, 0x180, true), d.find(8, 0x200, false)), (Some(Ok((0x1180, 0x7f))), Some(Err(Why::NotShown)), Some(Err(Why::NotShown))));
        assert_eq!(d.find(10, 0, false), None);
        assert_eq!(d.does(Order::Detach { card: 8, domain: 2 }), Said::Invalid);
        // It leaves the one where it was also if it cannot come in.
        assert_eq!((attach(&mut d, 10, 2, true), attach(&mut d, 8, 2, false)), (Said::Ok, Said::Invalid));
        assert_eq!((d.find(8, 0, false), d.find(10, 7, true), map(&mut d, 2, 0, 1)), (None, Some(Ok((7, u64::MAX - 7))), Said::Invalid));
        assert_eq!(pages(&d).len(), 1);
        assert_eq!(attach(&mut d, 9, 3, false), Said::Ok);
        assert_eq!((pages(&d).len(), d.count, d.all.len()), (0, 0, 2), "the first one is not there without cards");
        d.check().unwrap();
    }

    #[test]
    fn a_copy_does_the_same() {
        let (mut d, mut kept) = (Domains::default(), Domains::default());
        let mut n = 7u64;
        for turn in 0..4000 {
            n = n.wrapping_mul(0x5851_f42d_4c95_7f2d).wrapping_add(0x1405_7b7e_f767_814f);
            let (a, b, domain, card) = (n >> 40 & 0xff, n >> 48 & 0x1f, (n >> 53 & 3) as u32, (n >> 55 & 3) as u32);
            d.does(match n >> 60 {
                0 => Order::Attach { card, domain, bypass: a == 0 },
                1 if a < 0x40 => Order::Detach { card, domain },
                2..5 => Order::Unmap { domain, first: a, last: a + b },
                _ => Order::Map { domain, first: a, page: Page { last: a + b % 8, to: a, flags: 3 } },
            });
            if turn % 7 == 0 {
                d.keep(&mut kept);
                assert_eq!((&d, d.count), (&kept, kept.count), "{turn}");
            }
        }
        let s = super::super::IommuState { domains: d.clone(), bypass: true };
        let back = super::super::IommuState::from_bytes(&s.to_bytes()).unwrap();
        assert_eq!((&back.domains, back.domains.count), (&d, d.count));
        assert!(d.count > 0);
    }
}
