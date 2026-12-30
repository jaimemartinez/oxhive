// From: gdb-xml/aarch64-core.xml
// From: gdb-xml/aarch64-fpu.xml
// From: gdb-xml/aarch64-mte.xml
// From: gdb-xml/aarch64-pauth.xml
// From: gdb-xml/arm-core.xml
// From: gdb-xml/arm-m-profile-mve.xml
// From: gdb-xml/arm-m-profile.xml
// From: gdb-xml/arm-neon.xml
// From: gdb-xml/arm-vfp-sysregs.xml
// From: gdb-xml/arm-vfp.xml
// From: gdb-xml/arm-vfp3.xml
// From: gdb-xml/avr-cpu.xml
// From: gdb-xml/cf-core.xml
// From: gdb-xml/cf-fp.xml
// From: gdb-xml/i386-32bit-linux.xml
// From: gdb-xml/i386-32bit.xml
// From: gdb-xml/i386-64bit-linux.xml
// From: gdb-xml/i386-64bit.xml
// From: gdb-xml/loongarch-base32.xml
// From: gdb-xml/loongarch-base64.xml
// From: gdb-xml/loongarch-fpu.xml
// From: gdb-xml/loongarch-lasx.xml
// From: gdb-xml/loongarch-lsx.xml
// From: gdb-xml/m68k-core.xml
// From: gdb-xml/m68k-fp.xml
// From: gdb-xml/microblaze-core.xml
// From: gdb-xml/microblaze-stack-protect.xml
// From: gdb-xml/power-altivec.xml
// From: gdb-xml/power-core.xml
// From: gdb-xml/power-fpu.xml
// From: gdb-xml/power-spe.xml
// From: gdb-xml/power-vsx.xml
// From: gdb-xml/power64-core.xml
// From: gdb-xml/riscv-32bit-cpu.xml
// From: gdb-xml/riscv-32bit-fpu.xml
// From: gdb-xml/riscv-32bit-virtual.xml
// From: gdb-xml/riscv-64bit-cpu.xml
// From: gdb-xml/riscv-64bit-fpu.xml
// From: gdb-xml/riscv-64bit-virtual.xml
// From: gdb-xml/rx-core.xml
// From: gdb-xml/s390-acr.xml
// From: gdb-xml/s390-fpr.xml
// From: gdb-xml/s390-vx.xml
// From: gdb-xml/s390x-core64.xml
// Copyright (C) 2007-2024 Free Software Foundation, Inc., and 2021 Linaro Ltd. Each file in xml/ has its own notice, whole.
//! The lists of registers, as GDB reads them. The files are of GDB and may be copied as each one says. One is changed: in loongarch-lsx.xml the register
//! after vr23 is vr24, where it said vr26 for the second time.
//! What is read here are these files and those that a part of the engine makes, and never what a stranger sends.

use std::borrow::Cow;

macro_rules! files {
    ($all:ident $folder:literal: $($name:literal)*) => {
        /// Their names and what they have.
        pub const $all: &[(&str, &str)] = &[$((concat!($name, ".xml"), include_str!(concat!($folder, $name, ".xml")))),*];
    };
}

files! { FILES "../xml/":
    "aarch64-core" "aarch64-fpu" "aarch64-mte" "aarch64-pauth"
    "arm-core" "arm-m-profile-mve" "arm-m-profile" "arm-neon" "arm-vfp-sysregs" "arm-vfp" "arm-vfp3"
    "avr-cpu" "cf-core" "cf-fp"
    "i386-32bit-linux" "i386-32bit" "i386-64bit-linux" "i386-64bit"
    "loongarch-base32" "loongarch-base64" "loongarch-fpu" "loongarch-lasx" "loongarch-lsx"
    "m68k-core" "m68k-fp" "microblaze-core" "microblaze-stack-protect"
    "power-altivec" "power-core" "power-fpu" "power-spe" "power-vsx" "power64-core"
    "riscv-32bit-cpu" "riscv-32bit-fpu" "riscv-32bit-virtual" "riscv-64bit-cpu" "riscv-64bit-fpu" "riscv-64bit-virtual"
    "rx-core" "s390-acr" "s390-fpr" "s390-vx" "s390x-core64"
}

// Written by us, with the names and in the order that programs which read them already know.
files! { OWN "../xml/own/": "s390-cr" "s390-gs" "s390-virt" }

pub fn file(name: &str) -> Option<&'static str> {
    FILES.iter().chain(OWN).find(|(n, _)| *n == name).map(|(_, text)| *text)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Register {
    pub name: String,
    pub number: usize,
    pub bytes: usize,
}

pub struct Part {
    pub name: Cow<'static, str>,
    pub text: Cow<'static, str>,
}

/// The registers of a processor, in the order that GDB counts them.
pub struct Description {
    target: String,
    parts: Vec<Part>,
    registers: Vec<Register>,
    /// How many of them are of the first part.
    main: usize,
}

impl Description {
    /// Fails if a name or a number is there twice, or if the text is not understood: it is a mistake of who wrote it.
    pub fn new(architecture: &str, parts: Vec<Part>) -> Result<Self, String> {
        let mut registers: Vec<Register> = Vec::new();
        let mut main = 0;
        for (i, part) in parts.iter().enumerate() {
            // They go in pieces, that are cut anywhere.
            if !part.text.is_ascii() || !part.name.is_ascii() {
                return Err(format!("{}: it has more than ASCII", part.name));
            }
            let mut next = registers.iter().map(|r| r.number + 1).max().unwrap_or(0);
            for tag in tags(&part.text) {
                let Some(rest) = tag.strip_prefix("reg").filter(|r| r.starts_with(char::is_whitespace)) else { continue };
                let wrong = || format!("{}: <{tag}>", part.name);
                let name = attribute(rest, "name").ok_or_else(wrong)?;
                let bits: usize = attribute(rest, "bitsize").and_then(|b| b.parse().ok()).ok_or_else(wrong)?;
                let number = attribute(rest, "regnum").map_or(Ok(next), |n| n.parse().map_err(|_| wrong()))?;
                if number > 1 << 16 || bits == 0 || bits > 1 << 14 || registers.iter().any(|r| r.name == name || r.number == number) {
                    return Err(wrong());
                }
                next = number + 1;
                registers.push(Register { name: name.into(), number, bytes: bits.div_ceil(8) });
            }
            if i == 0 {
                main = registers.len();
            }
        }
        registers[..main].sort_by_key(|r| r.number);
        let mut target = String::from("<?xml version=\"1.0\"?><!DOCTYPE target SYSTEM \"gdb-target.dtd\"><target>");
        if !architecture.is_empty() {
            target += &format!("<architecture>{architecture}</architecture>");
        }
        for p in &parts {
            target += &format!("<xi:include href=\"{}\"/>", p.name);
        }
        target += "</target>";
        Ok(Self { target, parts, registers, main })
    }

    /// From the files that are here.
    pub fn of(architecture: &str, names: &[&'static str]) -> Result<Self, String> {
        let part = |n: &&'static str| Ok(Part { name: (*n).into(), text: file(n).ok_or_else(|| format!("there is no {n}"))?.into() });
        Self::new(architecture, names.iter().map(part).collect::<Result<_, String>>()?)
    }

    pub fn text(&self, name: &str) -> Option<&str> {
        if name == "target.xml" {
            return Some(&self.target);
        }
        self.parts.iter().find(|p| p.name == name).map(|p| &*p.text)
    }

    pub fn registers(&self) -> &[Register] {
        &self.registers
    }

    pub fn main(&self) -> &[Register] {
        &self.registers[..self.main]
    }

    pub fn register(&self, number: usize) -> Option<&Register> {
        self.registers.iter().find(|r| r.number == number)
    }
}

/// What is between `<` and `>`, without the comments.
fn tags(mut text: &str) -> impl Iterator<Item = &str> {
    std::iter::from_fn(move || {
        loop {
            text = &text[text.find('<')? + 1..];
            if let Some(comment) = text.strip_prefix("!--") {
                text = &comment[comment.find("-->")? + 3..];
                continue;
            }
            let end = text.find('>')?;
            let tag = &text[..end];
            text = &text[end + 1..];
            return Some(tag.trim_end_matches('/').trim());
        }
    })
}

fn attribute<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let mut left = tag;
    loop {
        let (key, rest) = left.split_once('=')?;
        let rest = rest.trim_start();
        let quote = rest.chars().next().filter(|q| matches!(q, '"' | '\''))?;
        let (value, rest) = rest[1..].split_once(quote)?;
        if key.trim() == name {
            return Some(value);
        }
        left = rest;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_file_is_understood_and_keeps_its_notice() {
        for (name, text) in FILES {
            let d = Description::of("x", &[name]).unwrap();
            // Some of them are inside of a comment, which goes over several lines.
            let mut said = text.split("<!--");
            let shown = said.next().unwrap().matches("<reg ").count() + said.map(|s| s.split_once("-->").unwrap().1.matches("<reg ").count()).sum::<usize>();
            assert_eq!(d.registers().len(), shown, "{name}");
            assert!(!d.main().is_empty(), "{name}");
            assert!(text.contains("Copyright (C)") && text.contains("are permitted in any medium without royalty"), "{name}");
            assert_eq!(d.text(name).unwrap(), *text);
        }
    }

    #[test]
    fn those_of_s390x_have_the_numbers_that_others_know() {
        let names = ["s390x-core64.xml", "s390-acr.xml", "s390-fpr.xml", "s390-vx.xml", "s390-gs.xml", "s390-cr.xml", "s390-virt.xml"];
        let d = Description::of("s390:64-bit", &names).unwrap();
        let some = [("pswm", 0), ("fpc", 34), ("f15", 50), ("v31", 82), ("gs_reserved", 83), ("gsepla", 86), ("cr0", 87), ("cr15", 102), ("prefix", 106)];
        for (name, number) in some {
            assert_eq!(d.registers().iter().find(|r| r.name == name).map(|r| r.number), Some(number), "{name}");
        }
        assert_eq!(d.registers().len(), 107);
    }

    #[test]
    fn the_vectors_of_loongarch_are_all_there() {
        let d = Description::of("loongarch64", &["loongarch-lsx.xml"]).unwrap();
        assert!(d.registers().iter().map(|r| r.name.clone()).eq((0..32).map(|n| format!("vr{n}"))));
    }

    #[test]
    fn the_numbers_go_on_from_one_part_to_the_next() {
        let d = Description::of("i386:x86-64", &["i386-64bit.xml", "i386-64bit-linux.xml"]).unwrap();
        let names: Vec<_> = d.registers()[..17].iter().map(|r| (r.name.as_str(), r.bytes)).collect();
        assert_eq!((names[0], names[7], names[16]), (("rax", 8), ("rsp", 8), ("rip", 8)));
        for (i, r) in d.registers().iter().enumerate() {
            assert_eq!((r.number, d.register(i)), (i, Some(r)));
        }
        assert!(d.main().len() < d.registers().len());
        assert!(d.text("target.xml").unwrap().ends_with("<xi:include href=\"i386-64bit-linux.xml\"/></target>"));
        assert!(d.text("other.xml").is_none());
        assert!(Description::of("x", &["i386-64bit.xml", "i386-64bit.xml"]).is_err());
        for bad in ["<reg name='a'/>", "<reg name='a' bitsize='0'/>", "<reg name='a' bitsize='8'/><reg name='a' bitsize='8'/>", "<reg bitsize='8'/>"] {
            assert!(Description::new("", vec![Part { name: "p".into(), text: bad.into() }]).is_err(), "{bad}");
        }
    }
}
