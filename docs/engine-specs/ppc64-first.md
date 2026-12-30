# PowerPC of 64 bits: what the tests touch before any instruction

Of the 452 cases of qtest of `qemu-system-ppc64`, more than half are those that every architecture has. Of the rest, the tests of devices reach the machine from outside: they read and write its memory, and call its firmware by its name. **No instruction of PowerPC is run in them**, so they can pass before there is a translator. This page has only that; the machine that starts Linux needs another. The clock and the calls to the firmware (`spapr_rtc.c`, `spapr_rtas.c`) are MIT and may be taken over, as [TAKE.tsv](TAKE.tsv) says. **The bridge of PCI may not**: its header is MIT, but a part of it says that it was copied from the kernel of Linux.

Public documents: "Linux on Power Architecture Reference" (LoPAR) for the calls and the tree of the device; "PCA9552" and "PCA9554" of NXP.

## pseries, for 139 cases of `qos-test`, 21 of `cpu-plug-test` and some 40 more

### What there is

- `pseries` is the default machine and the newest of its versions, `pseries-10.0`. Memory from 0; 512 MiB if nobody says; each node of memory is a multiple of 256 MiB. Processor `power10_v2.0`. A firmware is always loaded at 0, and it is an error if it is not found: `slof.bin`, or `vof.bin` with `x-vof=on`. The tests of devices write over it from 1 MiB on.
- Orders of the guest and of qtest are of big end: a word that qtest writes with `writel` is in memory with the high byte first. The registers of a PCI device are of little end behind the bridge.
- The clock, a bus of virtual devices with an NVRAM and a terminal for each `-serial`, and a PCI bridge with the index 0.

The virtual bus and its devices are whole in [pseries-vio.md](pseries-vio.md); the calls, the agreement at the start, plugging and distances in [pseries-calls.md](pseries-calls.md); the interrupts of POWER9 in [pseries-xive.md](pseries-xive.md); the machine itself, its tree and its small firmware in [pseries-machine.md](pseries-machine.md).

### The PCI bridge, `spapr-pci-host-bridge`

| | For the bridge of index N |
|---|---|
| Its number | 0x800000020000000 + N |
| Ports, 64 KiB | 0x200000000000 + N × 0x10000 |
| Memory of 32 bits, 2 GiB, that the bus sees from 0x80000000 | 0x200000000000 + (N + 1) × 0x80000000 |
| Memory of 64 bits, 1 TiB, the same address on both sides | 0x200000000000 + (N + 1) × 0x10000000000 |
| Interrupts of its four wires | 0x1200 + 4 × N |

- N from 0 to 30: more is `"index" for PAPR PHB is too large (max 30)`. Another one with the same is `PCI host bridges must have unique indexes`. One test starts the machine with `-device spapr-pci-host-bridge,index=30`.
- The devices go in bus 0 by their number, 32 of 8 functions, with the configuration space extended to 4 KiB for those that are PCI Express. The wire of a device is (number + pin) modulo 4.
- What a device reads and writes by itself goes through a table of the bridge, that is empty at the start: it reaches nothing. Virtio without `iommu_platform` does not go through it.
- `mem_win_size`, `mem64_win_size`, `dma_win_size` (1 GiB), `ddw`, `pgsz`, `numa_node`, `pcie-extended-configuration-space` (yes) are its options, besides `index`, that is needed.
- The tests of e1000e, igb and virtio-blk that need MSI pass themselves over here, also with QEMU: the calibration of the judge says which.

### Calling the firmware from qtest

`rtas NAME NARGS ARGS NRET RETS` in the channel of [qtest.md](qtest.md): `NAME` is that of the call, `ARGS` and `RETS` addresses of memory where there are and where it leaves words of 32 bits. The numbers may be written with 0x. The answer is `OK 0`, or `OK 18446744073709551612` (-4) if there is no such call; the result of the call itself is in the first word of `RETS`.

| Call | Words that go in | Words that come out |
|---|---|---|
| `ibm,read-pci-config` | address, high and low half of the number of the bridge, size | 0 and the value; or -1 |
| `ibm,write-pci-config` | the same four and the value | 0, or -1 |
| `read-pci-config`, `write-pci-config` | the same without the number of the bridge, which is taken as 0 | the same |
| `get-time-of-day` | none | 0, year, month from 1, day, hour, minute, second, nanoseconds; in UTC |
| `set-time-of-day` | the seven | 0; or -3. It sends the event `RTC_CHANGE` |

- The address has the register in its low 8 bits, the function and device in 8 to 15 and the bus in 16 to 23; the high 4 bits of a register of PCI Express are in 28 to 31. It is -1 if the size is not 1, 2 or 4, there is no device, it is not aligned, or the register is beyond the end. With another number of words than those, -1 for those of PCI and -3 for those of the clock.
- To look for devices, the tests read all 256: a -1 is taken as "there is nothing".

### Plugging and unplugging

- `POWERMODEL-spapr-cpu-core` with `core-id`: a core with all its threads. `cpu-plug-test` starts `pseries-3.0` to `10.0` with `power8_v2.0` and `-smp 1,sockets=2,cores=3,threads=1,maxcpus=6`, and plugs the five that are free, as `query-hotpluggable-cpus` tells them.
- `-numa cpu,node-id=N,core-id=M`: `query-cpus-fast` gives the node of each one.
- `device_del` waits for the guest, but **a reset of the machine finishes it**, also with the guest stopped, and `DEVICE_DELETED` comes. For a device of PCI, a core, a `pc-dimm` and a whole bridge.
- The memory that can be plugged begins at the end of the first one, rounded up to 1 GiB, in pieces of 256 MiB; 32 places at least.

### What does need instructions

`boot-serial`, `prom-env` and `pxe` of `pseries` run SLOF, that is of BSD licence, with `cap-cfpc=broken,cap-sbbc=broken,cap-ibs=broken,cap-ccf-assist=off`. `-prom-env` puts variables in the NVRAM.

## powernv, 8 cases of `pnv-xscom-test` and 4 of `pnv-host-i2c-test`

The whole machine and its small chips are in [powernv-machine.md](powernv-machine.md).

`powernv8`, `powernv9`, `powernv10` and `powernv10-rainier`: the machine without a hypervisor. The processor sets which chip there is.

### XSCOM

A window of memory over the inner registers of the chip, only by 8 bytes, of big end. The register R is at:

- POWER8: 0x3FC0000000000, 32 GiB for each chip. Address: (R × 16 without its low 8 bits) or (R × 8 and 0x78).
- POWER9 and POWER10: 0x603FC00000000, 16 GiB. Address: R × 8.

| Register | What it reads |
|---|---|
| 0xF000F, the chip | POWER8E 0x221EF04980000000, POWER8 0x220EA04980000000, POWER8NVL 0x120D304980000000, POWER9 0x220D104900008000, POWER10 0x220DA04980000000 |
| 0x18002, and those of errors that the firmware looks at when it starts | 0 |
| Core N of POWER8, 0x10000000 + N × 0x1000000 + 0x50000 and the next one: temperatures | 0x026F024F023F0000, 0x024F000000000000 (38 °C) |
| Core N of POWER9, (N + 0x20) × 0x1000000 + 0x50000 and the next one | the same |
| Core N of POWER10, ((N without its low 2 bits) + 0x20) × 0x1000000 + 0x20000 + (0x1000 << (3 - N modulo 4)) + 0x412 | Bit 56 + T, counting from the high one, for each thread T that is stopped. 0 at the start |
| Any other | 0, and the processor that asks is told that it failed |

The first core is 1 in POWER8 and 0 in the others.

### I2C

Four controllers in POWER9 (2, 13, 2 and 2 ports) and POWER10 (14, 14, 2 and 16), each at register 0xA0000 + 0x1000 × N. Bits are counted from the high one, as IBM does.

| Register | Read | Written |
|---|---|---|
| 4 | The next byte, in bits 0–7 | A byte |
| 5 | The order | Bit 0 start, 1 with address, 2 goes on reading, 3 stop, 8–14 address, 15 reads, 16–31 length |
| 6 | Mode | 0–15 speed, 16–21 port, 30 waits instead of failing |
| 7 | Levels of the queue | 16–19 high, 24–27 low |
| 8 | Mask of interrupts | the same |
| 9 | Causes without mask: the high half of the state, 16 bits lower | Sets bits in the mask |
| 0xA | Causes with mask | The mask keeps only these bits |
| 0xB | State | Reset of the controller, with any value |
| 0xC | State, more | Takes the errors away, and empties the queue |
| 0xD | What is left: 0–15 on the side of the bus, 16–31 on the side of the processor | |
| 0xE | A bit for each port that is busy, from the low one | |

- State: 0 order not valid, 2 too much read or written, 3 access without anything left, 5 no answer, 6 wants data, **7 the order is finished**, 9–15 the number of ports less 1, 20 and 21 the two wires high, 24–31 bytes in the queue. After a reset: 7, 20, 21 and the ports. The errors are 0 to 5 and 8.
- State, more: 0–7 the size of the queue, 8; 22 and 23 over the high and under the low level; 24 and 25 busy; 27–31 the version, 23. After a reset, only size and version.
- An order without start, address, stop nor length, or while another is not finished, is not valid. The bytes go one at a time as they are written; reading begins with the first byte already in the queue. With the last one, 7 comes back, and if the order had stop, the bus is let go.
- `powernv10-rainier` has in controller 2, port 1, a PCA9552 at 0x63 and a PCA9554 at 0x25. In the first one, the outputs 0 to 4 go to the inputs 5 to 9: switching on a slot of PCI says that it has current.
- PCA9552: when an output is not driven, it reads 1; driven low, 0. PCA9554: registers 0 input, 1 output, 2 inversion, 3 which are inputs; a pin that is an input and is not connected reads 1.

`pnv-spi-seeprom-test` is in [powernv-spi.md](powernv-spi.md).

## What it was seen with

Nothing of this page was run. The values of the chips and of the temperature are what the tests expect too.

Described from: 2026-12-30, QEMU 10.0.16. Opened: `hw/ppc/spapr_pci.c`, `hw/ppc/spapr_rtc.c`, `hw/ppc/pnv_i2c.c`, `hw/ppc/pnv_xscom.c`, and parts of `hw/ppc/{spapr,spapr_rtas,pnv,pnv_core}.c` and their headers; `tests/qtest/{rtas,device-plug,pnv-xscom,pnv-host-i2c}-test.c`, `tests/qtest/libqos/{pci-spapr,rtas,malloc-spapr,ppc64_pseries-machine}.c`.
