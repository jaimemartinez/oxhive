use super::*;
use crate::line::Values;
use oxhive_blocks::img;
use oxhive_blocks::options::json;

const MOST: Duration = Duration::from_secs(30);

struct At(tempfile::TempDir);
impl At {
    fn file(&self, name: &str) -> String {
        self.0.path().join(name).to_str().unwrap().into()
    }
}
fn at() -> At {
    At(tempfile::tempdir().unwrap())
}
fn drive(all: &Drives, text: &str) {
    all.open(&Values::of(text, None)).unwrap();
}
fn add(all: &Drives, tree: &str) {
    all.add(json::parse(tree.as_bytes()).unwrap().object().unwrap()).unwrap();
}
fn first(all: &Drives, id: &str) -> Result<u8, i32> {
    let mut b = [0; 512];
    all.node(id).unwrap().read(0, &mut b).map(|()| b[0]).map_err(|e| e.code)
}
fn puts(all: &Drives, id: &str, with: u8) {
    all.node(id).unwrap().write(0, &[with; 512]).unwrap();
}

#[test]
fn they_go_from_one_program_to_another_and_back() {
    let at = at();
    std::fs::write(at.file("raw"), [0; 1 << 20]).unwrap();
    img::new("qcow2", &at.file("q"), 4 << 20, None).unwrap();
    let ask = |all: &Drives| {
        drive(all, &format!("file={},format=raw,if=none,id=r", at.file("raw")));
        add(all, &format!(r#"{{"driver": "file", "node-name": "f", "filename": "{}"}}"#, at.file("q")));
        add(all, r#"{"driver": "qcow2", "node-name": "q", "file": "f"}"#);
    };
    let (one, two) = (Drives::default(), Drives::default());
    two.will_wait();
    ask(&one);
    ask(&two);
    // What it is, is known before it is here, and nothing else.
    let shown = two.node("q").unwrap();
    assert_eq!((shown.len(), shown.writable(), shown.format()), (4 << 20, true, "qcow2"));
    assert!(first(&two, "q").is_err() && two.lend("q", "a trial", false).is_err() && two.share("r", true).is_err() && two.go_away(MOST).is_err());
    let told = two.all().iter().find(|d| d.id == "q").unwrap().told(false).unwrap().unwrap();
    assert_eq!(told.get("ro"), Some(&false.into()));
    // While the first one has them, they are not taken.
    assert!(two.come_back().is_err() && !two.are_here());
    for turn in 1..5u8 {
        let (from, to) = if turn % 2 == 1 { (&one, &two) } else { (&two, &one) };
        ["r", "q"].iter().for_each(|id| puts(from, id, turn));
        from.go_away(MOST).unwrap();
        assert!(first(from, "r").is_err() && first(from, "q").is_err() && !from.are_here());
        to.come_back().unwrap();
        assert_eq!((first(to, "r"), first(to, "q")), (Ok(turn), Ok(turn)), "{turn}");
        // Of two that want them, one has them.
        assert!(from.come_back().is_err());
    }
    one.close();
    two.close();
}

/// Without a storage of both: a copy is written there while the machine is still here.
#[test]
fn one_is_written_before_the_machine_comes() {
    let at = at();
    img::new("qcow2", &at.file("q"), 4 << 20, None).unwrap();
    std::fs::write(at.file("only"), [0; 4096]).unwrap();
    let all = Drives::default();
    all.will_wait();
    add(&all, &format!(r#"{{"driver": "file", "node-name": "f", "filename": "{}"}}"#, at.file("q")));
    add(&all, r#"{"driver": "qcow2", "node-name": "q", "file": "f"}"#);
    drive(&all, &format!("file={},format=raw,if=none,id=only,readonly=on", at.file("only")));
    assert!(all.share("only", true).is_err_and(|e| e.contains("read-only")) && all.share("none", true).is_err());
    let (a, b) = (all.share("q", true).unwrap(), all.share("q", true).unwrap());
    assert!(same(&a, &b));
    a.write(1 << 20, &[5; 512]).unwrap();
    // Nobody else has it meanwhile, and the machine does not either.
    let other = Drives::default();
    assert!(other.open(&Values::of(&format!("file={},format=qcow2,if=none,id=q", at.file("q")), None)).is_err());
    assert!(all.come_back().unwrap_err().contains("still writes in the drive q") && first(&all, "q").is_err());
    all.unshare("q", true);
    assert!(all.come_back().is_err());
    a.write(2 << 20, &[6; 512]).unwrap();
    all.unshare("q", true);
    assert!(a.write(0, &[7; 512]).is_err(), "it was closed");
    // Once more, from another one.
    all.share("q", true).unwrap().write(0, &[4; 512]).unwrap();
    all.unshare("q", true);
    let read = all.share("only", false).unwrap();
    assert!(read.read(0, &mut [0; 512]).is_ok() && !read.writable());
    all.unshare("only", false);
    all.come_back().unwrap();
    let mut b = [0; 512];
    for (place, is) in [(0u64, 4u8), (1 << 20, 5), (2 << 20, 6)] {
        all.node("q").unwrap().read(place, &mut b).unwrap();
        assert_eq!(b, [is; 512]);
    }
    all.share("q", true).unwrap();
    all.unshare("q", true);
    assert_eq!(all.go_away(MOST), Ok(()));
}

#[test]
fn one_that_somebody_uses_keeps_all_here() {
    let at = at();
    let all = Drives::default();
    for id in ["a", "b"] {
        std::fs::write(at.file(id), [0; 4096]).unwrap();
        drive(&all, &format!("file={},format=raw,if=none,id={id}", at.file(id)));
    }
    all.lend("b", "mirror", false).unwrap();
    assert!(all.may_go(false).is_ok() && all.go_away(MOST).unwrap_err().contains("mirror"));
    all.give_back("b");
    all.share("a", false).unwrap();
    assert!(all.go_away(MOST).unwrap_err().contains("somebody else"));
    all.unshare("a", false);
    puts(&all, "a", 3);
    assert_eq!(first(&all, "a"), Ok(3));
    all.go_away(MOST).unwrap();
    all.come_back().unwrap();
    assert_eq!(first(&all, "a"), Ok(3));
}

/// A new image was put over a disk while the machine ran, and another one in the middle went: what opens them again is that, and not what was asked at the beginning.
#[test]
fn a_chain_comes_back_as_it_was() {
    let at = at();
    let all = Drives::default();
    img::new("qcow2", &at.file("base"), 4 << 20, None).unwrap();
    drive(&all, &format!("file={},format=qcow2,if=none,id=d", at.file("base")));
    let base = all.all()[1].is.clone().unwrap();
    puts(&all, "d", 1);
    for (n, name) in ["mid", "top"].into_iter().enumerate() {
        img::new("qcow2", &at.file(name), 4 << 20, None).unwrap();
        // As `blockdev-snapshot` does with an image that was opened without anything behind.
        add(&all, &format!(r#"{{"driver": "qcow2", "node-name": "{name}", "backing": null, "file": {{"driver": "file", "filename": "{}"}}}}"#, at.file(name)));
        let below = all.node("d").unwrap();
        all.node(name).unwrap().set_behind(Some(below)).unwrap();
        all.pass("d", &all.node(name).unwrap());
        all.is_over(name, if n == 0 { &base } else { "mid" }, true);
        all.node("d").unwrap().write((n as u64 + 1) << 20, &[n as u8 + 2; 512]).unwrap();
    }
    let holds = |deep: usize| {
        let node = all.node("d").unwrap();
        assert_eq!(super::super::chain(&node).len(), deep);
        for (n, at) in [(1u8, 0u64), (2, 1 << 20), (3, 2 << 20)] {
            let mut b = [0; 512];
            node.read(at, &mut b).unwrap();
            assert!(b.iter().all(|x| *x == n), "{n}");
        }
        // Each name is still the same one that is in the chain.
        assert!(same(&node, &all.node("top").unwrap()) && same(&node.backing().unwrap(), &all.node("mid").unwrap()));
    };
    holds(3);
    for _ in 0..2 {
        all.go_away(MOST).unwrap();
        all.come_back().unwrap();
        holds(3);
    }
}

#[test]
fn bitmaps_go_with_them_and_come_back() {
    let at = at();
    std::fs::write(at.file("raw"), [0; 1 << 20]).unwrap();
    let ask = |all: &Drives| drive(all, &format!("file={},format=raw,if=none,id=r", at.file("raw")));
    let (one, two) = (Drives::default(), Drives::default());
    two.will_wait();
    ask(&one);
    ask(&two);
    one.node("r").unwrap().notes().unwrap().add("a", 1 << 20, 4096, true).unwrap();
    one.node("r").unwrap().notes().unwrap().add("off", 1 << 20, 1 << 16, false).unwrap();
    one.node("r").unwrap().write(8192, &[1; 100]).unwrap();
    let runs = |all: &Drives, name: &str| {
        let b = all.node("r").unwrap().notes().unwrap().find(name).unwrap();
        (b.is_on(), b.track.now().runs().collect::<Vec<_>>())
    };
    // It did not go after all.
    one.go_away(MOST).unwrap();
    one.come_back().unwrap();
    assert_eq!((runs(&one, "a"), runs(&one, "off")), ((true, vec![(8192, 4096)]), (false, vec![])));
    one.node("r").unwrap().write((1 << 20) - 512, &[1; 512]).unwrap();
    let marks = one.marks();
    two.marks_came(&marks).unwrap();
    one.go_away(MOST).unwrap();
    two.come_back().unwrap();
    assert_eq!((runs(&two, "a"), runs(&two, "off")), ((true, vec![(8192, 4096), ((1 << 20) - 4096, 4096)]), (false, vec![])));
    two.node("r").unwrap().write(0, &[1; 512]).unwrap();
    assert_eq!(runs(&two, "a").1[0], (0, 4096));

    // What came is not believed.
    let three = Drives::default();
    three.will_wait();
    ask(&three);
    for cut in 0..marks.len() {
        // One of them may end there.
        let _ = three.marks_came(&marks[..cut]);
    }
    assert!(three.marks_came(&[&marks[..], &marks].concat()).unwrap_err().contains("twice"));
    for n in 0..marks.len() {
        let mut bad = marks.clone();
        bad[n] ^= 0xff;
        let _ = three.marks_came(&bad);
    }
    let one = |drive: &str, name: &str, len: u64, unit: u64, words: &[u64]| {
        let mut b = Vec::new();
        for s in [drive, name] {
            b.extend((s.len() as u32).to_le_bytes());
            b.extend(s.as_bytes());
        }
        b.push(1);
        [len, unit].iter().chain(words).for_each(|w| b.extend(w.to_le_bytes()));
        three.marks_came(&b)
    };
    assert_eq!(one("r", "a", 1 << 20, 1 << 16, &[0xffff]), Ok(()));
    for (bad, why) in [
        (one("x", "a", 1 << 20, 1 << 16, &[0]), "no such drive"),
        (one("r", "a", 1 << 40, 512, &[0]), "here it has"),
        (one("r", "a", 1 << 20, 1 << 16, &[0x1ffff]), "outside"),
        (one("r", "a", 1 << 20, 3000, &[0]), "cannot be"),
        (one("r", "a", 1 << 20, 0, &[0]), "cannot be"),
        (one("r", "", 1 << 20, 1 << 16, &[0]), "cannot be"),
        (one("r", "a", 1 << 20, 1 << 16, &[]), "cut"),
        (one("r", &"n".repeat(1024), 1 << 20, 1 << 16, &[0]), "too long"),
    ] {
        assert!(bad.as_ref().is_err_and(|e| e.contains(why)), "{bad:?}: {why}");
    }
}

/// A flash has the node of the moment, and its program is read before the machine is here.
#[test]
fn a_flash_goes_too() {
    let at = at();
    std::fs::write(at.file("code"), [7; 0x20000]).unwrap();
    std::fs::write(at.file("vars"), [5; 0x20000]).unwrap();
    let ask = |all: &Drives| {
        drive(all, &format!("file={},format=raw,if=pflash,unit=0,readonly=on,id=code", at.file("code")));
        drive(all, &format!("file={},format=raw,if=pflash,unit=1,id=vars", at.file("vars")));
        ["code", "vars"].map(|id| all.flash(id).unwrap())
    };
    let (one, two) = (Drives::default(), Drives::default());
    two.will_wait();
    let [_, vars] = ask(&one);
    let [code, later] = ask(&two);
    let read = |seat: &Seat| {
        let mut b = [0; 16];
        of_seat(seat).read(0, &mut b).map(|()| b[0]).map_err(|e| e.code)
    };
    assert_eq!(read(&code), Ok(7));
    assert!(read(&later).is_err());
    of_seat(&vars).write_through(0, &[6; 16]).unwrap();
    one.go_away(MOST).unwrap();
    assert!(read(&vars).is_err());
    two.come_back().unwrap();
    assert_eq!((read(&code), read(&later)), (Ok(7), Ok(6)));
}
