// Own
//! The drives of the controller that a machine has from its beginning: SATA in `q35`, and the two cables of IDE in `pc`. Which one goes in which place, with `-drive`, with the short names, and with `-device ide-hd` and `ide-cd`.
use crate::drives::{Drives, Needs, Of};
use crate::line::Values;
use oxhive_engine_base::Options;
use oxhive_engine_drives::ata;

/// The cables of a board, and how many drives there are in each one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Cables {
    pub cables: u8,
    pub each: u8,
    /// The controller, as a firmware calls it.
    pub path: &'static str,
}

/// A drive in its place.
#[derive(Clone, Debug)]
pub struct Plugged {
    pub setup: ata::Setup,
    /// Its place, from the first of the first cable on.
    pub place: u8,
    /// Which one of the drives of the machine it is.
    pub drive: usize,
    pub of: Of,
    /// When a firmware tries it. Those without it are not in its list.
    pub turn: Option<u32>,
}

/// What was asked for: how it was said, and its values.
pub struct Asked {
    pub said: String,
    pub values: Values,
}

pub fn is_drive(v: &Values) -> bool {
    matches!(v.get("driver"), Some("ide-hd" | "ide-cd"))
}

/// `-hda`, `-hdb`, `-hdc`, `-hdd` and `-cdrom` as a `-drive`.
pub fn short(name: &str, file: &str) -> Values {
    let (index, media) = match name {
        "hdb" => ("1", "disk"),
        "hdc" => ("2", "disk"),
        "hdd" => ("3", "disk"),
        "cdrom" => ("2", "cdrom"),
        _ => ("0", "disk"),
    };
    Values([("index", index), ("media", media), ("file", file)].map(|(k, v)| (k.to_string(), v.to_string())).to_vec())
}

fn number(v: &Values, key: &str, expects: &str) -> Result<Option<u64>, String> {
    v.get(key).map(|t| t.parse().map_err(|_| format!("Parameter '{key}' expects {expects}"))).transpose()
}

/// Puts them all: first what `-drive` asks for, which comes with the machine, and then the devices, each kind in its order. `others` is how many other devices without a name there are.
pub fn plug(at: Cables, drives: &Drives, asked: Vec<Asked>, devices: Vec<Asked>, others: usize) -> Result<Vec<Plugged>, String> {
    let mut all = Vec::new();
    for a in asked {
        all.push(drive(at, drives, &a.values, &all).map_err(|e| format!("{}: {e}", a.said))?);
    }
    let mut unnamed = others;
    for a in devices {
        all.push(device(at, drives, &a.values, &all, &mut unnamed).map_err(|e| format!("{}: {e}", a.said))?);
    }
    Ok(all)
}

fn setup(drives: &Drives, n: usize, cd: bool, mut options: Options) -> Result<ata::Setup, String> {
    if drives.goes_through(n) && options.text("write-cache").is_none() {
        options.0.push(("write-cache".into(), "off".into()));
    }
    let mut setup = ata::Setup::of(cd, &options).map_err(|e| e.to_string())?;
    if !cd && setup.shape.is_none() {
        setup.shape = drives.begins(n).and_then(|(first, sectors)| ata::shape_of(&first, sectors));
    }
    Ok(setup)
}

fn drive(at: Cables, drives: &Drives, v: &Values, all: &[Plugged]) -> Result<Plugged, String> {
    let (cables, each) = (u64::from(at.cables), u64::from(at.each));
    let taken = |cable: u64, unit: u64| all.iter().any(|p| u64::from(p.place) == cable * each + unit);
    let [index, bus, unit] = ["index", "bus", "unit"].map(|k| number(v, k, "a number"));
    let (index, bus, unit) = (index?, bus?, unit?);
    if index.is_some() && (bus.unwrap_or(0) != 0 || unit.is_some()) {
        return Err("index says the place by itself, without bus and unit".into());
    }
    let (cable, unit) = match (index, unit) {
        (Some(n), _) => (n / each.max(1), n % each.max(1)),
        (None, Some(unit)) if each > 0 && unit >= each => return Err(format!("unit {unit} too big (max is {})", each - 1)),
        (None, Some(unit)) => (bus.unwrap_or(0), unit),
        // The first one that is free from there on, and if there is none, one that is not there.
        (None, None) => (bus.unwrap_or(0)..cables).flat_map(|c| (0..each).map(move |u| (c, u))).find(|(c, u)| !taken(*c, *u)).unwrap_or((bus.unwrap_or(0).max(cables), 0)),
    };
    if cable >= cables {
        return Err(format!("machine type does not support if=ide,bus={cable},unit={unit}"));
    }
    if taken(cable, unit) {
        return Err(format!("drive with bus={cable}, unit={unit} (index={}) exists", cable * each + unit));
    }
    let cd = Drives::is_cd(v)?;
    let kind = if cd { "cd" } else { "hd" };
    let id = drives.open_as(v, |_| format!("ide{cable}-{kind}{unit}"))?;
    let n = drives.take(&id, &format!("ide-{kind}"), if cd { Needs::Cd } else { Needs::Disk })?;
    let place = (cable * each + unit) as u8;
    Ok(Plugged { setup: setup(drives, n, cd, Options::default())?, place, drive: n, of: Of { name: format!("/machine/unattached/{id}"), cd }, turn: None })
}

fn device(at: Cables, drives: &Drives, v: &Values, all: &[Plugged], unnamed: &mut usize) -> Result<Plugged, String> {
    let kind = v.get("driver").unwrap_or_default();
    let cd = kind == "ide-cd";
    if at.cables == 0 {
        return Err(format!("No 'IDE' bus found for device '{kind}'"));
    }
    // The last one if nothing is said.
    let cable = match v.get("bus") {
        None => at.cables - 1,
        Some(bus) => bus.strip_prefix("ide.").and_then(|n| n.parse().ok()).filter(|n| *n < at.cables && bus == format!("ide.{n}")).ok_or_else(|| format!("Bus '{bus}' not found"))?,
    };
    let taken = |unit: u64| all.iter().any(|p| u64::from(p.place) == u64::from(cable * at.each) + unit);
    let unit = number(v, "unit", "integer")?.unwrap_or(u64::from(taken(0)));
    if unit >= at.each.into() {
        return Err(format!("Can't create IDE unit {unit}, bus supports only {} units", at.each));
    }
    if taken(unit) {
        return Err(format!("IDE unit {unit} is in use"));
    }
    let turn = match number(v, "bootindex", "integer")? {
        Some(n) if all.iter().any(|p| p.turn.map(u64::from) == Some(n)) => return Err(format!("The bootindex {n} has already been used")),
        Some(n) => Some(u32::try_from(n).map_err(|_| "Parameter 'bootindex' expects integer")?),
        None => None,
    };
    let of_here = ["driver", "id", "drive", "bus", "unit", "bootindex", "werror", "rerror", "share-rw"];
    let options = Options(v.0.iter().filter(|(k, _)| !of_here.contains(&k.as_str())).cloned().collect());
    // Before its drive is taken: what is wrong in it is said first.
    ata::Setup::of(cd, &options).map_err(|e| e.to_string())?;
    v.yes("share-rw")?;
    let n = match v.get("drive") {
        Some(id) => drives.take(id, kind, if cd { Needs::Cd } else { Needs::Disk })?,
        None if cd => drives.empty(),
        None => return Err("No drive specified".into()),
    };
    drives.errors(n, v)?;
    let name = v.get("id").map_or_else(|| format!("/machine/peripheral-anon/device[{unnamed}]"), String::from);
    *unnamed += usize::from(v.get("id").is_none());
    Ok(Plugged { setup: setup(drives, n, cd, options)?, place: cable * at.each + unit as u8, drive: n, of: Of { name, cd }, turn })
}

/// As the controller takes them.
pub fn setups(all: &[Plugged]) -> Vec<Option<ata::Setup>> {
    let most = all.iter().map(|p| usize::from(p.place) + 1).max().unwrap_or(0);
    let mut out = vec![None; most];
    for p in all {
        out[usize::from(p.place)] = Some(p.setup.clone());
    }
    out
}

/// What a firmware reads to know what it tries, and in which order (`bootorder`). Nothing if nobody said it.
pub fn turns(at: Cables, all: &[Plugged]) -> Option<Vec<u8>> {
    let mut those: Vec<_> = all.iter().filter_map(|p| Some((p.turn?, p.place))).collect();
    those.sort_unstable();
    let lines: Vec<_> = those.iter().map(|(_, place)| format!("{}/drive@{}/disk@{}", at.path, place / at.each.max(1), place % at.each.max(1))).collect();
    (!lines.is_empty()).then(|| (lines.join("\n") + "\0").into_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    const Q35: Cables = Cables { cables: 6, each: 1, path: "/pci@i0cf8/pci8086,2922@1f,2" };
    const PC: Cables = Cables { cables: 2, each: 2, path: "/pci@i0cf8/ide@1,1" };

    /// Several `-drive`, and after a `/` several `-device`, as the program would have them. What comes out is where each one is, and its name.
    fn put(at: Cables, line: &str) -> Result<Vec<(u8, String)>, String> {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a");
        std::fs::write(&file, [0; 4096]).unwrap();
        let file = format!("file={},format=raw", file.display());
        let drives = Drives::default();
        let (ides, devices) = line.split_once('/').unwrap_or((line, ""));
        let mut asked = Vec::new();
        for one in ides.split_whitespace() {
            let v = Values::of(&one.replace("file", &file), None);
            if Drives::is_ide(&v) {
                asked.push(Asked { said: "-drive".into(), values: v });
            } else {
                drives.open(&v)?;
            }
        }
        let devices = devices.split_whitespace().map(|d| Asked { said: "-device".into(), values: Values::of(d, Some("driver")) }).collect();
        plug(at, &drives, asked, devices, 0).map(|all| all.into_iter().map(|p| (p.place, p.of.name.rsplit('/').next().unwrap_or_default().into())).collect())
    }
    #[track_caller]
    fn are(at: Cables, line: &str, wanted: &[(u8, &str)]) {
        assert_eq!(put(at, line).unwrap(), wanted.iter().map(|(n, t)| (*n, t.to_string())).collect::<Vec<_>>(), "{line}");
    }

    /// As QEMU 10.0.13 puts them.
    #[test]
    fn where_each_one_goes() {
        are(Q35, "file file,if=ide", &[(0, "ide0-hd0"), (1, "ide1-hd0")]);
        are(PC, "file file,if=ide,media=cdrom", &[(0, "ide0-hd0"), (1, "ide0-cd1")]);
        are(PC, "file,index=3 file,unit=1 file,bus=1 file,index=0,bus=0,id=mine", &[(3, "ide1-hd1"), (1, "ide0-hd1"), (2, "ide1-hd0"), (0, "mine")]);
        are(Q35, "media=cdrom,index=5", &[(5, "ide5-cd0")]);
        are(Q35, "file /ide-cd ide-cd,id=c,bus=ide.2", &[(0, "ide0-hd0"), (5, "device[0]"), (2, "c")]);
        are(PC, "file,if=none,id=x /ide-hd,drive=x,id=d ide-cd ide-cd,bus=ide.0,unit=1", &[(2, "d"), (3, "device[0]"), (1, "device[1]")]);
    }

    #[test]
    fn what_cannot_be() {
        let x = "file,if=none,id=x /ide-hd,drive=x";
        for (at, line, wanted) in [
            (Q35, "file,bus=1,unit=1", "-drive: unit 1 too big (max is 0)"),
            (PC, "file,unit=2", "-drive: unit 2 too big (max is 1)"),
            (PC, "file,index=1 file,index=1", "-drive: drive with bus=0, unit=1 (index=1) exists"),
            (PC, "file,index=5", "-drive: machine type does not support if=ide,bus=2,unit=1"),
            (Q35, "file,bus=9", "-drive: machine type does not support if=ide,bus=9,unit=0"),
            (Cables::default(), "file,if=ide", "-drive: machine type does not support if=ide,bus=0,unit=0"),
            (Q35, "file,index=x", "-drive: Parameter 'index' expects a number"),
            (Q35, "file,media=x", "-drive: 'x' invalid media"),
            (Q35, "if=ide", "-drive: Device needs media, but drive is empty"),
            (Q35, "file,readonly=on", "-drive: Block node is read-only"),
            (Q35, "/ide-hd", "-device: No drive specified"),
            (Q35, "/ide-cd ide-cd", "-device: Can't create IDE unit 1, bus supports only 1 units"),
            (PC, "/ide-cd ide-cd ide-cd", "-device: IDE unit 1 is in use"),
            (Cables::default(), "/ide-cd", "-device: No 'IDE' bus found for device 'ide-cd'"),
            (Q35, "/ide-hd,drive=no", "-device: Property 'ide-hd.drive' can't find value 'no'"),
            (Q35, "/ide-cd,cyls=1", "-device: Property 'ide-cd.cyls' not found"),
            (Q35, "/ide-cd,bootindex=1 ide-cd,bus=ide.1,bootindex=1", "-device: The bootindex 1 has already been used"),
            (Q35, &format!("{x},bus=ide.9"), "-device: Bus 'ide.9' not found"),
            (Q35, &format!("{x} ide-hd,drive=x,bus=ide.0"), "-device: Drive 'x' is already in use by another device"),
            (Q35, &format!("{x},physical_block_size=100"), "-device: parameter physical_block_size must be a power of 2 between 512 and 2097152"),
            (Q35, &format!("{x},logical_block_size=4096"), "-device: logical_block_size > physical_block_size not supported"),
            (Q35, &format!("{x},logical_block_size=4096,physical_block_size=4096"), "-device: discard_granularity must be a multiple of logical_block_size"),
            (Q35, &format!("{x},logical_block_size=4096,physical_block_size=4096,discard_granularity=0"), "-device: logical_block_size must be 512 for IDE"),
            (Q35, &format!("{x},cyls=10"), "-device: heads must be between 1 and 16"),
            (Q35, &format!("{x},heads=1"), "-device: cyls must be between 1 and 65535"),
            (Q35, &format!("{x},cyls=1,heads=1,secs=256"), "-device: secs must be between 1 and 255"),
            (Q35, &format!("{x},rotation_rate=70000"), "-device: Parameter 'rotation_rate' expects uint16_t"),
            (Q35, &format!("{x},wwn=x"), "-device: Parameter 'wwn' expects integer"),
            (Q35, &format!("{x},discard_granularity=100"), "-device: discard_granularity must be 512 for ide"),
        ] {
            assert_eq!(put(at, line), Err(wanted.into()), "{line}");
        }
    }

    #[test]
    fn the_order_of_a_firmware() {
        let drives = Drives::default();
        let of = |text: &str| Asked { said: String::new(), values: Values::of(text, Some("driver")) };
        let all = plug(PC, &drives, vec![], vec![of("ide-cd,bootindex=3,bus=ide.0"), of("ide-cd,bus=ide.1"), of("ide-cd,bus=ide.1,bootindex=1")], 0).unwrap();
        assert_eq!(turns(PC, &all).unwrap(), b"/pci@i0cf8/ide@1,1/drive@1/disk@1\n/pci@i0cf8/ide@1,1/drive@0/disk@0\0");
        assert_eq!((turns(PC, &all[1..2]), setups(&all).iter().map(Option::is_some).collect::<Vec<_>>()), (None, vec![true, false, true, true]));
    }
}
