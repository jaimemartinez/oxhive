// Own
// For the build of a crate of devices: makes the list of its folders, so that nobody writes it. build.rs has this file with `include!`.
fn list(from: &str) {
    let root = std::path::PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").unwrap()).join(from);
    println!("cargo::rerun-if-changed={}", root.display());
    let mut names: Vec<String> = std::fs::read_dir(&root)
        .unwrap()
        .map(|e| e.unwrap())
        .filter(|e| e.path().join("mod.rs").is_file())
        .map(|e| e.file_name().into_string().unwrap())
        .collect();
    names.sort();
    let mut out = String::new();
    for n in &names {
        out += &format!("#[path = {:?}]\npub mod {n};\n", root.join(n).join("mod.rs"));
    }
    out += "/// All the kinds of this crate.\npub static KINDS: &[&oxhive_engine_base::Kind] = &[";
    out += &names.iter().map(|n| format!("&{n}::KIND")).collect::<Vec<_>>().join(", ");
    out += "];\n";
    std::fs::write(std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap()).join("list.rs"), out).unwrap();
}
