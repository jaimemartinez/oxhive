//! Android as one more system: its image is published by somebody else, always the same one here and with
//! its sum written down, and it is prepared before its first start so that nobody has to touch a menu.
//! Which one it is, why and what it does not have is in `docs/ANDROID.md`.

use super::backup::{Job, Occupied, blocking};
use super::template::Copy;
use super::*;
use crate::downloads::{Ours, Sum, sum_of};
use crate::model::{Pointer, Seen, System, VideoCard};
use crate::tasks::Tasks;
use image::Image;
use std::sync::atomic::{AtomicBool, AtomicU64};

mod arm;
mod image;

/// LineageOS 24.0 for virtual machines. The second sum is that of the disk, once out of its file.
const IMAGE: Ours = Ours {
    name: "lineageos-24.0-20261217-x86_64.qcow2",
    url: "https://github.com/jqssun/android-lineage-qemu/releases/download/v2026.12.17/UTM-VM-lineage-24.0-20261217-jqssun-virtio_x86_64.zip",
    sum: "b15676f176ae75c6fd01bc187b1aec13fd55ff34ba79c9b2d13d684fd8883e4d",
    inside: "vda.qcow2",
};
/// How people know it.
pub const NAME: &str = "LineageOS 24.0 (Android 17)";
const SUM: &str = "403bbd4fcdcc595015cacb10a020330e100ad770ff39745ba412fcc03e454771";
/// Of the disk of the system. What people keep goes in another one, which Android prepares by itself.
const SYSTEM_GIB: u64 = 5;
/// Its applications, once unpacked, and a little for each person.
const LEAST_GIB: u64 = 8;
const LEAST_MIB: u64 = 2048;

/// Lines of its system that say nothing with the values that they have, and leave their place to ours.
const SPARE: &str = "persist.pcc.audit_mode.enabled=0
persist.pcc.audit_mode.max_log_files=10
persist.pcc.audit_mode.max_log_file_size_kb=10240
persist.pcc.audit_mode.batching.enabled=1
persist.pcc.audit_mode.batching.max_batch_size=100
persist.pcc.audit_mode.batching.flush_time_ms=10000
";

/// What only an Android asks, when it is made.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewAndroid {
    /// Its screen does not follow the window: it is drawn by the processor, and a larger one is slower.
    #[serde(default)]
    pub shape: Shape,
    /// As browsers say it, `es-ES`.
    #[serde(default)]
    pub language: Option<String>,
    /// As `Europe/Madrid`.
    #[serde(default)]
    pub timezone: Option<String>,
    /// Also applications that only have code for ARM, translated while they run. Experimental.
    #[serde(default)]
    pub arm: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Shape {
    #[default]
    Tablet,
    Phone,
    /// As the screen of a computer. Its processors draw twice as many points.
    Computer,
}

impl Shape {
    /// The size, and how many points Android believes that there are in an inch.
    fn screen(self) -> (&'static str, &'static str) {
        match self {
            Self::Tablet => ("1280x720", "160"),
            Self::Phone => ("720x1280", "320"),
            Self::Computer => ("1920x1080", "160"),
        }
    }
}

impl NewAndroid {
    pub fn validate(&self) -> Result<()> {
        let word = |s: &str, most, also: &str| !s.is_empty() && s.len() <= most && s.chars().all(|c| c.is_ascii_alphanumeric() || also.contains(c));
        if self.timezone.as_deref().is_some_and(|z| !word(z, 40, "/_+-")) || self.language.as_deref().is_some_and(|l| !word(l, 35, "-")) {
            return Err(Error::bad("That is not a language, as es-ES, or not a time zone, as Europe/Madrid"));
        }
        Ok(())
    }

    /// Both disks, and what it does not work without, whatever was asked.
    pub fn settle(&self, settings: &mut Settings, disks: &mut Vec<NewDisk>) -> Result<()> {
        self.validate()?;
        let [data] = &mut disks[..] else { return Err(Error::bad("An Android has one disk for what people keep in it, and the one of its system is added here")) };
        if settings.arch() != Arch::X86_64 {
            return Err(Error::bad("The Android that is prepared here is for x86_64"));
        }
        if data.size_gib < LEAST_GIB || settings.memory_mib < LEAST_MIB {
            return Err(Error::bad(format!("An Android needs a disk of {LEAST_GIB} GiB and {} GiB of memory at least", LEAST_MIB / 1024)));
        }
        data.bus = crate::model::Bus::Virtio;
        (settings.system, settings.firmware, settings.secure_boot, settings.tpm, settings.iso) = (System::Android, Firmware::Uefi, false, false, None);
        settings.screen = Seen { card: VideoCard::Virtio, pointer: Pointer::Tablet, tools: true, sound: true };
        let system = NewDisk { size_gib: SYSTEM_GIB, ..data.clone() };
        disks.insert(0, system);
        Ok(())
    }

    /// What its menu reads before it starts.
    fn menu(&self) -> Vec<(&'static str, &'static str)> {
        let (size, density) = self.shape.screen();
        vec![
            ("grub_timeout", "0"),
            ("quiet", "1"),
            ("android_nobootanim", "1"),
            ("android_insecure_adb", "0"),
            ("kms_display_resolution", size),
            ("android_lcd_density", density),
            // Of those that it has to draw without a card, the one that is fastest.
            ("grub_android_default", "advancedoptions-virtio_common>android-virtio_common-mesaswrast"),
        ]
    }

    /// Words of its system by others of the same length.
    fn words(&self) -> Vec<(Vec<u8>, Vec<u8>)> {
        let mut ours = "ro.setupwizard.mode=DISABLED\n".to_string();
        if let Some(z) = &self.timezone {
            ours += &format!("persist.sys.timezone={z}\n");
        }
        ours += &"#".repeat(SPARE.len() - ours.len() - 1);
        ours.push('\n');
        let mut all = vec![
            // The shell in the first console, which only this node reaches. Not as its developers have it: one that starts before all of the
            // system is in its place never sees the rest, nor do those that come after it.
            ("\non init && property:ro.debuggable=1\n    start console\n".into(), "\non property:sys.boot_completed=1   \n    start console\n".to_string()),
            // The one that it gives to its whole network. Without a port it takes the usual one, and this one is not given to it; `begin.sh` turns it off.
            ("\nservice.adb.tcp.port=5555\n".into(), "\nservice.adb.tcp.port=0001\n".into()),
            (SPARE.to_string(), ours),
        ];
        // Those that do not have this form stay in English, and can be changed inside.
        let plain = |l: &&String| l.len() == 5 && l.as_bytes()[2] == b'-' && l[..2].bytes().all(|b| b.is_ascii_lowercase()) && l[3..].bytes().all(|b| b.is_ascii_uppercase());
        if let Some(l) = self.language.as_ref().filter(plain) {
            all.push(("\nro.product.locale=en-US\n".into(), format!("\nro.product.locale={l}\n")));
        }
        all.into_iter().map(|(a, b)| (a.into_bytes(), b.into_bytes())).collect()
    }
}

impl Manager {
    /// The image is here and whole, even if it has to be downloaded.
    pub async fn bring_android(self: &Arc<Self>, tasks: &Arc<Tasks>, new: &NewAndroid, user: &str) -> Result<()> {
        if new.arm {
            self.fetch_ours(tasks, &arm::TRANSLATOR, user).await?;
        }
        self.fetch_ours(tasks, &IMAGE, user).await
    }

    /// Puts the system in the first disk of a machine that was just made and has never started.
    pub async fn fill_android(self: &Arc<Self>, id: u32, new: NewAndroid) -> Result<()> {
        let e = self.entry(id)?;
        let op = self.turn_of(&e).await?;
        e.require_stopped()?;
        let vm = e.vm();
        let (_occupied, busy) = Occupied::new(&e, Job::Import);
        drop(op);
        let _turn = crate::tasks::waited(self.copy_turn.lock(), super::ONE_COPY).await;
        let dir = self.building()?;
        let (from, ready) = (self.import_dir().join(IMAGE.name), dir.0.join("system.qcow2"));
        let (there, folder, translator) = (ready.clone(), dir.0.clone(), new.arm.then(|| self.import_dir().join(arm::TRANSLATOR.name)));
        let made = blocking(move || {
            std::fs::copy(&from, &there)?;
            // Its copy, and not the original: that one is of whoever manages the images.
            let (want, never) = (Sum::parse(SUM).map_err(anyhow::Error::msg)?, AtomicBool::new(false));
            anyhow::ensure!(sum_of(&there, &Some(want), &AtomicU64::new(0), &never)? == Some(true), "{} is not the image that it should be: delete it in Images, and it will be downloaded again", IMAGE.name);
            let mut image = Image::open(&there)?;
            image.set_menu(&new.menu())?;
            image.replace("super", &new.words())?;
            let volume = translator.map(|t| arm::unpack(&mut image, &t, &folder)).transpose()?;
            Ok((image.size, volume))
        });
        let cannot = |e: anyhow::Error| Error::conflict(format!("The Android could not be prepared: {e:#}"));
        let (size, volume) = made.await.map_err(cannot)?;
        let source = match volume {
            Some(v) => format!("driver=raw,{}", file_options(&self.put_translator(&dir.0, &v).await.map_err(cannot)?, None)),
            None => qemu::image_options(&ready),
        };
        if size != SYSTEM_GIB << 30 {
            return Err(Error::conflict("The image of Android does not have the size that it should"));
        }
        let to = self.drives(&vm).await?.swap_remove(0);
        busy.total.store(size, Ordering::Relaxed);
        // `opens` is the key of the one that is written: what it comes from has none.
        self.fill_image(&Copy { to: to.path.clone(), source, size, whole: false, opens: to.key.clone(), key: None }, &dir.0, &busy).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings() -> Settings {
        serde_json::from_value(json!({ "name": "a", "cores": 4, "memory_mib": 4096, "secure_boot": true, "iso": "x.iso" })).unwrap()
    }

    #[test]
    fn what_it_does_not_work_without_is_not_asked() {
        let (mut s, mut d) = (settings(), vec![NewDisk { size_gib: 16, bus: crate::model::Bus::Sata, encrypted: Some(true), ..Default::default() }]);
        NewAndroid::default().settle(&mut s, &mut d).unwrap();
        s.validate().unwrap();
        assert!(s.system == System::Android && s.firmware == Firmware::Uefi && !s.secure_boot && s.iso.is_none() && s.screen.tools);
        assert!(d.len() == 2 && d[0].size_gib == SYSTEM_GIB && d.iter().all(|d| d.bus == crate::model::Bus::Virtio && d.encrypted == Some(true)));
        assert!(NewAndroid::default().settle(&mut s, &mut d).is_err(), "one disk is asked for");
        assert!(NewAndroid::default().settle(&mut s, &mut vec![NewDisk { size_gib: 4, ..Default::default() }]).is_err());
        let mut arm = Settings { arch: Some(Arch::Aarch64), ..settings() };
        assert!(NewAndroid::default().settle(&mut arm, &mut vec![NewDisk { size_gib: 16, ..Default::default() }]).is_err());
    }

    #[test]
    fn every_word_is_as_long_as_the_one_that_it_replaces() {
        let of = |language: &str, timezone: &str| NewAndroid { language: Some(language.into()), timezone: Some(timezone.into()), ..Default::default() };
        for (l, z, count) in [("es-ES", "Europe/Madrid", 4), ("en", "UTC", 3), ("zh-Hans-CN", "America/Argentina/ComodRivadavia", 3)] {
            let w = of(l, z).words();
            of(l, z).validate().unwrap();
            assert!(w.len() == count && w.iter().all(|(a, b)| a.len() == b.len()), "{l} {z}");
            assert!(String::from_utf8_lossy(&w[2].1).contains(&format!("\npersist.sys.timezone={z}\n#")));
        }
        for (l, z) in [("es\nES", "UTC"), ("es-ES", "a\nro.adb.secure=0"), ("", "UTC"), ("es-ES", &"a".repeat(41))] {
            assert!(of(l, z).validate().is_err());
        }
        assert!(NewAndroid::default().words().iter().all(|(a, b)| a.len() == b.len()));
    }
}
