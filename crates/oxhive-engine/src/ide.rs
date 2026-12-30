// Own
//! The drives of SATA and IDE: which one goes in which place, with `-drive`, with the short names, and with `-device ide-hd` and `ide-cd`. The first controller is that of the board: SATA in `q35`, and the two cables of IDE in `pc`. The others come with `-device`, and the names and numbers of their cables go on from those of the board.
use crate::drives::{Drives, Needs, Of};
use crate::engine::Asked as Device;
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
    /// Which of the devices its controller is, if it is not that of the board. The place is in that one.
    pub on: Option<usize>,
    /// How that controller is told of it.
    pub said: String,
    pub of: Of,
    /// When a firmware tries it. Those without it are not in its list.
    pub turn: Option<u32>,
}

/// What was asked for: how it was said, and its values.
pub struct Asked {
    pub said: String,
    pub values: Values,
    /// How many devices with a place of their own were asked for before it.
    pub after: usize,
}

/// One that there is.
struct Controller {
    on: Option<usize>,
    /// Its cables are called by its name, and if it has none, `ide` with the numbers that follow.
    name: String,
    first_name: usize,
    cables: u8,
    each: u8,
    isa: bool,
    /// How many cables there are before its own ones, with a name or not: the numbers of the drives come from there.
    first: usize,
}

/// The cables that a device brings, and how many drives each one has.
fn brings(kind: &str) -> Option<(u8, u8)> {
    match kind {
        "ich9-ahci" => Some((6, 1)),
        "piix3-ide" | "piix4-ide" => Some((2, 2)),
        ISA => Some((1, 2)),
        _ => None,
    }
}
pub const ISA: &str = "isa-ide";
/// The path of the cables of a board without PCI, that has a controller for each one.
pub const OLD: &str = "/isa";

fn controllers(at: Cables, others: &[Device]) -> Vec<Controller> {
    let mut all = vec![Controller { on: None, name: "ide".into(), first_name: 0, cables: at.cables, each: at.each, isa: false, first: 0 }];
    let (mut names, mut first) = (usize::from(at.cables), usize::from(at.cables));
    for (n, d) in others.iter().enumerate() {
        let Some((cables, each)) = brings(d.kind.name) else { continue };
        let (name, first_name) = d.id.clone().map_or_else(|| ("ide".into(), names), |id| (id, 0));
        names += if d.id.is_none() { cables.into() } else { 0 };
        all.push(Controller { on: Some(n), name, first_name, cables, each, isa: d.kind.name == ISA, first });
        first += usize::from(cables);
    }
    all.retain(|c| c.cables > 0);
    all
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

/// Puts them all: first what `-drive` asks for, which comes with the machine, and then the devices, each kind in its order. `others` are the devices that have a place of their own.
pub fn plug(at: Cables, drives: &Drives, asked: Vec<Asked>, devices: Vec<Asked>, others: &[Device]) -> Result<Vec<Plugged>, String> {
    let mut all = Vec::new();
    for a in asked {
        all.push(drive(at, drives, &a.values, &all).map_err(|e| format!("{}: {e}", a.said))?);
    }
    let there = controllers(at, others);
    let mut unnamed = others.iter().filter(|d| d.id.is_none()).count();
    for a in devices {
        all.push(device(&there, drives, &a, &all, &mut unnamed).map_err(|e| format!("{}: {e}", a.said))?);
    }
    Ok(all)
}

fn setup(drives: &Drives, n: usize, cd: bool, options: &mut Options) -> Result<ata::Setup, String> {
    if drives.goes_through(n) && options.text("write-cache").is_none() {
        options.0.push(("write-cache".into(), "off".into()));
    }
    let mut setup = ata::Setup::of(cd, options).map_err(|e| e.to_string())?;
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
    Ok(Plugged { setup: setup(drives, n, cd, &mut Options::default())?, place, drive: n, on: None, said: String::new(), of: Of { name: format!("/machine/unattached/{id}"), cd }, turn: None })
}

fn device(there: &[Controller], drives: &Drives, asked: &Asked, all: &[Plugged], unnamed: &mut usize) -> Result<Plugged, String> {
    let v = &asked.values;
    // Those that come later are not there yet.
    let mut there = there.iter().filter(|c| c.on.is_none_or(|n| n < asked.after));
    let kind = v.get("driver").unwrap_or_default();
    let cd = kind == "ide-cd";
    let (at, cable) = match v.get("bus") {
        // The last cable of the last one if nothing is said: first those of PCI, then that of the board, and those of ISA at the end.
        None => there.max_by_key(|c| (!c.isa, c.on)).map(|c| (c, c.cables - 1)).ok_or_else(|| format!("No 'IDE' bus found for device '{kind}'"))?,
        Some(bus) => there.find_map(|c| (0..c.cables).find(|n| bus == format!("{}.{}", c.name, c.first_name + usize::from(*n))).map(|n| (c, n))).ok_or_else(|| format!("Bus '{bus}' not found"))?,
    };
    let taken = |unit: u64| all.iter().any(|p| p.on == at.on && u64::from(p.place) == u64::from(cable * at.each) + unit);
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
    if turn.is_some() && at.on.is_some() {
        return Err("bootindex is only for the drives of the controller of the board yet".into());
    }
    let of_here = ["driver", "id", "drive", "bus", "unit", "bootindex", "werror", "rerror", "share-rw"];
    let mut options = Options(v.0.iter().filter(|(k, _)| !of_here.contains(&k.as_str())).cloned().collect());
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
    let mut setup = setup(drives, n, cd, &mut options)?;
    let place = cable * at.each + unit as u8;
    let mut said = String::new();
    if at.on.is_some() {
        // Each cable has two numbers, also where there is only one drive.
        setup.serial.get_or_insert_with(|| format!("QM{:05}", (at.first + usize::from(cable)) * 2 + unit as usize + 1));
        said = setup.said(place, &options);
    }
    Ok(Plugged { setup, place, drive: n, on: at.on, said, of: Of { name, cd }, turn })
}

/// The option of a controller that came by itself, with its drives.
pub fn told(all: &[Plugged], on: usize) -> Option<String> {
    let those: Vec<_> = all.iter().filter(|p| p.on == Some(on)).map(|p| p.said.as_str()).collect();
    (!those.is_empty()).then(|| those.join("/"))
}

/// As the controller of the board takes them.
pub fn setups(all: &[Plugged]) -> Vec<Option<ata::Setup>> {
    let all = || all.iter().filter(|p| p.on.is_none());
    let most = all().map(|p| usize::from(p.place) + 1).max().unwrap_or(0);
    let mut out = vec![None; most];
    for p in all() {
        out[usize::from(p.place)] = Some(p.setup.clone());
    }
    out
}

/// What a firmware reads to know what it tries, and in which order (`bootorder`). Nothing if nobody said it. `strict`: it stops after those.
pub fn turns(at: Cables, all: &[Plugged], strict: bool) -> Option<Vec<u8>> {
    let mut those: Vec<_> = all.iter().filter_map(|p| Some((p.turn?, p.place))).collect();
    those.sort_unstable();
    let lines: Vec<_> = those.iter().map(|(_, place)| format!("{}/drive@{}/disk@{}", at.path, place / at.each.max(1), place % at.each.max(1))).collect();
    (!lines.is_empty()).then(|| (lines.join("\n") + if strict { "\nHALT\0" } else { "\0" }).into_bytes())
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
                asked.push(Asked { said: "-drive".into(), values: v, after: 0 });
            } else {
                drives.open(&v)?;
            }
        }
        let (mut plugs, mut others) = (Vec::new(), Vec::new());
        for d in devices.split_whitespace().map(|d| Values::of(d, Some("driver"))) {
            if is_drive(&d) {
                plugs.push(Asked { said: "-device".into(), values: d, after: others.len() });
            } else {
                others.push(Device::read(&d)?);
            }
        }
        // Those of another controller go from 100 on, and from 200, by which one of the devices it is.
        plug(at, &drives, asked, plugs, &others).map(|all| all.into_iter().map(|p| (p.place + p.on.map_or(0, |n| (n as u8 + 1) * 100), p.of.name.rsplit('/').next().unwrap_or_default().into())).collect())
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
        // Other controllers: the last one of PCI is the first where a drive without a place goes, and those with a name leave their numbers to the next.
        are(PC, "/ide-cd ich9-ahci ide-cd,id=a ide-cd,id=b,bus=ide.2 ide-cd,id=c,bus=ide.1,unit=1", &[(2, "device[1]"), (105, "a"), (100, "b"), (3, "c")]);
        are(Q35, "/piix3-ide,id=x ide-cd,id=a,bus=x.1 ide-cd,id=b ich9-ahci ide-cd,id=c,bus=ide.6 ide-cd,id=d", &[(102, "a"), (103, "b"), (200, "c"), (205, "d")]);
        are(Q35, "/isa-ide,iobase=0x168,iobase2=0x36e,irq=10 ide-cd,id=a ide-cd,id=b,bus=ide.6 ide-cd,id=c,bus=ide.6,unit=1", &[(5, "a"), (100, "b"), (101, "c")]);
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
            (PC, "/isa-ide,id=x ide-cd,bus=x.1", "-device: Bus 'x.1' not found"),
            (PC, "/ide-cd,bus=ide.2 ich9-ahci", "-device: Bus 'ide.2' not found"),
            (PC, "/ich9-ahci,id=x ide-cd,bus=ide.2", "-device: Bus 'ide.2' not found"),
            (PC, "/ich9-ahci,id=x ide-cd ide-cd", "-device: Can't create IDE unit 1, bus supports only 1 units"),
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
        let of = |text: &str| Asked { said: String::new(), values: Values::of(text, Some("driver")), after: 1 };
        let all = plug(PC, &drives, vec![], vec![of("ide-cd,bootindex=3,bus=ide.0"), of("ide-cd,bus=ide.1"), of("ide-cd,bus=ide.1,bootindex=1")], &[]).unwrap();
        assert_eq!(turns(PC, &all, false).unwrap(), b"/pci@i0cf8/ide@1,1/drive@1/disk@1\n/pci@i0cf8/ide@1,1/drive@0/disk@0\0");
        assert!(turns(PC, &all, true).unwrap().ends_with(b"/disk@0\nHALT\0"));
        assert_eq!((turns(PC, &all[1..2], true), setups(&all).iter().map(Option::is_some).collect::<Vec<_>>()), (None, vec![true, false, true, true]));
        // What another controller is told: the number goes on from the cables before it.
        let ahci = [Device::read(&Values::of("ich9-ahci", Some("driver"))).unwrap()];
        let all = plug(PC, &Drives::default(), vec![], vec![of("ide-cd,bus=ide.3,model=a:b/c%"), of("ide-cd,serial=x")], &ahci).unwrap();
        assert_eq!((told(&all, 0).unwrap(), told(&all, 1), setups(&all).len()), ("1:cd:model=a%3ab%2fc%25:serial=QM00007/5:cd:serial=x".into(), None, 0));
    }
}
