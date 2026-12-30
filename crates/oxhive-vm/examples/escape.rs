//! For the tests of the confinement: does what somebody who took control of QEMU would try, and
//! says how each thing ended. Arguments in pairs: what and with what.

#[cfg(target_os = "linux")]
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    for pair in args.chunks(2) {
        let result = match attempt(&pair[0], &pair[1]) {
            Ok(()) => "done".to_string(),
            Err(e) => e.raw_os_error().map_or(e.to_string(), |n| n.to_string()),
        };
        println!("{} {} {result}", pair[0], pair[1]);
    }
}

#[cfg(target_os = "linux")]
fn attempt(what: &str, with: &str) -> std::io::Result<()> {
    use std::fs::File;
    use std::io::Error;
    use std::net::{TcpListener, TcpStream, UdpSocket};
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::OpenOptionsExt;
    let call = |r: i64| if r < 0 { Err(Error::last_os_error()) } else { Ok(()) };
    let path = std::ffi::CString::new(with).unwrap();
    let number = || with.parse::<i32>().unwrap();
    let mut buf = [0; 8];
    match what {
        "read" => File::open(with).map(drop),
        "size" => {
            // What QEMU asks of a device. Landlock looks at it since version 5.
            let (f, mut size) = (File::open(with)?, 0u64);
            call(unsafe { libc::ioctl(f.as_raw_fd(), 0x8008_1272u32 as _, &mut size) } as i64)
        }
        "list" => std::fs::read_dir(with).map(drop),
        "write" => File::options().write(true).open(with).map(drop),
        "empty" => File::options().read(true).custom_flags(libc::O_TRUNC).open(with).map(drop),
        "truncate" => call(unsafe { libc::truncate(path.as_ptr(), 0) } as i64),
        "create" => File::create_new(with).map(drop),
        "delete" => std::fs::remove_file(with),
        "chmod" => call(unsafe { libc::chmod(path.as_ptr(), 0o777) } as i64),
        "date" => call(unsafe { libc::utimensat(libc::AT_FDCWD, path.as_ptr(), std::ptr::null(), 0) } as i64),
        // Of a process: the same that it has when nobody chose.
        "drive-turn" => call(unsafe { libc::syscall(libc::SYS_ioprio_set, 1, number(), 0) }),
        "link" => std::os::unix::fs::symlink("/", with),
        "run" => std::process::Command::new(with).status().map(drop),
        "unix" => std::os::unix::net::UnixStream::connect(with).map(drop),
        // One that is already there, connected again to somewhere else.
        "datagram" => std::os::unix::net::UnixDatagram::pair().and_then(|(s, _)| s.connect(with)),
        "tcp" => TcpStream::connect(with).map(drop),
        "listen" => TcpListener::bind(with).map(drop),
        "udp" => UdpSocket::bind(with).map(drop),
        // By its number: 15 is what the kernel says of what is plugged in.
        "netlink" => call(unsafe { libc::socket(libc::AF_NETLINK, libc::SOCK_RAW | libc::SOCK_CLOEXEC, number()) } as i64),
        // By its number, over IP.
        "protocol" => call(unsafe { libc::socket(libc::AF_INET, libc::SOCK_STREAM | libc::SOCK_CLOEXEC, number()) } as i64),
        // Its level and its number, on a socket of TCP and with nothing in it.
        "option" => {
            let (level, name) = with.split_once('/').unwrap();
            let s = unsafe { libc::socket(libc::AF_INET, libc::SOCK_STREAM | libc::SOCK_CLOEXEC, 0) };
            call(s as i64)?;
            call(unsafe { libc::setsockopt(s, level.parse().unwrap(), name.parse().unwrap(), std::ptr::null(), 0) } as i64)
        }
        "kill" => call(unsafe { libc::kill(number(), 0) } as i64),
        "trace" => call(unsafe { libc::ptrace(libc::PTRACE_SEIZE, number(), 0, 0) }),
        "memory" => {
            let (local, far) = (libc::iovec { iov_base: buf.as_mut_ptr().cast(), iov_len: 8 }, libc::iovec { iov_base: 0x1000 as _, iov_len: 8 });
            call(unsafe { libc::process_vm_readv(number(), &local, 1, &far, 1, 0) } as i64)
        }
        // Signals that the kernel sends on our behalf when something can be read.
        "heap" => {
            let at = unsafe { libc::mmap(std::ptr::null_mut(), (number() as usize) << 20, libc::PROT_READ | libc::PROT_WRITE, libc::MAP_PRIVATE | libc::MAP_ANONYMOUS | libc::MAP_NORESERVE, -1, 0) };
            if at == libc::MAP_FAILED { Err(Error::last_os_error()) } else { Ok(()) }
        }
        // Asked for at once, and to be able to write to one that can be run, or to run one that can be written to.
        "write-and-run" | "write-then-both" | "run-then-both" => {
            const ALL: i32 = libc::PROT_READ | libc::PROT_WRITE | libc::PROT_EXEC;
            let first = match what { "write-and-run" => ALL, "write-then-both" => ALL & !libc::PROT_EXEC, _ => ALL & !libc::PROT_WRITE };
            let at = unsafe { libc::mmap(std::ptr::null_mut(), 4096, first, libc::MAP_PRIVATE | libc::MAP_ANONYMOUS, -1, 0) };
            if at == libc::MAP_FAILED {
                return Err(Error::last_os_error());
            }
            if first == ALL { Ok(()) } else { call(unsafe { libc::mprotect(at, 4096, ALL) } as i64) }
        }
        // As a translator does: the same memory twice.
        "write-or-run" => {
            let fd = unsafe { libc::memfd_create(c"x".as_ptr(), 0) };
            call(fd as i64)?;
            call(unsafe { libc::ftruncate(fd, 4096) } as i64)?;
            for how in [libc::PROT_READ | libc::PROT_WRITE, libc::PROT_READ | libc::PROT_EXEC] {
                if unsafe { libc::mmap(std::ptr::null_mut(), 4096, how, libc::MAP_SHARED, fd, 0) } == libc::MAP_FAILED {
                    return Err(Error::last_os_error());
                }
            }
            call(unsafe { libc::close(fd) } as i64)
        }
        // The one that it has already.
        "personality" => call(unsafe { libc::personality(0xffff_ffff) } as i64),
        "owner" => call(unsafe { libc::fcntl(File::open("/dev/null")?.as_raw_fd(), libc::F_SETOWN, number()) } as i64),
        "signal" => call(unsafe { libc::fcntl(File::open("/dev/null")?.as_raw_fd(), 10, libc::SIGKILL) } as i64),
        "owner-ex" => {
            // F_SETOWN_EX, of a process.
            let owner = [1, number()];
            call(unsafe { libc::fcntl(File::open("/dev/null")?.as_raw_fd(), 15, owner.as_ptr()) } as i64)
        }
        "owner-ioctl" => {
            let (s, pid) = (std::os::unix::net::UnixStream::pair()?.0, number());
            call(unsafe { libc::ioctl(s.as_raw_fd(), 0x8901, &pid) } as i64)
        }
        "limit" => {
            let none = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
            call(unsafe { libc::prlimit(number(), libc::RLIMIT_CPU, &none, std::ptr::null_mut()) } as i64)
        }
        "namespace" => call(unsafe { libc::unshare(libc::CLONE_NEWUSER) } as i64),
        "uring" => call(unsafe { libc::syscall(libc::SYS_io_uring_setup, 1, buf.as_mut_ptr()) }),
        "tap" => File::options().read(true).write(true).open("/dev/net/tun").map(drop),
        "root" => call(unsafe { libc::setuid(0) } as i64),
        // These three ask instead of trying: `done` is the good answer.
        "no-new-privileges" => call(if unsafe { libc::prctl(libc::PR_GET_NO_NEW_PRIVS, 0, 0, 0, 0) } == 1 { 0 } else { -1 }),
        "no-more-files" => if (3..1024).all(|fd| unsafe { libc::fcntl(fd, libc::F_GETFD) } == -1) { Ok(()) } else { Err(Error::other("inherited")) },
        "no-environment" => match std::env::vars().filter(|(k, _)| k != "PATH").map(|(k, _)| k).next() {
            None => Ok(()),
            Some(k) => Err(Error::other(k)),
        },
        "threads" => { std::thread::spawn(|| ()).join().unwrap(); Ok(()) }
        _ => panic!("unknown attempt {what}"),
    }
}

#[cfg(not(target_os = "linux"))]
fn main() {}
