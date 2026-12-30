// Own
//! Any text given as a name, as options, as an object or as JSON is read or refused, and what is read is written and read again the same.
//!
//!     cargo +nightly fuzz run options -- -max_total_time=300

#![no_main]

use libfuzzer_sys::fuzz_target;
use oxhive_blocks::options::{Flat, Opts, Value, create, flat, json, keyval, number, objects, opts};

fuzz_target!(|bytes: &[u8]| {
    let Some((&kind, bytes)) = bytes.split_first() else { return };
    if kind % 4 == 0 {
        // In pieces or whole, the same first value or the same fault.
        let whole = json::parse(bytes);
        if let Ok(v) = &whole {
            // The first time -0.0 becomes -0, which is a whole number, and that one 0.
            let line = json::line(v);
            let line = json::line(&json::parse(line.as_bytes()).unwrap());
            assert_eq!(json::line(&json::parse(line.as_bytes()).unwrap()), line);
            assert_eq!(json::line(&json::parse(json::lines(v).as_bytes()).unwrap()), line);
        }
        let mut reader = json::Reader::new();
        let mut all = Vec::new();
        for part in bytes.chunks(1 + usize::from(kind) / 4) {
            reader.push(part);
            while let Some(v) = reader.next() {
                all.push(v);
            }
        }
        reader.end();
        while let Some(v) = reader.next() {
            all.push(v);
        }
        if let Ok(v) = &whole {
            assert_eq!(all.len(), 1);
            assert_eq!(all[0].as_ref().map(json::line), Ok(json::line(v)));
        } else if let Some(Err(e)) = all.first() {
            assert_eq!(Err(e), whole.as_ref().map(|_| ()));
        }
        return;
    }
    let Ok(text) = std::str::from_utf8(bytes) else { return };
    match kind % 4 {
        1 => {
            _ = flat::shown(text);
            if let Ok(Some(f)) = Flat::of_name(&format!("json:{text}")) {
                _ = f.clone().children("a");
                _ = f.clone().child("file");
                if let Ok(Value::Object(tree)) = f.clone().tree() {
                    _ = Flat::of_tree(&tree);
                }
                let again = Flat::of_name(&flat::json_name(&f.iter().map(|(k, v)| (k, v.clone())).collect())).unwrap().unwrap();
                let twice = Flat::of_name(&json_of(&again)).unwrap().unwrap();
                assert_eq!(json_of(&twice), json_of(&again));
            }
        }
        2 => {
            let written = |o: &Opts| o.all.iter().map(|(k, v)| format!("{k}={}", opts::escaped(v))).collect::<Vec<_>>().join(",");
            if let Ok(o) = Opts::parse(text, Some("file")) {
                if o.all.iter().all(|(k, _)| k != "id") {
                    assert_eq!(Opts::parse(&written(&o), None).unwrap().all, o.all);
                }
                _ = Flat::from(&o).tree();
            }
            _ = flat::shown_options(text);
            _ = create::joined(&[text]);
            if let Ok(n) = number::bytes(text) {
                assert_eq!(number::bytes(&n.to_string()), Ok(n));
            }
            _ = (number::whole(text), number::signed(text));
        }
        _ => {
            _ = keyval::parse_or_json(text, Some("qom-type"));
            _ = objects::read(text);
        }
    }
});

fn json_of(f: &Flat) -> String {
    flat::json_name(&f.iter().map(|(k, v)| (k, v.clone())).collect())
}
