//! Writes the list of the files of the page, for src/whole.rs: whoever adds one does not have to say it there.

use std::{env, fmt::Write, fs, path::Path};

fn main() {
    println!("cargo:rerun-if-changed=ui");
    let ui = Path::new(&env::var("CARGO_MANIFEST_DIR").expect("Cargo says it")).join("ui");
    let mut names: Vec<String> = fs::read_dir(&ui).expect("the page is there").map(|f| f.expect("it can be read").file_name().into_string().expect("its names are plain")).collect();
    names.sort();
    let mut list = String::from("pub(super) const FILES: &[(&str, &str)] = &[\n");
    for name in names.iter().filter(|n| n.ends_with(".js")) {
        writeln!(list, "    ({name:?}, include_str!({:?})),", ui.join(name).display().to_string()).expect("a text always takes more");
    }
    list.push_str("];\n");
    fs::write(Path::new(&env::var("OUT_DIR").expect("Cargo says it")).join("files.rs"), list).expect("there is room for a list");
}
