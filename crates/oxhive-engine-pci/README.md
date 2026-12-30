# The PCI bus of the engine

What a PCI device is, and the chips that join the bus to the machine. [src/sample](src/sample/mod.rs) is the example to copy: registers, a timer, a message or a pin, and a table of messages. What every
device keeps, PCI or not, is in the [README of the base](../oxhive-engine-base/README.md).

## To write one

A folder with a `mod.rs` that has `pub static KIND: Kind = Kind::of::<Pci<Yours>>();`, in the crate of its family. `Yours` implements `Function`, which is `Device` with these changes:

| | |
|---|---|
| `about(seat)` | Instead of `shape`: its numbers, its BARs, its capabilities, its pin. It is asked once. It may depend on the seat, as virtio does |
| `State` | Only its own things. The configuration, the table of messages, the level of the pin and the reset of its slot are kept by `Pci`, in the same state |
| Its areas | `place.area` counts from 0: the parts of the BARs in their order, and then `About::areas`. The table of MSI-X is not one of them |
| `mask` | For a register of the configuration that closes others |
| `configured` | The guest wrote there. What the BARs, the messages and the pin need is already done |
| `written` | The same, with the bytes as they were and as the guest wrote them |
| `looked_at` | The guest is going to read there: the last moment to change it with `cx.set_config` |

Its `Cx` has what that of the base has, and:

- **`cx.memory()` is an error while the guest does not let it be master of the bus**, and messages are lost. So the check is never forgotten.
- `cx.pin(high)`: that it has something to say, said each time that it changes, whatever the guest chose. It is not seen if there are messages or if the guest closed it.
- `cx.message(n)`: a message now. Held by the guest, it waits and goes out by itself. `cx.messages()` says what the guest chose, and how many there are.
- `cx.config()` and `cx.set_config(at, bytes)`; `cx.seat()`.

- `cx.message_to(n)`: where a message goes now. If somebody else gives it (vhost, a card of the node, the kernel by a file), say `const ROUTES: bool = true`, and `routed(n, to)` is called each time
  that it changes: with somewhere, that is what to tell the kernel; with `None`, nobody is to give it, and what comes meanwhile is said with `cx.message(n)`, so that it waits.

`resume` calls `cx.pin` again, and never `cx.message`: that was already sent.

A BAR has a size that is a power of 2; `Bar::new(number, wide, area)` makes it from one area, and one with several says in `parts` where each begins. `Cap::msix_alone(number, count)` gives the capability and a BAR only for it, as in QEMU; if the
table shares a BAR with registers, `Cap::Msix` says where. Every function has the options `addr` (`1f.2`), `bus` and `multifunction`.

The program for the firmware is seen to for all, with the options `romfile`, `romsize` and `rombar`. A function that has one says its file in `const ROM`, or its bytes in `About::rom`. With `rombar=0` it has none; that QEMU then gives it to the firmware in another way is not done.

`cx.bar(n)` says where a BAR is, and `placed(cx)` is called each time that it may have changed, for a device that shows something of its own there with `cx.window`: the memory of a screen, say. That memory is what `memory()` gives,
as in the base, and `cx.own()` its space; the laws make copies of it with `apart`.

`Cap::Express` is that of a device of PCI Express; `seat.link` says in what kind of bus it is, and so whether it has it: virtio, for example, only with `Link::Port`. If the guest resets the function by it, `reset(Reset::Bus)` is called.

## Virtual functions (SR-IOV)

`About::virtuals` says how many a device can have, where they are, and what each one is, with another `About`. The capability, their configuration, their BARs, their messages and their bit of master of the bus are seen to by `Pci`, and kept in the state of the
device. Nothing changes for a device that has none. What it has to write, `n` being which one, from 0:

| | |
|---|---|
| `virtuals(on)` | The guest turned them on or off: so many are on, and all have just begun. A reset of the device turns them off and calls only `reset` |
| `virtual_read(n, …)`, `virtual_write(n, …)` | Their registers, only of those that are on |
| `virtual_configured(n, at, len)` | The guest wrote in the configuration of that one: also when it lets it be master, and when it turns its messages on or lets them all go |
| `virtual_reset(n)` | The guest reset that one alone |

And in `Cx`: `virtuals()`, how many are on; `virtual_memory(n)`, an error while that one is not master of the bus; `virtual_message(n, m)`, that waits if the guest holds it. **What is of a virtual function goes by these two and never by `memory` and `message`**, that are of
the device. The memory has no identity yet: an IOMMU does not hold them apart. `routed` is not called for their messages.

**The laws**: `trial::laws::<Pci<Yours>>(&(seat, setup))`. They also write in the configuration, in the BARs and in the table.

## Of the bus

- `Bus(n)` has three spaces: `config()`, with 4096 bytes for each function; `memory()`; `ports()`. The ports of the first one are those of the machine. The guest finds what is in its memory where the board has nothing else.
- Each function has three lines (`FunctionLines::of`): its pin, and two of its slot, without power and resetting.
- `host::RAM` is the memory of the machine in one row, `host::SMM` what is seen in SMM: a processor that is in SMM uses that space in its `Door`, and with KVM it is address space 1.

## What there is

`mch`, `lpc` and `smb`, of `q35`; `i440fx`, `piix3` and `piix4pm`, of `pc`. `rootport`, a port of PCI Express with a bus behind it, where a device is plugged with the machine running. `pcibridge`, a bridge to a bus of PCI, and `pciepcibridge`, the same from PCI Express, both
with their controller of plugging. `ioh3420`, `x3130` and `xio3130`, the port of a chip of Intel and
those of a switch; `i82801b11`, the bridge of the ICH. `plugging`, the registers with which ACPI plugs.
