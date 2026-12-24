//! What is behind a disk that QEMU sees.

/// How a request of the guest ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Done,
    NoSpace,
    /// The data is lost.
    Lost,
    /// This node no longer has the disk.
    Gone,
}

pub type Finish = Box<dyn FnOnce(Outcome, Vec<u8>) + Send>;

/// What QEMU has at the other end of a connection.
pub trait Served: Send + Sync {
    fn blocks(&self) -> u64;
    fn read(&self, block: u64, count: usize, finish: Finish);
    fn write(&self, block: u64, data: &[u8], finish: Finish);
    /// Leaves a range as if it had never been written.
    fn zero(&self, block: u64, count: u64, finish: Finish);
}
