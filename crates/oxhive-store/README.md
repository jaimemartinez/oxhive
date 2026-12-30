# oxhive-store

4 KiB blocks replicated across nodes, and the service that serves them to QEMU as disks.
**Experimental: do not store anything here without a backup.** What a person sees, how it is used and
what it does when something fails is in [docs/REPLICATED.md](../../docs/REPLICATED.md); this is the inside.

## Failure model

Tolerated: power cuts at any instant, partial and reordered writes, fsync failures (after
which the kernel "lies", treating pages that never reached the disk as clean), full disks,
flipped bits, and lost, repeated, delayed or reordered messages. With N replicas, the volume
keeps serving while a majority is sound.

Assumed: a successful fsync leaves the data on disk; a power cut leaves each sector with old
bytes, new bytes or a mix; a file cut short while growing ends at its old length, its new
one or a sector boundary; and nodes fail but do not lie on purpose.

## Local engine

A directory with `seg-N.log` segments. Each record has a 128-byte header (kind, volume,
block, epoch, version, its own offset and segment, and "fsynced up to here") with its
checksum, and a separate one for the payload. A small file, `marks`, says up to where the last
segment was confirmed, in two copies that take turns. Checksums are BLAKE3 with a random key per
segment: a guest cannot write anything on its disk that looks like a record.

| Invariant | Why it holds |
|---|---|
| **M1. The state is the maximum of the records.** Read order and repeats do not matter | Blocks: the highest (epoch, version) wins. Metadata: field-by-field maximum; every field only grows |
| **M2. Confirmed data is on disk** | A batch is written and fsynced, and then `marks` is, which vouches for it. The index and the answer come after. A new segment is used only after fsync of the file and the directory |
| **M3. A torn tail is not corruption** | Damage before the point that `marks` gives is corruption; after it, a batch that was never confirmed, which is trimmed. It is in another file because the end of the log is damaged together, and because what is written there later hides what was the end before. A copy of `marks` is only written with its batch on disk and nothing after it, so a power cut never leaves a copy and the end of the log torn at once: if both are bad, it is damage. A log that ends before that point has lost something |
| **M4. Damaged data is never returned or replaced by older data** | If the header can be read, the block is "lost" with its version. If not, we cannot tell what is missing: the whole replica becomes **suspect** and stops voting |
| **M5. No carrying on after a failed fsync** | Any write error takes the engine out of service. On reopening, whatever follows the last safe point is rewritten and fsynced before use, since it may live only in the cache |
| **M6. Compaction survives a cut at any step** | Everything live is copied to a new segment, which is sealed; the next active one is created; only then is the old data deleted. If the old data is complete, the compacted copy is discarded; if anything is missing, the copy was already definitive |
| **M7. No segment disappears silently** | Each segment names the previous one, and opening walks the chain |
| **M8. What is wrong is seen until it is written down** | Opening may fail halfway. If something unknown is missing nothing is trimmed or deleted until a complete copy, which says that the replica is suspect, is on disk. Otherwise what `marks` does not cover is trimmed first, and only then is `marks` written again: a power cut in between cannot leave both of them torn. Nothing relies on a file whose name may not have reached the disk |

An empty disk is not simply put to use: it must be formatted as `new` (votes) or as
`replacement` (does not vote until rebuilt). Otherwise a swapped disk would say "there is
nothing here", and its vote could make confirmed writes be forgotten.

## Replication

One writer per volume, with an **epoch** granted by another module and never reused. Each
replica keeps on disk the highest epoch it *promised* and the last one it *sealed* (one for
which it received the full state of the volume).

Taking over with epoch E:

1. **Promise.** Replicas store E and reject lower epochs. A majority of voting replicas is
   needed.
2. **Decide.** With *all* promises already in, the inventory is requested from those
   replicas, which must still hold the promise. Let S be the highest epoch sealed among
   them: replicas that sealed S count and, from the others, only what was written since S.
   For each block the highest version wins. The decision never changes within the epoch,
   even across retries.
3. **Level and seal.** Each replica receives what it is missing. If it holds anything beyond
   the decision (an unconfirmed write), the decided value is rewritten with a version of E.
   Only then does it seal E. Serving starts with a sealed majority.
   A block that no replica at hand has is sealed as lost, which is only true if they were all asked: one that was sent
   it and did not answer may have stored it. So it is read from there, and given to the rest, before giving it up.

| Invariant | Why it holds |
|---|---|
| **R1. An old writer neither confirms nor reads** | Writing needs a majority sealed in its epoch, and any majority intersects the one that promised the new epoch. Each read asks a majority too |
| **R2. Confirmed data is not lost** | It is on a majority sealed at e, which intersects the next writer's in a replica that voted *after* storing it. If that replica has a later seal, that writer had already collected the data (induction) |
| **R3. Data that was read neither disappears nor changes by itself** | The decision is on every replica sealed at E before serving; from the rest, anything older than E does not count in the next decision. An unconfirmed write is completed before being read |
| **R4. A suspect replica breaks neither R1 nor R2** | It does not vote. It may have forgotten a promise, so it is only trusted again after levelling and *then* checking that a majority of other healthy replicas is still at E. Step 2 checks the symmetric case |
| **R5. Who forgot is given away by who did not** | What is written once more than half of the replicas have sealed the epoch says so in its version. Any later takeover meets one of those, so if none of them knows of that epoch, one has forgotten it. Then the disk stops, touches nothing of the replica that still has the data, and waits for a person |

Each block is confirmed on its own: there are no atomic multi-block writes.

Answers may be repeated, lost or late, and in any order. So each question remembers the last version that there was when it was
asked: its answer says nothing of what was written later, which that replica may already have confirmed. Between real nodes
the answers of each one come in order, as there is only one connection with it, and one that is closed delivers nothing
more. What is not stored may be answered before what was asked earlier, but a read never gets ahead of a write of its volume that came before it. The rule
does not depend on any of that.

`Writer::maintain` performs one repair or scrub step, within a bandwidth limit, and returns
without sleeping, so it does not hold up writes. Call it periodically.

### Witness

At most one voter keeps no data. It stores only the epochs that it promised and sealed. While it is
there, a write is confirmed by **every** copy that sealed the current epoch, because any of them could
be the one left with the witness. To go on without a copy, the writer moves to the next epoch: the
copies that stay seal it first and the witness last, and nothing is confirmed in between. From then on
the copy that was left out has an older seal than the witness, so both together are not enough to
decide what the disk contains until it is up to date again.

### Epochs

Each time that a disk is taken, its epoch grows by at least 65536; the ones in between are for the
changes that the same writer tells the witness. The *guard* is the epoch of whoever decides where a
machine runs (high availability). It is stored next to the promise, only grows, and a replica
refuses anyone who comes with a lower one.

## The service

| File | What it does |
|---|---|
| `node.rs`, `link.rs` | Identity of the node and connections with the others: TLS 1.3 with the certificates of the paired nodes, one connection for each pair, and what each one tells the others |
| `keeper.rs` | The only thread that changes the engine of a location. It groups the writes that arrive together in one fsync, and scrubs. Also the threads that [read](#reads) |
| `writer.rs` | The writer of a part of a disk: writes in flight, reads, repairs |
| `export.rs` | A disk is 8 parts in turns of 256 KiB, each with its writer |
| `nbd.rs` | Serves a disk to QEMU through a unix socket. `client.rs` is the other end, for the manager |
| `relay.rs` | Keeps the only connection of a QEMU that cannot make another one, whatever happens to the service |
| `notes.rs` | Small texts that more than half of the nodes of a location keep: the configuration of a protected machine |
| `daemon.rs` | Locations, disks, who may use each one, completing the disks that nobody uses |
| `api.rs` | What the manager can ask, one line of JSON through `store/control.sock` |

```sh
oxhive-store --data DIR [--nodes 0.0.0.0:14793] [--listen 127.0.0.1:8093] [--repair MIB/S] [--scrub MIB/S] [--supervised]
```

`DIR` is the data folder of the VM manager. `GET /healthz` and `GET /v1/status` are at `--listen`,
only on loopback. If it cannot work, it still answers and explains why.

**A machine that comes from another node** (`Follow`) reads its disk here before it has it: the node that uses the
disk answers for it. Its writes wait. It takes the disk with `Open` once the other node has given the machine up, and then its
connections end and come back, now to the disk itself.

**A request that goes twice through two connections is safe, and through one it would not be**: after the first one is
answered another write could go in between, and the second one would undo it. So whoever connects again only repeats what had
no answer, and the service forgets what was left to read in a connection that it closed.

### Reads

A read needs two things: the data, which one copy gives, and the word of a majority that the disk still belongs to who reads (R1). Neither
of them waits for the thread that stores, which may be in the middle of an fsync:

| What | Who answers |
|---|---|
| Whether it is still the owner (`Beat`) | Whoever receives the question, by looking at the index in memory |
| Data that is in the memory of the system, in this node | The part of the disk that asked, before going on: up to 8 for each disk at once. The question to the others is already on its way |
| Data that has to be read from the drive, or that another node asks for | One of the 16 threads that read |
| Anything that is not simply "yes, here it is": another owner, a block that is missing or damaged, a replica that is not up to date | The thread that stores, as always. It is the only one that refuses, corrects or takes something for lost |

| Why it is safe | |
|---|---|
| Another writer cannot be missed | Its promise is in the index before it is told that it has it. So whoever answers "still yours" does it before the other one has begun, and what is read by then is not old |
| What is read is what the index says | Nothing is written twice in the same place, no file has the name of one before it, and each record says which block and version it is. If the segment was cleaned meanwhile, the file is not there and the thread that stores answers |
| A write that was sent before is not said to be missing | With writes of that volume in the queue, the read goes behind them |
| A drive that does not go on is noticed | If the thread that stores has been more than a second in the same thing, nobody says "still yours" for it |

**Why each read goes on asking.** With a lease, the replicas would accept nobody else for some time, and the owner would read meanwhile without asking. That
needs the clock of the owner to advance. If the node is a virtual machine and it is suspended, or restored with its memory, its clocks may stop: when it goes
on it would see that it has time left, when the others gave the disk to another one long ago, and it would give old data as good. From inside there is no sure way
of knowing it. Besides, whoever takes the disk of a node that died would have to wait for the lease to end. So there is no lease.

### Every use of the disk is known

Rule R5 looks at the last seal, so by itself it only sees that something was forgotten while the use that began without it goes on.
After that use there is a higher seal, and the newer data of the replica that remembers looks like an old write that
was never confirmed. What was missing is knowing **which uses the disk had**. An honest replica cannot have served in one
that the others do not know.

**What is written down.** The *history* of the volume: the epoch in which every replica last had everything (`start`), and the epoch
of each use since then, without its low bits. The first time that a use writes, it reads the history, adds its own epoch and writes it. If
every replica has everything at that moment, only `start` is left.

**Where.** In one more block of the volume, with a number that no guest can reach (`HISTORY`). It is replicated, confirmed,
repaired and scrubbed by the same rules as the rest, so R2 already says that it is not lost while the replicas are
honest. A note of the location was the other choice, and it was discarded: the disk would have to wait for it when a machine moves.

**The rule.** A write has a second mark, `KNOWN`, if when it was sent the history with its epoch was already confirmed. If a
replica holds one with that mark, of an epoch later than `start` that is not in the history, the others have forgotten
that use: the disk stops, as in R5. It is looked at before levelling anything, both when taking the volume and when a
replica joins later. If those at hand have no history, nobody is accused.

| Question | Answer |
|---|---|
| False alarms | The mark is only put after more than half have the history with that epoch, or with a witness, after all those that are up to date. Any later takeover meets one of them, or only replicas without a history, which accuse nobody |
| Cost of each write | None: one bit of the version |
| Cost of each use | For each of the 8 parts of the disk, a read of 4 KiB when taking it, and with its first write another one of 4 KiB **before** it, that is waited for. So nothing is written that could be forgotten without being noticed |
| Space | 32 KiB in each copy |
| Limit | About 500 uses with a replica missing. Beyond that the oldest ones are taken out and `start` goes up: it sees less, and never gives a false alarm |
| Going on without what was forgotten | `start` goes up to the epoch that the person gave up |
| If no copy of it can be read | It is written again from what the writer knows, or begins there |

**An earlier version.** Its replica refuses that block, without any other effect. While fewer than half keep the history, or any one with a witness, there is no
`KNOWN` mark and it works as before; the page says so in each disk that has a copy there. When it is updated it gets the history
with the next write. One that already has the history and is put back to an earlier version is another matter: its copy cannot be completed, it says so, and
it is completed by itself when it is updated again. If that is done with more than half, a machine in a node of this version **cannot write** until they are
updated.

**What it does not see.** That the replicas forget everything since before the disk had a history: its first use, or the first one after updating.
And all of them going back at once: then nobody remembers.

### The last copy is never written over by a hole

When a disk is opened, the decided version of a block can have no data anywhere: every copy that knows of it says "lost". It
takes damage in one copy and a write cut short in the other. If some copy holds *other* data of that block, older or newer, telling it
"lost" would write over the only thing left. So before that is told to any copy, the writer reads what the copy holds there:

| It holds | What is done |
|---|---|
| Nothing, or nothing that can be read | It is told that the block is lost |
| The decided version after all | It is not told anything: it had it |
| Data of another version | The data is **put aside** in two copies, and only when both have it is this one told |
| The same, and it cannot be put aside | It is not touched. It does not seal, and its trouble says why. It is tried again by itself |

**Put aside** is two blocks with numbers that no guest can reach, like the history of uses: one with the data, and one that says which block,
which version, which node, and the blake3 of the data. Their numbers come from the block and its version, so doing it twice does it once. They are
replicated, repaired and scrubbed as the rest. A power cut in between leaves the data in its place, aside, or in both.

The disk never uses them. That would be possible in one case (what is held is of the last sealed epoch or later, and nobody can have read the block
since), and it was left out: a person can do it with the file.

**Limits.** 128 in each of the 8 parts of a disk, so 1024 at most, and one part can be full before. It needs two copies at hand that keep the history of
uses: with one copy, or with a node of an earlier version, nothing is put aside and that copy stays out. With **two copies and a witness**, the one at
hand does not open the disk with a hole while the other one is away: it waits for it, so nothing is put aside before both are there. A guest that **writes the whole block again** before that
copy is looked at replaces what was there, as in any drive: it is its decision, and nothing is put aside.

**Discarding** is only done by a person: zeros in both blocks, the data first. `Ask::Asides`, `TakeAside` and `DiscardAside` are done by the node that uses the
disk, whoever is asked. How many there are is kept in a note of the location, `aside-DISK`, so that it is known with the disk closed.

## Limitations

- **Undetected loss**: the log and `marks` going back to an earlier moment, both to the same one, as when
  an old copy of the folder is put in its place. The replica votes unaware that it forgot. Anything else
  that vanishes, gets shorter or is damaged is detected.
- A folder from before `marks` existed, when nothing used this crate yet, is refused and left as it is.
  The versions that made those folders have a defect that this one does not: if a compaction cannot flush the
  folder after deleting the old segments, something else is confirmed and then the power goes, a replica that has
  everything may call itself damaged. It loses nothing, but it does not vote until it is rebuilt, and if that
  happens in more than half of them at once the disk does not open.
- Rule R5 needs the replica with the forgotten data to come back while the disk is still in the use that
  began without it. If the disk was closed and opened again meanwhile, its data is taken for an
  unconfirmed write and replaced without a word. The service does not open it by itself if those at hand are all the same,
  but it does if one of them is behind, or if the disk was not closed in order.
- Once a disk has been used without the replica that remembers, a person can only give up what that one has: nothing
  makes the others take its data instead.
- For rule R5 the epochs come from the clock of the node that opens the disk and end in its slot, always above
  the ones it finds. If that clock is behind, an earlier one was ahead or both opened within a second, the new
  epoch may be below one that everybody at hand has forgotten. They are never the same, but R5 may not see it. That there is a single writer does not
  depend on any clock.
- Each confirmation costs two fsyncs per replica, the price of telling damage from torn tails.
- If two of three replicas become suspect, the volume does not open: there is no override.
- A block whose latest version is damaged on every reachable replica returns an error until
  a good one comes back or it is overwritten, even if that version was never confirmed.
- A volume first created while most replicas are suspect cannot be opened.
- A sector that cannot be read at startup keeps the engine from opening; format a new disk
  as `replacement`.
- The index is in memory, and compaction stalls the writes of the replica while it copies the live data of a
  segment.
- The nodes of a disk do not change, except when another one takes the place of one of them.
- If the disk is really full (not just `--capacity`) the engine does not open until space is
  freed.
- The power of a real computer was never cut. The tests lose what the kernel had not written, by killing the
  virtual machine where the nodes are, and what the drive had accepted and not flushed, with dm-log-writes. A
  drive that says that it flushed and did not is not covered. After a power cut with one of those, `marks`
  and the log may have lost different things. If the log ends before what `marks` gives, or neither of its
  copies can be read, the replica says so and does not vote until it is rebuilt; if that happens in more
  than half of them, the disk does not open. If both went back to the same moment nothing shows it, and the
  replica votes having forgotten what it had confirmed.

## Tests

```sh
cargo test -p oxhive-store
OXHIVE_SEED=123 cargo test -p oxhive-store --test histories one_seed -- --ignored --nocapture
OXHIVE_SECONDS=300 cargo test -p oxhive-store --test histories long -- --ignored --nocapture
# Faults aimed at the rare moments, such as a change of writer, a rebuild, or a disk that is new, full or damaged.
OXHIVE_SECONDS=300 cargo test -p oxhive-store --test histories rare -- --nocapture
# The histories of before the reads had their own threads, with their seeds: OXHIVE_READERS=0 in `one_seed`.
# And at those of a single disk: opening, compacting and cleaning, one after another.
OXHIVE_SEED=1 OXHIVE_RUNS=1000000 cargo test -p oxhive-store --test crash faults_while -- --nocapture
# Three services in a small virtual machine that loses power OXHIVE_ROUNDS times, also while it recovers.
OXHIVE_KERNEL=/path/to/vmlinuz cargo test -p oxhive-store --test nodes -- --ignored --nocapture --exact power::every_node_loses_power_at_once
# The same three, losing also what their drive had not flushed. LATE=1 and NOSYNC=1 are its controls.
sudo python3 crates/oxhive-store/tests/real/drive_cache.py target/release/oxhive-store 100 20
```

**Still without a trial that runs: nodes of two versions at once.** It needs the program of a published version, and none has this
service yet. The first one that does brings the trial back, in `tests/nodes.rs`, called from `packaging/trial/before.sh`:

1. Three nodes, two of them with the earlier program. A disk is made and written, and the page says what those two do not keep.
2. They are updated one by one while the disk is written. Every write is confirmed, and it stops being said.
3. One goes back to the earlier program, and the disk is used by another machine. The page says that its copy cannot be completed.
4. That one is updated again. Its copy is completed by itself, and what is read is the last thing written.
