// From: net/tap.c
//
// Release 10.0.16 of QEMU.
//
// Copyright (c) 2003-2008 Fabrice Bellard
// Copyright (c) 2009 Red Hat, Inc.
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
//! The programs of a person that prepare a tap: the scripts that put it in its bridge and take it out, and the helper that opens one for whoever may not.
use rustix::io::{Errno, IoSliceMut};
use rustix::net::{AddressFamily, RecvAncillaryBuffer, RecvAncillaryMessage, RecvFlags, SocketFlags, SocketType, recvmsg, socketpair};
use std::mem::MaybeUninit;
use std::os::fd::OwnedFd;
use std::process::{Command, ExitStatus, Stdio};

/// Runs `path` with the name of the tap as its only word, and waits for it.
pub fn run(path: &str, tap: &str) -> Result<(), String> {
    match Command::new(path).arg(tap).stdin(Stdio::null()).status() {
        Err(e) => Err(format!("could not launch network script {path}: {e}")),
        Ok(s) if s.success() => Ok(()),
        Ok(s) => Err(format!("network script {path} failed: {s}")),
    }
}

/// The tap that `helper` opens in the bridge `bridge`. With a blank it is an order for the shell; without, a program. The way back is its standard input, so that nothing else of ours has to stay open in it.
pub fn help(helper: &str, bridge: &str) -> Result<OwnedFd, String> {
    let (ours, its) = socketpair(AddressFamily::UNIX, SocketType::STREAM, SocketFlags::CLOEXEC, None).map_err(|e| format!("socketpair() failed: {e}"))?;
    let mut child = {
        let mut c = if helper.contains([' ', '\t']) {
            let mut c = Command::new("/bin/sh");
            // The name of the bridge is a word of its own, and never something that the shell does.
            if helper.contains("--br=") {
                c.arg("-c").arg(format!("{helper} --use-vnet --fd=0"));
            } else {
                c.arg("-c").arg(format!("{helper} --use-vnet --fd=0 \"$1\"")).arg("sh").arg(format!("--br={bridge}"));
            }
            c
        } else {
            let mut c = Command::new(helper);
            c.args(["--use-vnet", "--fd=0"]).arg(format!("--br={bridge}"));
            c
        };
        // Our copy of its end goes with the order, so the wait ends if the helper does.
        c.stdin(Stdio::from(its)).spawn().map_err(|e| format!("Can't run bridge helper {helper}: {e}"))?
    };
    let got = receive(&ours);
    drop(ours);
    let ended = child.wait();
    let got = got.map_err(|e| format!("failed to recv file descriptor: {e}"))?;
    match (got, ended.as_ref().is_ok_and(ExitStatus::success)) {
        (Some(fd), true) => Ok(fd),
        (None, true) => Err("failed to recv file descriptor: the bridge helper sent none".into()),
        (_, false) => Err("bridge helper failed".into()),
    }
}

fn receive(from: &OwnedFd) -> Result<Option<OwnedFd>, Errno> {
    let mut space = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(1))];
    let mut with = RecvAncillaryBuffer::new(&mut space);
    let mut byte = [0];
    rustix::io::retry_on_intr(|| recvmsg(from, &mut [IoSliceMut::new(&mut byte)], &mut with, RecvFlags::CMSG_CLOEXEC))?;
    Ok(with.drain().find_map(|m| if let RecvAncillaryMessage::ScmRights(mut all) = m { all.next() } else { None }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_a_program_of_a_person_answers() {
        let at = std::env::temp_dir().join(format!("oxhive-net-script-{}", std::process::id()));
        assert_eq!(run("/bin/true", "tap0"), Ok(()));
        assert!(run("/bin/false", "tap0").unwrap_err().starts_with("network script /bin/false failed"));
        assert!(run("/nowhere", "tap0").unwrap_err().starts_with("could not launch network script /nowhere"));
        for (helper, wanted) in [("/bin/true", "the bridge helper sent none"), ("/bin/false", "bridge helper failed"), ("/nowhere", "Can't run"), ("exit 3 #", "bridge helper failed")] {
            let said = help(helper, "br0").unwrap_err();
            assert!(said.contains(wanted), "{helper}: {said}");
        }
        // The bridge comes as a word, whatever it has in it.
        let order = format!("printf '%s' >{} \"$1\"; true ", at.display());
        assert!(help(&order, "a b;$(c)").unwrap_err().contains("sent none"));
        assert_eq!(std::fs::read_to_string(&at).unwrap(), "--br=a b;$(c)");
        std::fs::remove_file(&at).unwrap();
    }
}
