# The machines of `avr`

Four boards with a chip of Atmel, now Microchip. One processor, no buses, no disks, no network, no firmware of its own.

Public documents: the data sheets of ATmega168, ATmega328P and ATmega640/1280/1281/2560/2561, and the "AVR Instruction Set Manual". What follows is what is done of them, and where it is different.

## The boards

| Machine | Other name | Text | Chip | Processor | Program memory | Memory |
|---|---|---|---|---|---:|---:|
| `arduino-duemilanove` | `2009` | Arduino Duemilanove (ATmega168) | `ATmega168` | `avr5` | 16 KiB | 1 KiB |
| `arduino-uno` | `uno` | Arduino UNO (ATmega328P) | `ATmega328` | `avr5` | 32 KiB | 2 KiB |
| `arduino-mega` | `mega` | Arduino Mega (ATmega1280) | `ATmega1280` | `avr51` | 128 KiB | 8 KiB |
| `arduino-mega-2560-v3` | `mega2560` | Arduino Mega 2560 (ATmega2560) | `ATmega2560` | `avr6` | 256 KiB | 8 KiB |

- The clock is of 16 MHz. The chip has it as `xtal-frequency-hz`, and does not start without it.
- One processor, no more. `-m` and `-cpu` change nothing in the chip. There is no machine by default.
- The names of the objects: the chip is `mcu` in the machine; in it `cpu`, `power0`, `power1`, `usart0`…, `timer1`…

## Memory

There are 24 bits of address. What the processor sees as program is at 0; what it sees as data is at 0x800000. Below, the addresses of data are without that 0x800000.

| At | Is |
|---:|---|
| 0x00 | The 32 registers. Only the processor sees them |
| 0x20 | 64 registers that `in` and `out` also reach, as 0–0x3f |
| 0x60 | More registers, up to 0x100 in the small two and 0x200 in the other two |
| 0x100 or 0x200 | Memory |

The program memory cannot be written, not even by the instruction for it. The memory begins with zeros.

### The registers of the chip

Those of Mega are also of Mega 2560.

| At | Small two | Mega |
|---:|---|---|
| 0x20, 0x23, 0x26, 0x29, 0x2c, 0x2f, 0x32 | Lines B, C, D (0x23–0x2b) | Lines A to G |
| 0x100, 0x103, 0x106, 0x109 | | Lines H, J, K, L |
| 0x44, with 0x6e and 0x35 | Clock 0, of 8 bits | The same |
| 0xb0, with 0x70 and 0x37 | Clock 2, of 8 bits | The same |
| 0x80, with 0x6f and 0x36 | **Clock 1, of 16 bits** | The same |
| 0x90, with 0x71 and 0x38 | | **Clock 3** |
| 0xa0, with 0x72 and 0x39 | | **Clock 4** |
| 0x120, with 0x73 and 0x3a | | **Clock 5** |
| 0xc0 | **Serial port 0** | The same |
| 0xc8, 0xd0, 0x130 | | **Serial ports 1, 2, 3** |
| 0x64 | **Saving, 0** | The same |
| 0x65 | | **Saving, 1** |
| 0x3f, 0x4c, 0x60, 0x74, 0x78, 0xb8 | Kept memory, SPI, watchdog, outer memory, converter, TWI | The same |

Only those in bold are done. The rest are there by name (as devices that say that they are not done), read 0 and ignore writes. Their names: `avr-eeprom` (3 bytes), `avr-spi` (3), `avr-watchdog` (1), `avr-ext-mem-ctrl` (2), `avr-adc` (8), `avr-twi` (6), `avr-timer8` (5), `avr-timer8-intmask` (1), `avr-timer8-intflag` (1), `atmega-gpio-a`… (3 each; I is not used, as in the chip), and under all of them `I/O`.

## Interrupts

The number is that of the data sheet, that counts from 1. The program goes to the word 2 × (number − 1).

| | Small two | Mega |
|---|---|---|
| Clock 1: capture, A, B, C, overflow | 11, 12, 13, —, 14 | 17, 18, 19, 20, 21 |
| Clock 3 | | 32 to 36 |
| Clock 4 | | 42 to 46 |
| Clock 5 | | 47 to 51 |
| Serial 0: arrived, empty, sent | 19, 20, 21 | 26, 27, 28 |
| Serial 1 | | 37, 38, 39 |
| Serial 2 | | 52, 53, 54 |
| Serial 3 | | 55, 56, 57 |

- The lowest number goes first. Nothing is taken while bit I is 0, nor between an instruction that skips and the one skipped.
- **Taking an interrupt forgets it**, though its device has not lowered the line. It comes again when the device raises the line again, also if it was already high. So for the serial port: each byte written with "empty" on, and each write of its register B.
- The address that is kept in the stack is of words, low byte first, three bytes in `avr6` and two in the others, and the stack pointer goes down after each one. Then I is 0.
- If the line goes low before it is taken, it is lost.

## The processor

Three models: `avr5`, `avr51`, `avr6`. All have the instructions of 2 words, the moves of pairs, the multiplications and the breakpoint. `avr51` adds RAMPZ and `elpm`; `avr6`, besides, EIND, `eijmp` and `eicall`, and addresses of 3 bytes. None has RAMPD, RAMPX nor RAMPY: they read 0 and ignore writes. EIND can be written in all three.

- On reset: program at 0, all registers 0, all flags 0 **except I, that is 1** (in the chip it is 0), and the stack pointer at the last byte of memory (`init-sp`).
- The stack pointer, the flags and those RAMP can be reached as registers 0x38–0x3f, and as data at 0x58–0x5f; the 32 registers as data at 0–0x1f. A load or a store there has to work as with any memory.
- `sleep` waits for an interrupt, and wakes only with I at 1. `wdr` does nothing. `break`, and an instruction that the model does not have, stop the machine as a breakpoint does.
- A program that runs past 0x800000 ends the engine in the original. It is not possible with the instructions there are.

### The debugger

35 registers: the 32 (1 byte), the flags (1), the stack pointer (2), the program counter in bytes (4). The description is that of GDB for AVR. The debugger asks for places of data with 0x800000 added, and so they are here. A breakpoint is placed at the address without that part.

### When a machine is moved

`cpu`, version 1: the program counter in words, the stack pointer, whether it is skipping, the 32 registers, each in 32 bits; the flags in one byte; RAMPD, RAMPX, RAMPY, RAMPZ and EIND in one byte each. **The clocks, the serial ports and the saving registers are not kept by the original**: a machine that is moved has them as new. Ours can add them only as pieces apart, that the original does not have to know of.

## The serial port

Seven registers of a byte: 0 state (A), 1 control (B), 2 format (C), 4 and 5 speed (the second, 4 bits), 6 data. 3 is empty. On reset, A is 0x20 and C is 0x06.

- Speed, parity and stop bits are kept and have no effect. Of the size of a character, the bits that are over are taken off when it is read: 5, 6, 7 or 8. Nine is taken as eight; the three sizes that are not allowed leave the last one.
- **Sending** goes out at once, all the bits. If sending is off (B bit 3) it is lost. State bit 6 (sent) and bit 5 (empty) go on; if B bit 6 asks for it, the line "sent" goes up and bit 6 goes off again; if B bit 5 asks for it, the line "empty" goes up.
- **Receiving**: one byte waits, no more. The next one is not taken from the other side until that is read, or while receiving is off (B bit 4). State bit 7 goes on, and the line if B bit 7 asks for it. Reading 6 gives it, lowers bit 7 and the line. Reading with nothing gives 0.
- Writing A: only bits 0, 1 and 6 count. Bit 6 at 1 clears it and lowers its line.
- Writing B: bit 1 cannot be written. Turning receiving off throws away what waits, but leaves state bit 7 as it was. Then the three lines are set again, each as its bit of B and its bit of A say.
- While it is off for saving (below) it reads 0 and ignores writes. Going off resets it.

## The clock of 16 bits

14 registers of a byte: 0, 1 and 2 control A, B, C; 4–5 the counter; 6–7 the top (ICR); 8–9, 10–11, 12–13 the three to compare with; low byte first. And apart, one byte of what is asked for and one of what happened: bit 0 overflow, 1 A, 2 B, 3 C, 5 capture.

- It counts on the clock of the machine, 16 MHz divided by what B bits 2-0 say: 1 by 1, 2 by 8, 3 by 64, 4 by 256, 5 by 1024; 0 is stopped (in the original nothing arrives then, but the counter still moves if it is read; ours stands still, as the chip). 6 and 7, from a pin, are not done: it stays stopped. The length of a count is a whole number of nanoseconds, cut: 62 for 1, 500 for 8.
- Ways of counting (B bits 4-3 and A bits 1-0): 0, up to 0xffff; 4, up to the first to compare with; 12, up to the top. The others (PWM) are not done: nothing happens at any moment, though the counter can be read. The pins and the capture are not done.
- Reading the low byte of the counter keeps the high one, that is what is read next; for writing, the high one first, and it is taken with the low one. The top goes the same way, and can be written only in way 12. The three to compare with are written byte by byte.
- When it arrives at one that is asked for, its bit of what happened goes on and its line goes up. Those that are not asked for leave no bit. On arriving at the top it begins again from 0; from 0xffff too.
- **What happened is a byte that keeps what is written**: a 1 does not clear it, as it would in the chip. The lines only go down with a reset.
- **Of the third to compare with**, the original looks at whether it is under what was found until then, but it waits for the place of the second one. In ours it waits for its own, as the chip does. No test sees it.
- Writing any register works out again when the next one is. Writing what is asked for does not: it counts from the next write or the next arrival.
- Reset puts the counter at 0 and lowers the lines; the registers stay as they were. Going off for saving only does that: it goes on counting.

`cpu-frequency-hz` has to be given, and there is an `id` with no effect.

## Saving

A byte, 0 on reset, that keeps what is written; each bit that is 1 turns something off. Of 0x64: 1 serial port 0; 3 clock 1. Of 0x65: 0, 1 and 2 serial ports 1, 2 and 3; 3, 4 and 5 clocks 3, 4 and 5. `avr_power.c` is free and can be taken.

## Giving it a program

`-bios FILE`. It is looked for as firmware is. If it is ELF, for AVR and little-endian, it is loaded where it says; its start has to be 0, and its model that of the chip, or it does not start: it says what the machine is and what the file is for. If the model is not known it warns and goes on. If it is not ELF it is put as it is at 0 of the program memory.

Without `-bios` it starts with the program memory at zeros, that is `nop`. `-kernel` is not used. An ELF file can also come by `-device loader`.

## What holds tests back

- `avr_mega2560` of the functional ones: it runs FreeRTOS with `-bios`, on the serial port 0 and a clock of 16 bits, and reads what it prints.
- All those that go through every machine: `test-hmp`, `qom-test` and `machine-none`, that ask for the four boards to start without anything.

## What is not proved

The devices and addresses agree with what Debian's program, 10.0.13, answers when it is asked for them. The rest was only read.
