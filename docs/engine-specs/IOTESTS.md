# Running the iotests of QEMU: what the scripts have to do

The iotests are the judge of our disks. They are GPL, so they stay outside this repository and are only run. This page says how they behave from
outside, for whoever writes the scripts that run them. That person has not opened any file of QEMU, and does not open the iotests either: the
scripts read them, the person does not. [Who read what](#who-read-what) is at the end.

## Where they come from

`https://download.qemu.org/qemu-10.0.16.tar.xz`, SHA-256 `6b7fb4f4b68a5c499daf711ef5f73e6a0577f050ab95d49377459e67bbb41812`. The signature of that file was
checked with the key that https://www.qemu.org/download/ names. Out of it are needed, below `qemu-10.0.16/`: `COPYING`, `VERSION`, `python` and
`tests/qemu-iotests`. Nothing else is to be taken out: the rest is source of QEMU.

## The tests

In `tests/qemu-iotests`, a test is an executable file whose name is three digits, or a file in the folder `tests` whose name has neither `.out` nor `.py`. The
first line says whether it is a program of Bash or of Python. A line `# group: WORD WORD...` gives its groups.

What a test is for is written in it:

| | Bash, at the start of a line | Python, arguments by name of a call, each a list of texts |
|---|---|---|
| Formats | `_supported_fmt A B...` | `supported_fmts` |
| Formats that are not | `_unsupported_fmt A B...` | `unsupported_fmts` |
| Protocols | `_supported_proto A B...` | `supported_protocols` |
| Protocols that are not | `_unsupported_proto A B...` | `unsupported_protocols` |

A comment (`#`) may follow in the same line. The word `generic`, or nothing said, means any. Any format is not `bochs`, `cloop`, `dmg` or
`vvfat`: those have to be named. An indented line of Bash depends on something that is only known when the test runs, and is not counted.
The exception is an indented `_unsupported_fmt`, which is counted, and where `$IMGFMT` means `luks`: it acts when the options go in the syntax that `check` turns on for luks.

- Formats: raw, bochs, cloop, parallels, qcow, qcow2, qed, vdi, vpc, vhdx, vmdk, luks, dmg, vvfat.
- Protocols: file, rbd, nbd, ssh, nfs, fuse.

## Running them

`./check -FORMAT -PROTOCOL -j JOBS --color off TEST...`, from their folder. It takes the programs from the environment, as whole paths, and all five have to
exist: `QEMU_PROG`, `QEMU_IMG_PROG`, `QEMU_IO_PROG`, `QEMU_NBD_PROG`, `QSD_PROG` (the storage daemon). `TEST_DIR` and `SOCK_DIR` are folders where it can write;
the path of the second one has to be short, because sockets are made in it. In each program that a test starts, `TEST_DIR` ends in
`FORMAT-PROTOCOL-NAME`, with the name of the test without its folder.

`TEST` is also the name without its folder: given `tests/NAME`, `check` says `Paths are unsupported for test selection` and ends with 1 without running anything.

For each test that ends it writes a line: the name without its folder, `pass`, `fail` or `not run`, the time when it started and the time when it ended, each one between
square brackets, the seconds that it took as `1.2s`, perhaps `(last: 1.2s)`, and a description, which for `not run` is the reason. With several jobs there is
also a line with the word `started`. For one that failed because it said something else, a unified difference follows after all the lines, whose `---` line names the
file that was expected: that of the test with `.out` after its name, and sometimes one more word before or after it. It ends with 1 if any failed.

## What is wanted

1. A script that brings them to a folder outside of the repository, with the sum checked, or takes a file that is already there.
2. An inventory: every test, once for each format and protocol that it is for, with the programs that it uses, its place in the order and its state. **The
   count is always said over all of them**, and never only over those that were tried.
3. The programs that a test uses are not to be guessed from its text: a stand-in for each of the five writes down the name of the last folder of `TEST_DIR` and the
   arguments, and then becomes the real program, with the same number of process and the same name. Asking a QEMU for `-machine help`, `-device help` or
   `-drive format=help` is not using it. From that, each test needs only the **tools** (img, io, nbd), also the **daemon**, or a whole **machine**.
4. A script that runs those of a format and a protocol and leaves one line for each: format, protocol, test, `pass`, `fail` or `notrun`, and the reason or the first
   line that differs. One that failed beside others is tried again alone. What gives no answer is a failure, never a pass.
   One that differs on purpose ([docs/BLOCKS.md](../BLOCKS.md#different-on-purpose)) is `different`, and is counted apart.

The order: qcow2 and raw over a file (first tools, then daemon, then machine); luks, and qcow2 and raw over nbd; vmdk, vhdx, vpc and vdi, which come from other
hypervisors; the other formats; and last what is over fuse, nfs, ssh and rbd.

## Who read what

The author of this page saw, of QEMU 10.0.16 in `tests/qemu-iotests`: `check`, most of `testrunner.py`, `testenv.py` and `common.rc`, part of `common.filter` and of
`iotests.py`, and of the tests only the lines that say what they are for. Four scripts written after that were thrown away. The scripts in
`crates/oxhive-blocks/iotests` are by another author, from this page alone.
