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
