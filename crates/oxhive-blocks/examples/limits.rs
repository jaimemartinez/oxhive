// Own
//! For compare/limits.py: `limits NAME=N,... r512 w4096 ...` asks for those requests one after another, with those limits and without any disk.

use oxhive_blocks::limits::{Clock, Config, Disk, Group};
use oxhive_blocks::{Error, Result};

fn main() -> Result<()> {
    let mut args = std::env::args().skip(1);
    let mut config = Config::default();
    for (name, n) in args.next().unwrap_or_default().split(',').filter_map(|s| s.split_once('=')) {
        config.set(name, n.parse().map_err(|_| Error::invalid("not a number"))?)?;
    }
    config.check()?;
    let disk = Disk::new();
    disk.join(&Group::new("g", &config, &Clock::real()));
    for request in args {
        let bytes = request[1..].parse().map_err(|_| Error::invalid("not a number"))?;
        if request.starts_with('r') { disk.read(bytes) } else { disk.write(bytes) }
    }
    Ok(())
}
