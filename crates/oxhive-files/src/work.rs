//! The reader itself: it answers one question and ends.

use crate::disk::{Area, Cached};
use crate::fs::{Fs, Kind};
use crate::parts::{Volume, volumes};
use crate::wire::{MOST, Request, What};
use crate::zip;
use anyhow::{Context, Result, bail, ensure};
use serde_json::json;
use std::cell::RefCell;
use std::io::{Read, Write};
use std::rc::Rc;

/// More names than this are not useful on a page; there is a filter for that.
const NAMES: usize = 5000;

pub fn frame(out: &mut dyn Write, kind: u8, body: &[u8]) -> Result<()> {
    let mut head = [kind, 0, 0, 0, 0];
    head[1..].copy_from_slice(&(body.len() as u32).to_le_bytes());
    out.write_all(&head)?;
    Ok(out.write_all(body)?)
}

/// Answers through `output`, with whatever it needs of the disks coming through `input`.
pub fn answer(request: &str, input: impl Read + 'static, output: impl Write + 'static) -> Result<()> {
    let out = Rc::new(RefCell::new(output));
    let result = run(request, Rc::new(RefCell::new(input)), out.clone());
    let mut out = out.borrow_mut();
    match result {
        Ok(()) => frame(&mut *out, b'Z', &[])?,
        Err(e) => frame(&mut *out, b'E', format!("{e:#}").as_bytes())?,
    }
    Ok(out.flush()?)
}

fn run<R: Read + 'static, W: Write + 'static>(request: &str, input: Rc<RefCell<R>>, out: Rc<RefCell<W>>) -> Result<()> {
    let r: Request = serde_json::from_str(request).context("the request is not valid")?;
    ensure!(r.disks.len() <= 64, "too many disks");
    let disks: Vec<Area> = r.disks.iter().enumerate().map(|(n, len)| {
        let (input, out) = (input.clone(), out.clone());
        Cached::area(*len, Box::new(move |mut at, buf| {
            for part in buf.chunks_mut(MOST) {
                let ask = [&(n as u32).to_le_bytes()[..], &at.to_le_bytes(), &(part.len() as u32).to_le_bytes()].concat();
                let mut o = out.borrow_mut();
                frame(&mut *o, b'R', &ask)?;
                o.flush()?;
                let mut i = input.borrow_mut();
                let mut ok = [0];
                i.read_exact(&mut ok)?;
                if ok[0] != 0 {
                    let mut len = [0; 4];
                    i.read_exact(&mut len)?;
                    let mut why = vec![];
                    i.by_ref().take(u32::from_le_bytes(len).into()).read_to_end(&mut why)?;
                    bail!("{}", String::from_utf8_lossy(&why));
                }
                i.read_exact(part)?;
                at += part.len() as u64;
            }
            Ok(())
        }))
    }).collect();
    let all = volumes(&disks);
    let send = |kind: u8, b: &[u8]| frame(&mut *out.borrow_mut(), kind, b);
    let json = |v: serde_json::Value| send(b'J', v.to_string().as_bytes());
    match r.what {
        What::Volumes => {
            let of = |v: &Volume| json!({ "place": v.place, "size": v.size, "kind": v.kind, "label": v.label, "problem": v.problem, "notes": v.fs.as_ref().map(|f| f.notes()).unwrap_or_default() });
            json(json!(all.iter().map(of).collect::<Vec<_>>()))
        }
        What::List { volume, node, find } => {
            let fs = pick(&all, volume)?;
            let find = find.map(|f| f.to_lowercase()).filter(|f| !f.is_empty());
            let (mut names, mut total) = (vec![], 0u64);
            fs.list(node.unwrap_or_else(|| fs.root()), &mut |n| {
                total += 1;
                ensure!(total <= 5_000_000, "the folder has too many files");
                if find.as_ref().is_none_or(|f| n.name.to_lowercase().contains(f)) {
                    names.push(n);
                }
                Ok(())
            })?;
            let found = names.len();
            names.sort_by_cached_key(|n| (n.name.to_lowercase(), n.name.clone()));
            names.truncate(NAMES);
            let mut items = vec![];
            for n in names {
                // One that is damaged does not hide the others.
                items.push(match fs.stat(n.node) {
                    Ok(s) => {
                        let target = (s.kind == Kind::Link).then(|| fs.target(n.node).ok()).flatten();
                        json!({ "name": n.name, "node": n.node.to_string(), "kind": s.kind, "size": s.size, "modified": s.modified, "mode": s.mode, "refused": s.refused, "target": target })
                    }
                    Err(e) => json!({ "name": n.name, "node": n.node.to_string(), "kind": "other", "size": 0, "modified": 0, "refused": format!("{e:#}") }),
                });
            }
            json(json!({ "items": items, "found": found, "total": total }))
        }
        What::Survey => {
            let one = |v: &Volume| {
                let found = v.fs.as_ref().map(|f| crate::survey::Survey::of(&**f));
                let why = match &found {
                    Some(Err(e)) => Some(format!("{e:#}")),
                    Some(Ok(_)) => None,
                    None => Some(v.problem.clone().unwrap_or_default()),
                };
                json!({ "place": v.place, "kind": v.kind, "size": v.size, "found": found.and_then(Result::ok), "problem": why })
            };
            json(json!(all.iter().map(one).collect::<Vec<_>>()))
        }
        What::File { volume, node } => {
            let fs = pick(&all, volume)?;
            let s = fs.stat(node)?;
            ensure!(s.kind == Kind::File, "it is not a file");
            if let Some(why) = s.refused {
                bail!("{why}");
            }
            json(json!({ "size": s.size }))?;
            let mut sent = 0;
            fs.read(node, &mut |p| {
                sent += p.len() as u64;
                p.chunks(MOST).try_for_each(|p| send(b'D', p))
            })?;
            ensure!(sent == s.size, "the file is cut short");
            Ok(())
        }
        What::Zip { volume, node, only } => {
            let fs = pick(&all, volume)?;
            let node = node.unwrap_or_else(|| fs.root());
            ensure!(fs.stat(node)?.kind == Kind::Folder, "it is not a folder");
            json(json!({}))?;
            zip::folder(fs, node, &only, &mut |p| send(b'D', p))
        }
    }
}

fn pick(all: &[Volume], n: usize) -> Result<&dyn Fs> {
    let v = all.get(n).context("that volume does not exist")?;
    match &v.fs {
        Some(fs) => Ok(&**fs),
        None => bail!("{}", v.problem.as_deref().unwrap_or("it cannot be read")),
    }
}
