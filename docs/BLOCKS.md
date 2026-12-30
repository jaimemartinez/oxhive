# The disks of the engine

The crate `oxhive-blocks` reads and writes the images of the disks, and brings the tools for them: `oxhive-img`, `oxhive-io` and `oxhive-nbd`.
Nothing of the product uses it yet. What this page says of the design is what is wanted; what is proved is said in "What is proved", and only there.

## What counts as finished

A piece is finished when all of this holds, and all of it weighs the same:

1. The iotests of QEMU for it pass, run as they are. The count is said of all of them (338 tests, 2851 with each format and protocol), never only of those that were begun.
2. It uses less than QEMU 10.0 for the same work: peak memory, processor time and calls to the system.
3. It is faster than QEMU 10.0: small and large, one and many at once, and also to create, convert, check and take snapshots. Where the drive is the limit and both reach it, that is said, and the processor is compared.
4. No code of it comes from a GPL or LGPL source.

None of the four is ever bought by dropping a check, a flush or the order of the writes.

## Different on purpose

Tests that do not pass because ours is better, by the rule of the owner of Oxhive: better for who uses it, proved by a test that runs, and with everything else in that test the same. They are counted apart as "different on purpose", never as passed.

| Test | What the original does | What ours does, and why |
|---|---|---|
| 098 (qcow2) | A fault while an image is emptied after a commit leaves clusters without an owner, or refcounts of 0 for clusters in use, which a later write could give out again | It empties the image in steps that are each right by themselves, so what is left is always sound, and a repair has nothing to do. `tests/empty-faults.sh` makes 48 faults with each program and asks both what is left: after ours nothing is ever wrong, after the original 21 times; the disk reads the same after all. `faults_while_it_is_emptied` does it at every call |
| 112 (qcow2) | A snapshot that cannot be made, because the refcounts are too narrow, leaves the cluster of its table in use for ever | It gives the cluster back: a failure takes no room. `a_snapshot_that_fails_leaves_nothing_over` proves it |
| 190 (qcow2) | Adding a bitmap writes the others again in a new place too, and leaves a hole where they were | Leaves in their place those that did not change, as in 303. The file is one cluster shorter, and that is the number that the test sees. `tests/bitmap-places.sh` compares both files cluster by cluster after each order: the same things in both, and the original with one more free cluster |
| 233 (qcow2) | When TLS does not go on it closes the connection and says nothing. Whoever was refused reads that it "was non-properly terminated", which is also what a net that fails looks like | Sends the alert that the standard has for it (RFC 8446, 6.2), and says goodbye when it leaves (6.1), so a refusal can be told from a cut. Who asks reads `access denied` or `decrypt error`, and who serves reads `bad certificate` or `unknown CA`. No alert says more than that: a name that has no key gets the same as a wrong key, and who may come in is looked at after the client has proved its key. `tests/nbd-refused.sh` has what each side reads, and its exit code, for seven cases in the four pairs of programs. The client of Debian with our server, and ours with that of Debian, still understand each other: in `tests/nbd-cross.sh` 128 of 132 cases print the same and leave the same disk, and the other 4 are where qcow2 leaves a hole and ours stays with it |
| qemu-img-bitmaps (qcow2) | Marks the bitmaps of an image as in use when it is opened to write. If the program dies before it writes anything, they are lost | Marks them, with a flush, before the first change reaches the drive. Until then they are still right, so a program that dies without having written loses none. `a_bitmap_is_marked_before_any_change_reaches_the_drive` cuts the power at every write in 13 ways of changing a disk, and `tests/bitmaps-cross.sh` has the original read what is left |
| qemu-img-close-errors (qcow2) | On a device that is nearly full, has no room to store the bitmaps again, and says that they are lost | Needs less room for it, so they are kept. If there is really no room, it says so and ends with an error. `tests/bitmaps-room.sh` tries both programs on devices of many sizes: none is lost without a word |
| 303 (qcow2) | Writes every bitmap again in a new place at each close, also those that did not change | Leaves in their place those that did not change, so the places that the test prints are others. `bitmaps_that_did_not_change_stay_in_their_place` closes with some changed and others not, and cuts the power at every write; `tests/bitmaps-stay.sh` has the original read what is left: which can be trusted, what they have, and that no place has two owners |

What no iotest looks at is under the same rule, with its own proof:

| Where | What the original does | What ours does, and why |
|---|---|---|
| The name of an alert of TLS | "A TLS fatal alert has been received.", without which | Adds its name from the standard. Without it a person knows that they were refused, and not why. `tests/nbd-refused.sh` sees it |
| A tie in `quorum` | With two against two and a threshold of 2, gives the version of the child with the highest number as good, and with `rewrite-corrupted` writes it over the others. That was read in its description, and not run | The read fails, and nothing is written. Nobody knows who is right, and a wrong guess would destroy the only good copy. So it is too with a threshold of 1: that says that one vote is enough when nobody says another thing or fewer do, not which of two is right, and the original takes the one that was written last in the list. The first tie of a disk is said on standard error, with the place and the children on each side. The way out is to open each child alone, read only, and go on with the one that is trusted. Proof: `tests/quorum-ties.sh`, with both programs and with that way out, and `who_wins_a_vote`. Any other vote ends as in the original (`compare/nested.py`) |
| `map` under `blkverify` | Says where data is by the disk that is trusted, with its offsets | Says it by the disk that is tried, which is the one that somebody wants to look at. Proof: the cases of `map` in `compare/nested.py`, where only the offset is another. Oxhive reads maps only of disks in use and of copies, never through `blkverify`, and the public documents of libvirt do not name it |
| A mirror of a disk where the guest writes without end | As far as its documents say, goes on copying in the background until somebody changes the mode by hand to `write-blocking`. Not run against it | After four passes that do not leave half of what there was, the guest waits for both disks, and they become equal. Until then nothing changes, and the program tells of it. Proof: `a_guest_that_does_not_stop_is_followed` and `nothing_that_the_guest_writes_is_lost` |

## Whose is each folder

| What | Where | Branch |
|---|---|---|
| Interfaces: `bytes.rs`, `node.rs`, `error.rs`, `memory.rs`, `qcow2/format.rs` | `src` | `own-blocks` |
| qcow2: tables, refcounts, reading, writing and the order of the writes | `src/qcow2/{tables,refs,cache,image}.rs` | `own-blocks` |
| qcow2: check and repair, snapshots, bitmaps, resizing, creating | `src/qcow2/{check,snapshot,bitmaps,resize,create}.rs` | `own-blocks` |
| Files and drives, raw, opening a chain | `src/{file,raw,open,debug}.rs` | `own-blocks` |
| `oxhive-img` | `src/img`, `src/bin/oxhive-img.rs` | `own-blocks` |
| Making the file longer than what is asked for (`preallocate`) | `src/ahead.rs` | `own-blocks` |
| Limits of speed, also shared by several disks | `src/limits` | `blocks-options` |
| Options and `json:` as text | `src/options` | `blocks-options` |
| `oxhive-io` | `src/io` and its binary | `blocks-io` |
| `oxhive-nbd` | `src/nbd` and its binary | `blocks-nbd` |

Each one changes only what is its own. Whoever lacks something in an interface asks `own-blocks` for it.

## What the others can count on

- **Opening from options.** `src/options` reads the text (`driver=raw,file.filename=x`, `json:`) into a tree of names and values. `open::from_options` takes
  that tree, already read, and gives the disk with all that is behind it. A plain name goes the same way, so there is one path and not two.
- **Faults on purpose.** `src/debug.rs` is a place for the bytes that sits between a format and its file. The formats say where they are (`Bytes::event`), and it
  fails, stops or goes on there: break, wait, resume, remove, inject an error.
- **Zeros.** `Node::zero` takes `Zeros { unmap, fast }`. With `fast` it answers ENOTSUP, with nothing done, if it would have to write them one by one.
- **Writing through.** The cache modes writethrough and directsync are not a matter of the file. Whoever is above the format calls `Node::write_through`, in one
  place, so a format can order its own tables. `FileBytes` syncs only when it is told to.
- **Opening again.** `Node::reopen` changes how a disk is used, whole or not at all.
- **The state of a machine.** `Node::{read_state, write_state, state_at}`, at an offset of its own that begins at 0. In qcow2 it is after the end of the disk, so the
  image itself says no to whoever asks for the disk past its end, by any way, whoever is above and whatever that one checked before.
- **Limits.** `driver=throttle` is a disk above another that only makes who asks wait (`src/limits`). Its group is one of the objects of the program, and it cannot go
  while a disk is in it.
- **"Format specific information".** One function in `src/img`, for every program that prints it.
- **Check and repair.** `Node::check`, for every format that has something to check; the tools ask no format by its name. A repair ends with a second look, see below.
- **Zones.** They will come as `Node::zones()`, which says "none" unless a driver has them. Adding it changes nobody's code.
- **Names of files** are `OsString` from the arguments on. A name that is not UTF-8 is never a panic.

Zones, and disks under a machine, are not written yet.


## The table says where, and whoever asked moves the bytes

The lock of the tables is held only to look up or change entries, never while data is read or written. So many queues can read at once without copies between
buffers: the bytes go from the file to the memory of whoever asked.

The locks of a file, those that programs see of each other, are the ones of QEMU. A lock that is in the way is waited for up to 50 ms, because a program that has just been stopped keeps its own until the system has ended it. `locking=off` takes none and looks at none. `Bytes::alone` keeps everybody else out, readers too, for who changes the keys of an encrypted disk.

`preallocate` differs from the one of QEMU in this: `prealloc-align` can be 1 GiB at most and `prealloc-size` 1 TiB; where the file has no quick way it is not asked again, and where there is no room, not at each write; a cut that fails while the disk is closed is said, because the file stays longer than needed.

- Reads hold the stretch of the disk that they read, shared. Whatever takes a cluster away from its place (a discard, zeros, a compressed cluster that is written again) waits for them.
- A write to part of a new cluster holds that cluster alone, so that two of them cannot each fill the rest with what was there before.
- A cluster that is freed is not given to anybody else until what pointed to it is gone from the drive, and the reads that had begun have ended.

## The order of the writes

What a power cut leaves has to be an image where nothing that was flushed is missing, and where the worst fault is a leaked cluster.

- **R1.** A cluster has its refcount on the drive before anything on the drive points to it.
- **R2.** What a pointer shows (data, a copy, a table) is on the drive before the pointer.
- **R3.** A refcount goes down only once the pointer is gone from the drive.
- **R4.** A freed cluster is not used again until R3 is done for it.
- **R5.** "Nobody else uses it" (COPIED) is set only when the refcount is 1, and is taken off before the refcount goes up.
- **R6.** After an error of a flush, every later flush and write fails: what the drive kept is not known.

Between flushes the tables stay in memory. A flush writes refcounts and new tables, waits for the drive, writes the pointers, and waits again. Flushes that come
together are done as one.

A drive that says that it kept what it did not (a cache without battery that ignores flushes) breaks these rules for any program. No order of writes cures
that: it shows in the next check.

## The end of a repair

A repair does not say that an image is right because it wrote what it meant to write. When it has ended, it forgets what it has in memory, reads the header and the
tables from the file again, and counts all of it once more. Only if nothing is wrong then, the image is marked as closed well and as not corrupt. If something is, or
if it cannot be read, that is told, and the marks stay. `a_repair_looks_at_what_it_wrote` loses each write of a repair without a word, one after another: no repair
says that the image is right when it is not.

## What an image says of its own size

An image can come from somebody hostile, and a few KiB can say that they are thousands of millions of tables. So no walk takes its length only from a number
of the image:

- **Tables of L1, L2 and bitmaps**: everything that goes through all of them (a check, a snapshot, a smaller disk, an older version) may read as many entries
  as sixteen for each byte that the file really holds, and 4 thousand million more. The length of the file does not count, because it can be a hole.
- **Blocks of refcounts**: whoever looks for room reads each block once. The same block in several places of the table is damage, and it is said.
- **Bitmaps in memory**: all of a disk together take at most four times what the file holds and 1 GiB. A cluster with only zeros takes none. A bitmap that does not
  fit is not followed, and stays marked as one that nobody may trust.
- **What a check says**: a million lines. The rest is counted, and not said one by one.
- **Snapshots**: at most 65,536 in 64 MiB, and a repair lets go only of what the file had.

## Encrypted disks

LUKS version 1, as a format of its own and inside of qcow2, in `src/crypto`. The old encryption of qcow2 is there only to read what there is and to try that it is read.

- Every primitive comes from a library. AES-256-XTS and AES-CBC, from AWS-LC with the instructions of the processor; the rest, from RustCrypto, which is slower. What is ours is there because that of the libraries is slow, and the tests compare it with them: XTS around the ciphers of RustCrypto, Serpent with four blocks at once, or eight where the processor has AVX2, Twofish, with whole tables made once
  for each key, and the rounds of PBKDF2 around the blocks of SHA of AWS-LC.
- Which part of a table is read depends on the key with Twofish, CAST5 and SM4, as in every program that is fast with them without instructions for them: who can measure the cache of the same processor may learn something of the key. AES has no such tables.
- A password in the arguments of a program (`data=`) is seen by everybody who uses the computer, whatever is wiped later. Use `file=`, or `secret_keyring`.
- To open a disk, to make one and to change its passwords take as long as its header says, up to hours in one made to do harm. All three take a `Stop`, that another thread can ask for, and give an error with the code `ECANCELED`. None of it goes in a thread that serves a machine. In the tools, the usual signals end the
  program: what is on the disk is as after a power cut.
- `sm4` with `xts` is that of IEEE 1619, the one that the kernel does with `sm4-xts-plain64`. The Chinese standard GB/T 17964 multiplies the number of each block with the bits in the other order, and its disks are not these: nothing in the header would tell one from the other, and `cryptsetup` makes the first.
- Keys and passwords are in pages of their own, that do not go to swap or to a dump if the system allows it, and are wiped when they are let go. No error, log or name has them: a disk is named with the id of its secret.
- What is decrypted is never in the file, and what is encrypted is never in the memory of a machine.
- A new disk reads as noise where nobody wrote. In qcow2, what has no cluster reads as zeros, and so does what is set apart when an image grows.
- A write of less than a sector reads it first, and no other write goes on meanwhile. Whole sectors go at once.
- To add a password: its material, a flush, the header, a flush. To take one away: the header, a flush, noise over its material, a flush. One in use is never written over: with `--force` the new one goes first to a free slot. So whenever the power goes, a password that opened the disk
  and was not going away opens it.
- Erasing cannot promise that an SSD, or a copy or a snapshot made before, does not keep the old material. If a password was known to somebody else, the disk has to be copied to a new one.
- `cipher-mode=ecb` and `ctr` are weak, and are there only so that an old disk can be opened, or one like it be made for another program. In `ecb` two equal blocks are seen to be equal; in `ctr` sectors that are together share most of what hides them, so whoever has two can take one from
  the other. Oxhive never offers them. Use `xts`, which is what a new disk gets if nothing is said. `md5`, `sm4` and `cast5` are there for the same reason.
- `iter-time` has the limits of a header: at least 1000 rounds, also with 0, and at most 2^32 - 1. Less than a second makes it easier to guess a short password. A header made to do harm may ask for the most and keep one thread busy for many minutes.

## Disks over the net

`src/nbd` has a server, a client (a place for bytes like a file, so a format can be over it) and `oxhive-nbd`, with the options of `qemu-nbd`.

- **Whoever is at the other end is not believed.** Each length has a limit before it is used. The greeting has ten seconds in all, however slowly it comes.
  The memory for data is counted for all the connections together, and whoever asks and does not read is cut when others need it.
- **What fails, fails alone.** An error of the disk is the answer of its request, and the connection goes on.
- **A flush is of the whole disk.** It covers what every connection had been told was written, and one that failed is never forgotten.
- **TLS with certificates** is of rustls. With shared keys (`tls-creds-psk`) or with nothing (`tls-creds-anon`) it is of OpenSSL 3, that of the system, which is
  only loaded if one of the two is asked for, or for a key with a password (`passwordid`). It is loaded, and the files are read, when the object is made and not
  when somebody connects; only a server looks again at `keys.psk` for each one, as the original does. A program that then gives up opening files calls `nbd::tls::load_no_more` first: what needs OpenSSL and comes later is refused if it
  is not there. `tls-creds-anon` hides from who listens and not from who sits in
  between: Oxhive does not use it.
- **`priority`** is a language of GnuTLS, and here its words are turned into what rustls and OpenSSL have. [These work](#the-words-of-priority). One that adds
  something that is not here is an error that names it, never something weaker in its place.
  An error in it is told when the object is made. The original finds it when somebody connects, so its server starts and then turns everybody away.
- **`verify-peer=off` in a client** takes any server, as in the original: with a certificate of another authority, of another name, or with no name to compare.
  It believes anybody who sits in between, so a line on the standard error says it. It has to be written: nothing that is missing or that fails does the same.
  Oxhive never writes it.
- **`reconnect-delay`** also keeps the writes, zeros and discards that the server has answered and that no flush covers yet, up to 16 MiB. When the connection
  is made again they are written first, in their order, and flushed; then everything else goes on. From the half on a flush
  makes room while the writes go on, and they wait for it only when there is none left.
  Without `reconnect-delay` nothing is kept.
- **A flush that could not cover what was answered** fails, and so do all the later ones until the disk is opened again: because the writes could not be
  written again, because the connection was made again with nothing kept, or because the server says that its flush failed. Whoever missed one error would
  believe the next one. Such a disk is not let go of either.
- **Limits of coming back.** A server that comes back with another size, or that does not let write any more, is refused and nothing is written. The size and
  the name are all that the protocol has to tell one disk from another: another one with both alike is taken for the same. The option is for a disk with one
  writer: what is written again would go over what another one wrote meanwhile. And a server that was cut off and still lives may end late a write of before,
  over a newer one: that can only be seen to at the server, which has to give up what is under way when its client goes.
- **`safe-answers=on`** is ours. It says that the server only answers a write when it is safe, so nothing is kept. It is a promise about the server: with one
  that does not do it, what it loses is lost.
- **More than one connection** is only made if `connections=N` is asked for, up to 16, and if the server says that they all see the same disk
  (`CAN_MULTI_CONN`). It helps where the net is far: one TCP connection has no more on the way than what the system of the server keeps for it. Each one takes a
  place of `-e` from others, and that is why it is one if nobody asks. If the server takes fewer, the disk goes on with those.
- **A device of the kernel** (`-c`): the program lets the terminal go when the device can be used, with its size. `-d`, or the end of the program, sends first
  what the kernel still kept.

`tests/nbd-cross.sh` puts each client against each server, ours and those of Debian, and compares what they print and what is left in the disk;
`tests/nbd-kernel.sh` puts a file system on a real device; `tests/nbd-measure.py` measures ours and theirs by turns. `fuzz` has four targets: `nbd_greeting`,
`nbd_requests`, `nbd_answers` and `nbd_tls`.

### The words of `priority`

A priority is a set to begin with and words after it, with `:` in between. `+` adds, `-` or `!` takes away, `%` is an option. What it says is kept by both sides:
the versions, the ciphers, the groups, the ways to sign, and how strong the certificates have to be. With certificates rustls keeps it, and in the rest OpenSSL.

| Works | What it does here |
|---|---|
| `NORMAL`, `LEGACY`, `SECURE128`, `@SYSTEM` or another `@NAME` | All that we have, which is TLS 1.2 and 1.3 without old ciphers |
| `PERFORMANCE` | The same, with AES-128 before AES-256 |
| `PFS` | The same, and a client does not take tickets |
| `SECURE192`, `SECURE256` | Without AES-128, groups below 384 bits nor SHA-256 to sign, and RSA certificates of 3072 bits or more |
| `SUITEB128`, `SUITEB192` | TLS 1.2 with AES-GCM and ECDSA certificates; the second one only with P-384 |
| `NONE` | Nothing, until the words after it add it |
| `VERS-TLS1.2`, `VERS-TLS1.3`, `VERS-ALL`, `VERS-TLS-ALL` | The versions |
| `AES-256-GCM`, `AES-128-GCM`, `CHACHA20-POLY1305`, `CIPHER-ALL` | The ciphers. Without certificates also `AES-256-CBC` and `AES-128-CBC` |
| `AEAD`, `MAC-ALL` | How data are proved. Without certificates also `SHA1`, `SHA256` and `SHA384` |
| `ECDHE-RSA`, `ECDHE-ECDSA`, `KX-ALL` | How a key is agreed on in TLS 1.2. Without them there is only 1.3 |
| `PSK`, `DHE-PSK`, `ECDHE-PSK`, `ANON-DH`, `ANON-ECDH` | The kind of the credentials puts them, and in the others they do nothing |
| `GROUP-` or `CURVE-` with `X25519`, `SECP256R1`, `SECP384R1`; `GROUP-` with `X25519-MLKEM768`, `SECP256R1-MLKEM768`, `SECP384R1-MLKEM1024` | The groups. Without certificates also `SECP521R1`, `X448` and `FFDHE2048` to `FFDHE8192` |
| `GROUP-ALL`, `GROUP-EC-ALL`, `GROUP-DH-ALL`, `CURVE-ALL` | All those of that kind that we have |
| `SIGN-RSA-SHA256`, `SIGN-RSA-PSS-RSAE-SHA256`, `SIGN-ECDSA-SHA256`, `SIGN-ECDSA-SECP256R1-SHA256` and theirs of 384 and 512; `SIGN-EDDSA-ED25519`; `SIGN-ML-DSA-44`, `-65` and `-87`; `SIGN-ALL` | The ways to sign |
| `+CTYPE-X509`, `+CTYPE-ALL`, `+COMP-NULL` | Nothing: there is no other |
| `%SERVER_PRECEDENCE` | The order of the server counts, and not that of the client |
| `%NO_TICKETS`, `%NO_TICKETS_TLS12` | A client does not take tickets. Our server never gives them |
| `%FORCE_SESSION_HASH` | No connection without the extended master secret, with certificates |
| `%PROFILE_LOW`, `_LEGACY`, `_MEDIUM`, `_HIGH`, `_ULTRA`, `_FUTURE` | How strong a certificate has to be. Below `_HIGH` it is what rustls takes, which has 112 bits at least |

| Does not work | Why |
|---|---|
| `+VERS-TLS1.1` and older, `+VERS-DTLS...` | Neither library is let speak them |
| `+AES-256-CCM`, `+CAMELLIA-...`, `+3DES-CBC`, `+ARCFOUR-128`, and those of CBC with certificates | rustls does not have them |
| `+RSA`, `+DHE-RSA`, `+DHE-DSS`, `+SRP...`, `+RSA-PSK` | The first one loses everything if the key is known one day, and rustls has none of them |
| `+SHA1`, `+MD5` and `+GROUP-SECP521R1`, `+GROUP-X448`, `+GROUP-FFDHE...` with certificates | rustls does not have them |
| What leaves only those groups with certificates, as `NORMAL:-GROUP-EC-ALL` | Refused when the object is made. The original connects with the numbers of `FFDHE`: missing here |
| `+SIGN-...-SHA1`, `+SIGN-RSA-PSS-SHA256`, `+SIGN-EDDSA-ED448`, `+SIGN-DSA-...` | rustls does not have them |
| `+CTYPE-RAWPK`, `-CTYPE-ALL`, `+COMP-DEFLATE` | There are only X.509 certificates, and nothing is compressed |
| `%FORCE_SESSION_HASH` without certificates | OpenSSL offers it and cannot demand it |
| `%SAFE_RENEGOTIATION` | Nothing is ever agreed on again here, but neither library can demand that the other side says so |
| `%COMPAT`, `%UNSAFE_RENEGOTIATION`, `%VERIFY_ALLOW_...`, `%PROFILE_VERY_WEAK` and other options that ask for less | There is no such thing to loosen here |

All of these can be taken away with `-`, since they are not there. A certificate of P-256 and `SECURE256` understand each other in TLS 1.2 with the original,
which signs with it and SHA-384; rustls does not, and the greeting ends with the reason. With `tls-creds-anon` the groups and the strength do not reach the
numbers that the server agrees on a key with, as in the original: ours gives 3072 bits, and takes no less than 2048.

`tests/nbd-keys.sh` compares the words with the programs of Debian: certificates of four kinds, shared keys and nothing, on each side, have to be let in by the
same ones.

## Replicated disks

They are in `oxhive-store`. The engine will use them as one more `Node`, in the same process, without NBD in between. Not written yet.

## When a machine goes to another computer

`src/away.rs`. The computer that has the machine lets go of its disks, and the other one takes them. If the move fails, the first one takes them back.

- **To let go closes the image, and to take it opens it again whole.** Nothing that an image keeps in memory has to be remembered as old: what is not there cannot be wrong.
- **All the disks of a machine, or none.** The answer to an error says whether they are still here.
- **To let go has three steps, the same in every format** (`Leave`, `src/door.rs`): the door closes to new requests, those that are under way end, and all is
  written and flushed, also with `cache=unsafe`; only then the locks are given up. Whoever asks says how long it may take. If a request does not end in that time, or
  something cannot be written, it is an error and nothing was let go of: the door opens, and those that came meanwhile, which waited outside, are served.
- The time is for the requests. A flush that the drive does not end cannot be left in the middle, so it is waited for.
- After the last step all is an error and nothing reaches the file, also if somebody still has the old disk. Who sends its requests straight to the file
  (`Node::plain`) says how many it sends and when each one has ended; those that it does not say are not waited for.
- Taking locks first, and then reads. What the system remembers of the file is dropped, because the other computer may have written it.
- Another file with the same name, or a disk of another size, is not taken. When a disk comes back to where it was, what is behind it has to be the same files too.
- The machine that waits looks at its images without a lock and without writing. What it saw is not used after it takes them.
- Files that somebody else opened (`/dev/fdset/N`) stay open in their set, and only the lock is given up. An NBD disk closes its connections.
- **Whether a lock reaches the other computer** is said for each disk (`Away::locks_reach`). Over NFS yes, if it is mounted so that locks go to the server, and
  if NFS 4 is not told to take again by itself a lock that it lost (`recover_lost_locks`): then nobody would know that another had the file. In a
  local file system, in a whole drive (there are no locks in it), over NBD and with `locking=off`, no. In any other it is not known, and that is to be taken for a
  no: then only who moves the machine sees to it that there are not two writing. It is read from how it is mounted; two real computers have not tried it.
- **A lock that is lost.** The server of a file takes back the lock of a computer that it does not hear for too long, and may give it to another one. After an error of the drive (EIO) in a
  file whose lock reaches other computers, its first block is read, past the memory of the system. If that can be done it was an error of the drive and nothing else. If not, the lock is taken
  for lost: from then on everything is an error, nothing more is written, not even at the close, and `Node::lost` says so. The machine cannot go on as it was, because what its system
  remembers of the disk may not be there any more; `Away::lost` gives up what is left, and then the disks can be opened as they are now. That a server answers so is not tried yet with real
  computers.
- Several images over the same one, by its name, are over the same one again.

- A disk with a moment kept beside it (`copy-before-write`) is not let go of: the error says that the moment has to end first.

The bitmaps that are only in memory (`src/jobs/notes.rs`) do not go with the disk. Whoever moves the machine sends them, and puts them in the disk that was taken.

## Several disks as one

`src/quorum.rs` reads several disks with the same content by vote, or in order, and writes to all of them; `src/verify.rs` compares a disk with one that is
trusted, and ends the program at the first difference. Who has several below says so in `Node::several`. They were written from descriptions of what the original
does. Where it could give wrong data as good, ours differs:

- In a tie nobody knows who is right: the read fails, and nothing is written over the others.
- Reading in order, one that missed a write is asked only if there is no other.
- A read and a write on the same place wait for each other, so half a write is not taken for damage.
- `blkverify` flushes both disks and changes the size of both, and says where data is by the disk that is tried.

A child cannot be added or removed yet while it is open: that comes with the orders of a machine.

## What is proved

Each round on GitHub says what passes, and only that counts. What is tried there:

- The iotests of QEMU that need no machine, as they are, with these programs in the place of its own. How many pass is always said out of all of them.
- The power cut at every write, and each write, flush and discard failing once: `src/qcow2/tests/cuts.rs`.
- Images from somebody hostile, by hand and by a fuzzer with a ceiling of memory. What it finds stays as a test.
  Once this is in the main branch, each target runs an hour each night and goes on from what the night before found; until then it is sent by hand (`fuzz/run.sh`, `.github/workflows/blocks-fuzz.yml`).
- The same orders given to Debian's programs and to these, and each reading what the other left: `compare`, `tests`.
- Time, processor, memory and calls to the system against Debian's programs, by turns and with the spread: `compare/against.py`.

### The rules made from faults of others

The rules are those of `docs/engine-specs/must-not.md`, by their number. One is kept when its test is there and fails without it; the rest is said as missing.

| Rule | Tests | Missing |
|---|---|---|
| 7, lengths; 8, places | `each_number_of_an_image_at_its_edges`, `nothing_that_an_image_says_is_believed`, `what_the_fuzz_found`, the targets of `fuzz`. Of the numbers made smaller with `as` in `src/qcow2`, `src/options`, `src/file.rs`, `src/raw.rs` and `src/open.rs`, 49, each was looked at: all have their limit before | Those of `src/crypto`, by who writes them |
| 13, rows with an end | `tables_on_top_of_each_other_are_not_all_read`, `bitmaps_on_top_of_each_other_are_not_all_read`, `a_file_that_says_that_it_is_huge_is_no_work`, `one_table_in_every_place_is_not_gone_through`, `a_snapshot_with_one_table_in_every_place_is_not_gone_through`, `one_full_block_in_every_place_is_not_gone_through`, `bitmaps_in_the_holes_of_a_file_take_no_memory`, `a_bitmap_with_a_huge_table_is_removed_in_little_memory` | A drive that does not answer while a guest goes on asking |
| 7, 8 and 13, disks over the net | `requests_at_the_edges`, `what_is_refused_and_with_which_error`, `who_does_not_read_is_cut_when_others_need_the_memory`, the four targets `nbd_*` of `fuzz`. Each number that `src/nbd` makes smaller with `as` was looked at: all have their limit before | |
| 17, an option longer than what comes | `an_option_is_never_longer_than_itself`, `any_negotiation` | |
| 18, what was agreed for one disk | `what_was_agreed_is_of_that_disk_and_no_other` in the server, `a_context_of_another_name_is_not_taken` in the client | A client that agrees on one disk, fails to enter another and enters the first keeps what it agreed: the protocol has it so |
| 19, an answer that is only a part | `an_answer_that_is_not_whole_is_an_error`, `any_server` | |
| 20, who fills the memory | `who_has_not_entered_and_does_not_read_is_not_listened_to_for_ever`, the same inside of TLS, `what_tls_answers_by_itself_has_an_end`; for the client, `an_answer_in_crumbs_does_not_fill_the_memory` and `a_list_that_does_not_end_is_left` | |
| 21, writing nothing | `nothing_to_send_is_not_a_failure`, with the three kinds of TLS | |
| 22, disks over the net | | Nothing of a connection is moved |
| 22, the state that arrives | `another_file_or_another_size_is_not_taken`, `what_another_has_is_not_taken_nor_touched`: no table comes with the machine, the other computer opens each disk from its own options and only the size is compared | The state of the jobs and of bitmaps that are only in memory, when they are moved |
| 23, units of the tables | `as_a_plain_disk` and `refcounts_of_every_width`, for qcow2 | The other formats |
| 24, a format that is guessed | `a_raw_disk_is_raw_whatever_it_begins_with`, `nothing_is_guessed_for_a_machine` | The tools guess, as those of QEMU do. Who opens the disks of a machine has to ask for `Access::said`: then a format that is not said is refused in what can be written and in what is behind, and what is only read is raw or is refused |
| 26, a key that is let go | `a_key_is_there_for_whoever_uses_it` | |

Nobody from outside has reviewed any of it.
