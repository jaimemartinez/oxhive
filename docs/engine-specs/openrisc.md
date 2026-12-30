# The machines of `or1k`

Public documents: "OpenRISC 1000 Architecture Manual" 1.3; the data sheets of the "Ethernet IP Core" of OpenCores and of the DP83848C; those of the 16550. What follows is what is done of them, and where it is different.

| Machine | Text | By default | Processors | Processor |
|---|---|---|---:|---|
| `or1k-sim` | or1k simulation | Yes | 1 to 4 | `or1200` |
| `virt` | or1k virtual machine | | 1 to 4 | `or1200` |

There are two models, `or1200` and `any`. Both are big-endian. The clock is of 20 MHz in the tree.

## Memory

| At | `or1k-sim` | `virt` | Line |
|---:|---|---|---:|
| 0x00000000 | Memory | Memory | |
| 0x90000000 | Four serial ports 16550, one each 0x100, big-endian, all on the same line | One | 2 |
| 0x92000000 | Network card `open_eth`: registers; and at 0x92000400 descriptors. Only if there is a network | | 4 |
| 0x96000000 | | `sifive_test`, as in the `virt` of RISC-V, big-endian | |
| 0x96005000 | | `goldfish_rtc`, little-endian | 3 |
| 0x97000000 | | Eight places of virtio, one each 0x1000, of the new kind (little-endian) | 4 to 11 |
| 0x98000000 | Calls between processors, only if there is more than one | The same | 1 |
| 0x9e000000 | | PCI Express: configuration of 16 buses | |
| 0x9f000000 | | PCI: ports, 16 MiB | |
| 0xa0000000 | | PCI: memory, 256 MiB, at the same address on both sides | 13 to 16 |

With more than one processor each line goes to all of them, except those of the calls.

## Giving it a program

`-kernel FILE`: an ELF for OpenRISC, big-endian; or an image of U-Boot; or, if it is neither, as it is, at 0x100. It starts where the file says, and if it says 0, at 0x100. After it, at a multiple of 8 KiB, `-initrd`; and after that, also at a multiple, the tree. Register 3 has the address of the tree in all the processors, and all start at the same place at once.

Without `-kernel` it starts at 0x100 with register 3 at 0, and there is no tree. Under the tests by `qtest` nothing is loaded.

### The tree

One cell for addresses and one for sizes. `compatible` of the root is `opencores,or1ksim` in both.

| Node | Has |
|---|---|
| `/memory@0` | `device_type` memory, `reg` |
| `/cpus/cpu@N` | `compatible` `opencores,or1200-rtlsvn481`, `reg` N, `clock-frequency` 20000000 |
| `/pic` | `compatible` `opencores,or1k-pic-level`, one cell, `interrupt-controller`; the root has it as `interrupt-parent` |
| `/chosen` | `bootargs`; `stdout-path`; `linux,initrd-start` and `-end` with an initrd; in `virt`, `rng-seed` of 32 bytes, new after each reset |
| `/aliases` | `serial0`…`serial3`, or `uart0` in `virt`; `enet0` if there is a network card |
| `/serial@90000000`… | `ns16550a`, `reg`, `interrupts` 2, `clock-frequency` 20000000, `big-endian`. The first port has to be the first in the tree |
| `/ompic@98000000` | `openrisc,ompic`, `reg`, `interrupt-controller`, no cells, `interrupts` 1 |
| `/ethoc@92000000` | `opencores,ethoc`, `reg`, `interrupts` 4, `big-endian` |
| `/soc` (`virt`) | `simple-bus`, with an empty `ranges`; the rest is in it |
| `/soc/test@96000000` | `syscon`, `reg` of 8 bytes, `big-endian`; with it, `/soc/reboot` (`syscon-reboot`, `offset` 0, `value` 0x7777) and `/soc/poweroff` (`syscon-poweroff`, 0x5555) |
| `/soc/rtc@96005000` | `google,goldfish-rtc`, `interrupts` 3 |
| `/soc/virtio_mmio@…` | `virtio,mmio`, `interrupts` |
| `/soc/pci@9e000000` | `pci-host-ecam-generic`, `linux,pci-domain` 0, `bus-range` 0 to 15, `dma-coherent`, `ranges`, and `interrupt-map` with four devices by four lines, mask 0x1800 and 7: line of the device plus its number, in turns of four, from 13 |

## The processor

- On reset: at 0x100, state word 0x8001 (supervisor, and the bit that is always 1), the rest 0. Then the machine puts what is said above.
- What it says of itself:

| Register | `or1200` | `any` |
|---|---:|---:|
| 0.0 version | 0x13000008 | 0x13000040 |
| 0.1 units | 0x719 | 0x719 |
| 0.2 processor | 0x10af | 0x98af |
| 0.3 and 0.4 memory | 0x1c | 0x1c |
| 0.9 second version | 0 | 0 |
| 0.10 architecture | 0 | 0x01030000 |

- 0.128 is the number of the processor, and 0.129 how many there can be.
- User mode can only reach 0.20 (floating point); any other is "not an instruction" (7). A register that does not exist: the write is lost, and **the read leaves the destination as it was**.
- The groups that are done: 0 with the 16 sets of registers from 0.1024, 1 and 2 (memory), 5 (sum, only for the supervisor), 8 (saving), 9 (interrupts), 10 (clock). There are no caches, counters nor debug unit.
- **Memory**: pages of 8 KiB; one way of 128 places for data and one for instructions. The ways 1 to 3 cannot be written and read nothing. A place counts if its bit 0 is 1 and the page is the same; the number of the space is not looked at. Not there: exception 9 or 10; there, but not allowed: 3 or 4. The address goes to EEAR. Data and instructions are turned on each by its bit.
- **An exception** N goes to N × 0x100, or'd with EVBAR, and with 0xf0000000 if the bit EPH is on. It keeps the state word and the address: that of the instruction; the next one for a system call and floating point; and in a delay slot that of the jump, with DSX on. It turns off memory, interrupts and clock, goes to supervisor, and forgets a reservation. In one that is not an instruction EEAR is its address.
- With an interrupt of a line (8) and one of the clock (5) at the same time, that of the clock goes first.
- **Lines** (9.0 mask, 9.2 state): 32, by level. The state follows the lines; writing 1 clears a bit until its line moves again.
- **Saving** (8.0): bits DME or SME stop the processor until an interrupt is asked for, also one that is not accepted.
- **Clock** (10.0 way, 10.1 count): it counts at 20 MHz, and **the count is only one for all the processors**; each has its own way. The low 28 bits are compared. When they are equal, if it is asked for (bit 29), bit 28 goes on and the interrupt stays until bit 28 is written 0; writing it 1 leaves it as it was. Then, by bits 31-30: 0 stopped, 1 begins again from 0, 2 stops, 3 goes on.
- Floating point: tiny is seen before rounding; what is no number is 0x7fc00000 when it is made. Which of two is given is not said by the manual: the original gives a quiet one before a signalling one, and between two of the same kind the one with the larger fraction, and with the same one the positive.

### The debugger

35 registers of 4 bytes: the 32, the address of the instruction before, that of the next one, the state word. Without a description: the debugger has to know the architecture.

## Calls between processors

`or1k-ompic`, with `num-cpus` (1 by default, 4 at most: `Exceeded maximum CPUs N`). Eight bytes for each processor: control and state.

- Writing in the control of A with bit 30: the state of the processor that bits 29-16 say is 0x40000000, or'd with A in bits 29-16 and with the low 16 bits of what is written; and its line goes up.
- With bit 31: bit 30 of the state of A goes off, and its line down.
- State cannot be written. Control reads what was written last.
- To a processor that is not there, nothing happens.

It is kept as `or1k-ompic` 1: state and control of the four, and `num-cpus`.

## The network card

`open_eth`. The original is free (BSD) and is in the list of what can be taken over. When it is taken: the number of the register of the transceiver has 5 bits, and only 16 exist; the others have to read 0. It is not kept when a machine is moved: with it, a machine that is moved has the card as new.

## When a machine is moved

`cpu` 1, with `env` 6 in it: the 16 sets of 32 registers; the address of the instruction, that of the one before, that of the jump that waits, that of the reservation and its value; EPCR; EEAR; the state word; then version, units, processor, the two of memory, EVBAR, saving, ESR, floating point; the sum (64 bits); `cpu_tlb` 2 (128 places of instructions and 128 of data, two words each); the alarm; the way of the clock; the mask and the state of the lines. And, only once, `or1k_timer` 2: the count, where it began (32 bits each) and when (64 bits).

## What holds tests back

- `or1k_sim` of the functional ones: Linux as an ELF on `or1k-sim`, up to a text on the serial port.
- `or1k_replay`: the same machine, writing down what happens and doing it again.
- All those that go through every machine: `test-hmp`, `qom-test`, `machine-none`; and those of virtio, that go through `virt`.

## What is not proved

The devices, and the addresses that the original says when it is asked, agree with Debian's program, 10.0.13. It does not say those of the serial ports, PCI and the network card: those were only read, as the rest.
