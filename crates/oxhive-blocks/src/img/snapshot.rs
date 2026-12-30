// From: qemu-img.c
// Copyright (c) 2003-2008 Fabrice Bellard
//! `snapshot`: the moments of a disk that its image keeps.

use super::getopt::{Id, Long, Options};
use super::info::{SNAPSHOT_HEAD, snapshot_line};
use super::{HELP, IMAGE_OPTS, OBJECT, Run, SHARE, Tool};
use crate::error::code::ENOTSUP;
use crate::error::strerror;
use crate::open::Want;

pub fn run(tool: &mut Tool, words: Vec<String>) -> Run {
    const LONGS: &[Long] = &[HELP, OBJECT, IMAGE_OPTS, SHARE];
    let mut want = Want { backing: true, data: true, ..Want::default() };
    let (mut order, mut by_options) = (None, false);
    let mut options = Options::new(words, "la:c:d:hqU", LONGS);
    while let Some((id, value)) = tool.option(&mut options)? {
        match id {
            Id::Letter(c @ ('l' | 'a' | 'c' | 'd')) => {
                if order.is_some() {
                    return tool.usage("Cannot mix '-l', '-a', '-c', '-d'");
                }
                order = Some((c, value));
            }
            Id::Letter('q') => {}
            Id::Letter('U') => want.access.share = true,
            Id::Name("object") => tool.object(&value, 1)?,
            _ => by_options = true,
        }
    }
    let name = tool.one_name(options)?;
    want.access.write = !matches!(order, Some(('l', _)));
    let node = tool.open(by_options, &name, &want)?.node;
    let Some((order, snapshot)) = order else { return Ok(()) };
    let image = node.qcow2();
    let done = match order {
        'l' => {
            let all = image.map(|i| i.snapshots()).unwrap_or_default();
            if !all.is_empty() {
                tool.say(format_args!("Snapshot list:\n{SNAPSHOT_HEAD}\n"));
                all.iter().for_each(|s| tool.say(format_args!("{}\n", snapshot_line(s))));
            }
            return Ok(());
        }
        'c' => {
            let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
            // The name has room for 255 bytes, and is cut there.
            let mut end = snapshot.len().min(255);
            while !snapshot.is_char_boundary(end) {
                end -= 1;
            }
            let nanoseconds = now.subsec_micros() * 1000;
            let done = image.ok_or(crate::Error::code(ENOTSUP)).and_then(|i| i.snapshot_create(&snapshot[..end], now.as_secs() as u32, nanoseconds));
            done.map_err(|e| tool.error(format_args!("Could not create snapshot '{snapshot}': {}", strerror(e.code))))
        }
        'a' => {
            let done = image.ok_or(crate::Error::code(ENOTSUP)).and_then(|i| i.snapshot_apply(&snapshot));
            done.map_err(|e| tool.fault(format_args!("Could not apply snapshot '{snapshot}': "), &e))
        }
        _ => {
            let all = image.map(|i| i.snapshots()).unwrap_or_default();
            match (image, all.iter().find(|s| s.name == snapshot || s.id == snapshot)) {
                (Some(image), Some(s)) => image
                    .snapshot_delete(&s.id, &s.name)
                    .map_err(|e| tool.fault(format_args!("Could not delete snapshot '{snapshot}': "), &e)),
                _ => {
                    tool.error(format_args!("Could not delete snapshot '{snapshot}': snapshot not found"));
                    Err(())
                }
            }
        }
    };
    let closed = node.close().map_err(|e| tool.error(format_args!("Error while closing the image: {}", strerror(e.code))));
    done.and(closed).map_err(|()| 1)
}
