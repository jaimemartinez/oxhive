//! Signs packages for the trial of the updates, with a key that anybody can make: never trust it on a real node.
//! `sign FILE...` writes FILE.minisig, and the public key on its output.

#[cfg(unix)]
fn main() -> std::io::Result<()> {
    let signer = oxhive_update::sign::testing::Signer::new(77);
    for f in std::env::args().skip(1) {
        let bytes = std::fs::read(&f)?;
        std::fs::write(format!("{f}.minisig"), signer.sign(&bytes, "trial"))?;
    }
    print!("{}", signer.public());
    Ok(())
}

#[cfg(not(unix))]
fn main() {}
