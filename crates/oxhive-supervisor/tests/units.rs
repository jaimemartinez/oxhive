//! What every unit of packaging/systemd has so that none stays off for ever after failing some times in a row.

use std::path::Path;

/// The lines of a section, without comments.
fn section<'a>(text: &'a str, name: &str) -> Vec<&'a str> {
    text.lines().skip_while(|l| *l != name).skip(1).take_while(|l| !l.starts_with('[')).filter(|l| !l.starts_with('#')).collect()
}

fn value<'a>(lines: &[&'a str], key: &str) -> Option<&'a str> {
    lines.iter().rev().find_map(|l| l.strip_prefix(key)?.strip_prefix('='))
}

#[test]
fn no_unit_stops_trying() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packaging/systemd");
    let mut seen = 0;
    for file in std::fs::read_dir(dir).unwrap() {
        let path = file.unwrap().path();
        if path.extension().is_none_or(|e| e != "service") {
            continue;
        }
        seen += 1;
        let (name, text) = (path.display(), std::fs::read_to_string(&path).unwrap());
        let (unit, service) = (section(&text, "[Unit]"), section(&text, "[Service]"));
        // In the other section systemd does not read it.
        assert_eq!(value(&unit, "StartLimitIntervalSec"), Some("0"), "{name}");
        if value(&service, "Type") == Some("oneshot") {
            continue;
        }
        assert!(matches!(value(&service, "Restart"), Some("on-failure" | "always")), "{name}");
        // Without a wait it would take a whole processor, and end the socket that starts it. The replicated disks wait less: until they
        // are back, the machines that use them are stopped.
        let wait: u32 = value(&service, "RestartSec").and_then(|w| w.parse().ok()).unwrap_or_else(|| panic!("{name}: without RestartSec in seconds"));
        assert!((1..=10).contains(&wait), "{name}: {wait}");
    }
    assert!(seen >= 15, "{seen}");
}
