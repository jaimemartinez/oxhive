// Own
//! `src/crypto/names.rs` takes the place of three functions of AWS-LC, whose names have its version in them. With another one nobody would call it, and nobody
//! would know: so nothing is built until somebody has looked at it.

const INSTEAD: [&str; 3] = ["OBJ_cbs2nid", "OBJ_sn2nid", "OBJ_ln2nid"];

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=../../Cargo.lock");
    let lock = std::fs::read_to_string("../../Cargo.lock").expect("the versions of the libraries are in Cargo.lock").replace('\r', "");
    let versions: Vec<_> = lock.split("name = \"aws-lc-sys\"\nversion = \"").skip(1).filter_map(|l| l.split('"').next()).collect();
    assert!(
        versions == ["0.48.0"],
        "aws-lc-sys is {versions:?}, and src/crypto/names.rs is for 0.48.0. See in the new one who asks for OBJ_cbs2nid, OBJ_sn2nid and OBJ_ln2nid, change \
         the names there, here and in the build.rs of oxhive-engine, and see that its tests pass"
    );
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("linux") {
        for name in INSTEAD {
            println!("cargo:rustc-link-arg-bins=-Wl,--wrap=aws_lc_0_48_0_{name}");
        }
    }
}
