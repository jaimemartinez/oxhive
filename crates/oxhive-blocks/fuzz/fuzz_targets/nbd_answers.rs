// Own
//! Whatever a server answers, the client gives an answer or an error, and never waits when nothing else can come.
//!
//!     cargo +nightly fuzz run nbd_answers -- -max_total_time=300 -max_len=2048

#![no_main]

use libfuzzer_sys::fuzz_target;
use oxhive_blocks::nbd::client::{Client, Wish};
use oxhive_blocks::nbd::proto::{ALLOCATION, GREETING, OPTION, OPTION_REPLY, opt, part, rep};
use oxhive_blocks::nbd::stream::Socket;
use std::io::Write;
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::time::Duration;

fn reply(option: u32, kind: u32, data: &[u8]) -> Vec<u8> {
    [&OPTION_REPLY.to_be_bytes()[..], &option.to_be_bytes(), &kind.to_be_bytes(), &(data.len() as u32).to_be_bytes(), data].concat()
}

fuzz_target!(|said: &[u8]| {
    let Some((how, mut said)) = said.split_first() else { return };
    let mut all = [GREETING.to_be_bytes(), OPTION.to_be_bytes()].concat();
    all.extend([0, 3]);
    // Half of them go past the greeting.
    if how & 1 != 0 {
        all.extend(reply(opt::EXTENDED, rep::ACK, &[]));
        all.extend(reply(opt::SET_CONTEXTS, rep::CONTEXT, &[&5u32.to_be_bytes()[..], ALLOCATION.as_bytes()].concat()));
        all.extend(reply(opt::SET_CONTEXTS, rep::ACK, &[]));
        all.extend(reply(opt::GO, rep::INFO, &[&[0, 0][..], &(1u64 << 20).to_be_bytes(), &0x5ffu16.to_be_bytes()].concat()));
        all.extend(reply(opt::GO, rep::ACK, &[]));
        // Each part: flags, kind, length and data.
        while let [flags, kind, len, more @ ..] = said {
            let (data, rest) = more.split_at((*len as usize).min(more.len()));
            said = rest;
            all.extend(oxhive_blocks::nbd::proto::LONG_PART.to_be_bytes());
            all.extend((*flags as u16 & 3).to_be_bytes());
            all.extend([part::NONE, part::DATA, part::HOLE, part::STATUS, part::LONG_STATUS, part::ERROR, part::ERROR_AT, 99][*kind as usize % 8].to_be_bytes());
            for n in [(*flags as u64 >> 2) << 8, 0, *len as u64] {
                all.extend(n.to_be_bytes());
            }
            all.extend(data);
        }
    } else {
        all.extend(said);
    }
    let (ours, mut theirs) = UnixStream::pair().unwrap();
    theirs.write_all(&all).unwrap();
    theirs.shutdown(Shutdown::Write).unwrap();
    if let Ok(c) = Client::new(Socket::unix(ours), &Wish { export: "n", time: Some(Duration::from_secs(20)), ..Wish::default() }) {
        let mut into = vec![0; 8192];
        let _ = if how & 2 != 0 { c.read(0, &mut into).err() } else { c.status(0, 8192).err() };
        let _ = c.write(0, &into, 0);
    }
});
