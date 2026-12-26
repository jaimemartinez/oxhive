//! A socket that sees what goes by one card, and no other.

use crate::proto::{Card, Fault, Result, Service};
use rustix::net::addr::{SocketAddrArg, SocketAddrLen, SocketAddrOpaque};
use rustix::net::{AddressFamily, Protocol, SocketFlags, SocketType, bind, socket_with, sockopt};
use std::fs::File;
use std::os::fd::AsRawFd;
use std::path::Path;
use std::time::Duration;

const SYS: &str = "/sys/class/net";
/// All of them, in the order of the network.
const EVERY: u16 = 3u16.to_be();

#[repr(C)]
struct LinkLayer {
    family: u16,
    protocol: u16,
    index: i32,
    kind: u16,
    packet: u8,
    len: u8,
    address: [u8; 8],
}

/// SAFETY: it is a `sockaddr_ll` of the kernel, whole and alive during the call.
unsafe impl SocketAddrArg for LinkLayer {
    unsafe fn with_sockaddr<R>(&self, f: impl FnOnce(*const SocketAddrOpaque, SocketAddrLen) -> R) -> R {
        f(std::ptr::from_ref(self).cast(), size_of::<Self>() as SocketAddrLen)
    }
}

type Step = libc::sock_filter;

/// What the kernel leaves out before copying it, or whoever asks about one connection would slow all the others of the
/// machine. It is always one of these three with the number of a port in it, and `frame::read` decides again afterwards.
fn only(service: Service) -> Vec<Step> {
    const fn at(code: u32, k: u32) -> Step {
        Step { code: code as u16, jt: 0, jf: 0, k }
    }
    const fn when(code: u32, k: u32, jt: u8, jf: u8) -> Step {
        Step { code: code as u16, jt, jf, k }
    }
    use libc::{BPF_ABS, BPF_B, BPF_H, BPF_IND, BPF_JEQ, BPF_JMP, BPF_JSET, BPF_K, BPF_LD, BPF_LDX, BPF_MSH, BPF_RET};
    const HALF: u32 = BPF_LD | BPF_H | BPF_ABS;
    const EQ: u32 = BPF_JMP | BPF_JEQ | BPF_K;
    const HAS: u32 = BPF_JMP | BPF_JSET | BPF_K;
    // After the header of IPv4, whatever its size.
    let (byte, half) = (|k: u32| at(BPF_LD | BPF_B | BPF_IND, 14 + k), |k: u32| at(BPF_LD | BPF_H | BPF_IND, 14 + k));
    // Each one begins with the protocol and is followed by the step that says no and the one that says yes.
    let own = match service {
        // From or to that port, with SYN or RST.
        Service::Tcp(p) => vec![when(EQ, 6, 0, 6), byte(13), when(HAS, 6, 0, 4), half(0), when(EQ, p.into(), 3, 0), half(2), when(EQ, p.into(), 1, 0)],
        // It is refused by ICMP, of which there is little.
        Service::Udp(p) => vec![when(EQ, 1, 6, 0), when(EQ, 17, 0, 4), half(0), when(EQ, p.into(), 3, 0), half(2), when(EQ, p.into(), 1, 0)],
        // Asked, or answered.
        Service::Icmp => vec![when(EQ, 1, 0, 3), byte(0), when(EQ, 8, 2, 0), when(EQ, 0, 1, 0)],
    };
    let n = own.len() as u8;
    let mut f = vec![
        at(HALF, 12), when(EQ, 0x0806, n + 6, 0), when(EQ, 0x0800, 0, n + 4),
        // Only the first part of one that was divided has ports.
        at(HALF, 20), when(HAS, 0x1fff, n + 2, 0),
        at(BPF_LDX | BPF_B | BPF_MSH, 14), at(BPF_LD | BPF_B | BPF_ABS, 23),
    ];
    f.extend(own);
    f.extend([at(BPF_RET | BPF_K, 0), at(BPF_RET | BPF_K, 0xffff)]);
    f
}

/// The switch of a card, which has to be one of ours: whoever asks only says a name.
pub fn switch(card: &Card) -> Result<String> {
    let up = std::fs::read_link(Path::new(SYS).join(card.name()).join("brport/bridge")).ok();
    let name = up.as_deref().and_then(Path::file_name).and_then(|n| n.to_str()).filter(|n| n.starts_with("oxb-"));
    let plain = |n: &&str| n.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b));
    name.filter(plain).map(String::from).ok_or_else(|| Fault::Refused("the card of the machine is not connected to a network of Oxhive now: is the machine on?".into()))
}

/// Without a service, all of it.
pub fn open(card: &Card, wait: Duration, service: Option<Service>) -> Result<File> {
    switch(card)?;
    let fail = |e: std::io::Error| Fault::Failed(format!("what goes by the card cannot be seen: {e}"));
    let index = std::fs::read_to_string(Path::new(SYS).join(card.name()).join("ifindex")).map_err(fail)?;
    let index = index.trim().parse().map_err(|_| Fault::Failed("the card has no number".into()))?;
    // Without a protocol it sees nothing until it is tied to the card.
    let fd = socket_with(AddressFamily::PACKET, SocketType::RAW, SocketFlags::CLOEXEC, None::<Protocol>).map_err(|e| fail(e.into()))?;
    sockopt::set_socket_timeout(&fd, sockopt::Timeout::Recv, Some(wait)).map_err(|e| fail(e.into()))?;
    // Enough for a burst while the disk writes.
    let _ = sockopt::set_socket_recv_buffer_size(&fd, 4 << 20);
    if let Some(f) = service.map(only) {
        let program = libc::sock_fprog { len: f.len() as u16, filter: f.as_ptr().cast_mut() };
        // SAFETY: the kernel copies the steps, which outlive the call, and checks them.
        let r = unsafe { libc::setsockopt(fd.as_raw_fd(), libc::SOL_SOCKET, libc::SO_ATTACH_FILTER, (&raw const program).cast(), size_of_val(&program) as libc::socklen_t) };
        if r != 0 {
            return Err(fail(std::io::Error::last_os_error()));
        }
    }
    let to = LinkLayer { family: AddressFamily::PACKET.as_raw(), protocol: EVERY, index, kind: 0, packet: 0, len: 0, address: [0; 8] };
    bind(&fd, &to).map_err(|e| fail(e.into()))?;
    Ok(File::from(fd))
}

/// Whether nothing came in the time that was given.
pub fn quiet(e: &std::io::Error) -> bool {
    matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut | std::io::ErrorKind::Interrupted)
}

