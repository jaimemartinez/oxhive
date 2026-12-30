# Who read what: the disks

The part of [who read what](RECORD.md) that is about the disks (`crates/oxhive-blocks`), apart because it is written on another branch. The same rules hold.
Everything is of QEMU 10.0.16.

## Who writes the disks

Before the rule of the two hands, on 2026-12-29:

| File | How much of its text was seen |
|---|---|
| `tests/qemu-iotests/check` | All |
| `tests/qemu-iotests/testrunner.py`, `testenv.py`, `common.rc` | Most of each |
| `tests/qemu-iotests/common.filter`, `iotests.py` | A part: of the second, the names of its functions and about ten of them |
| The 338 iotests | The lines where each one says its formats, protocols and groups. Some more lines of 174, 238, 240, 277, 297, 300 and `tests/file-io-error` |

All of that is GPL and belongs to the tests. **No source of the programs of QEMU was read**, free or not: a script of ours went through them to sort them by their header.
Four scripts for running the iotests that were written after that were thrown away. Those in `crates/oxhive-blocks/iotests` are by another author, who only had
[the description of how the iotests behave](IOTESTS.md) and opened nothing of QEMU. Whoever read those files writes no program that runs tests.

Since the rule: only files of `TAKE.tsv`, the documents of formats in `docs/interop`, and what `check` prints when it runs. No iotest is opened, nor what it expects.

## Who writes the exerciser of disks (`src/io`, `compare/io.py`)

Read: `QEMU-IO.md`, this crate, and the answers of the `qemu-io` of Debian 13 to commands of our own. No source of QEMU, no iotest and no expected output was opened.

On 2026-12-29 the writer of the core sent, by mistake, two short texts of errors of `reopen` as `check` had printed them from a failed test (133), so pieces of its expected
output, and said so soon after. About six lines of `src/io/session.rs` had been written from them, in the commit 0d41f049 (20:54), which was sent to a branch of tests and joined
nowhere. They were taken out of the branch at 20:59, by writing that commit again. `compare/io.py` got cases that ask the program itself the same thing, and that part is only to be
written from its answers.

Later the same evening the writer of the core changed `change_how` in `src/io/session.rs` after seeing in what `check` prints of the test 133 that the original names an
option of the file or of the backing without what is before the last dot, and that it takes a value that was already so. What was taken is that behaviour. The sentence itself was in
the program before, from the answers of the `qemu-io` of Debian 13.

## Who writes the tools of images (`src/img`, `compare/img.py`)

The writer of the core gave that writer lists of tests that did not pass, with what was different in each. According to what that writer told the coordinator on
2026-12-29, each text written from those lists was then looked up in the files that may be read (`TAKE.tsv`), and is taken from there. Nobody else has checked it yet.

On the same day that writer also changed what `close` says in `src/io/session.rs`. The three sentences are of `block.c` and `block/qcow2.c`, both under the MIT licence. Their order in
`qemu-io`, where nothing is said before the tables, is what the writer of the core told that `check` prints of the test 026; only the order was taken from there. Which image is
named, and what is said when one cannot be emptied, was also seen in the answers of the `qemu-img` of Debian 13 to commands of our own (`compare/closing.py`).

## What was described by somebody else

Whoever wrote these modules had the page and not the file. The one who read the files writes no program of ours, and keeps the record of what was read (`RECORD-disks.md`).

| Page | Read by who wrote it, whole | For |
|---|---|---|
| `LUKS.md` | `crypto/block-luks.c`, `crypto/block.c`, `crypto/block-qcow.c`, `crypto/pbkdf.c`, `block/crypto.c` | `src/crypto` |
| `NBD.md` | `qemu-nbd.c`, `nbd/server.c`, `nbd/client.c` | `src/nbd` |
| `JOBS.md` | `block/mirror.c`, `block/commit.c`, `block/stream.c` | `src/jobs` |
| `QUORUM.md` | `block/quorum.c` | `src/quorum.rs` |
| `BLKVERIFY.md` | `block/blkverify.c` | `src/verify.rs` |
