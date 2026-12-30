# What a network card is joined to

A card of the engine asks its outside to send packets and to hear them (`Request::{Transmit, Hear, Link}` of the [base](../oxhive-engine-base/README.md)). This crate is that outside, for any card, and has the functions about a packet that cards use
too. It knows nothing of any card.

## The parts

| | |
|---|---|
| `Turn` | The one thread that waits for all the files. A program has one, made with the first net |
| `Net` | Ends that are joined. A card and its tap are a net of two; a hub is one of more, where a packet goes to all the others |
| `Port` | An end of a net, to take its cable away (`set_link`), put filters or remove it |
| `Cable` | What is given to `Machine::set_outside`: a `Port` for each queue of the card. A card with several has a net for each one, and says which with `Request::Of` |
| `Far` | An end that is out of the program: `tap::Tap`, `socket::Stream`, `socket::Dgram`. A new kind implements this |
| `Filter` | Sees each packet and may keep it. `filter::Dump` writes them in the format of `tcpdump` |

```rust
let turn = Turn::new()?;
let net = Net::new(&turn);
let (tap, name) = Tap::open("tap0", false, None)?;
net.add_far(Box::new(tap));
machine.set_outside(&card, |back| Box::new(Cable { queues: vec![net.add_card(back)], memory }));
```

`memory` is that of the guest, and whoever gives it changes it when `Machine::watch_memory` says so.

## Who waits, and what is lost

- **With two ends nothing is lost that the kernel has.** A far end is read only while its card has a `Hear` with no answer: what the guest has no room for stays in the tap or in the socket, and stops whoever sends if that is what they do. So a card
  without room only has to not ask again until it has it.
- `Transmit` is `Done` when the packet has gone. If the other end has no room, that answer waits, and with it the guest. `Failed` is that it is lost.
- **In a hub nobody waits for the slowest.** Each end keeps up to 10,000 packets and 32 MiB, and what comes beyond is lost.
- Without a cable, or while a connection has nobody at its other end, what is sent is lost and is `Done`, as with a real one.
- `Net::hold(true)` while the machine does not run: nothing is read nor given.

## The work of a packet

A packet may still need its sum, or to be cut in pieces (`Work`). A card says what it accepts in `Takes`, and may send any: what the other end cannot do is done here, by `cut::Cutter`, piece by piece. Its numbers come from the guest, so none is believed: what
does not fit is lost. A card never gets less than 60 bytes, and nothing goes that is more than `MOST`.

## Rules for a new `Far`

It is called with the lock of its net held. It never waits, never calls a machine, and says that there is nothing (`None`, `false`) if it cannot be now: it is called again when its file says so. An error ends it, and `again` says if it starts once more.

The `unsafe` is all in `tap.rs`: the calls that say to the kernel how a tap is.

## What is not here yet

Programs before and after a tap (`script=`, `helper=`), the options of `-netdev`, the filters of `-object` except the record, and reading and writing straight in the memory of the guest without a copy.
