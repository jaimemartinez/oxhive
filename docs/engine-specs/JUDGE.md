# The judge

`packaging/engine/sealed.sh` judges programs of ours with the tests of QEMU 10.0.16, as they are. The tests stay outside this repository; what comes back is, for each case, its name, its result and a cause in our own words. The total is always that of [CASES.tsv](CASES.tsv), 19,237, whatever was asked for.

- Two containers. The first has network, brings the sources and the packages, and judges nothing. The second compiles and runs: no network but its own loopback, no token, no docker, the sources and the system only to be read. `closed.py` looks at it before anything is compiled and again as who judges, and refuses to go on if something is open; before that, it has to find all of it open in a container where it is.
- The loopback has one more address, `192.0.2.1`, and the multicast ends in it: some tests ask for an address that is not `127.0.0.1`. It is not a way out.
- Traps stand where a program of QEMU would be called. One that is called makes the case fail, and it says so.
- **Not run** is not passed. What cannot be run stays in the total.
- A case that the original itself passes over is not run for it either, and stays in the total.

## Its calibration

The judge is believed for a family when QEMU itself, built from the same source in the same container, gets in it what it should. State on 2026-12-30:

| Family | Of the original | |
|---|---|---|
| Translator, programs of Linux | 4,468 pass of 5,875; none fails; 1,407 not run | Calibrated, as a sum of rounds. Not run for want of a compiler in Debian: `hexagon`, `armeb`, `microblaze`, `xtensa`, `xtensaeb`, `sparc`, one of `aarch64_be` |
| Translator, whole systems | 231 pass of 231 | Calibrated, **as a sum of rounds**: no single one has run them all |
| `qtest`, the 25 smaller architectures | 3,832 pass of the 4,018 asked; 151 fail; 35 not run | **Not calibrated yet.** Before correcting it. 127 of the 151 were seen to be of the judge by reading what they need: a program, an address, a script and a firmware that were not there. 24, of shared folders, without a known cause |
| `qtest`, `x86_64`, `i386`, `arm`, `aarch64` | | Not tried in this container |
| Functional, disks, the others | | Not tried in this container |

A figure of ours in a family that is not calibrated says little: a case may fail for what the judge does not have.
