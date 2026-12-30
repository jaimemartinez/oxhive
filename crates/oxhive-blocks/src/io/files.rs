// Own
//! Opens the disks from the name of their files, or from their options.

use super::command::Opening;
use super::disk::{Disk, Keep, access};
use super::session::Drives;
use super::temporary::over;
use crate::error::code::EPERM;
use crate::open::{Want, from_options, open};
use crate::options::{Flat, Opts};
use crate::{Error, Result};

pub struct Files;

/// All the lists as one: where two have the same option, the last one wins.
fn joined<'a>(lists: impl IntoIterator<Item = &'a str>, warn: &mut dyn FnMut(&str)) -> Result<Flat> {
    let mut all = Flat::new();
    for list in lists {
        let read = Opts::parse(list, None)?;
        read.warnings.iter().for_each(|w| warn(w));
        all.over(Flat::from(&read));
    }
    Ok(all)
}

impl Drives for Files {
    fn open(&self, how: &Opening, image_opts: bool, warn: &mut dyn FnMut(&str)) -> Result<Disk> {
        let name = how.name.as_deref();
        let mut options = joined(how.options.iter().map(|o| &**o).chain(name.filter(|_| image_opts)), warn)?;
        if (image_opts || name.is_none()) && !options.iter().any(|(key, _)| key == "driver" || key.starts_with("file")) {
            return Err(Error::invalid("Must specify either driver or file"));
        }
        // What the options say goes before `-r`.
        let read_only = options.switch("read-only")?.unwrap_or(how.read_only);
        if how.share && !read_only {
            return Err(Error::invalid("force-share=on can only be used with read-only images"));
        }
        // What is not there is said before.
        let there = image_opts || name.is_none_or(|n| n.contains(':') || std::fs::metadata(n).is_ok());
        if how.native && !how.cache.direct() && there {
            return Err(Error::invalid("aio=native was specified, but it requires cache.direct=on, which was not specified."));
        }
        let mut access = access(how);
        (access.write, access.resize) = (!read_only, !read_only);
        if how.snapshot {
            (access.write, access.resize) = (false, false);
        }
        let want = Want { format: how.format.clone(), access, backing: true, check: false, data: true, ..Want::default() };
        let node = match name.filter(|_| !image_opts) {
            Some(name) if options.is_empty() => open(name, &want)?,
            Some(name) => {
                let mut all = match Flat::of_name(name)? {
                    Some(all) => all,
                    None => {
                        let mut all = Flat::new();
                        all.set("file.filename", name);
                        all
                    }
                };
                if how.format.is_some() {
                    // What was asked for goes before what the name says.
                    all.name("driver");
                }
                all.over(options);
                from_options(all, &want)?
            }
            None => from_options(options, &want)?,
        };
        let node = if how.snapshot { over(node, !read_only)? } else { node };
        if how.copy_on_read && !node.writable() {
            return Err(Error::invalid("Can't use copy-on-read on read-only device"));
        }
        if !how.read_only && !node.writable() {
            return Err(Error::new(EPERM, "Block node is read-only"));
        }
        Ok(Disk::new(node, Keep::of(how)))
    }
}
