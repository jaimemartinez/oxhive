//! The process apart of a folder, for the tests that need one.

fn main() -> anyhow::Result<()> {
    oxhive_backup::keep_folder(std::path::Path::new(&std::env::args_os().nth(1).expect("the folder")))
}
