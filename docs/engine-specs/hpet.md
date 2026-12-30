# HPET

**What it is.** The clock of high precision of a PC, `hpet`: a counter and some timers, in 1 KiB of memory at 0xFED00000. `pc` and `q35` have it unless `hpet=off`, and so has every machine of Oxhive. Guests with KVM have better clocks, and hardly use it once they have started.

## Public document

IA-PC HPET Specification, revision 1.0a. Everything there holds; here is what it leaves open.

## Properties

| | By itself | |
|---|---|---|
| `timers` | 3 | Between 3 and 32: what is out of that is taken to the nearest one, without a word. The window is of 1 KiB, so only the first 24 have registers that can be reached |
| `msi` | off | The timers can send an MSI |
| `hpet-intcap` | 0 | Which lines a timer may take, one bit for each. The machine gives it if it is 0: `pc` only 2 (0x4), `q35` 2, 8 and 16 to 23 (0xFF0104). 0 when it is made: a warning, `Hpet's intcap not initialized` |
| `hpet-offset-saved` | on | See State |

No more than 8: `Only 8 instances of HPET is allowed`. The firmware is told of each one in the key 0x8004 of fw_cfg: a byte with how many, and for each: the low 4 bytes of its capabilities, 8 of the address, 2 with the least time (0) and 1 of protection (0), little end first and with nothing between them.

## Registers

Only 4 and 8 bytes at a time. What does not exist reads 0 and heeds nothing.

| Offset | |
|---|---|
| 0x000 | Capabilities: 0x8086A001, with the number of timers less one in bits 12 to 8; and in the high half 10,000,000, as each tick is 10 ns. Read only |
| 0x010 | Configuration: bit 0 on, bit 1 to take the place of the 8254 and of the clock. No other is kept |
| 0x020 | Which timers of level have asked: a 1 clears it |
| 0x0F0 | Counter, 64 bits |
| 0x100 + 0x20 N | Configuration of timer N. Bits that can be written: 1, 2, 3, 6, 8, 9 to 13, 14. Fixed: 4 and 5 on (it can be periodic, it has 64 bits), 15 with `msi`, and `hpet-intcap` in the high half |
| 0x108 + 0x20 N | Comparator |
| 0x110 + 0x20 N | MSI: low half the data, high half the address |

## Behaviour

- **Counter.** On, it follows the time of the machine (stopped with it) at 100 MHz; off, it stays. A write while it is on does nothing: the document says that nobody does it.
- **Turning it on**: every timer is set again, also those that do not interrupt, and one that was asking and may interrupt raises its line. **Off**: they stop, and their lines go down, but what was asked stays noted.
- **A timer** goes off when the counter passes its comparator. If it is on (bit 2) it interrupts; if it is not, it still notes that it went off, if it is of level.
- **Any write in the configuration or the comparator of a timer while the counter runs calculates again when it goes off.** If its comparator of 64 bits is already behind the counter it goes off at once, also when it had gone off before. One of all ones, as at the start, counts as behind: turning on a timer before its comparator is written makes it go off.
- **Of 32 bits** (bit 8): the comparator and the period are cut to 32 bits, a write in their high half does nothing, and it goes off when the low 32 bits of the counter get there. When it is not periodic and has to wait for the counter to turn over, it interrupts at the turn too.
- **Periodic** (bit 3): at each time the comparator moves on by the period as many times as it needs to pass the counter; if several were lost it interrupts once. The period is the last thing written in the comparator. Bit 6 says that this write is also the next comparator; it goes off by itself. Without bit 6, only the period.
  With a period of 0 it goes off once.
  With the clock stopped exactly at the comparator (only a test does it) QEMU leaves the comparator where it is and goes off once more, a microsecond later, when it moves it on. No test of QEMU sees it; ours moves it on the first time.
- **Never more often than once every microsecond.** How many periods were lost is found with one division.
- **Interrupt.** By MSI, with bit 14: 4 bytes of data at the address. Of level (bit 1): the line goes up, and down when its note is cleared. Of edge: up and down. The line is that of bits 9 to 13. **It is not looked at whether `hpet-intcap` has it.** Lines from 24 on go nowhere.
- Writing the configuration of a timer from level to edge lowers its line and clears its note; if its time has passed it goes off again at once, now as edge. Turning on one that has its note on raises it.
- **In the place of the others** (bit 1 of the configuration): timer 0 goes to line 0 and timer 1 to line 8, whatever they say; the 8254 is told to be quiet and what comes from the clock stays inside, but how its line is kept, and it is given back when the bit goes off.
  Out of that, both go through as they come.
- A guest may name a timer that is not there: it reads 0 and writes nothing.

At reset: all off, counter 0, comparators all ones, period 0. The 8254 speaks again.

## State

Configuration, notes, counter now, how many timers (it must be the same at the other end, or it does not load), and of each one: configuration, comparator, MSI, period, whether it waits for the turn of 32 bits, and when it next goes off. Besides, the line of the clock if it is up; and, with `hpet-offset-saved`, the difference between its count and the time of the machine, so that nothing is lost in
rounding. Old machines do not send it, and it is worked out from the counter.

## What the tests ask

- `bios-tables-test`: its table of ACPI: [acpi-tables.md](acpi-tables.md). It always says 0x8086A201, address 0xFED00000 and number 0, and does not look at `timers`.
- `qom-test`, `device-introspect-test`, `test-hmp`: that it can be made and looked at.
- **No test of QEMU watches it count.** Ours has its own: every line of Behaviour, with qtest and the clock in hand, run against QEMU first.

Described from: 2026-12-29, QEMU 10.0.16. Opened: `hw/timer/hpet.c`, `include/hw/timer/hpet.h`, parts of `hw/i386/pc.c` and of `hw/i386/acpi-build.c`.

## Compared

`packaging/engine/pages.py` asked this of a QEMU 10.0.16 that runs, and it is as this page says:

- registers at the start, in q35 and pc
- how many timers: between 3 and 32; msi puts bit 15
- the counter: one each 10 ns when on, still when off, and a write only when off
- a timer of level raises its line, notes it, and a 1 in the notes lowers it
- a timer of edge goes up and down; one that is off notes it if it is of level
- a write when its time has passed makes it go off at once; by MSI it writes 4 bytes
- a line that hpet-intcap does not have works the same
- a periodic timer moves its comparator on, and several lost interrupt once
- of 32 bits: the comparator is cut, and it goes off at the low half of the counter
- in the place of the others, timer 0 goes to line 0, seen as 0 or 2, and timer 1 to line 8
- what the firmware is told of it

The rest was only read. Of weight: the turn of 32 bits, the 8254 that is silent and speaks again, the state that travels, and the reset.
