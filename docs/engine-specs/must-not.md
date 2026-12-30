# What ours must not do

The faults of safety that QEMU published in 2026, turned into rules for whoever writes a part of the engine. Rust already refuses some of them, but not all: a program that ends by a check is
also a machine that is lost, a state that is believed twice is wrong in any language, and there is `unsafe` where memory is shared with the guest or with the kernel.

Who is not believed: **the guest**, also its administrator; **a file that somebody brings**; **whoever is at the other end of a connection**, before and after saying who it is; and **the node that sends a machine**.

A rule is kept when its test is there and fails without it. The numbers are those of published faults that are corrected, for whoever wants to read about the class. Rules without a number are there because the class is known anywhere.

## Who is called while it works

| | The fault | The rule for ours | The test that shows it | Writers |
|---|---|---|---|---|
| 1 | What a device writes for the guest reaches a register, and the device is changed or taken away while it is still working (2026-17588, 2026-111819, 2026-128868) | A device writes only to memory of the guest. An address of registers is `Beyond`, for data, rings, the answer of a request and the message of an interrupt alike. No way around `cx` "because it is faster" | For each address that the guest gives to the device: point it at each kind of register that the machine has, its own among them. Nothing changes there, and the device goes on or says that it failed | 5, 6, 7, 12, 13, 14, 15, 16, 17 |
| 2 | The same, but from a timer, a cable, a packet or a drive that answers, which did not go through the guard that the accesses of the guest had (2026-111819, 2026-17588) | Everything that enters goes by the same door: `due`, `answered`, `line` and `message` have the same limits as `write`. No call from outside of `Machine` | Rule 1 again, begun by a timer, by an answer and by something that is plugged | 1, 5, 6, 7, 12, 13, 15 |
| 3 | What was under way comes back to a device that is no longer there (2026-66899, 2026-50625) | To take out or to reset is: forget what was asked, wait until nobody has a piece of the memory, and only then let go. An answer to something forgotten does nothing. The same for the timers and the threads of a processor that is taken out | With one request that does not answer yet: take the device out, reset it from each place that can do it, reset the machine, and move it. Then let the request answer. Each in every kind of request | 1, 5, 6, 7, 8, 12, 13, 14, 15, 17 |
| 4 | Two threads look at the same list or name, and one changes it (2026-142016, 2026-93834) | The state is of one thread or behind the lock of `Machine`. What another thread needs is given to it whole, as a copy that does not change | Add and take away without rest from one thread while the other uses it, under the checker of threads | 1, 8, folders |
| 5 | A thing is taken away and its name stays in another place (2026-66020) | One owner for each thing. The others keep its number, and look for it each time; not being there is an answer | Make, use, take away, and use by each of the ways that had it: the pointer of the mouse, the screen, a queue | 7, 14 |

## Lengths, places and rings

| | The fault | The rule for ours | The test that shows it | Writers |
|---|---|---|---|---|
| 6 | A length is checked, and another one is used to copy (2026-66900, 2026-18237) | One length for each piece: the one checked is the one used. What a header says is never more than what arrived, and what is over is cut before anything is kept | Packets with less, the same and more than their header says, also when two are joined, up to the largest | 7, 15, 22 |
| 7 | A subtraction goes under zero, or a number changes its sign or its size on the way (2026-127233, 2026-61403, 2026-6426, 2026-18204) | Numbers of others are added and taken away with `checked_`, and changed of size with `try_from`. No `as` with a number of the guest, of a file, of the network or of a state | Every length with 0, 1, one less than the header, the header, the largest, and with its highest bit on | all |
| 8 | A place inside of a message, or the number of a line, is used without looking whether it is there (2026-132127, 2026-123070) | `get`, and not `[ ]`, with what comes from outside; not being there is an error for the guest | The first one that is not there, and the largest that can be written | all |
| 9 | What the guest wrote is read twice, and it changed in between | What is in memory of the guest is copied once, checked, and used from the copy | Another processor that changes the descriptor without rest while the device works | 6, 7, 12, 13, 14, 15, 17 |
| 10 | Rings are used by whoever still has their old address, or an address is worked out from another ring (2026-135813, 2026-135062) | A ring has its address looked for again when it is set, and nobody has it after it is stopped. Whoever has it outside of the program (the kernel, another process) is told to stop, and has answered, before it is given up. One that is stopped does not start by a notice of the guest | Rings beyond the memory, on its edge, in two pieces and moved while it works; a notice after stopping, before starting and between both | 6, 7, 8 |
| 11 | What the kernel leaves in a page shared with it is believed (2026-142127) | Also the kernel's lengths are cut to the room that there is: it costs nothing | A page with every length wrong | 8 |
| 12 | An answer has more or fewer bytes than the guest gave room for, and the program ends (2026-18609) | Room too small is an error for the guest. No `assert`, `unwrap` or `expect` on what the guest chose | Each answer with room for 0 bytes, 1 and one less than it needs | 6, 7, 12, 13, 17 |
| 13 | A guest asks faster than somebody answers, and what waits fills up (2026-18410) | Every row has an end, and when it is full the guest waits or is told no. Nothing grows because the guest wants it to | Ask without rest with an outside that does not answer: the memory stays the same, and all goes on when it answers | all |
| 14 | A device is told to work in a way that is not its own (2026-7180) | What the guest says of a device is compared with what the device is, before giving it anything | Each kind of transfer against each kind of end | 13 |

## Pictures

| | The fault | The rule for ours | The test that shows it | Writers |
|---|---|---|---|---|
| 15 | The size of the picture is remembered from before, and the picture is now another, smaller one (2026-77913, 2026-97889) | The size goes with the picture, in one thing. Whoever draws takes both at once and remembers neither | Text, graphics and blank, one after another, with each size going down, and with two drawers on one screen; a look and a photograph in between | 14, 7 |
| 16 | The bytes of a line are fewer than its points need, or so many that the last line falls outside (2026-16271, 2026-15251) | Width, height, bytes of a line and where it begins are checked together, with numbers that do not overflow, against the memory that there is. The way in and the way out each have their own bytes of a line | Bytes of a line of 0, one less than needed, negative where there is a sign, and the largest; the last line exactly at the end and one byte beyond | 14, 7 |

## The other end of a connection

| | The fault | The rule for ours | The test that shows it | Writers |
|---|---|---|---|---|
| 17 | An NBD client says a length larger than what it sends, and the server ends (2026-125683) | An option is read whole, up to a limit, and taken apart inside of its own bytes. What does not fit is an error for that client alone | Each option with a length larger and smaller than its contents, and cut at each byte. Another client goes on | disks |
| 18 | What a client agreed on for one disk is used for another (2026-124559) | What was agreed belongs to that disk and that connection, and is forgotten when another one is chosen or the choice fails | Agree on one, choose another, and ask with what was agreed first | disks |
| 19 | An NBD server says that it has answered, and has answered only a part (2026-126657) | The room for an answer is zeros or is not given. An answer is good when all its bytes have been counted, each once; if not, it is an error of the disk | Answers with a hole, twice the same piece, beyond the end, and "done" with nothing | disks |
| 20 | Somebody who has not said who they are fills the memory (2026-101291) | A limit in **each** place where bytes wait, counted after opening them too, and shorter before knowing who it is | Send without rest to one that does not read, before and after entering | 2, 14, disks |
| 21 | Writing nothing is taken as a failure, with the reason of an earlier one (2026-84788) | An error is what the call gave back, never what was left from before. Nothing to write is done | A first message of 0 bytes, on a connection that had to wait just before | 2, 14, disks |
| 22 | The state that arrives in a move is believed (2026-6426) | `check` refuses all that could not have been written by the guest or by ours: each length against its room, each place against its ring | The laws with states of any bytes: it is refused, or the machine works and does not end | all |

## Files, firmware and help inside the guest

| | The fault | The rule for ours | The test that shows it | Writers |
|---|---|---|---|---|
| 23 | A count of blocks is worked out with the wrong unit, and the table is shorter than what is read of it (2026-118594) | A table is asked for by how many it has, and read by the same number. The unit is in the name or in the type | Each format with every size of block and of table that it allows, not only the usual ones | disks |
| 24 | A format is guessed from bytes that the guest can write | Who opens says the format. A raw disk is never another thing because of how it begins | A raw disk that begins as each other format is opened as raw | disks |
| 25 | A window over memory is put on top of memory that was locked (2026-81627) | What the chipset locks stays locked whatever asks: a device, a window or a helper of the firmware. A window is checked against its own room when it is moved, not only when it is made | With the memory of SMM locked, try each window that moves on each of its pages: the guest reads and writes the same as before | 4, 5, 8, 11 |
| 26 | A key is let go while another thread uses it | Whoever uses a key has a part in it (`Arc`), and it is wiped when the last one ends | Close the session with work under way | 7, disks |
| 27 | A message for a person is longer than the room worked out for it (2026-142015) | Text is made with what the language gives, and what the guest puts in it is cut and shown without signs of control | A guest that ends with every byte in its message | 8 |
| 28 | A file is opened by a name that somebody else can change for a link (2026-12080, 2026-93834) | Each step is opened from the one before, without following links, and what is changed is what was opened, not its name | Change the folder for a link, and back, without rest while it is used | folders, agent |

One of 2026 is not of safety but breaks the network: frames shorter than 60 bytes from any network are filled with zeros up to there before a card has them (2026-118490; writers 15 and 22).

## Before saying that a part is done

1. For each number that enters: who says it, its least and its most, and what happens outside of them.
2. Rules 1, 2 and 3 with **your** device, and not only with the example.
3. The fuzzer of the part knows how to say all of its orders, and has gone on for a night.
4. `grep` for `unwrap`, `expect`, `[`, `as` and `unsafe` in what you wrote: each has a reason that does not depend on the guest.

Described from: 2026-12-30, the descriptions of the published faults of 2026 in the tracker of Debian, and what the messages of the corrections of QEMU that are public say. Whoever wrote this page
has read source of QEMU for other work, and writes nothing of the engine; there is nothing here of how QEMU is made inside.
