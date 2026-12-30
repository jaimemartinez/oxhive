// Own
//! The layer of `-s`: what is written goes to a file that has no name any more, so it goes with the program however it ends.

use crate::file::{Access, Cache, FileBytes};
use crate::node::Node;
use crate::open::{Want, open};
use crate::qcow2::create::{Options, create};
use crate::{Error, Result};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

/// A new file that only this user can open. Nobody can have put another in its place: it fails if the name is taken, also by a link.
fn new_file(folder: &Path) -> Result<PathBuf> {
    let mut last = None;
    for n in 0..100u32 {
        let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |t| t.as_nanos());
        let path = folder.join(format!("oxhive-layer-{}-{now:x}-{n}", std::process::id()));
        let mut options = std::fs::OpenOptions::new();
        options.read(true).write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        match options.open(&path) {
            Ok(_) => return Ok(path),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => last = Some(e),
            Err(e) => return Err(e.into()),
        }
    }
    Err(last.map_or(Error::code(crate::error::code::EIO), Into::into))
}

/// An empty layer over `base`, which is not written.
pub fn over(base: Arc<dyn Node>, write: bool) -> Result<Arc<dyn Node>> {
    let folder = std::env::var_os("TMPDIR").map_or_else(|| PathBuf::from("/var/tmp"), PathBuf::from);
    let failed = |e: Error| e.at("Could not make a temporary layer");
    let path = new_file(&folder).map_err(failed)?;
    let made = path.to_str().ok_or(Error::invalid("The folder of temporary files is not in UTF-8")).and_then(|name| {
        // It never has to outlive the program.
        let access = Access { write: true, resize: true, cache: Cache::Unsafe, unmap: true, ..Access::default() };
        create(Arc::new(FileBytes::open(name, access)?), None, &Options { size: base.len(), ..Options::default() })?;
        open(name, &Want { format: Some("qcow2".into()), access: Access { write, ..access }, backing: false, check: false, data: true, ..Want::default() })
    });
    let removed = std::fs::remove_file(&path);
    let layer = made.map_err(failed)?;
    removed?;
    layer.set_behind(Some(base))?;
    Ok(layer)
}
