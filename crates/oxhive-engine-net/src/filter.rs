// From: net/dump.c
//
// Release 10.0.16 of QEMU.
//
// Copyright (c) 2003-2008 Fabrice Bellard
//
// Permission is hereby granted, free of charge, to any person obtaining a copy
// of this software and associated documentation files (the "Software"), to deal
// in the Software without restriction, including without limitation the rights
// to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
// copies of the Software, and to permit persons to whom the Software is
// furnished to do so, subject to the following conditions:
//
// The above copyright notice and this permission notice shall be included in
// all copies or substantial portions of the Software.
//
// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
// IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
// FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL
// THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
// LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
// OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN
// THE SOFTWARE.
//! What sees the packets as they go by, and the one that writes them in a file.
use oxhive_engine_base::Packet;
use std::fs::File;
use std::io::{self, Write};
use std::path::Path;

/// Where a packet goes, as seen from the end where the filter is.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Way {
    /// That end sends it.
    Out,
    In,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Verdict {
    Pass,
    /// The filter has it, and it goes no further.
    Taken,
}

/// It is called with the lock of its net held: it may not wait, nor send there.
pub trait Filter: Send {
    fn see(&mut self, packet: &Packet, way: Way) -> Verdict;
}

/// Seconds and millionths since 1970: when the record began, and since then the time of the machine.
pub type Now = Box<dyn Fn() -> (u32, u32) + Send>;

/// The record of what goes by, in the format of `tcpdump`.
pub struct Dump {
    /// `None` after an error: the record ends, and the net goes on.
    file: Option<File>,
    most: u32,
    now: Now,
}

impl Dump {
    pub fn new(path: &Path, most: u32, now: Now) -> Result<Dump, String> {
        let mut file = File::create(path).map_err(|e| format!("net dump: can't open {}: {e}", path.display()))?;
        let mut head = Vec::with_capacity(24);
        head.extend(0xa1b2_c3d4u32.to_ne_bytes());
        head.extend(2u16.to_ne_bytes());
        head.extend(4u16.to_ne_bytes());
        for n in [0, 0, most, 1] {
            head.extend(n.to_ne_bytes());
        }
        file.write_all(&head).map_err(|e| format!("net dump write error: {e}"))?;
        Ok(Dump { file: Some(file), most, now })
    }
    fn write(&mut self, p: &[u8]) -> io::Result<()> {
        let Some(file) = &mut self.file else { return Ok(()) };
        let kept = &p[..p.len().min(self.most as usize)];
        let (seconds, rest) = (self.now)();
        let mut all = Vec::with_capacity(16 + kept.len());
        for n in [seconds, rest, kept.len() as u32, p.len() as u32] {
            all.extend(n.to_ne_bytes());
        }
        all.extend_from_slice(kept);
        // At once, so that what is there can always be read.
        file.write_all(&all)
    }
}

impl Filter for Dump {
    fn see(&mut self, packet: &Packet, _: Way) -> Verdict {
        if self.write(&packet.bytes).is_err() {
            eprintln!("network dump write error - stopping dump");
            self.file = None;
        }
        Verdict::Pass
    }
}
