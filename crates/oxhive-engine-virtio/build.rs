// Own
//! Makes the list of the folders of `src`, so that nobody writes it: each one has `KIND`, by MMIO, and `PCI`, its names by PCI: three, or one if it has only the new interface.
use std::path::PathBuf;

fn main() {
    let of = |name| PathBuf::from(std::env::var_os(name).unwrap());
    let root = of("CARGO_MANIFEST_DIR").join("src");
    println!("cargo::rerun-if-changed={}", root.display());
    let folders = std::fs::read_dir(&root).unwrap().map(|e| e.unwrap()).filter(|e| e.path().join("mod.rs").is_file());
    let mut names: Vec<String> = folders.map(|e| e.file_name().into_string().unwrap()).collect();
    names.sort();
    let modules: String = names.iter().map(|n| format!("#[path = {:?}]\npub mod {n};\n", root.join(n).join("mod.rs"))).collect();
    let one = |n: &String| std::fs::read_to_string(root.join(n).join("mod.rs")).unwrap().contains("PCI: [Kind; 1]");
    let kinds: String = names.iter().map(|n| if one(n) { format!("&{n}::KIND, &{n}::PCI[0], ") } else { format!("&{n}::KIND, &{n}::PCI[0], &{n}::PCI[1], &{n}::PCI[2], ") }).collect();
    let all = format!("{modules}/// All the kinds of this crate.\npub static KINDS: &[&oxhive_engine_base::Kind] = &[{kinds}];\n");
    std::fs::write(of("OUT_DIR").join("list.rs"), all).unwrap();
}
