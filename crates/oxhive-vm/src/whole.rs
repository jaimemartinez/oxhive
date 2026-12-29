//! The page in one file. It is written in a hundred modules, and each one says which others it needs: a browser that asks for them one after
//! another waits for the network once for every step of that chain, on every load. Here they are put together the first time that somebody
//! asks, compressed, and with a name that changes when they do, so that a browser keeps it and never asks for it again.
//!
//! Each module becomes a function that stops halfway: first it gives its functions, as a browser does before it runs anything, then it takes
//! what it needs from the others, and then it runs. That is why some of them can need each other. How a module writes what it takes and
//! gives is always the same, and the tests see that no line of another kind gets in.

use crate::{api::App, tls::Secured, users_api};
use axum::{
    extract::State,
    http::{HeaderMap, HeaderValue, header},
    response::{IntoResponse, Response},
};
use flate2::{Compression, write::GzEncoder};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write as _,
    io::Write as _,
    sync::LazyLock,
};

include!(concat!(env!("OUT_DIR"), "/files.rs"));
/// It goes alone: it runs in a worker.
const APART: &str = "screen-worker.js";
const FIRST: &str = "app.js";
const INDEX: &str = include_str!("../ui/index.html");
const STYLES: [&str; 2] = [include_str!("../ui/style.css"), include_str!("../ui/screen.css")];

struct Kept {
    path: String,
    mime: &'static str,
    plain: String,
    small: Vec<u8>,
}

impl Kept {
    fn new(kind: &str, mime: &'static str, plain: String) -> Kept {
        let hex: String = Sha256::digest(&plain)[..8].iter().map(|b| format!("{b:02x}")).collect();
        let mut z = GzEncoder::new(Vec::new(), Compression::best());
        z.write_all(plain.as_bytes()).expect("a text always takes more");
        Kept { path: format!("/whole/{hex}.{kind}"), mime, plain, small: z.finish().expect("a text always takes more") }
    }
}

static SCRIPT: LazyLock<Kept> = LazyLock::new(|| Kept::new("js", "text/javascript; charset=utf-8", together(FILES)));
static STYLE: LazyLock<Kept> = LazyLock::new(|| Kept::new("css", "text/css; charset=utf-8", STYLES.join("\n")));
static PAGE: LazyLock<String> = LazyLock::new(|| {
    INDEX
        .replace("  <link rel=\"stylesheet\" href=\"/screen.css\">\n", "")
        .replace("\"/style.css\"", &format!("\"{}\"", STYLE.path))
        .replace("\"/app.js\"", &format!("\"{}\"", SCRIPT.path))
});

/// What `refresh` of app.js asks for the first time, for whoever sees the whole node. Said here, it comes at the same time as the page and not
/// after it: with a network that takes long to answer, that is a second less.
const SOON: [&str; 9] = ["node", "vms", "tasks", "containers", "cluster", "modules", "nodes", "alerts", "fleet"];

pub(crate) async fn page(State(app): State<App>, secure: Secured, headers: HeaderMap) -> Response {
    let mut page = PAGE.clone();
    // To the others some of them are refused, and each refusal goes to the audit log.
    if users_api::sees_all(&app.auth, &headers, secure) {
        let all: String = SOON.iter().map(|p| format!("  <link rel=\"preload\" href=\"/api/{p}\" as=\"fetch\" crossorigin>\n")).collect();
        page = page.replacen("</head>", &format!("{all}</head>"), 1);
    }
    ([(header::CONTENT_TYPE, "text/html; charset=utf-8")], page).into_response()
}

/// Of another version there is nothing: who has it open goes on with what it has, and a new load gets the new names.
pub(crate) async fn part(axum::extract::Path(name): axum::extract::Path<String>, headers: HeaderMap) -> Response {
    let Some(k) = [&*SCRIPT, &*STYLE].into_iter().find(|k| k.path.strip_prefix("/whole/") == Some(name.as_str())) else {
        return axum::http::StatusCode::NOT_FOUND.into_response();
    };
    let mut res = if crate::light::takes_gzip(&headers) {
        ([(header::CONTENT_ENCODING, "gzip")], k.small.as_slice()).into_response()
    } else {
        k.plain.as_str().into_response()
    };
    for (name, value) in [(header::CONTENT_TYPE, k.mime), (header::CACHE_CONTROL, "public, max-age=31536000, immutable"), (header::VARY, "accept-encoding")] {
        res.headers_mut().insert(name, HeaderValue::from_static(value));
    }
    res
}

/// `import { a, b as c } from "./x.js";`: the file and what is between the braces.
fn taken(line: &str) -> Option<(&str, &str)> {
    let (names, from) = line.strip_prefix("import {")?.split_once("} from \"./")?;
    Some((from.strip_suffix("\";")?, names))
}

/// As it is there, and as it is called here.
fn names(list: &str) -> impl Iterator<Item = (&str, &str)> {
    list.split(',').map(str::trim).filter(|n| !n.is_empty()).map(|n| n.split_once(" as ").unwrap_or((n, n)))
}

/// The name that begins there.
fn word(t: &str) -> &str {
    &t[..t.find(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '$')).unwrap_or(t.len())]
}

/// `await import("./x.js")`, which is asked for only when it is needed: the file.
const LATER: &str = "import(\"./";

/// Each one after those that it needs, as far as they do not need each other.
fn visit<'a>(name: &'a str, files: &BTreeMap<&'a str, &'a str>, seen: &mut BTreeSet<&'a str>, order: &mut Vec<&'a str>) {
    if !seen.insert(name) {
        return;
    }
    for (from, _) in files[name].lines().filter_map(taken) {
        visit(from, files, seen, order);
    }
    order.push(name);
}

fn together(all: &[(&str, &str)]) -> String {
    let files: BTreeMap<&str, &str> = all.iter().copied().filter(|(n, _)| *n != APART).collect();
    let (mut seen, mut order) = (BTreeSet::new(), Vec::new());
    visit(FIRST, &files, &mut seen, &mut order);
    for name in files.keys().copied() {
        visit(name, &files, &mut seen, &mut order);
    }
    let at: BTreeMap<&str, usize> = order.iter().enumerate().map(|(i, n)| (*n, i)).collect();
    // What the others take of each one. Of those that are asked for later, `const { a } = await import(…)`.
    let mut wants: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    for text in files.values() {
        for line in text.lines() {
            if let Some((from, list)) = taken(line) {
                wants.entry(from).or_default().extend(names(list).map(|(there, _)| there));
            }
            if let Some((before, after)) = line.split_once(LATER)
                && let Some((list, _)) = before.split_once("const {").and_then(|(_, l)| l.split_once('}'))
                && let Some((from, _)) = after.split_once('"')
            {
                wants.entry(from).or_default().extend(names(list).map(|(there, _)| there));
            }
        }
    }
    let mut out = String::with_capacity(files.values().map(|t| t.len()).sum::<usize>() + 64 * 1024);
    out.push_str("const $x=[],$g=[];\n");
    for name in &order {
        let (mut early, mut late, mut body, mut takes, mut here) = (BTreeSet::new(), String::new(), String::new(), String::new(), Vec::new());
        let mut note = false;
        for line in files[name].lines() {
            if let Some((from, list)) = taken(line) {
                let pairs: Vec<String> = names(list).map(|(there, mine)| format!("{there}:{mine}")).collect();
                here.extend(names(list).map(|(_, mine)| mine));
                let _ = write!(takes, "({{{}}}=$x[{}]);", pairs.join(","), at[from]);
                continue;
            }
            // What is only for whoever reads the code. On a slow network, a page a little larger waits for the network once more.
            if note || line.trim_start().starts_with("/**") {
                note = !line.trim_end().ends_with("*/");
                continue;
            }
            if line.trim_start().starts_with("//") {
                continue;
            }
            if let Some(rest) = line.strip_prefix("export default ") {
                late.push_str("default:$default,");
                let _ = writeln!(body, "const $default = {rest}");
                continue;
            }
            // Its names are among those that the others want.
            if line.starts_with("export {") {
                continue;
            }
            let rest = line.strip_prefix("export ").unwrap_or(line);
            if rest.len() != line.len()
                && let Some(f) = rest.strip_prefix("async ").unwrap_or(rest).strip_prefix("function")
            {
                early.insert(word(f.trim_start_matches(['*', ' '])));
            }
            let mut rest = rest;
            while let Some((before, after)) = rest.split_once(LATER) {
                let Some((from, after)) = after.split_once("\")") else { break };
                let _ = write!(body, "{before}Promise.resolve($x[{}])", at[from]);
                rest = after;
            }
            body.push_str(rest);
            body.push('\n');
        }
        for n in wants.get(name).into_iter().flatten().filter(|n| **n != "default" && !early.contains(*n)) {
            let _ = write!(late, "{n},");
        }
        let early: Vec<&str> = early.into_iter().collect();
        let mine = if here.is_empty() { String::new() } else { format!("let {};", here.join(",")) };
        let _ = write!(out, "$g.push(function*(){{const $e=$x[{}]={{{}}};{mine}yield()=>{{{takes}}};\n{body}Object.assign($e,{{{late}}});}}());\n", at[name], early.join(","));
    }
    out.push_str("{const f=$g.map((g)=>g.next().value),all=()=>f.forEach((x)=>x());all();for(const g of $g){g.next();all();}}\n");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_that_takes_or_gives_is_left_in_the_page() {
        for (name, text) in FILES {
            for line in text.lines() {
                assert!(!line.starts_with("import ") || taken(line).is_some(), "{name}: each `import` in one line, by its names, and from \"./FILE.js\": {line}");
                let known = ["export function ", "export async function ", "export function* ", "export async function* ", "export const ", "export let ", "export class ", "export default ", "export { "];
                assert!(!line.starts_with("export") || known.iter().any(|k| line.starts_with(k)), "{name}: an `export` that is not known: {line}");
                assert!(!line.starts_with("export default ") || !line.contains("function"), "{name}: what is given without a name is a value: {line}");
            }
        }
        // A comment that ended in the middle of a line would take the rest of it away.
        for (name, text) in FILES {
            let mut note = false;
            for line in text.lines() {
                if note || line.trim_start().starts_with("/**") {
                    assert!(line.find("*/").is_none_or(|i| line[i + 2..].trim().is_empty()), "{name}: something after a comment in its line: {line}");
                    note = !line.contains("*/");
                }
            }
            assert!(!note, "{name}: a comment without an end");
        }
        let whole = together(FILES);
        assert!(!whole.lines().any(|l| l.trim_start().starts_with("/**")), "a comment is left");
        assert!(!whole.lines().any(|l| l.starts_with("import ") || l.starts_with("export ") || l.contains(LATER)), "a line of a module is left");
    }

    #[test]
    fn those_that_need_each_other_get_what_they_need() {
        let out = together(&[
            ("app.js", "// It says hello.\n/** And hello\n * again. */\nimport { b, c as d } from \"./b.js\";\nexport const a = 1;\nexport function f() { return b + d; }"),
            ("b.js", "import { f } from \"./app.js\";\nexport const c = 2, b = 3;\nexport { later };\nconst later = async () => { const { z } = await import(\"./z.js\"); return z + f(); };"),
            ("z.js", "export const z = 4, not = 5;"),
        ]);
        assert!(out.contains("const $e=$x[0]={};let f;yield()=>{({f:f}=$x[1]);};\nconst c = 2, b = 3;"), "{out}");
        assert!(out.contains("const $e=$x[1]={f};let b,d;yield()=>{({b:b,c:d}=$x[0]);};\nconst a = 1;"), "{out}");
        assert!(out.contains("Object.assign($e,{b,c,});"), "{out}");
        assert!(out.contains("const { z } = await Promise.resolve($x[2])"), "{out}");
        assert!(out.contains("Object.assign($e,{z,});") && !out.contains("hello"), "{out}");
    }

    #[test]
    fn the_page_asks_for_the_names_that_there_are() {
        assert!(PAGE.contains(&format!("src=\"{}\"", SCRIPT.path)) && PAGE.contains(&format!("href=\"{}\"", STYLE.path)));
        assert!(!PAGE.contains("app.js") && !PAGE.contains("screen.css"));
    }

    #[test]
    fn what_comes_with_the_page_is_what_it_asks_for() {
        let app = FILES.iter().find(|(n, _)| *n == "app.js").unwrap().1;
        let keys = app.lines().find(|l| l.trim_start().starts_with("const keys = [")).unwrap();
        let mut asked: Vec<&str> = keys.split('"').skip(1).step_by(2).collect();
        let mut soon = SOON.to_vec();
        asked.sort();
        soon.sort();
        assert_eq!(asked, soon, "what is asked for twice costs more than not saying it");
    }

    #[tokio::test]
    async fn it_is_kept_by_the_browser_and_only_under_its_own_name() {
        let ask = |name: &str, zip: bool| {
            let mut h = HeaderMap::new();
            if zip {
                h.insert(header::ACCEPT_ENCODING, HeaderValue::from_static("gzip, br"));
            }
            part(axum::extract::Path(name.to_string()), h)
        };
        let name = SCRIPT.path.strip_prefix("/whole/").unwrap();
        let small = ask(name, true).await;
        assert_eq!(small.headers()[header::CONTENT_ENCODING], "gzip");
        assert!(small.headers()[header::CACHE_CONTROL].to_str().unwrap().contains("immutable"));
        assert!(!ask(name, false).await.headers().contains_key(header::CONTENT_ENCODING));
        assert_eq!(ask("0000000000000000.js", true).await.status(), 404);
    }
}
