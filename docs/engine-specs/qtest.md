# The qtest protocol

**What it is.** How the tests of QEMU take the place of the processors of a machine: they read and write its ports and memory, move its clock and see its
interrupts. Every test called `qtest-*` needs all of it. Oxhive does not use it, and a machine that was not started for it cannot be given it.

## What it is made with

A test starts the program through a shell, with these options and then its own ones:

```
-qtest unix:PATH -qtest-log /dev/null -chardev socket,path=PATH2,id=char0 -mon chardev=char0,mode=control -display none -audio none ... -accel qtest
```

- The test listens on both paths and the program connects to them: first the one of `-qtest`, which the test accepts first, and QMP on the other. The test removes both paths as soon as it has them.
- `-qtest` takes what a character device takes (`unix:PATH`, `stdio`, `fd:N`...). `-qtest-log` is a file where each request and answer is written; `none` for nowhere, and without the option the error output.
- `-accel qtest` is a machine whose processors never run. The virtual clock begins at 0 and only moves when it is told to.
- Tests may also use `-qtest` with KVM or translation. Then the ports and the memory work the same, and the two orders of the clock are not known.
- The same service can be made while the program runs: an object `qtest` with the properties `chardev` and `log`.
- The child is ended with SIGTERM, and the test looks at how it ended: with 0 it is well. If it does not end by itself it is killed, and the test fails.

## What is seen

Lines that end in `\n`, with words separated by exactly one space. One answer for each request, in order. Lines that begin with `IRQ ` may come at any moment before an answer.
Numbers in requests are as in C: `0x` for sixteen, `0` for eight, or ten.

| Request | Answer | What it does |
|---|---|---|
| `outb`, `outw`, `outl` PORT VALUE | `OK` | Writes in a port, up to 0xffff |
| `inb`, `inw`, `inl` PORT | `OK 0x%04x` | At least four digits, more for `inl` |
| `writeb`, `writew`, `writel`, `writeq` ADDRESS VALUE | `OK` | Memory as the first processor sees it. VALUE is a number, kept in the order of bytes of the machine |
| `readb`, `readw`, `readl`, `readq` ADDRESS | `OK 0x%016x` | Always sixteen digits |
| `read` ADDRESS SIZE | `OK 0x` and two digits for each byte, in lower case | SIZE is not 0 |
| `write` ADDRESS SIZE 0xDIGITS | `OK` | If there are fewer digits than SIZE the rest is zeros. With no digit after `0x`: `ERR invalid argument size` |
| `b64read` ADDRESS SIZE | `OK` and the bytes in base 64 | |
| `b64write` ADDRESS SIZE DATA | `OK` | If they are not of the same size, the smaller counts |
| `memset` ADDRESS SIZE VALUE | `OK` | SIZE may be 0 |
| `endianness` | `OK little` or `OK big` | The first thing that every test asks |
| `clock_step` NS | `OK` and the time now | Moves the clock that much, and everything that was due meanwhile happens in its order, each thing with the clock at its own time |
| `clock_step` | `OK` and the time now | To the next thing that is due. `FAIL cannot advance clock to the next deadline because there is no pending deadline`. Without `-nodefaults` there is one: the network that is made by itself announces itself by IPv6 every so often, at a time by chance |
| `clock_set` NS | `OK` or `FAIL`, and the time now | To that time. If it is already past the clock stays, and the answer is `FAIL` with the time that it has |
| `irq_intercept_in` PATH | `OK` | From now on, tells of the lines that enter that device |
| `irq_intercept_out` PATH [NAME] | `OK` | The same with those that leave it; with a NAME, only those of that group |
| `set_irq_in` PATH NAME NUMBER LEVEL | `OK` | Puts a line that enters a device at a level. The lines without a group are `unnamed-gpio-in` |
| `module_load` PREFIX NAME | `OK` or `FAIL` | Brings a part of the program that was apart. For ours: whether it has it |
| Any other | `FAIL Unknown command 'NAME'` | |

`clock_step` when the clock did not move: `FAIL could not advance time`.

An address where nobody is reads as nobody answers in that machine, and the request does not fail. Accesses go through the same way as those of a processor: a device cannot tell them apart.

**Interrupts.** `IRQ raise N` and `IRQ lower N`, where N is the place of the line in the device, from 0. Every line begins low, and only a change is told. For the lines that enter,
the device goes on seeing them. For those that leave, whoever was at the other end does not see them any more. PATH is that of an object in the tree of QMP, whole or the last part if there is only one: `ioapic` in a PC, where the
timer is seen as 0.

Only one device at a time: the same one again answers `OK` and changes nothing; another, `FAIL IRQ intercept already enabled`. Others: `FAIL Unknown device`, `FAIL No intercepts installed`,
and for lines that enter with a NAME, `FAIL Interception of named in-GPIOs not yet supported`.

**Orders of only some machines.** pSeries: `rtas NAME NARGS ARGS NRET RET`. RISC-V: `csr get_csr|set_csr CPU NUMBER VALUE`. They are described with those machines.

## Limits and faults

- A request with fewer words than it needs, or a number that is not one, ends QEMU at once. No test looks at it. Ours answers `ERR` with what is wrong and goes on.
- A line may be as long as a `write` of some MiB asks for. Ours sets the limit at 64 MiB and closes beyond it.
- A digit that is not one in `write` puts any value in QEMU. Ours answers `ERR`.
- When the test closes, the program goes on: QMP or a signal ends it.

## What the tests ask

`tests/qtest` whole. The simplest, that need little more than this: `endianness-test`, `rtc-test`, `boot-serial-test` (with translation or KVM), `i440fx-test`, `fw_cfg-test`, `pvpanic-test`, `m48t59-test`.

Described from: QEMU 10.0.16, 2026-12-29, `system/qtest.c` and parts of `tests/qtest/libqtest.c`.

## Compared

`packaging/engine/pages.py` asked this of a QEMU 10.0.16 that runs, and it is as this page says:

- each request and the form of its answer
- the clock begins at 0 and moves when told
- lines of a device
- SIGTERM ends it with 0

The rest was only read. Of weight: the lines that leave a device, `clock_set` over things that are due, `read` and `write` of large sizes, and the requests of one architecture only (`rtas`, `csr`).
