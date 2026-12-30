//! That every module of the page can be loaded. A browser puts them all together before running any, so with a
//! name that is there twice, or that nobody exports, no page opens at all.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

#[derive(Default)]
struct Module {
    /// Of which file, what it is called there and here.
    imports: Vec<(String, String, String)>,
    exports: BTreeSet<String>,
    /// Everything with a name at its top level, as many times as it is given one.
    names: Vec<String>,
}

fn word(s: &str) -> String {
    s.trim_start().chars().take_while(|c| c.is_alphanumeric() || "_$".contains(*c)).collect()
}

/// `a, b as c`: each one with the name before and after.
fn list(s: &str) -> Vec<(String, String)> {
    let one = |p: &str| p.split_once(" as ").map_or((p.trim().into(), p.trim().into()), |(a, b)| (a.trim().into(), b.trim().into()));
    s.split(',').filter(|p| !p.trim().is_empty()).map(one).collect()
}

fn read(name: &str, text: &str) -> Module {
    let mut m = Module::default();
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("import ") {
            // One written in another way would go unseen.
            let parts = rest.strip_prefix('{').and_then(|r| r.split_once("} from \"./")).and_then(|(l, f)| Some((l, f.strip_suffix("\";")?)));
            let (names, from) = parts.unwrap_or_else(|| panic!("{name}: this test does not understand {line}"));
            for (there, here) in list(names) {
                m.names.push(here.clone());
                m.imports.push((from.into(), there, here));
            }
            continue;
        }
        if let Some(l) = line.strip_prefix("export {") {
            m.exports.extend(list(l.split('}').next().unwrap()).into_iter().map(|x| x.1));
            continue;
        }
        if line.starts_with("export default ") {
            m.exports.insert("default".into());
            continue;
        }
        let (exported, rest) = line.strip_prefix("export ").map_or((false, line), |r| (true, r));
        let rest = rest.strip_prefix("async ").unwrap_or(rest);
        let Some(rest) = ["function* ", "function ", "const ", "let ", "class "].iter().find_map(|k| rest.strip_prefix(k)) else {
            assert!(!exported, "{name}: this test does not understand {line}");
            continue;
        };
        let given = match rest.strip_prefix('{') {
            Some(l) => list(l.split('}').next().unwrap()).into_iter().map(|x| word(x.1.rsplit(':').next().unwrap())).collect(),
            None => vec![word(rest)],
        };
        let given: Vec<_> = given.into_iter().filter(|w| !w.is_empty()).collect();
        if exported {
            m.exports.extend(given.iter().cloned());
        }
        m.names.extend(given);
    }
    m
}

/// What keeps them from being loaded.
fn wrong(all: &BTreeMap<String, Module>) -> Vec<String> {
    let mut out = vec![];
    for (file, m) in all {
        let mut seen = BTreeSet::new();
        out.extend(m.names.iter().filter(|n| !seen.insert(*n)).map(|n| format!("{file} has two things called {n}")));
        for (from, there, _) in &m.imports {
            match all.get(from) {
                None => out.push(format!("{file} asks for {from}, which does not exist")),
                Some(f) if !f.exports.contains(there) => out.push(format!("{file} asks {from} for {there}, which it does not export")),
                _ => {}
            }
        }
    }
    out
}

#[test]
fn every_module_can_be_loaded() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut all = BTreeMap::new();
    for f in std::fs::read_dir(root.join("ui")).unwrap() {
        let path = f.unwrap().path();
        let name = path.file_name().unwrap().to_str().unwrap().to_string();
        if name.ends_with(".js") {
            all.insert(name.clone(), read(&name, &std::fs::read_to_string(&path).unwrap()));
        }
    }
    assert!(all.len() > 40 && !all["pages.js"].imports.is_empty());
    assert_eq!(wrong(&all), Vec::<String>::new());
    // And the server has them.
    let routes = std::fs::read_to_string(root.join("src/api.rs")).unwrap();
    for name in all.keys() {
        assert!(routes.contains(&format!("(\"/{name}\"")) && routes.contains(&format!("include_str!(\"../ui/{name}\")")), "{name} is not served");
    }
}

/// What puts a text in the page as something else than text.
const NOT_TEXT: [&str; 9] = ["innerHTML", "outerHTML", "insertAdjacentHTML", "document.write", "createContextualFragment", "srcdoc", "eval(", "new Function", "javascript:"];

fn not_text(text: &str) -> Vec<&'static str> {
    NOT_TEXT.into_iter().filter(|w| text.contains(w)).collect()
}

#[test]
fn what_is_shown_is_always_text() {
    let mut seen = 0;
    for f in std::fs::read_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("ui")).unwrap() {
        let path = f.unwrap().path();
        if path.extension().is_some_and(|e| e == "js" || e == "html") {
            assert_eq!(not_text(&std::fs::read_to_string(&path).unwrap()), Vec::<&str>::new(), "{}", path.display());
            seen += 1;
        }
    }
    assert!(seen > 40);
    assert_eq!(not_text("el.innerHTML = name;"), ["innerHTML"]);
}

#[test]
fn what_cannot_be_loaded_is_seen() {
    let page = |text: &str| {
        let a = "export function page() {}\nexport const { left, right } = both();\nconst mine = 1;";
        wrong(&[("a.js".to_string(), read("a.js", a)), ("b.js".to_string(), read("b.js", text))].into())
    };
    assert!(page("import { page as one, left } from \"./a.js\";\nimport { page } from \"./a.js\";").is_empty());
    for (text, why) in [
        ("import { page } from \"./a.js\";\nimport { page } from \"./a.js\";", "two things called page"),
        ("import { page } from \"./a.js\";\nasync function page() {}", "two things called page"),
        ("import { mine } from \"./a.js\";", "does not export"),
        ("import { page } from \"./c.js\";", "does not exist"),
    ] {
        let said = page(text);
        assert!(said.len() == 1 && said[0].contains(why), "{said:?}");
    }
}
