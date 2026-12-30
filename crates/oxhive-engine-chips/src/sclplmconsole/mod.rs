// Spec: docs/engine-specs/s390x-machine.md
//! The console of s390x that goes by lines. What it does is with the other one.
use crate::sclpconsole::Console;
use oxhive_engine_base::Kind;

pub static KIND: Kind = Kind::of::<Console<true>>();
