# The serial bus of POWER10

For `pnv-spi-seeprom-test`. Six controllers in each chip, `pnv-spi`, in the registers 0xC0000 + 0x20 × N of [powernv-machine.md](powernv-machine.md). Read, not seen running. Bits from the high one of 64.

Each one has a bus, `chipC.spi.N`, with one device at most: `-device 25csm04,bus=chip0.spi.2,cs=0,drive=ID`, a memory of 512 KiB. In it, 3 reads (three bytes of address, then data as long as it is selected), 6 lets it be written, 2 writes, 5 reads its state. Bytes go to the device in groups of 4, high byte first, and one by one in controller 2.

## Registers

| | |
|---|---|
| 0, 2 | Kept |
| 1 | Counts: bits 0–7 N1 and 8–15 N2, in bits, rounded up to bytes; 24–31 and 32–39 the turns of the two loops. For N1: 49 the counts of the order are forced, 50 sends, 51 receives. For N2: 52 waits for new data, 53, 54, 55 as 49 to 51 |
| 3 | Clock. 24–27: 5 and then 10 start the controller again, and it is 0x0084000000000000. 29–30: 0 or 2, each ninth byte is of correction |
| 4 | 32–47 what is waited for, 48–63 the bits that are not looked at |
| 5 | What is to be sent. Writing puts "full", takes away "missing", and **makes the sequence go on** |
| 6 | What was received, the last 8 bytes. Reading takes "full" away, and makes the sequence go on if it was waiting |
| 7 | The sequence, eight orders of a byte |
| 8 | State. Only 1 and 5 are written |

State: 0 received full, 1 received over another, 4 to send full, 5 over another, 6 missing; 8–15 the sequence: 1 stopped, 2 reads an order, 4 does it, 8 goes on; 16–27 the shifter: 1 stopped, 2 begins, 4 N1, 0x10 waits, 0x20 N2, 0x100 finished; 28–31 which order; 35 error. Others of 0x20 read all ones. A reset takes the counts away and lets go of the device; the registers and the state stay.

## The sequence

From the first order if it was stopped, or from the one it was in. The error is taken away. After the eighth, as if there was a 0x00.

| | |
|---|---|
| 0x00 | Stops: both stopped, loops at 0 |
| 0x10 | Lets go of the device: the shifter, finished |
| 0x11 | Selects it: begins. Another number: the shifter is stopped, and the sequence too |
| 0x3M | N1. If the shifter is stopped or finished, error and stops |
| 0x4M | N2. Without an N1 since it was selected, error and stops |
| 0x6M | If received is not full, waits. The low 16 bits are compared: the same, the next one; if not, to M, and after 16 times it stops. In both, it is not full any more |
| 0xEM, 0xFM | To M, as many times as the turns say; then the next |
| 0xC0, others | Nothing |

**N1 and N2.** With M, M bytes: N1 sends and N2 receives; if they are forced, as the bits of register 1 say. With M 0, the count of register 1 and its bits. At most 8 bytes, or 9 with correction. An N1 with an N2 right after it is one single transfer, and it goes with the N2.

- One that sends takes its bytes from register 5, high one first; N2 goes on after those of N1. Beyond the eighth, and if it does not send, 0xFF. With N1, if it is not full, it waits, without going on. When it has gone out, it is not full.
- One that receives, if received is full, waits, without going on.
- If N2 waits for new data (bit 52) and there is N1 before it: "missing", the shifter in N2, and it stops at N2 until 5 is written.
- What comes in the part that receives goes in register 6, pushing what there was to the left, but the ninth bytes. Then received is full, or, if it was, over another.
