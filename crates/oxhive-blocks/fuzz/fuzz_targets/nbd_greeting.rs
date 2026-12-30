// Own
//! Whatever a stranger says to the server from the first byte, it answers or leaves, and never waits when nothing else can come.
//!
//!     cargo +nightly fuzz run nbd_greeting -- -max_total_time=300 -max_len=2048

#![no_main]

use libfuzzer_sys::fuzz_target;
use oxhive_blocks::memory::Memory;
use oxhive_blocks::nbd::export::{Export, Setup};
use oxhive_blocks::nbd::server::{Limits, Server};
use oxhive_blocks::nbd::stream::Socket;
use oxhive_blocks::raw::Raw;
use std::io::{Read, Write};
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

fn server() -> &'static Arc<Server> {
    static SERVER: OnceLock<Arc<Server>> = OnceLock::new();
    SERVER.get_or_init(|| {
        let s = Server::new(Limits { greeting: None, ..Limits::default() }, None, |_| ()).unwrap();
        let disk = Memory::new();
        oxhive_blocks::bytes::Bytes::set_len(&disk, 1 << 20).unwrap();
        let disk = Arc::new(Raw::new(Arc::new(disk), true).unwrap());
        for name in ["", "n"] {
            s.add(Export::new(Setup { depth: true, ..Setup::new(name, disk.clone()) }).unwrap()).unwrap();
        }
        s
    })
}

fuzz_target!(|said: &[u8]| {
    let (mut ours, theirs) = UnixStream::pair().unwrap();
    server().attend(Socket::unix(theirs));
    ours.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    // The first flags are those of a client that knows the protocol: without them there is little to see.
    let gone = ours.write_all(&3u32.to_be_bytes()).and_then(|()| ours.write_all(said)).is_err();
    let _ = ours.shutdown(Shutdown::Write);
    let mut b = [0; 64 << 10];
    loop {
        match ours.read(&mut b) {
            Ok(0) => break,
            Ok(_) => {}
            // The clock of the fuzzer.
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => {
                assert!(gone || e.kind() == std::io::ErrorKind::ConnectionReset, "it neither answers nor leaves: {e}");
                break;
            }
        }
    }
});
