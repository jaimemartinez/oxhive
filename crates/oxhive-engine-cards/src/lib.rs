// Own
//! The network cards that are real chips. Each folder of `src` is one, and `KINDS` has them all: a new one is only its folder. The files besides them are what several have in common. README.md says how.
#![forbid(unsafe_code)]

#[cfg(test)]
mod bench;
#[cfg(test)]
mod rules;
pub mod eeprom;
pub mod intel;
pub mod later;
pub mod leaves;
pub mod ns8390;
pub mod wire;

/// Other names by which a card is asked for: the name, the kind, and its `model`.
pub const NAMES: &[(&str, &str, &str)] = &[
    ("e1000-82540em", "e1000", "82540em"),
    ("e1000-82544gc", "e1000", "82544gc"),
    ("e1000-82545em", "e1000", "82545em"),
    ("i82550", "eepro100", "i82550"),
    ("i82551", "eepro100", "i82551"),
    ("i82557a", "eepro100", "i82557a"),
    ("i82557b", "eepro100", "i82557b"),
    ("i82557c", "eepro100", "i82557c"),
    ("i82558a", "eepro100", "i82558a"),
    ("i82558b", "eepro100", "i82558b"),
    ("i82559a", "eepro100", "i82559a"),
    ("i82559b", "eepro100", "i82559b"),
    ("i82559c", "eepro100", "i82559c"),
    ("i82559er", "eepro100", "i82559er"),
    ("i82562", "eepro100", "i82562"),
    ("i82801", "eepro100", "i82801"),
];

include!(concat!(env!("OUT_DIR"), "/list.rs"));
