// Own
// Spec: docs/engine-specs/qmp.md
//! The open files that come beside the orders of a channel, for the order that they came with and for those after it that say their name.
use std::cell::RefCell;
use std::collections::HashMap;
use std::fs::File;
use std::io::Read;
use std::sync::{Arc, Mutex};

/// Where orders come from. What came with the last that was read is given once.
pub trait Brings: Read {
    fn files(&mut self) -> Vec<File> {
        Vec::new()
    }
}
impl Brings for &[u8] {}
/// By itself it reads bytes only.
#[cfg(unix)]
impl Brings for std::os::unix::net::UnixStream {}

/// Those of one channel that have a name. Another channel does not see them, and they are closed with it.
pub(crate) type Named = Arc<Mutex<HashMap<String, File>>>;

thread_local! {
    /// Of the order that this thread carries out.
    static NOW: RefCell<(Vec<File>, Named)> = RefCell::default();
}

/// Carries out an order with what came with it. What it does not take is closed: nobody gets it by mistake with a later one.
pub(crate) fn with<R>(came: Vec<File>, named: &Named, run: impl FnOnce() -> R) -> R {
    /// Also if it falls.
    struct Back((Vec<File>, Named));
    impl Drop for Back {
        fn drop(&mut self) {
            NOW.set(std::mem::take(&mut self.0));
        }
    }
    let _back = Back(NOW.replace((came, named.clone())));
    run()
}

/// The next one that came with this order.
pub fn next() -> Option<File> {
    NOW.with_borrow_mut(|(came, _)| (!came.is_empty()).then(|| came.remove(0)))
}
/// From now on this channel calls it so. One that had that name is closed.
pub fn name(name: &str, file: File) {
    let old = NOW.with_borrow(|(_, named)| named.lock().unwrap_or_else(|e| e.into_inner()).insert(name.into(), file));
    drop(old);
}
/// The one with that name, which it has no longer.
pub fn take(name: &str) -> Option<File> {
    NOW.with_borrow(|(_, named)| named.lock().unwrap_or_else(|e| e.into_inner()).remove(name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_order_has_its_own() {
        let at = std::env::temp_dir().join(format!("oxhive-files-{}", std::process::id()));
        let new = || File::create(&at).unwrap();
        let (one, other) = (Named::default(), Named::default());
        with(vec![new(), new()], &one, || name("a", next().unwrap()));
        // The second was of that order only.
        with(vec![], &one, || assert!(next().is_none()));
        with(vec![], &other, || assert!(take("a").is_none()));
        with(vec![], &one, || assert!(take("a").is_some() && take("a").is_none()));
        assert!(next().is_none() && take("a").is_none());
        let _ = std::fs::remove_file(at);
    }
}
