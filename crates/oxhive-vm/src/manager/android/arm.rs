//! Applications that only have code for ARM, in an Android for x86_64: Digitalis, a free translator over the one of Android
//! itself, is put in the system before its first start. Experimental, and only for whoever asks for it.
//!
//! The volume of the system is opened with `debugfs`, that needs no mounting and no privileges. The image is always the same,
//! with its sum checked, so where that volume begins is known.

use super::image::Image;
use super::*;
use crate::confine::{Program, Reach};
use std::fmt::Write;

/// Apache-2.0. Its source, and how it is made from it, is in the same place.
pub const TRANSLATOR: Ours = Ours {
    name: "digitalis-android17-20261123.tar.gz",
    url: "https://github.com/DigitalisX64/digitalis_prebuilts/releases/download/android17-2026-11-23-5d66dd11/digitalis-prebuilts-android17-2026-11-23-5d66dd11.tar.gz",
    sum: "682125b347789f65559669d3cfccb6ce84b59900c9923b89d3c092a19b8e7725",
    inside: "",
};
/// Of the volume `system`, inside of the partition that has all of them.
const SYSTEM: u64 = 1_462_272 * 512;
const PROPERTIES: &str = "/system/build.prop";
const OLD: &str = "\nro.dalvik.vm.native.bridge=0\n";
const NEW: &str = "\nro.dalvik.vm.native.bridge=libberberis_arm64.so\nro.dalvik.vm.isa.arm64=x86_64\nro.enable.native.bridge.exec=1\n\
    ro.product.product.cpu.abilist=x86_64,arm64-v8a\nro.product.product.cpu.abilist64=x86_64,arm64-v8a\n";
/// The files with these names are ours, and the orders name them as they are seen from their folder.
const RAW: &str = "system.raw";
const TREE: &str = "translator";
const TEXT: &str = "build.prop";
const LABELS: [(&str, &[u8]); 2] = [("file", b"u:object_r:system_file:s0\0"), ("lib", b"u:object_r:system_lib_file:s0\0")];

/// The image as a plain file, and the translator out of its own. Gives how `debugfs` names the volume.
pub fn unpack(image: &mut Image, bundle: &Path, dir: &Path) -> anyhow::Result<String> {
    let copy = dir.join("translator.tar.gz");
    std::fs::copy(bundle, &copy)?;
    let want = Sum::parse(TRANSLATOR.sum).map_err(anyhow::Error::msg)?;
    anyhow::ensure!(sum_of(&copy, &Some(want), &AtomicU64::new(0), &AtomicBool::new(false))? == Some(true), "the translator for applications of ARM is not the one that it should be");
    tar::Archive::new(flate2::read::GzDecoder::new(std::fs::File::open(&copy)?)).unpack(dir.join(TREE))?;
    let at = image.partitions()?.into_iter().find(|p| p.name.eq_ignore_ascii_case("super")).context("it has no system")?.at;
    image.unfold(&dir.join(RAW))?;
    for (name, label) in LABELS {
        std::fs::write(dir.join(name), label)?;
    }
    Ok(format!("{RAW}?offset={}", at + SYSTEM))
}

/// What `debugfs` is told so that every file is in its place, with the owner, the mode and the label that Android expects.
fn orders(dir: &Path, is_there: impl Fn(&str) -> bool) -> anyhow::Result<String> {
    let tops: Vec<_> = std::fs::read_dir(dir.join(TREE))?.collect::<std::io::Result<_>>()?;
    let root = tops.iter().map(|t| t.path().join("system")).find(|p| p.is_dir()).context("the translator has no files")?;
    let mut out = format!("rm {PROPERTIES}\nwrite {TEXT} {PROPERTIES}\n");
    let mut done = vec![(PROPERTIES.to_string(), "file", 0o100600)];
    let mut left = vec![(root, "/system".to_string())];
    while let Some((folder, there)) = left.pop() {
        let kind = if there.starts_with("/system/lib64") { "lib" } else { "file" };
        if !is_there(&there) {
            writeln!(out, "mkdir {there}")?;
            done.push((there.clone(), kind, 0o40755));
        }
        let mut all: Vec<_> = std::fs::read_dir(&folder)?.collect::<std::io::Result<_>>()?;
        all.sort_by_key(|e| e.file_name());
        for e in all {
            let name = e.file_name().into_string().ok().filter(|n| n.chars().all(|c| c.is_ascii_alphanumeric() || "._-+@".contains(c))).context("a file of the translator has a strange name")?;
            let (path, to) = (e.path(), format!("{there}/{name}"));
            if e.file_type()?.is_dir() {
                left.push((path, to));
                continue;
            }
            writeln!(out, "write {} {to}", path.strip_prefix(dir)?.to_str().context("a strange name")?)?;
            done.push((to, kind, if there.starts_with("/system/bin") { 0o100755 } else { 0o100644 }));
        }
    }
    for (f, kind, mode) in done {
        let group = if f.starts_with("/system/bin/") { 2000 } else { 0 };
        writeln!(out, "sif {f} mode 0{mode:o}\nsif {f} uid 0\nsif {f} gid {group}\nea_set -f {kind} {f} security.selinux")?;
    }
    Ok(out)
}

impl Manager {
    async fn debugfs(&self, dir: &Path, args: &[&str]) -> anyhow::Result<String> {
        let path = ["/usr/sbin/debugfs", "/sbin/debugfs"].into_iter().map(Path::new).find(|p| p.exists()).context("this node does not have debugfs, of the package e2fsprogs")?;
        let mut cmd = Program::new(path, self.tools.confine, Reach { own: vec![dir.into()], ..Default::default() });
        cmd.args(args).current_dir(dir).kill_on_drop(true);
        let out = tokio::time::timeout(Duration::from_secs(300), cmd.output()).await.context("it takes too long")??;
        let said = String::from_utf8_lossy(&[out.stdout, out.stderr].concat()).into_owned();
        anyhow::ensure!(out.status.success(), "debugfs: {}", said.trim());
        Ok(said)
    }

    /// Puts it in the volume that `unpack` said, and gives the file that is ready.
    pub(super) async fn put_translator(&self, dir: &Path, volume: &str) -> anyhow::Result<PathBuf> {
        self.debugfs(dir, &["-R", &format!("dump {PROPERTIES} {TEXT}"), volume]).await?;
        let text = std::fs::read_to_string(dir.join(TEXT))?;
        anyhow::ensure!(text.matches(OLD).count() == 1, "its system is not the one that was expected");
        std::fs::write(dir.join(TEXT), text.replace(OLD, NEW))?;
        // Only those that it already has are asked: the others are made.
        let mut there = std::collections::BTreeSet::new();
        for d in ["/system", "/system/bin", "/system/etc", "/system/etc/init", "/system/lib64"] {
            if self.debugfs(dir, &["-R", &format!("stat {d}"), volume]).await?.contains("Type: directory") {
                there.insert(d);
            }
        }
        std::fs::write(dir.join("orders"), orders(dir, |d| there.contains(d))?)?;
        let said = self.debugfs(dir, &["-w", "-f", "orders", volume]).await?;
        // It goes on after an error, and ends well.
        let wrong = said.lines().find(|l| !l.is_empty() && !l.starts_with("debugfs") && !l.starts_with("Allocated inode"));
        anyhow::ensure!(wrong.is_none(), "debugfs: {}", wrong.unwrap_or_default());
        Ok(dir.join(RAW))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_file_has_its_place_its_owner_and_its_label() {
        let dir = std::env::temp_dir().join(format!("oxhive-arm-{}", std::process::id()));
        let root = dir.join(TREE).join("made-1/system");
        for f in ["bin/tool", "lib64/liba.so", "lib64/arm64/libc.so", "etc/new/x.rc"] {
            std::fs::create_dir_all(root.join(f).parent().unwrap()).unwrap();
            std::fs::write(root.join(f), "x").unwrap();
        }
        let o = orders(&dir, |d| ["/system", "/system/bin", "/system/lib64", "/system/etc"].contains(&d)).unwrap();
        let at = |l: &str| o.lines().position(|x| x == l).unwrap_or_else(|| panic!("{l}\n{o}"));
        assert!(at("mkdir /system/lib64/arm64") < at(&format!("write {TREE}/made-1/system/lib64/arm64/libc.so /system/lib64/arm64/libc.so")));
        assert!(at("rm /system/build.prop") < at("write build.prop /system/build.prop") && at("sif /system/build.prop mode 0100600") > 0);
        for l in ["sif /system/bin/tool mode 0100755", "sif /system/bin/tool gid 2000", "sif /system/etc/new mode 040755", "ea_set -f lib /system/lib64/arm64/libc.so security.selinux", "ea_set -f file /system/etc/new/x.rc security.selinux"] {
            at(l);
        }
        assert!(!o.contains("mkdir /system/bin"));
        std::fs::write(root.join("bin/a b"), "x").unwrap();
        assert!(orders(&dir, |_| true).is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
