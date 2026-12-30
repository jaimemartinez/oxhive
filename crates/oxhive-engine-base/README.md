# How a device of the engine is written

`oxhive-engine-base` has the words that all the parts speak, and the machine that holds the devices. The example to copy is the serial port: [`oxhive-engine-chips/src/serial`](../oxhive-engine-chips/src/serial/mod.rs).
Why it is like this is in [ENGINE.md](../../docs/ENGINE.md).

## A new one

1. A folder `src/NAME/` in the crate of its family, with `mod.rs`, `tests.rs` and `states/1.hex`. Nothing is written anywhere else: the build finds it. (A new crate needs the `build.rs` and the `lib.rs` of `oxhive-engine-chips`, that are three lines each.)
2. The first lines say where it comes from: `// From:`, `// Spec:`, `// Public:` or `// Own`. `python3 packaging/engine/licences.py check` looks at it.
3. `state! { pub struct NameState: "name", version 1 { ... } }` with **all** that a guest can notice and nothing else.
4. `impl Device for Name`, and `pub static KIND: Kind = Kind::of::<Name>();`
5. In its tests, `trial::laws::<Name>(&setup)` for each setup that changes what it does, and `trial::old_states`, which says by itself what to put in `states/1.hex`. The fuzz target comes with `KIND`.

## What it is given

| | |
|---|---|
| `read`, `write` | An access inside of one of its areas, as wide as the area says in `works`, and in its place unless it said `unaligned`. The machine cuts or widens the others as [memory.md](../../docs/engine-specs/memory.md) says, and turns the bytes around |
| `line(n, high)` | A line that enters. **Told the level that it already had, nothing may happen**: keep the last level in the state. After a machine is put back all are told again |
| `message(n, at, data)` | What the device at the other end of line `n` said with `cx.send`: so many bytes at that address, for example. The two agree on what it means |
| `due(n)` | A timer that it set with `cx.wake`. It is no longer set: clear it in the state too |
| `answered(ask, answer)` | The answer to `cx.ask`. Once for each, and never one that it forgot |
| `reset(why)` | Also the first time, with `Reset::On`. It forgets what it had asked and the level of the lines that enter, and keeps only the counter of its requests. Those that are high are told right after |
| `resume` | The state was put there. It says to `cx` everything that the state holds: each line, timer, place and request under way. Whoever put it sees to it that nothing is done twice |
| `check(state)` | A state from a file. What could end in a panic is refused |

## What it can do

All through `Cx`, and only then: `now`, `date`, `wake`, `set`, `send`, `place`, `rank`, `window`, `close`, `memory`, `signal`, `ask`, `unsure`, `forget`, `tell`, `pass`. It opens no file, makes no thread and asks nobody the time.

- **A call is done whole or not at all.** What it asks of `cx` happens when the call returns. If it panics, the state goes back to before the call and the call is done once more; if it panics again it is left out. Only what it wrote in the
  memory of the guest stays written, so it writes there last.
- After each call the state is copied (`Value::keep`). Up to some hundreds of bytes that costs nothing worth saying. What is bigger goes in a `Buffer`, that copies only what changed.
- **What comes from outside is the answer to something asked**: `Request::Listen` stays under way until there is something. So nothing arrives without room for it, and nothing is lost when the engine changes.
- What moves many bytes goes straight between the outside and the memory of the guest: `Request::{Fill, Drain, Receive}`, with a list of `Pieces`. The outside finds them with `Memory::lend_all`, in the memory that `Machine::watch_memory_of` gives it, and
  says what it wrote with `Lent::wrote`. The guest chose those addresses: any of them may be of no memory, and the answer is then `Failed`.
- A request has its number from an `Ask` in the state (`self.s.next.take()`), and stays in the state until its answer. In `resume`: `cx.ask` if doing it twice does no harm, `cx.unsure` if it does, and then the answer may be `Unknown`.
- **Two devices speak by a line that joins them**: its level with `cx.set`, or two numbers with `cx.send` (what a DMA grants, for example). It is all one row: what is said first comes first. The answer, if there is one, is
  another call later, never in this one. A message is said once: in `resume` it is left out.
- What a person does is `Request::Input`, with keys, movements, places and buttons; the lights of the keyboard are `Tell::Lights`.
- `cx.place` moves one of its areas, and `cx.window` shows a piece of one space in another: a bridge, or a part of the memory that is seen or not. Where the other one has nobody, what is under the window is seen. What one call
  moves is all seen at once. Who is over whom goes by `rank`, and never by who came first: a state has to give the same in every engine.
- A device that has memory of its own (the picture of a card) makes it in `setup`, gives it in `memory`, and shows it with windows of the space `cx.own()`. It reaches it by the `Memory` that it keeps, and not by `cx.memory()`, so it counts there from the beginning of its
  own and never leaves it. What it has is not in the state: `Slot::memory` gives it to whoever moves the machine. For the laws it writes `apart` too.
- `cx.set`, `cx.place` and `cx.window` can be said each time: only a change counts. Down and up in the same call are both seen by whoever is at the other end.
- `cx.pass` says that this access is for another place: the pair of ports of the configuration of PCI, for example. No device ever calls another one.
- **Nor itself.** `cx.memory` is only the memory of the guest: the registers of any device, its own too, are `Beyond` in it, and nothing is done. An access that is passed on more than four times ends where nobody is. So a guest that points a device at itself gets nowhere.
- One that has its state in several places, as a card with another device inside, writes `keep` and `put` too.
- For a move while the machine runs, the pages that devices write are noted by themselves (`Memory::log`, `Memory::changed`). Only what the kernel writes by the address of a `Lent` has to be said, when it has ended: `lent.wrote(from, len)`.
- No lock of its own, no `unsafe`, and nothing that repeats if the guest did not ask for it.

## The state

- The name of each field, its kind and its order are what is written: to change one is a new version.
- A field that comes later says since when, and what those before had: `colour: u8 => since 2 else 7`. The last version keeps its file in `states/`, and those of before stay there.
- The kinds: numbers, `bool`, `Ns`, `Ask`, `Option`, `Vec`, arrays, pairs, `Fifo<N>`, `Buffer`, `Secret` (it is not shown, it is wiped, and it goes last), other `state!`, and `choice!` for one of a few.
- No times of the node, no hash maps and nothing that comes out in another order in another engine.

## The machine

`Machine` holds the devices (`add`), says where they are (`place`, `rank`, `window`), what memory each space has (`set_memory_of`) and what is seen (`memory_of`, and `watch_memory` for the kernel), joins their lines (`join`, `join_sink`), takes and puts all their states (`take`, `put`), and has the clock: one that runs with `serve` in a thread, or one that a test moves (`held`, `step`,
`next_due`). Each processor has a `Door`, that finds whose an address is without a lock.

The interrupts that are messages (`cx.signal`) go to a function (`set_signals`: the kernel) or to a device (`signals_to`). The date is that of the node, also with a clock that a test moves; with `clock.set_dates` it goes with the clock, or goes on evenly while the machine is stopped.

`Machine::listen` hears what any device tells (`cx.tell`): that is how the program learns that the guest asks for a restart or for the end.

Whoever gives a device its outside (`Outside`: a socket, a file) or takes its lines (`Sink`: the kernel, a test) is called with the lock of the device held: it may not wait, nor call the machine.

**Whoever serves a drive**, besides:

- What is done when a drive fails or is full (`werror`, `rerror`) is his, if it is to stop the machine: he keeps the request without an answer, stops the machine, and does it again when it goes on. No device has code for it.
- After a `forget`, nothing that is asked later of that drive is done before the forgotten one has ended or has been taken back, and a forgotten `Fill` writes nothing in the memory of the guest after the machine began again. In `Reset::On`,
  `Reset::Machine` and `Reset::Bus` the device calls `cx.forget` for each one that it has under way; in `Machine::remove`, and when a state is put, the base does it. After them the guest may give that memory to something else, and nobody tells it when the device has ended. Only in a reset that the guest asks of the device by
  its own registers does the device wait for its answers, and says that it has ended when it has them.
- He takes the memory of the guest from `watch_memory_of`, with the device whose outside he is, and not from `watch_memory`: what a chipset has closed (`cx.close`) is not for a drive nor for a network, and there may be an IOMMU between that device and
  the memory (`view.rs`). He looks for an address when he writes there, not before, and never keeps a `Lent` while he waits for something that may not come.
- `Medium` with 0 seen is answered at once, inside `ask`: the size is known before the first access.

## The program

`oxhive-engine` is asked for with the same words as QEMU, and refuses what is not done yet. `oxhive-engine -machine none -accel qtest -qtest unix:PATH -qmp unix:PATH2` is an empty machine that a test drives.

- **A board** is a file of `oxhive-engine-boards` and a line in its `BOARDS`: what it says of itself, and a function that makes its machine ([how](../oxhive-engine-boards/README.md)).
- **An order of QMP** is a line in `ORDERS` (`oxhive-engine/src/engine.rs`): its arguments, what it gives and what it does. The checks of the arguments and `query-qmp-schema` come out of it. One that is there does what it says;
  one that does not work yet is not there.
- **A device without its board** can be driven in its own tests with `oxhive_engine_talk::qtest::Qtest::answer("outb 0x3f8 0x41")`, word by word as the tests of QEMU do. `qtest.rs` has the example, with two serial ports.
- `python3 packaging/engine/pages.py PROGRAM [PAGE...]` asks a program, QEMU's or ours, whether it does what the descriptions say.

## What is measured and counted

- `cargo run --release -p oxhive-engine-chips --example cost`: what each access costs. `tests/quiet.rs`: that none asks for memory.
- `Slot::spent`: calls, time, how long its requests took, and how many times it failed.
- `tests/machine.rs` counts each `unsafe`. They are all in `memory.rs`.
- `LAWS=100000 cargo test --release -p CRATE laws`: more rounds of the laws than the usual ones.
