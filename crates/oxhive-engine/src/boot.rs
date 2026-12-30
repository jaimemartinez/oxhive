// Spec: docs/engine-specs/command-line.md
// From: system/bootdevice.c
// From: hw/i386/pc.c
// From: hw/nvram/fw_cfg.c
//
// Copyright (c) 2014 HUAWEI TECHNOLOGIES CO., LTD.
// Copyright (c) 2003-2004 Fabrice Bellard
// Copyright (c) 2008 Gleb Natapov
//
// Permission is hereby granted, free of charge, to any person obtaining a copy
// of this software and associated documentation files (the "Software"), to deal
// in the Software without restriction, including without limitation the rights
// to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
// copies of the Software, and to permit persons to whom the Software is
// furnished to do so, subject to the following conditions:
//
// The above copyright notice and this permission notice shall be included in
// all copies or substantial portions of the Software.
//
// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
// IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
// FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL
// THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
// LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
// OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN
// THE SOFTWARE.
//! From where a machine starts (`-boot`), as its firmware is told: two places of the memory of the clock, and files of fw_cfg.
use crate::line::Values;
use crate::told::tell;
use oxhive_engine_base::{Door, Space};
use oxhive_engine_boards::board::Turns;
use oxhive_engine_boot::fw_cfg::{Item, Setup, key};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};

/// What a PC tries if nobody says it: the disk, the disc and the floppy.
const OWN: &str = "cad";

#[derive(Clone, Default)]
pub struct Boot {
    order: Option<String>,
    once: Option<String>,
    menu: bool,
    files: Vec<(&'static str, Vec<u8>)>,
    /// The firmware does not look at whether a floppy can start.
    pub any_floppy: bool,
    /// It is not the first time any more.
    began: Arc<AtomicBool>,
}

/// Each letter is a kind of drive, and is there once.
fn look(order: &str) -> Result<(), String> {
    for (n, c) in order.char_indices() {
        if !('a'..='p').contains(&c) {
            return Err(format!("Invalid boot device '{c}'"));
        }
        if order[..n].contains(c) {
            return Err(format!("Boot device '{c}' was given twice"));
        }
    }
    Ok(())
}
/// The first three, as the firmware of a PC reads them.
fn three(order: &str) -> Result<[u8; 3], String> {
    let mut out = [0; 3];
    if order.len() > out.len() {
        return Err("Too many boot devices for PC".into());
    }
    for (to, c) in out.iter_mut().zip(order.chars()) {
        *to = match c {
            'a' | 'b' => 1,
            'c' => 2,
            'd' => 3,
            'n' => 4,
            _ => return Err(format!("Invalid boot device for PC: '{c}'")),
        };
    }
    Ok(out)
}
/// Its name for the firmware, if it can show it.
fn picture(bytes: &[u8]) -> Option<&'static str> {
    match (bytes.len() >= 30).then(|| (bytes[0], bytes[1]))? {
        (0xff, 0xd8) => Some("bootsplash.jpg"),
        (b'B', b'M') if bytes[28..30] == [24, 0] => Some("bootsplash.bmp"),
        _ => None,
    }
}
/// The firmware has no use for a bigger one.
const PICTURE: u64 = 64 << 20;

fn splash(path: &str) -> Result<(&'static str, Vec<u8>), String> {
    let bad = |e: std::io::Error| format!("failed to read splash file '{path}': {}", crate::chars::plain(&e));
    // A pipe would keep the machine waiting.
    if !std::fs::metadata(path).map_err(bad)?.is_file() {
        return Err(format!("failed to read splash file '{path}': it is not a file"));
    }
    let mut bytes = Vec::new();
    std::io::Read::read_to_end(&mut std::io::Read::take(std::fs::File::open(path).map_err(bad)?, PICTURE + 1), &mut bytes).map_err(bad)?;
    if bytes.len() as u64 > PICTURE {
        return Err(format!("splash file '{path}' is too big"));
    }
    let name = picture(&bytes).ok_or_else(|| format!("splash file '{path}' format not recognized; must be JPEG or 24 bit BMP"))?;
    Ok((name, bytes))
}

impl Boot {
    pub fn read(&mut self, v: &Values) -> Result<(), String> {
        v.of_group("boot-opts")?;
        let number = |key: &str, least: i64, why: &str| -> Result<Option<i64>, String> {
            let Some(t) = v.get(key) else { return Ok(None) };
            let n: i64 = t.parse().map_err(|_| format!("Parameter '{key}' expects a number"))?;
            if (least..=0xffff).contains(&n) { Ok(Some(n)) } else { Err(why.into()) }
        };
        for (key, to) in [("order", &mut self.order), ("once", &mut self.once)] {
            if let Some(order) = v.get(key) {
                look(order)?;
                *to = Some(order.into());
            }
        }
        self.menu = v.yes("menu")?.unwrap_or(self.menu);
        // Without places given to the drives, nothing is left out of the order.
        v.yes("strict")?;
        if let Some(n) = number("splash-time", 0, "splash-time is invalid,it should be a value between 0 and 65535")? {
            self.files.push(("etc/boot-menu-wait", (n as u16).to_le_bytes().into()));
        }
        if let Some(n) = number("reboot-timeout", -1, "reboot timeout is invalid,it should be a value between -1 and 65535")? {
            self.files.push(("etc/boot-fail-wait", (n as i32).to_le_bytes().into()));
        }
        if let Some(path) = v.get("splash") {
            match splash(path) {
                Ok(one) => self.files.push(one),
                // The machine starts without it.
                Err(e) => tell!("{e}"),
            }
        }
        Ok(())
    }

    /// For the boards that are not PCs. The files go with the others.
    pub fn turns(&self) -> Turns {
        Turns { order: self.order.clone(), once: self.once.clone(), menu: self.menu, began: self.began.clone() }
    }
    pub fn files(&self) -> impl Iterator<Item = (String, Item)> {
        self.files.iter().map(|(name, bytes)| (name.to_string(), Item::bytes(bytes.clone())))
    }
    /// The same as `again` for the boards that are not PCs, that look at it by themselves.
    pub fn over(&self) {
        self.began.store(true, SeqCst);
    }
    /// What goes by fw_cfg.
    pub fn tell(&self, to: &mut Setup) {
        to.number(key::BOOT_MENU, u16::from(self.menu).to_le_bytes());
        for (name, bytes) in &self.files {
            to.files.insert((*name).into(), Item::bytes(bytes.clone()));
        }
    }

    fn own(&self) -> &str {
        self.order.as_deref().unwrap_or(OWN)
    }
    fn write(&self, order: &str, door: &mut Door) -> Result<(), String> {
        let [a, b, c] = three(order)?;
        for (at, byte) in [(0x3d, b << 4 | a), (0x38, c << 4 | u8::from(self.any_floppy))] {
            door.write(Space::PORTS, 0x70, &[at]);
            door.write(Space::PORTS, 0x71, &[byte]);
        }
        door.write(Space::PORTS, 0x70, &[0]);
        Ok(())
    }
    /// Before the machine is there for the first time.
    pub fn first(&self, door: &mut Door) -> Result<(), String> {
        three(self.own())?;
        self.write(self.once.as_deref().unwrap_or(self.own()), door)
    }
    /// When it starts again: what was for once is over.
    pub fn again(&self, door: &mut Door) {
        if self.once.is_some() && !self.began.swap(true, SeqCst) {
            // It was looked at before the first time.
            let _ = self.write(self.own(), door);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(text: &str) -> Result<Boot, String> {
        let mut b = Boot::default();
        b.read(&Values::of(text, Some("order"))).map(|()| b)
    }

    #[test]
    fn what_is_said_is_looked_at() {
        for (text, wanted) in [
            ("order=x", "Invalid boot device 'x'"),
            ("cdc", "Boot device 'c' was given twice"),
            ("once=é", "Invalid boot device 'é'"),
            ("splash-time=65536", "splash-time is invalid,it should be a value between 0 and 65535"),
            ("reboot-timeout=-2", "reboot timeout is invalid,it should be a value between -1 and 65535"),
            ("menu=x", "Parameter 'menu' expects 'on' or 'off'"),
            ("nothing=1", "Invalid parameter 'nothing'"),
        ] {
            assert_eq!(read(text).err(), Some(wanted.to_string()), "{text}");
        }
        assert!(splash("/nowhere").unwrap_err().contains("failed to read splash file") && splash("/").is_err() && read("splash=/nowhere").is_ok());
        assert_eq!((three("ndc"), three("a"), three("")), (Ok([4, 3, 2]), Ok([1, 0, 0]), Ok([0; 3])));
        assert!(three("cdna").is_err() && three("p").is_err());
    }

    #[test]
    fn the_firmware_is_told() {
        let b = read("menu=on,splash-time=20000,reboot-timeout=-1").unwrap();
        let mut s = Setup::default();
        b.tell(&mut s);
        let bytes = |i: &Item| {
            let Item::Fixed(f) = i else { panic!() };
            let mut out = vec![0; f.len().unwrap() as usize];
            f.read(0, &mut out).unwrap();
            out
        };
        assert_eq!((bytes(&s.items[&key::BOOT_MENU]), bytes(&s.files["etc/boot-menu-wait"]), bytes(&s.files["etc/boot-fail-wait"])), (vec![1, 0], vec![0x20, 0x4e], vec![0xff; 4]));
        let mut bmp = vec![0; 40];
        bmp[..2].copy_from_slice(b"BM");
        assert_eq!(picture(&bmp), None);
        bmp[28] = 24;
        assert_eq!((picture(&bmp), picture(&bmp[..29]), picture(&[0xff, 0xd8]), picture(&[])), (Some("bootsplash.bmp"), None, None, None));
    }
}
