//! For which processor an image is, with the names that images use.

use crate::proto::{Result, refused};
use serde::{Deserialize, Serialize};

/// Those that there are, with the processor and its variant as an index of images says them.
const ALL: [(&str, &str, &str); 5] = [("linux/amd64", "amd64", ""), ("linux/386", "386", ""), ("linux/arm64", "arm64", ""), ("linux/arm/v7", "arm", "v7"), ("linux/arm/v6", "arm", "v6")];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Platform {
    pub name: &'static str,
    pub architecture: &'static str,
    /// Of the processor. Empty if there is only one.
    pub variant: &'static str,
}

/// How this node runs the images of a platform.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum How {
    /// Its processor does it by itself.
    Native,
    /// Something else understands its programs: slower.
    Translated,
}

/// What `status` says of each one.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Runs {
    pub name: String,
    pub how: How,
    /// Why not, and what has to be installed. Null if it can.
    pub missing: Option<String>,
}

pub fn parse(name: &str) -> Result<Platform> {
    let found = ALL.iter().find(|(n, ..)| *n == name).map(|(name, architecture, variant)| Platform { name, architecture, variant });
    found.ok_or_else(|| refused(format!("There is no platform called {name:.40?}. There are {}", ALL.map(|(n, ..)| n).join(", "))))
}

/// That of the node.
pub fn own() -> Platform {
    parse(match std::env::consts::ARCH {
        "aarch64" => "linux/arm64",
        _ => "linux/amd64",
    })
    .expect("it is in the list")
}

/// Those that this node can have, its own first.
pub fn here() -> Vec<Runs> {
    let native = |p: &str, missing: Option<&str>| Runs { name: p.into(), how: How::Native, missing: missing.map(Into::into) };
    let mut all = vec![native(own().name, None)];
    if cfg!(target_arch = "x86_64") {
        all.push(native("linux/386", (!runs_small()).then_some("its kernel does not run programs of 32 bits. Start the node with ia32_emulation=1, or with a kernel that has it")));
        #[cfg(target_os = "linux")]
        all.extend(ALL[2..].iter().filter_map(|(n, ..)| parse(n).ok()).map(|p| Runs { name: p.name.into(), how: How::Translated, missing: crate::translate::missing(&p) }));
    }
    if cfg!(target_arch = "aarch64") {
        let missing = (!runs_small()).then_some("its processor or its kernel does not run programs of 32 bits. Many processors for ARM do not have them any more");
        all.extend([native("linux/arm/v7", missing), native("linux/arm/v6", missing)]);
    }
    all
}

impl Runs {
    pub fn translated(&self) -> bool {
        self.how == How::Translated
    }
}

/// A whole program of 32 bits for the processor of the node, which only ends with this code.
pub fn small(code: u8) -> Vec<u8> {
    const AT: u32 = 0x0804_0000;
    const HEAD: u32 = 52 + 32;
    let (machine, flags, run) = if cfg!(target_arch = "aarch64") {
        // mov r7, #1; mov r0, #code; svc #0
        (40, 0x0500_0000, [1, 0x70, 0xa0, 0xe3, code, 0, 0xa0, 0xe3, 0, 0, 0, 0xef])
    } else {
        // mov eax, 1; mov ebx, code; int 0x80
        (3, 0, [0xb8, 1, 0, 0, 0, 0xbb, code, 0, 0, 0, 0xcd, 0x80])
    };
    let len = HEAD + run.len() as u32;
    let mut b = b"\x7fELF\x01\x01\x01\0\0\0\0\0\0\0\0\0".to_vec();
    let half = |b: &mut Vec<u8>, all: &[u16]| all.iter().for_each(|v| b.extend(v.to_le_bytes()));
    let word = |b: &mut Vec<u8>, all: &[u32]| all.iter().for_each(|v| b.extend(v.to_le_bytes()));
    // A program, for which processor, where it begins, and its only part just after this.
    half(&mut b, &[2, machine]);
    word(&mut b, &[1, AT + HEAD, 52, 0, flags]);
    half(&mut b, &[52, 32, 1, 0, 0, 0]);
    // It is read and run, all of it.
    word(&mut b, &[1, 0, AT, AT, len, len, 5, 0x1_0000]);
    b.extend(run);
    b
}

/// Whether the kernel takes such a program. It may have been built without them, or started so.
#[cfg(target_os = "linux")]
fn runs_small() -> bool {
    use std::io::Write;
    use std::os::fd::{AsRawFd, FromRawFd};
    // SAFETY: the name ends in zero, and what it returns is checked and is of nobody else.
    let fd = unsafe { libc::memfd_create(c"small".as_ptr(), 0) };
    if fd < 0 {
        return true;
    }
    // SAFETY: it was opened just now.
    let mut f = unsafe { std::fs::File::from_raw_fd(fd) };
    if f.write_all(&small(0)).is_err() {
        return true;
    }
    match std::process::Command::new(format!("/proc/self/fd/{}", f.as_raw_fd())).env_clear().status() {
        // It began. How it ended does not matter: this service may not let it do anything.
        Ok(_) => true,
        // Any other fault says nothing of the kernel.
        Err(e) => e.raw_os_error() != Some(libc::ENOEXEC),
    }
}

#[cfg(not(target_os = "linux"))]
fn runs_small() -> bool {
    true
}

/// As it is kept beside an image: nothing for that of the node, as before there was another one. Refused if this node cannot run it.
pub fn wanted(name: Option<&str>) -> Result<Option<Platform>> {
    let Some(p) = name.map(parse).transpose()?.filter(|p| *p != own()) else { return Ok(None) };
    match here().into_iter().find(|r| r.name == p.name) {
        None => Err(refused(format!("This node cannot run {}: its processor is for {}", p.name, own().name))),
        Some(Runs { missing: Some(why), .. }) => Err(refused(format!("This node cannot run {} yet: {why}", p.name))),
        Some(_) => Ok(Some(p)),
    }
}

impl Platform {
    /// Whether what an index or an image says of itself is this. A variant that is not said is accepted: the older ones do not say it.
    pub fn is(&self, said: &serde_json::Value) -> bool {
        let of = |k: &str| said[k].as_str().unwrap_or_default();
        of("os") == "linux" && of("architecture") == self.architecture && (self.variant.is_empty() || ["", self.variant].contains(&of("variant")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_the_names_of_the_list() {
        for (name, ..) in ALL {
            assert_eq!(parse(name).unwrap().name, name);
        }
        for bad in ["", "amd64", "linux", "linux/arm", "linux/arm64/v8", "windows/amd64", "LINUX/386", "linux/386 "] {
            assert!(parse(bad).unwrap_err().message.contains("linux/386"), "{bad}");
        }
    }

    #[test]
    fn that_of_the_node_is_as_if_nobody_had_said_it() {
        assert_eq!((wanted(None).unwrap(), wanted(Some(own().name)).unwrap()), (None, None));
        assert!(wanted(Some("linux/s390x")).is_err());
        assert_eq!(here()[0], Runs { name: own().name.into(), how: How::Native, missing: None });
        assert_eq!(serde_json::to_value(&here()[0]).unwrap(), json!({ "name": own().name, "how": "native", "missing": null }));
        #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
        {
            let path = std::env::temp_dir().join(format!("oxhive-small-{}", std::process::id()));
            std::fs::write(&path, small(42)).unwrap();
            std::fs::set_permissions(&path, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
            // Another test that starts a program just now has this file open for a moment, and then it is busy.
            let ended = (0..100).find_map(|_| std::process::Command::new(&path).status().inspect_err(|_| std::thread::sleep(std::time::Duration::from_millis(20))).ok());
            assert_eq!(ended.unwrap().code(), Some(42));
            std::fs::remove_file(path).unwrap();
            assert_eq!(wanted(Some("linux/386")).unwrap().unwrap().architecture, "386");
            let arm = here().into_iter().find(|r| r.name == "linux/arm64").unwrap();
            assert_eq!((arm.translated(), arm.missing.is_none()), (true, wanted(Some("linux/arm64")).is_ok()));
        }
    }

    #[test]
    fn what_an_earlier_version_wrote_is_read_and_written_the_same() {
        use crate::proto::{Ask, Origin};
        let was = json!({ "name": "nginx:latest", "digest": "sha256:0", "kind": "app", "run": { "entrypoint": [], "command": [], "env": [], "folder": "", "user": "", "stop": null, "ports": [], "volumes": [] } });
        let o: Origin = serde_json::from_value(was.clone()).unwrap();
        assert_eq!((o.platform.is_none(), serde_json::to_value(&o).unwrap()), (true, was));
        let ask = json!({ "op": "pull", "reference": "nginx", "user": "", "password": "" });
        assert_eq!(serde_json::to_value(serde_json::from_value::<Ask>(ask.clone()).unwrap()).unwrap(), ask);
    }

    #[test]
    fn an_image_says_its_processor() {
        let is = |p: &str, v| parse(p).unwrap().is(&v);
        assert!(is("linux/386", json!({ "os": "linux", "architecture": "386" })) && !is("linux/386", json!({ "os": "linux", "architecture": "amd64" })));
        assert!(is("linux/arm/v7", json!({ "os": "linux", "architecture": "arm", "variant": "v7" })) && !is("linux/arm/v6", json!({ "os": "linux", "architecture": "arm", "variant": "v7" })));
        assert!(is("linux/arm/v7", json!({ "os": "linux", "architecture": "arm" })) && is("linux/arm64", json!({ "os": "linux", "architecture": "arm64", "variant": "v8" })));
        assert!(!is("linux/amd64", json!({ "os": "windows", "architecture": "amd64" })) && !is("linux/amd64", json!({})));
    }
}
