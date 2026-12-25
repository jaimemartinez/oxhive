//! Asks an NVMe drive for its health, with the kernel and nothing else installed.

use rustix::io::Result;
use rustix::ioctl::{Ioctl, IoctlOutput, Opcode, ioctl};
use std::ffi::c_void;
use std::fs::File;
use std::os::unix::fs::{FileTypeExt, OpenOptionsExt};
use std::path::Path;

/// `struct nvme_passthru_cmd` of `linux/nvme_ioctl.h`.
#[repr(C)]
#[derive(Default)]
struct Command {
    opcode: u8,
    flags: u8,
    rsvd1: u16,
    nsid: u32,
    cdw2: u32,
    cdw3: u32,
    metadata: u64,
    addr: u64,
    metadata_len: u32,
    data_len: u32,
    cdw10: u32,
    cdw11: u32,
    cdw12: u32,
    cdw13: u32,
    cdw14: u32,
    cdw15: u32,
    timeout_ms: u32,
    result: u32,
}
const _: () = assert!(size_of::<Command>() == 72);

const LEN: usize = 512;

/// The only command there is here: "Get Log Page", which reads. The fields are private, so that
/// nobody can make another one.
struct ReadHealth {
    command: Command,
    page: Box<[u8; LEN]>,
}

impl ReadHealth {
    fn new() -> Self {
        let command = Command {
            opcode: 0x02,
            nsid: u32::MAX,
            data_len: LEN as u32,
            // How many words of four bytes, less one, and which page.
            cdw10: ((LEN as u32 / 4 - 1) << 16) | 0x02,
            timeout_ms: 5000,
            ..Command::default()
        };
        Self { command, page: Box::new([0; LEN]) }
    }
}

// SAFETY: NVME_IOCTL_ADMIN_CMD takes a `struct nvme_passthru_cmd`, which `Command` is, and writes in it
// and in the `data_len` bytes of `addr`, which `page` keeps alive for as long as the call lasts.
unsafe impl Ioctl for &mut ReadHealth {
    /// 0, or the status that the drive answered.
    type Output = i32;
    const IS_MUTATING: bool = true;

    fn opcode(&self) -> Opcode {
        rustix::ioctl::opcode::read_write::<Command>(b'N', 0x41)
    }

    fn as_ptr(&mut self) -> *mut c_void {
        self.command.addr = self.page.as_mut_ptr() as u64;
        (&raw mut self.command).cast()
    }

    unsafe fn output_from_ptr(out: IoctlOutput, _: *mut c_void) -> Result<i32> {
        Ok(out)
    }
}

/// The page of a drive, such as `/dev/nvme0n1`.
pub fn read(device: &Path) -> std::result::Result<Vec<u8>, String> {
    let nofollow = rustix::fs::OFlags::NOFOLLOW.bits() as i32;
    let file = File::options().read(true).custom_flags(nofollow).open(device).map_err(|e| format!("It could not be opened: {e}"))?;
    if !file.metadata().is_ok_and(|m| m.file_type().is_block_device()) {
        return Err("It could not be opened: it is not a drive".into());
    }
    let mut ask = ReadHealth::new();
    // SAFETY: the file is an NVMe drive, whose driver knows this call; any other driver answers
    // that it does not.
    match unsafe { ioctl(&file, &mut ask) } {
        Ok(0) => Ok(ask.page.to_vec()),
        Ok(status) => Err(format!("It refused to tell its state (code {status:#x})")),
        Err(e) => Err(format!("It did not tell its state: {e}")),
    }
}
