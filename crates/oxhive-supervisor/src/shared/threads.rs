//! The threads of a service. Included with `#[path]` by the program of each one.
#![allow(dead_code)]

use std::future::Future;

/// What each thread may put on its stack. The usual 2 MiB were not enough once, and a service that goes over it ends at once, with all that it was
/// doing. It is only room: what is not used takes no memory.
pub const STACK: usize = 8 << 20;

/// The whole of a service, until it ends.
pub fn run<T>(work: impl Future<Output = T>) -> T {
    let all = tokio::runtime::Builder::new_multi_thread().enable_all().thread_stack_size(STACK).build();
    all.expect("the system gives no threads").block_on(work)
}
