//! Reads the files inside the disks of a machine for the server, which hands it the blocks that it
//! asks for. It has no files, no network and no keys, because what it reads may be hostile.

use anyhow::{Context, Result};

fn main() -> Result<()> {
    oxhive_files::main(&std::env::args().nth(1).context("this is used by oxhive-vm. It has no use by hand")?)
}
