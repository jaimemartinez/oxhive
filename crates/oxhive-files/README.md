# oxhive-files

Reads the files inside the disks of a machine without mounting them. `oxhive-vm` runs it as a
process apart for each request; why, and what it reads, is in
[PROTECTION.md](../../docs/PROTECTION.md).

It gets one request as its argument, opens nothing, and talks through stdin and stdout: it asks for
blocks of a disk, and answers with a list, a file or a zip. Before looking at the first block it
gives up everything else (`src/shut.rs`): on Linux, any other system call ends it.

The disks are hostile. Every size and position that comes from them is checked, every loop has an
end, and what is not understood is refused with a reason instead of guessed.

## Tests

`tests/images.sh DIR` makes images with the real tools of each system, as root and only on Linux.
Then:

```sh
OXHIVE_FILES_IMAGES=DIR cargo test --release -p oxhive-files
```

compares every file with the hash that the kernel read, and damages the images at random to see
that nothing worse than an error comes out. Without the variable, those tests do nothing.
