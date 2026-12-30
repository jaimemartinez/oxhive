# The PC machines: q35, i440fx and isapc

**What it is.** Which chips each machine has, at what place, and what their versions change.

**Most of it may be taken**, with its notice: `hw/i386/{pc,pc_piix,pc_q35,pc_sysfw,x86,x86-common,port92,vmport,vmmouse,e820_memory_layout,multiboot}.c`, `hw/pci-host/{q35,i440fx,pam}.c`, `hw/isa/{lpc_ich9,piix}.c`, `hw/nvram/fw_cfg.c`, `hw/dma/i8257.c`, `hw/input/{pckbd,ps2}.c`, `hw/audio/pcspk.c`, `hw/i2c/smbus_eeprom.c`, `hw/ide/piix.c`. What the clean tree has of these is right and is not said again here. **This page has what they need from files that may not be read**: the numbers of two chips, what the firmware is told, the SMBus, and the versions.

Public documents: Intel 3 Series Express Chipset (MCH), Intel ICH9, Intel 440FX, Intel 82371SB (PIIX3) and 82371AB (PIIX4), System Management Bus 2.0, `docs/specs/fw_cfg.rst` and `docs/specs/standard-vga.rst` of QEMU.

## What is where

| q35 | | i440fx | |
|---|---|---|---|
| 00.0 | MCH, `8086:29c0` revision 0 | 00.0 | 82441FX, `8086:1237` revision 2 |
| 1f.0 | ICH9 LPC, `8086:2918` revision 2 | 01.0 | PIIX3, `8086:7000` |
| 1f.2 | AHCI, `8086:2922` revision 2 (`sata=on`) | 01.1 | IDE, `8086:7010` |
| 1f.3 | SMBus, `8086:2930` revision 2 (`smbus=on`) | 01.2 | USB, `8086:7020`, only with `usb=on` |
| 1d.0, 1d.1, 1d.2, 1d.7 | USB, only with `usb=on`: three UHCI and the EHCI | 01.3 | Power, `8086:7113` revision 3 (`acpi=on`) |

The screen and then the network cards take the first free slot after those, unless told otherwise. `isapc` has no PCI: its IDE, its clock and its DMA are on the ISA bus. Ports 0x80 and 0xF0 read all ones in all three.

## Numbers of the MCH (q35)

Those of its public document, in the configuration of 00.0, and these of its own:

| Place | What |
|---|---|
| 0x50, 2 bytes | Size of the extended TSEG, in MiB. At the start, after a reset and when 0xFFFF is written it reads the size that `mch.extended-tseg-mbytes` gives, 4095 at most. If that is 0, it is a plain register that starts at 0 |
| 0x60, 8 bytes | PCIEXBAR. 0xB0000000 and off at the start. Bit 0 puts it on; bits 2:1 the size: 0 is 256 MiB, 1 is 128, 2 is 64, 3 is not valid. Address, from bit 28, 27 or 26 to 35 |
| 0x90 to 0x96 | PAM. 0x90 rules 0xF0000 to 0xFFFFF by its high half; each of the others two pieces of 16 KiB from 0xC0000, the low one in its low half. Bit 0 of each half, reads go to memory; bit 1, writes |
| 0x9C | SMBASE in memory. 0xFF written reads 0x01: it can be. 0x02 written closes it: the 128 KiB from 0x30000 are seen only in SMM, and the register can no longer be changed until a reset |
| 0x9D | SMRAM. 0x02 at the start; bits 6, 5, 4 and 3 can be written. Closed by bit 4 (D_LCK): then bit 6 (D_OPEN) goes to 0 and only bit 5 can still be written |
| 0x9E | ESMRAMC. 0x38 at the start; bits 7, 2:1 and 0 can be written, and none of them after D_LCK. Bits 2:1, the size of TSEG: 1, 2 or 8 MiB, and 3, the extended one |

**What is closed reads all ones to who is not in SMM, and writes to it are lost**; what was in it before is there again after the reset. This is one of the few places where memory answers with ones.

## Numbers of the ICH9 LPC

| Place | What |
|---|---|
| 0x40, 4 bytes | PMBASE, address in bits 15:7, 0x1 at the start: 128 ports |
| 0x44 | ACPI_CNTL. Bit 7, the ports of PMBASE answer. Bits 2:0, the line of the SCI: 0, 1, 2 are 9, 10, 11; 4, 5 are 20, 21; others change nothing |
| 0x60 to 0x63, 0x68 to 0x6B | PIRQ A to D, E to H: bits 3:0 the line of the PIC, bit 7 not joined to it. 0x80 at the start. The I/O APIC always has them at 16 to 23 |
| 0xA0, 2 bytes | GEN_PMCON_1. Bit 4, SMI_LOCK: once put, neither it nor bit 0 of SMI_EN can be changed until a reset |
| 0xF0, 4 bytes | RCBA: address in bits 31:14, bit 0 puts it on. 16 KiB |
| In RCBA | 0x3140 to 0x3150 (D31IR 0x3140, D30IR 0x3142, D29IR 0x3144, D28IR 0x3146, D27IR 0x3148, D26IR 0x314C, D25IR 0x3150): the PIRQ of each pin in 4 bits, of which 3 count. 0x3210 at the start, but D30IR, 0. 0x3410 (GCS) 0x20 at the start: its bit 5 is NO_REBOOT |
| In PMBASE | 0x00 PM1_STS, 0x02 PM1_EN, 0x04 PM1_CNT, 0x08 PM_TMR, 0x20 GPE0_STS and 0x28 GPE0_EN (8 bytes each), 0x30 SMI_EN, 0x34 SMI_STS, 0x60 the TCO (32 bytes) |
| SMI_EN | Bit 5 an SMI by port 0xB2, 6 by the software timer, 13 by the TCO, 14 by the periodic timer. SMI_STS: 6 and 14, those of the timers |
| Port 0xB2 | 2 turns ACPI on, 3 off; any other, an SMI if SMI_EN allows it |
| Port 0xCF9 | Bit 2 resets the machine; bits 1 and 3 are kept |

Slots without a register (0 to 24) have their pins at PIRQ E to H: pin plus slot, modulo 4.

**SMI by agreement with the firmware**, in files of fw_cfg of 8, 8 and 1 bytes: `etc/smi/supported-features`, `etc/smi/requested-features` (it can be written) and `etc/smi/features-ok`. Bit 0, the SMI goes to all the processors; bit 1, plugging a processor with an SMI; bit 2, taking one out. When the firmware **reads** the last one what it asked is judged: 1 if it is all offered, 2 is not without 1, nor 1 without 0. Once it is 1 it is closed until a reset; if it is 0 it may ask again.

## What the firmware is told

By fw_cfg, ports 0x510, 0x511 and 0x514 (DMA). Besides what every machine says:

| Key | What |
|---|---|
| 0x05, 2 bytes | Processors at the start, with those of `-device` |
| 0x0F, 2 bytes | **One more than the greatest APIC identity possible**, not the number of processors |
| 0x03, 8 bytes | Memory |
| 0x0D | 8 bytes each: how many nodes; the node of each APIC identity, for as many as key 0x0F says; the memory of each node |
| 0x8000 | The tables of `-acpitable`, if there are |
| 0x8001 | SMBIOS in the old form, only in versions that use it |
| 0x8002, 4 bytes | 1: the line of the clock is at 2 in the I/O APIC |
| 0x8004 | The HPETs ([hpet.md](hpet.md)) |

| File | What |
|---|---|
| `etc/e820` | Each piece of memory: 8 bytes the address, 8 the length, 4 the kind (1 memory, 2 reserved). Without spaces between |
| `etc/smbios/smbios-tables`, `etc/smbios/smbios-anchor` | [smbios.md](smbios.md) |
| `etc/msr_feature_control`, 8 bytes | What to put in MSR 0x3A. Bit 0 always; 2 with VMX; 20 with LMCE; 18 with SGX; 17 with its launch control. **There is no file if none but bit 0 would be put** |
| `etc/reserved-memory-end`, 8 bytes | Where the place for memory to be plugged ends, up to a whole GiB. Only if there is one |

Little end first. The ACPI table says it is there: `\_SB` ... `FWCF`, `_HID` `QEMU0002`, `_STA` 0x0B, ports from 0x510, 12 with DMA and 2 without.

## The SMBus

In i440fx within the power function, in q35 at 1f.3. Eight memories of 256 bytes, at 0x50 to 0x57, all zeros. The registers are those of the ICH9, 64 ports, one byte at a time; what is not in this table reads 0:

| Port | What |
|---|---|
| 0 HST_STS | 0 busy, 1 finished, 2 error of the device, 4 stopped, 7 a byte is ready. They go off by writing 1, but busy |
| 2 HST_CNT | 0 interrupt, 1 stop, 4:2 kind, 5 last byte, 6 begin. It reads only bits 4:0 |
| 3, 4, 5, 6 | Command; address in 7:1 and reading in 0; data 0; data 1 |
| 7 | A byte of a block |
| 0xD AUX_CTL | Bits 0 and 1. Bit 1: the block goes through a store of 32 bytes |

- Kinds: 0 quick, 1 byte, 2 byte of data, 3 word, 5 block, 6 block of I2C, where the address comes from data 1 and the bit of reading does not count. The others are an error of the device.
- **If "error of the device" is on, no order is carried out**, and it stays on.
- With the interrupt on, an order is finished when the write that begins it returns. **Without it, the port says "busy" in the first read of HST_STS, and the order is carried out in that read**: the firmware of AMI needs to see it busy once.
- A block without the store goes byte by byte: each time the guest clears bit 7 the next is ready in port 7. When it reads with "last byte" on, that is the last. When it writes, the order goes out with the last one.
- With the store, a written block needs as many bytes as data 0 says, or it is an error. The place in the store begins again at 0 after 32.
- Stop gives "stopped" and is no longer busy.
- The interrupt is up while something but "busy" is in the state and bit 0 of HST_CNT is on. In q35 it is pin A.
- In q35, at 0x40 of its configuration: bit 0 puts the ports on, but it is looked at only when that byte is written: until the first write they answer although it reads 0. Bit 2 is I2C (blocks without their length), 3 resets it and goes off by itself.

## The versions

`pc-q35-N` and `pc-i440fx-N`, and `q35` and `pc` for the last one. `isapc` has none. Each one changes what a device has by itself. **These are data, not code**: `query-machines` with `compat-props: true` gives, for each machine, type, property and value, in the order in which they are put: the last one counts. They are in `answers.py`, under `machines`. What a version changes in the machine itself, and not in a device, is in the free files.

Oxhive gives each machine the version that it was made with, and a machine made with QEMU 10.0 must see the same devices in ours: a difference there makes Windows ask for its licence again, or a network card change its name.

## What the tests ask

| Program | What |
|---|---|
| `q35-test` | D_OPEN and its lock, and that a reset opens it. The four sizes of TSEG with 128 MiB: the byte before it is memory, its first one reads 0xFF. SMBASE: 0 at the start, 0xFF gives 1, 2 closes it for whatever is written, and **what was in memory there is found after the reset**. In `pc-q35-4.1`, 0x9C is a plain register |
| `i440fx-test` | Each register at the start, and each PAM in its four ways |
| `lpc-ich9-test` | An odd PIRQ route does not end the program |
| `tco-test` | [watchdog.md](watchdog.md) |
| `boot-order-test` | The CMOS places 0x38 and 0x3D for each `-boot`, before and after a reset with `once` |
| `fw_cfg-test` | Keys 0 to 0x0F and the files of `-boot` |
| `bios-tables-test` | Every table, byte by byte, of about a hundred machines |

Described from: 2026-12-29, QEMU 10.0.16. Opened, of what may not be taken: `hw/i386/fw_cfg.c`, `hw/i2c/pm_smbus.c`, `hw/i2c/smbus_ich9.c`, `include/hw/pci-host/{q35,i440fx}.h`, `include/hw/southbridge/ich9.h`, `tests/qtest/q35-test.c`; parts of `hw/core/machine.c`, `include/hw/pci/pci_ids.h`, `hw/ide/ich.c`, `hw/acpi/piix4.c`. **Not yet compared with the running program.**

## Compared

`packaging/engine/pages.py` asked this of a QEMU 10.0.16 that runs, and it is as this page says:

- what is in each place of q35 and pc
- registers of the MCH
- what is closed for SMM reads ones and keeps what it had
- registers of the ICH9 LPC
- the agreement with the firmware on SMI
- keys of the firmware
- the SMBus: its memories, and that it is busy once without the interrupt
- versions: they come with query-machines

The rest was only read. Of weight: the SMI that an order raises and what the firmware does with it, the hot plug of processors, the clock of real time, and that each version is as `compat-props` says.
