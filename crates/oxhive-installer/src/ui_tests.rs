use super::*;
use fontdue::{Font, FontSettings};

fn begin(lang: &str) -> Value {
    let k = [("us", "English (US)"), ("gb", "English (UK)"), ("es", "Spanish"), ("latam", "Spanish (Latin America)"), ("de", "German"), ("fr", "French"), ("it", "Italian"), ("pt", "Portuguese"), ("br", "Portuguese (Brazil)")];
    let steps = [("prepare", "Erasing and preparing the drive"), ("copy", "Copying the system"), ("check", "Checking what was written"), ("setup", "Setting it up"), ("start", "Making it able to start")];
    json!({"ok": {"language": lang, "languages": [("en", "English"), ("es", "Español")], "keyboard": if lang == "es" { "es" } else { "us" }, "keyboards": k, "steps": steps, "zones": zones(if lang == "es" { &["Madrid", "Islas Canarias"] } else { &["New York", "Chicago", "Los Angeles"] }, ""), "password_least": 10}})
}

/// With UTC, as when nothing was written.
fn zones(places: &[&str], zone: &str) -> Value {
    let mut rows: Vec<_> = places.iter().map(|p| json!({"id": format!("Example/{p}"), "name": p, "now": "13:42", "far": "UTC-5"})).collect();
    rows.push(json!({"id": "UTC", "name": "UTC", "now": "18:42", "far": "UTC"}));
    json!({"zone": zone, "proposed": false, "rows": rows, "more": 0, "nothing": ""})
}

fn found(places: &[&str], more: usize) -> Value {
    let mut z = zones(places, "");
    z["rows"].as_array_mut().unwrap().pop();
    (z["more"], z["nothing"]) = (json!(more), json!(if places.is_empty() { "Not found. Try a larger city nearby, or the country" } else { "" }));
    json!({"ok": z})
}

fn with_zone(lang: &str) -> Value {
    let mut b = begin(lang);
    b["ok"]["zones"]["zone"] = json!("UTC");
    b
}

fn drive(n: usize, name: &str, bus: &str, tb: u64, refused: &str, holds: &[&str], parts: &[(u64, &str)]) -> Value {
    let text = |b: u64| if b >= 1000 { format!("{:.1} TB", b as f64 / 1000.0) } else { format!("{b} GB") };
    let parts: Vec<_> = parts.iter().map(|p| json!({"size": p.0 * 1_000_000_000, "size_text": text(p.0), "what": p.1, "label": p.1.split('\'').nth(1).unwrap_or_default()})).collect();
    json!({"id": format!("/dev/x{n}"), "size": tb * 1_000_000_000, "size_text": text(tb), "name": name, "serial": format!("EX123456{n}"), "bus": bus, "refused": refused, "holds": holds, "parts": parts,
        "asks_for": if holds.is_empty() { Value::Null } else { json!("serial") }})
}

fn drives() -> Value {
    json!({"ok": [
        drive(0, "Example USB", "usb", 16, "the installer started from it, or it has its image or its answers", &["a file system iso9660"], &[]),
        drive(1, "Example NVMe 980", "nvme", 1000, "", &[], &[]),
        drive(2, "Example HDD 4000", "sata", 4000, "", &["a file system of Windows called 'Windows'", "a file system ext4 called 'photos'"], &[(480, "a file system of Windows called 'Windows'"), (2500, "a file system ext4 called 'photos'")]),
        drive(3, "Example SSD 8", "sata", 8, "it is too small: 17 GB are needed", &[], &[]),
    ]})
}

fn cards() -> Value {
    json!({"ok": [{"mac": "02:00:00:00:00:01", "name": "Example 10 Gb", "port": "eno1", "cable": true, "now": "192.0.2.57", "proposed": "oxhive-0001"}, {"mac": "02:00:00:00:00:02", "name": "Example 1 Gb", "port": "eno2", "cable": false, "now": "", "proposed": "oxhive-0002"}]})
}

fn plan() -> Value {
    let d = drives()["ok"].clone();
    json!({"ok": {"plan": "0123", "name": "node1", "keyboard": "English (US)", "zone": "Madrid (Europe/Madrid, UTC+1)", "network": "192.0.2.10/24, gateway 192.0.2.1, DNS 192.0.2.53", "card": cards()["ok"][0], "drives": [d[2]], "unused": "", "others": [d[0], d[1], d[3]]}})
}

/// What the others would be as the second one of the mirror.
fn seconds(all: &[(usize, &str, bool, &str)]) -> Value {
    json!({"ok": all.iter().map(|(n, why, alike, unused)| json!({"id": format!("/dev/x{n}"), "why": why, "alike": alike, "unused": unused})).collect::<Vec<_>>()})
}

/// What was asked, as install.py would hear it.
fn asked(ui: &mut Ui) -> Vec<Value> {
    std::mem::take(&mut ui.out)
}

fn write(ui: &mut Ui, text: &str) {
    text.chars().for_each(|c| ui.key(Key::Char(c)));
}

fn press(ui: &mut Ui, keys: &[Key]) {
    keys.iter().for_each(|k| ui.key(*k));
}

/// In the screen of the drives, with them in sight.
fn at_drives() -> Ui {
    let mut ui = Ui::new();
    ui.heard(with_zone("en")).unwrap();
    ui.focus = Stop::Next;
    ui.key(Key::Enter);
    ui.heard(drives()).unwrap();
    ui.out.clear();
    ui
}

fn at_access() -> Ui {
    let mut ui = at_drives();
    press(&mut ui, &[Key::Down, Key::Enter]);
    ui.heard(seconds(&[])).unwrap();
    ui.heard(cards()).unwrap();
    ui.key(Key::Enter);
    ui.heard(json!({"ok": null})).unwrap();
    ui.out.clear();
    ui
}

#[test]
fn from_the_first_question_to_the_end_with_only_the_keyboard() {
    let mut ui = Ui::new();
    assert_eq!(asked(&mut ui), [json!({"ask": "begin"})]);
    ui.heard(begin("en")).unwrap();
    press(&mut ui, &[Key::Down]);
    assert_eq!(asked(&mut ui), [json!({"ask": "language", "language": "es"})]);
    ui.heard(begin("es")).unwrap();
    assert_eq!(ui.begin.keyboard, "es", "the usual one of the language");
    press(&mut ui, &[Key::Tab, Key::Up, Key::Up]);
    // One at a time: the second waits for the answer of the first.
    assert_eq!(asked(&mut ui), [json!({"ask": "keyboard", "keyboard": "gb"})]);
    ui.heard(json!({"ok": zones(&["Madrid"], "")})).unwrap();
    press(&mut ui, &[Key::Tab]);
    assert_eq!((ui.focus, ui.may_go_on()), (Stop::Field(PLACE), false), "no time zone is taken for known");
    // Whoever writes fast does not wait for the answers.
    write(&mut ui, "me");
    assert_eq!(asked(&mut ui), [json!({"ask": "zones", "text": "m"}), json!({"ask": "zones", "text": "me"})]);
    ui.heard(found(&["Madrid", "Melilla"], 9)).unwrap();
    ui.key(Key::Enter);
    assert_eq!((ui.focus, asked(&mut ui)), (Stop::List(2), vec![]), "those are of the letter before");
    ui.heard(found(&["Bogotá (Medellín)"], 0)).unwrap();
    press(&mut ui, &[Key::BackTab, Key::Enter]);
    assert_eq!(asked(&mut ui), [json!({"ask": "zone", "zone": "Example/Bogotá (Medellín)"})]);
    ui.heard(json!({"ok": zones(&["Bogotá (Medellín)"], "Example/Bogotá (Medellín)")})).unwrap();
    assert!(ui.may_go_on());
    press(&mut ui, &[Key::Tab]);
    write(&mut ui, "@#");
    assert_eq!(ui.fields[PROBE], "@#");
    press(&mut ui, &[Key::Tab, Key::Enter]);
    assert_eq!(asked(&mut ui), [json!({"ask": "drives"})]);
    ui.heard(drives()).unwrap();
    press(&mut ui, &[Key::Down, Key::Down, Key::Enter]);
    assert_eq!((ui.at, asked(&mut ui)), (At::NotEmpty, vec![]));
    write(&mut ui, "4562");
    ui.key(Key::Enter);
    assert_eq!(asked(&mut ui), [json!({"ask": "accept", "drive": "/dev/x2", "words": "4562"})]);
    ui.heard(json!({"ok": null})).unwrap();
    assert_eq!(asked(&mut ui), [json!({"ask": "seconds", "drive": "/dev/x2"})]);
    // There is no other that can be chosen, so nothing is asked.
    ui.heard(seconds(&[])).unwrap();
    assert_eq!(asked(&mut ui), [json!({"ask": "cards"})]);
    ui.heard(cards()).unwrap();
    press(&mut ui, &[Key::Tab, Key::Down, Key::Tab]);
    write(&mut ui, "192.0.2.10/24");
    ui.key(Key::Tab);
    write(&mut ui, "192.0.2.1");
    ui.key(Key::Tab);
    write(&mut ui, "192.0.2.53, 192.0.2.54");
    ui.key(Key::Enter);
    let net = json!({"ask": "network", "address": "192.0.2.10/24", "gateway": "192.0.2.1", "dns": ["192.0.2.53", "192.0.2.54"]});
    assert_eq!(asked(&mut ui), std::slice::from_ref(&net));
    ui.heard(json!({"ok": null})).unwrap();
    assert_eq!((ui.at, ui.fields[NAME].as_str()), (At::Access, "oxhive-0001"));
    ui.key(Key::Tab);
    write(&mut ui, "a long password");
    ui.key(Key::Tab);
    write(&mut ui, "a long password");
    ui.key(Key::Enter);
    let sent = asked(&mut ui);
    assert_eq!((&sent[0]["ask"], &sent[0]["drives"], &sent[0]["words"], &sent[0]["dns"], &sent[0]["again"]), (&json!("plan"), &json!(["/dev/x2"]), &json!(["4562"]), &net["dns"], &json!("a long password")));
    ui.heard(plan()).unwrap();
    // Enter by itself does not erase.
    assert_eq!((ui.at, ui.focus), (At::Review, Stop::Back));
    press(&mut ui, &[Key::Right, Key::Enter]);
    assert_eq!(asked(&mut ui), [json!({"ask": "install", "plan": "0123"})]);
    ui.heard(json!({"ok": null})).unwrap();
    ui.heard(json!({"event": "step", "step": "copy", "done": 5, "of": 10})).unwrap();
    press(&mut ui, &[Key::Enter, Key::Escape]);
    assert_eq!((ui.at, asked(&mut ui)), (At::Progress, vec![]));
    ui.heard(json!({"event": "done", "address": "192.0.2.10", "may_change": false})).unwrap();
    ui.key(Key::Enter);
    assert_eq!(asked(&mut ui), [json!({"ask": "leave", "how": "reboot"})]);
    ui.heard(json!({"ok": null})).unwrap();
    assert!(ui.over);
}

#[test]
fn a_place_that_is_not_there_is_said() {
    let mut ui = Ui::new();
    ui.heard(with_zone("en")).unwrap();
    ui.focus = Stop::Field(PLACE);
    write(&mut ui, "x");
    assert!(!ui.may_go_on(), "until it is known");
    ui.heard(found(&[], 0)).unwrap();
    assert!(!ui.may_go_on() && !ui.stops().contains(&Stop::List(2)));
    ui.out.clear();
    ui.key(Key::Erase);
    ui.key(Key::Erase);
    assert_eq!(asked(&mut ui), [json!({"ask": "zones", "text": ""})], "the second did not change it");
    ui.heard(json!({"ok": zones(&[], "")})).unwrap();
    press(&mut ui, &[Key::Tab, Key::Down]);
    assert_eq!(asked(&mut ui), [json!({"ask": "zone", "zone": "UTC"})]);
}

#[test]
fn no_drive_is_chosen_for_anybody() {
    let mut ui = at_drives();
    assert!(ui.drive.is_none() && !ui.stops().contains(&Stop::Next));
    press(&mut ui, &[Key::Enter, Key::Enter, Key::Enter]);
    ui.next();
    assert!(ui.at != At::Network && ui.out.is_empty());
    let mut ui = at_drives();
    // The arrows skip those that cannot be used, and stop at the last one.
    press(&mut ui, &[Key::Down]);
    assert_eq!(ui.drive, Some(1));
    press(&mut ui, &[Key::Up]);
    assert_eq!(ui.drive, Some(1));
    press(&mut ui, &[Key::Down, Key::Down, Key::Down]);
    assert_eq!(ui.drive, Some(2));
    // Looking again forgets it.
    ui.key(Key::F5);
    ui.heard(drives()).unwrap();
    assert_eq!(ui.drive, None);
}

#[test]
fn a_mirror_of_two() {
    let mut ui = at_drives();
    press(&mut ui, &[Key::Down, Key::Enter]);
    assert_eq!(asked(&mut ui), [json!({"ask": "seconds", "drive": "/dev/x1"})]);
    ui.heard(seconds(&[(2, "", false, "3 TB")])).unwrap();
    // Neither one nor two is chosen for anybody.
    assert_eq!((ui.at, ui.second, ui.may_go_on()), (At::Second, None, false));
    press(&mut ui, &[Key::Down, Key::Enter]);
    assert_eq!((asked(&mut ui), ui.other().is_none()), (vec![json!({"ask": "cards"})], true), "only one");
    ui.heard(cards()).unwrap();
    ui.key(Key::Escape);
    assert_eq!(ui.at, At::Second);
    press(&mut ui, &[Key::Down, Key::Enter]);
    assert_eq!((ui.at, asked(&mut ui)), (At::SecondNotEmpty, vec![]));
    write(&mut ui, "4562");
    ui.key(Key::Enter);
    assert_eq!(asked(&mut ui), [json!({"ask": "accept", "drive": "/dev/x2", "words": "4562"})]);
    ui.heard(json!({"ok": null})).unwrap();
    assert_eq!(asked(&mut ui), [json!({"ask": "cards"})]);
    ui.heard(cards()).unwrap();
    ui.key(Key::Enter);
    ui.heard(json!({"ok": null})).unwrap();
    ui.fields[PASSWORD] = "a long password".into();
    ui.fields[AGAIN] = "a long password".into();
    ui.out.clear();
    ui.next();
    let sent = asked(&mut ui);
    assert_eq!((&sent[0]["drives"], &sent[0]["words"]), (&json!(["/dev/x1", "/dev/x2"]), &json!(["", "4562"])));
}

#[test]
fn one_that_cannot_go_with_the_first_is_not_chosen() {
    let mut ui = at_drives();
    press(&mut ui, &[Key::Down, Key::Enter]);
    ui.heard(seconds(&[(2, "its sectors are of 4096 bytes", false, "")])).unwrap();
    press(&mut ui, &[Key::Down, Key::Down, Key::Down]);
    assert_eq!(ui.second, Some(0));
    // If the first one is another, what was chosen for it does not count.
    press(&mut ui, &[Key::Escape, Key::Down, Key::Enter]);
    assert_eq!(ui.at, At::NotEmpty);
    write(&mut ui, "4562");
    ui.key(Key::Enter);
    ui.heard(json!({"ok": null})).unwrap();
    ui.heard(seconds(&[(1, "", true, "")])).unwrap();
    assert_eq!((ui.at, ui.second), (At::Second, None));
}

#[test]
fn a_drive_that_comes_or_goes_is_seen_by_itself() {
    let mut ui = at_drives();
    press(&mut ui, &[Key::Down]);
    let chosen = ui.drives[1].clone();
    ui.drives_changed();
    assert_eq!(asked(&mut ui), [json!({"ask": "drives"})]);
    // One more while it looks: it looks again, and only once.
    ui.drives_changed();
    assert!(ui.out.is_empty());
    let mut more = drives();
    more["ok"].as_array_mut().unwrap().insert(0, drive(9, "Example 9000", "sas", 9000, "", &[], &[]));
    ui.heard(more.clone()).unwrap();
    assert_eq!((ui.drive, ui.drives[2].id == chosen.id), (Some(2), true), "what a person chose stays, in its new place");
    assert_eq!(asked(&mut ui), [json!({"ask": "drives"})]);
    // With the same name and something else on it, it is not the one that was chosen.
    more["ok"][2]["serial"] = json!("OTHER");
    ui.heard(more).unwrap();
    assert_eq!((ui.drive, ui.may_go_on(), asked(&mut ui)), (None, false, vec![]));
    // In another page it waits until they are seen.
    press(&mut ui, &[Key::Down, Key::Down, Key::Down, Key::Enter]);
    assert_eq!(ui.at, At::NotEmpty);
    ui.drives_changed();
    assert!(ui.out.is_empty());
    ui.key(Key::Escape);
    assert_eq!((ui.at, asked(&mut ui)), (At::Drive, vec![json!({"ask": "drives"})]));
}

#[test]
fn passwords_have_to_be_the_same_and_long() {
    let mut ui = at_access();
    ui.key(Key::Tab);
    write(&mut ui, "short");
    ui.key(Key::Tab);
    write(&mut ui, "short");
    ui.key(Key::Enter);
    assert!(ui.out.is_empty() && !ui.may_go_on());
    write(&mut ui, " and more");
    assert!(!ui.may_go_on());
    ui.focus = Stop::Field(PASSWORD);
    write(&mut ui, " and more");
    assert!(ui.may_go_on());
    // What install.py refuses is shown, and nothing moves.
    ui.next();
    ui.heard(json!({"error": "cannot be the name of a node"})).unwrap();
    assert_eq!((ui.at, ui.why.as_str()), (At::Access, "cannot be the name of a node"));
}

#[test]
fn what_is_not_understood_ends_it() {
    assert!(Ui::new().heard(json!({"ok": 1})).is_err());
    assert!(Ui::new().heard(json!({"error": "x"})).is_err());
    let mut ui = at_drives();
    assert!(ui.heard(json!({"ok": null})).is_err(), "nobody asked");
}

/// Any letter of the system where the tests run.
fn fonts() -> [Font; 2] {
    let of = |all: &[&str]| all.iter().find_map(|p| Font::from_bytes(std::fs::read(p).ok()?, FontSettings::default()).ok()).expect("install fonts-dejavu-core");
    let normal = of(&["/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf", "C:/Windows/Fonts/segoeui.ttf"]);
    let strong = of(&["/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf", "C:/Windows/Fonts/seguisb.ttf"]);
    [normal, strong]
}

/// Each screen, with a name for its picture.
fn all(lang: &str) -> Vec<(&'static str, Ui)> {
    let say = |mut ui: Ui| {
        ui.begin.language = lang.into();
        ui
    };
    let fields = |mut ui: Ui, all: &[(usize, &str)]| {
        all.iter().for_each(|(f, t)| ui.fields[*f] = t.to_string());
        ui
    };
    let mut language = Ui::new();
    language.heard(begin(lang)).unwrap();
    let place = |text: &str, z: Value| {
        let mut ui = Ui::new();
        ui.heard(begin(lang)).unwrap();
        ui.focus = Stop::Field(PLACE);
        ui.fields[PLACE] = text.into();
        ui.begin.zones = serde_json::from_value(z).unwrap();
        ui
    };
    let mut proposed = zones(&["Berlin"], "Example/Berlin");
    proposed["proposed"] = json!(true);
    let long = "Guadalajara (Guadalajara de Buga, a city with a very long name)";
    let more = found(&[long, "Madrid (Guadalajara)", "Ciudad de México", "Puerto Rico"], 12)["ok"].clone();
    let mut chosen = at_drives();
    press(&mut chosen, &[Key::Down, Key::Down]);
    let mut not_empty = at_drives();
    press(&mut not_empty, &[Key::Down, Key::Down, Key::Enter]);
    let mut doubt = at_drives();
    let mut unsure = drive(1, "Example USB", "usb", 32, "", &["perhaps the installer itself: it is not known from which drive it started", "a file system iso9660 called 'OXHIVE_INSTALL'"], &[]);
    unsure["asks_for"] = json!("whole");
    doubt.key(Key::F5);
    doubt.heard(json!({"ok": [unsure]})).unwrap();
    press(&mut doubt, &[Key::Down, Key::Enter]);
    assert_eq!(doubt.at, At::NotEmpty);
    let second = |all: &[(usize, &str, bool, &str)], keys: &[Key]| {
        let mut ui = at_drives();
        press(&mut ui, &[Key::Down, Key::Enter]);
        ui.heard(seconds(all)).unwrap();
        press(&mut ui, keys);
        ui
    };
    let mut second_of_many = at_drives();
    let of = (0..24).map(|n| if n % 5 == 3 { drives()["ok"][2].clone() } else { drive(n, "Example 9000", "sas", 9000, "", &[], &[]) }).enumerate().map(|(n, mut d)| { d["id"] = json!(format!("/dev/x{n}")); d }).collect::<Vec<_>>();
    second_of_many.key(Key::F5);
    second_of_many.heard(json!({"ok": of})).unwrap();
    press(&mut second_of_many, &[Key::Down, Key::Enter]);
    second_of_many.heard(seconds(&(1..24).map(|n| (n, if n % 7 == 6 { "its sectors are of 4096 bytes, and those of the other one of 512: what one writes in one step, the other does not" } else { "" }, n % 5 != 3, if n % 5 == 3 { "5 TB" } else { "" })).collect::<Vec<_>>())).unwrap();
    press(&mut second_of_many, &[Key::Down; 14]);
    let mut many = at_drives();
    let of = (0..24).map(|n| if n % 5 == 3 { drives()["ok"][2].clone() } else { drive(n, "Example 9000", "sas", 9000, "", &[], &[]) }).collect::<Vec<_>>();
    many.key(Key::F5);
    many.heard(json!({"ok": of})).unwrap();
    let mut network = at_access();
    network.go(At::Network);
    let mut fixed = at_access();
    fixed.go(At::Network);
    fixed.fixed = true;
    fixed.focus = Stop::Field(GATEWAY);
    let mut review = at_access();
    review.go(At::Review);
    review.plan = serde_json::from_value(plan()["ok"].clone()).ok();
    let mut review_two = at_access();
    review_two.go(At::Review);
    let mut two = plan()["ok"].clone();
    let full = two["drives"][0].clone();
    two["drives"] = json!([full, full]);
    two["unused"] = json!("3 TB");
    review_two.plan = serde_json::from_value(two).ok();
    let mut progress = at_access();
    progress.plan = review.plan.clone();
    progress.heard(json!({"event": "step", "step": "copy", "done": 812u64 << 20, "of": 1480u64 << 20})).unwrap();
    let end = |address: &str, may: bool| {
        let mut ui = at_access();
        ui.heard(json!({"event": "done", "address": address, "may_change": may})).unwrap();
        ui
    };
    let mut stopped = at_access();
    stopped.heard(json!({"event": "stopped", "why": "The drive did not keep what was written to it: /usr/lib/x is not the same. It may be failing"})).unwrap();
    let mut wrong = at_access();
    wrong.why = "'Node' cannot be the name of a node: lowercase letters, digits and hyphens, up to 63".into();
    vec![
        ("1-language", say(language)),
        ("1-zone-proposed", say(place("", proposed))),
        ("1-zone-found", say(place("medell", zones(&["Bogotá (Medellín)"], "Example/Bogotá (Medellín)")))),
        ("1-zone-more", say(place("g", more))),
        ("1-zone-nothing", say(place("atlantis", found(&[], 0)["ok"].clone()))),
        ("2-drive", say(at_drives())),
        ("2-drive-chosen", say(chosen)),
        ("2-drive-many", say(many)),
        ("3-not-empty", say(fields(not_empty, &[(WORDS, "45")]))),
        ("3-which-drive", say(fields(doubt, &[(WORDS, "EX12")]))),
        ("3-second", say(second(&[(2, "", true, "")], &[]))),
        ("3-second-chosen", say(second(&[(2, "", false, "3 TB")], &[Key::Down, Key::Down]))),
        ("3-second-cannot", say(second(&[(2, "its sectors are of 4096 bytes, and those of the other one of 512: what one writes in one step, the other does not", false, "")], &[Key::Down]))),
        ("3-second-many", say(second_of_many)),
        ("3-second-not-empty", say(fields(second(&[(2, "", true, "")], &[Key::Down, Key::Down, Key::Enter]), &[(SECOND_WORDS, "45")]))),
        ("4-network", say(network)),
        ("4-network-fixed", say(fields(fixed, &[(ADDRESS, "192.0.2.10/24")]))),
        ("5-access", say(fields(wrong, &[(PASSWORD, "a long password"), (AGAIN, "a long")]))),
        ("6-review", say(review)),
        ("6-review-two", say(review_two)),
        ("7-progress", say(progress)),
        ("8-ready", say(end("192.0.2.10", false))),
        ("8-ready-dhcp", say(end("192.0.2.57", true))),
        ("8-ready-nothing", say(end("", true))),
        ("9-stopped", say(stopped)),
    ]
}

/// With OXHIVE_PICTURES=FOLDER it leaves them there, to be looked at.
#[test]
fn everything_fits_in_the_screen() {
    let fonts = fonts();
    assert!(Canvas::new(640, 480, fonts.clone()).is_none(), "too small: in text");
    for (w, h) in [(1024, 768), (800, 600), (1280, 800), (1920, 1080), (3840, 2160)] {
        for lang in ["en", "es"] {
            let mut c = Canvas::new(w, h, fonts.clone()).unwrap();
            for (name, mut ui) in all(lang) {
                ui.draw(&mut c);
                let row = ((c.size().1 - 70.0) * c.scale) as usize;
                assert!(c.pixels[row * w..(row + 1) * w].iter().all(|p| *p == BACK), "{name} ({lang}, {w}x{h}) runs over the buttons");
                if let Ok(to) = std::env::var("OXHIVE_PICTURES") {
                    let mut ppm = format!("P6 {w} {h} 255\n").into_bytes();
                    c.pixels.iter().for_each(|p| ppm.extend(&p.to_be_bytes()[1..]));
                    std::fs::write(format!("{to}/{name}-{lang}-{w}.ppm"), ppm).unwrap();
                }
            }
        }
    }
}

#[test]
fn with_the_mouse() {
    let fonts = fonts();
    let mut c = Canvas::new(1024, 768, fonts).unwrap();
    let mut ui = at_drives();
    ui.draw(&mut c);
    let click = |ui: &mut Ui, s: Spot| {
        let (r, _) = *ui.spots.iter().find(|x| x.1 == s).unwrap();
        ui.click(r.x + r.w / 2.0, r.y + r.h / 2.0)
    };
    // One that cannot be used has nowhere to be clicked, and Continue does nothing yet.
    assert!(!ui.spots.iter().any(|s| s.1 == Spot::Row(0, 0)));
    click(&mut ui, Spot::Only(Stop::Next));
    assert_eq!((ui.at, ui.out.len()), (At::Drive, 0));
    click(&mut ui, Spot::Row(0, 2));
    click(&mut ui, Spot::Only(Stop::Next));
    assert_eq!(ui.at, At::NotEmpty);
    // Many of them: the arrows bring the chosen one into sight.
    let (_, mut many) = all("en").into_iter().find(|s| s.0 == "2-drive-many").unwrap();
    for _ in 0..24 {
        many.draw(&mut c);
        many.key(Key::Down);
        many.draw(&mut c);
        let n = many.drive.unwrap();
        assert!(many.spots.iter().any(|s| s.1 == Spot::Row(0, n)), "drive {n} is chosen out of sight");
    }
}

/// As a phone would: from the pixels, on the smallest screen and with the longest address, by a decoder that is not ours.
#[test]
fn the_code_leads_to_the_page() {
    let fonts = fonts();
    for (w, h) in [(800, 600), (1024, 768), (1280, 800), (3840, 2160)] {
        let mut c = Canvas::new(w, h, fonts.clone()).unwrap();
        for (address, page) in [
            ("192.0.2.10", "https://192.0.2.10:8443"),
            ("2001:db8::1", "https://[2001:db8::1]:8443"),
            ("2001:db8:1234:5678:9abc:def0:1234:5678", "https://[2001:db8:1234:5678:9abc:def0:1234:5678]:8443"),
        ] {
            let mut ui = at_access();
            ui.heard(json!({"event": "done", "address": address, "may_change": true})).unwrap();
            ui.draw(&mut c);
            assert!(c.written.iter().any(|t| t == page), "{page} is not written");
            let grey = |x: usize, y: usize| {
                let p = c.pixels[y * w + x];
                (((p >> 16 & 255) * 3 + (p >> 8 & 255) * 6 + (p & 255)) / 10) as u8
            };
            let mut seen = rqrr::PreparedImage::prepare_from_greyscale(w, h, grey);
            let grids = seen.detect_grids();
            let read: Vec<_> = grids.iter().map(|g| g.decode().map(|d| d.1)).collect();
            assert!(matches!(&read[..], [Ok(t)] if t == page), "{w}x{h}: {read:?}, and it is {page}");
        }
    }
}
