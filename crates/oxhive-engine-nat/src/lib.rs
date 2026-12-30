// Own
//! The network inside of the program: a guest reaches what the program reaches, without any right of the system.
#![forbid(unsafe_code)]

pub mod config;
pub mod dhcp;
pub mod host;
pub mod pieces;
pub mod tcp;
pub mod tftp;
pub mod wire;
