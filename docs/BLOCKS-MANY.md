# Several requests from one thread

Agreed by those who write the disks over the net, the encryption and the VirtIO disk. Of it there is `src/many.rs`, for raw and qcow2 in a file without the memory of the system, and `bench` uses it. The rest of this page is not made yet: NBD, LUKS, `bell`, `cancel`, memory in parts and the limit in bytes. It is not joined with anything of a machine until it has been measured as the end of this page says.

**Why.** Today a request is a call that returns when it ends, so 32 at once are 32 threads that sleep and wake. The client over the net loses there with 4 KiB. The VirtIO disk does not wait for this with raw and no memory of the system: it has the file by `Node::plain` and gives all of a turn in one call already. So what is to be won is in qcow2, over the net and with LUKS, and it is measured before it is built, with a drive as fast as memory, where the drive does not hide the rest.

**What was measured** (2026-12-30, `bench` of ours and of Debian 13's qemu-img, by turns, 15 of each; the drive is in memory, without the memory of the system in between; two machines with an AMD EPYC 7763). Ours divided by theirs with native calls: less than 1 is better.

| qcow2 | Time | Processor |
|---|---|---|
| 4 KiB, 1 at once | 0.72 to 0.81 | 0.60 to 0.64 |
| 64 KiB, 1 at once | 0.78 to 0.86 | 0.73 to 0.79 |
| 4 KiB, 32 at once | 0.78 to 0.97 | 2.2 to 2.3 |
| 64 KiB, 32 at once | 0.81 to 0.96 | 2.5 to 2.7 |

Theirs with threads uses more processor than ours in all of them. With 32 at once each request of ours wakes a thread, and with native calls nearly none does: that is what this page is for. So it goes on with qcow2 and NBD. LUKS and raw are not measured yet.

**What it gives** (the same day and in the same way, with the interface, against the best of theirs, with threads or native; one machine with an AMD EPYC 9V74 and one with a 7763). The last column is a small program that asks the same of the drive with no format at all and one thread, divided by theirs: nothing with one thread can be much below it.

| 32 at once | Time | Processor | The least there can be, in time |
|---|---|---|---|
| raw, 4 KiB, read | 0.47 to 0.53 | 0.47 to 0.53 | 0.44 to 0.51 |
| raw, 4 KiB, write | 0.53 to 0.54 | 0.54 | 0.47 to 0.50 |
| qcow2, 4 KiB, read | 0.67 to 0.69 | 0.83 | 0.56 to 0.65 |
| qcow2, 4 KiB, write | 0.69 to 0.77 | 0.83 to 0.88 | 0.59 to 0.60 |
| raw, 64 KiB, read | 0.90 to 0.94 | 0.86 to 0.89 | 0.84 to 0.90 |
| raw, 64 KiB, write | 0.87 to 0.88 | 0.85 to 0.88 | 0.84 to 0.85 |
| qcow2, 64 KiB, read | 0.83 | 0.24 to 0.92 | 0.76 to 0.77 |
| qcow2, 64 KiB, write | 0.88 to 0.89 | 0.22 to 0.23 | 0.75 to 0.76 |

Where theirs was faster with threads, its processor is that of the threads: that is why some of the figures are so low. Not measured yet: a drive that is not in memory.

On two Intel processors, in the same way (microseconds, ours / the best of theirs; *level*: the turns overlap):

| | Xeon 6975P-C | Xeon Platinum 8573C |
|---|---|---|
| raw, 4K x1, read | 5.4 / 10.76 | 28.51 / 28.95 *level* |
| raw, 4K x1, write | 5.81 / 11.75 | 29.76 / 29.38 *level* |
| raw, 4K x32, read | 2.01 / 3.26 | 2.17 / 3.68 |
| raw, 4K x32, write | 2.15 / 3.32 | 2.53 / 3.67 |
| raw, 64K x1, read | 23.4 / 29.31 *level* | 32.33 / 38.61 |
| raw, 64K x1, write | 21.32 / 23.69 *level* | 33.95 / 41.32 |
| raw, 64K x32, read | 10.58 / 12.05 | 9.58 / 11.45 |
| raw, 64K x32, write | 9.58 / 10.41 | 12.68 / 14.25 |
| qcow2, 4K x1, read | 5.76 / 10.63 | 29.71 / 29.25 *level* |
| qcow2, 4K x1, write | 6.07 / 15.08 | 29.02 / 31.02 *level* |
| qcow2, 4K x32, read | 2.13 / 3.35 | 2.24 / 3.44 |
| qcow2, 4K x32, write | 3.19 / 4.14 | 3.0 / 4.35 |
| qcow2, 64K x1, read | 21.08 / 34.14 *level* | 31.59 / 38.76 |
| qcow2, 64K x1, write | 20.28 / 34.1 | 35.98 / 42.58 |
| qcow2, 64K x32, read | 10.87 / 11.95 | 9.5 / 11.45 |
| qcow2, 64K x32, write | 11.87 / 10.37 **behind** | 13.58 / 14.23 |

The one that is behind is so against their threads, which take 13.9 us of processor for each request, and ours 3.0. Why is not known yet.

## What there is for who asks

`Queue::new(&node, most)` gives a queue for as many as `most` requests. None: that disk gains nothing with it, and it is asked in the old way. A disk can have several. One thread may submit and another collect.

| Call | What it does |
|---|---|
| `submit(list)` | Takes as many as fit, in one go, and returns how many. It waits neither for the drive nor for a socket. None: it is full, and there is room when `collect` has given one; or an error that says that it will never take more, so that nobody asks for ever. One that is alone may begin only with `collect`, which then does it in the thread that waits |
| `collect(ends, wait)` | Does the work that there is for who waits, and puts in `ends` all that have ended, each with its number and its own result. `wait`: not at all, until one ends, or until a moment |
| `bell()` | A descriptor that can be read when `collect` has something to do: there may be no end yet. It also rings when there is room again. It is for who already waits for other things |
| `cancel(number)`, or all | Asks for it. It may do nothing. The end comes all the same, once |
| `settle(limit)` | Waits until nothing is under way, or that long, and says what has not ended |

A request has a number that who asks chooses, what it is (read, write, zeros, discard, flush), a place, its memory in one or more parts, and whether it has to be on the drive when it ends (FUA).

## What holds, whatever is below

1. **Each request ends once**, also when it fails, is cancelled or the connection goes.
2. **The memory is of the queue until the end is collected.** To drop a queue does not wait for ever for a drive that does not answer: after a limit the queue, its memory and the file are left to a thread that waits, and whoever dropped it goes on. Nobody writes in memory that was let go. What is lent of the memory of a guest needs besides that the guest is not told that a reset ended before all has ended.
3. **There is no order between those under way.** Who wants one after another waits for the end of the first. It is what VirtIO, NVMe and NBD already say.
4. **A flush covers what was collected before it was submitted**, and no more. So a guest is told that a write ended only after it was collected. An error of it is for ever, in all the queues of that disk and in `flush`: what the drive said that it could not keep is not known to be there because a later flush goes well.
5. **FUA is a promise and not a hint.** What is below does it (NBD, a file that can), or the write is followed by a flush before its end is told.
6. **What was done in part is not an end.** The rest is asked again, and only then it is told.
7. **Snapshot, resize, check, close and letting go of the disk wait for all that is under way**, from the moment in which `submit` took it, also if no thread has begun it yet, and what comes after waits for them. They wait until it has ended, not until it is collected, and whoever waits moves the ends of all the queues meanwhile: so the thread that would collect may be the same one that asks for a snapshot.
8. The four rules of the order of the writes of qcow2 do not change: the end of a write is told when `write` would have returned.

9. **What is read encrypted goes to memory of our own.** In that of who asked only decrypted bytes are ever written, and only of what was read whole. If a read fails, what is there is not known, but it is never what was encrypted. LUKS1 has nothing that proves that the bytes are the right ones, and this does not promise it.
10. **Memory of our own stays with its request until what is below has really ended**, also after a cancel or a connection that went: a late answer never writes in that of another.
11. **What is written encrypted is copied in `submit`**, so a guest that changes its memory meanwhile changes nothing.
12. **The memory for all that is under way has a limit in bytes for each queue.** When it is reached `submit` takes fewer and does not wait: it is tried again after `collect` has given at least one, because who asks may be the one that has to collect. With nothing under way it always takes at least one; one larger than the limit is done in pieces, and ends once with the worst of its results.
13. **Each request has its part in the key**, so a close or another password does not take it away in the middle.
14. **Each request has its own error**, and one that fails says nothing of the others. After a read that failed, what is in its memory is not known.
15. **A request ends with the image with which it began**, also if another takes its place meanwhile.
16. **Who writes less than a block waits for those that touch it, and they for it.** To write a part, the block is read and written whole, and another that ended in between would be lost. The same for a sector of LUKS and for the part of a cluster that is copied.
17. **To drop a queue of a connection that others use** leaves what is under way without an owner: its answers are read and thrown away.
18. **While a connection is being made again** `submit` goes on taking up to `most`. Only then is there a thread for it.
19. **At rest there is nothing**: no thread, and nobody that wakes or looks at the clock. The end says when it was submitted, for who counts.

## What is below

| | How |
|---|---|
| Any disk | A few threads that call `read` and `write`. They begin when there is work and go when there has been none for a while, so at rest there are none, nor their memory. All that has nothing better uses this, and the old way stays while somebody calls it |
| File, without the memory of the system (`O_DIRECT`) | The native calls of Linux (`io_submit`, `io_getevents`), many in one call. The filter of Oxhive lets them through today |
| File, with the memory of the system | The threads: there the native calls wait inside, so nothing would be gained |
| io_uring | The filter of Oxhive closes it, and this page does not ask to open it: it has had many faults of the kernel, and a machine would be nearer to them. If it can be begun it may be used, and that is measured apart. Nothing depends on it |
| raw | Moves the place, and hands the list down |
| NBD | The heads and the data of the whole list in one `sendmsg`; what did not fit goes before anything else. Who collects reads all the answers that have come. No thread for each one. `bell` is an epoll with the socket and an eventfd, for what the socket does not tell: what TLS has decrypted already, ends that did not fit, errors. To cancel does nothing; to drop the queue closes the connection. A queue has a connection of its own only if the server says that several see the same. What is smaller than the block of the server goes in the threads |
| LUKS | Encrypts the list before handing it down and decrypts when it collects, by rules 9 to 13. What does not begin or end with a sector goes the usual way. Not shared among threads until a measure says that it pays |
| qcow2 | Goes once through the tables for the whole list. What has its place goes down as it is; what needs a new cluster, a copy or a table that is not in memory goes the usual way, in the threads |

What a request of qcow2 or raw holds is a count that any thread can lower (`src/door.rs`), and who wants to be alone shuts it. It is the same with which a disk is let go of.

A disk that keeps nothing (`null-co`, `null-aio`) ends its reads and writes in `submit` itself, also when one is alone. With `latency-ns` they go to a thread, which waits.

**One thread or two.** `many::threads` says in how many threads, each with a queue of its own, so many requests at once go best: two for raw with 16 or more of up to 16 KiB, and one for all the rest. The program without a format took 8 to 13 % less time in raw with 4 KiB with two threads, and nothing less with four, for 0.6 to 1.0 us more of processor for each request. In raw that leaves the whole well under the best of the original. In qcow2 it would not, so there it is one. `bench` asks it, and what it gives in ours is not measured yet.

Two queues in one connection wake each other up: it is measured before anything is built for it.

## When it goes on

qcow2 (with raw, that is below it) and NBD first, by turns with Debian's programs and with our old way, with the spread: 4 KiB and 64 KiB, 1 and 32 at once, reads and writes; time, processor, calls to the system and memory, also at rest.

- With 1 at once it is no slower than the old way. With 32 it is faster than the original and uses less processor. If not, it stops here and is thought again.
- The power cut at every write and each write, flush and discard failing once, asked by a queue, with the ends in any order.
- A queue dropped with requests under way, a connection that goes in the middle, a cancel at every moment.
- All of it again with the filter of Oxhive on, and with the native calls closed too: slower, and right.

Then the VirtIO disk and LUKS, in this order, each with the same.
