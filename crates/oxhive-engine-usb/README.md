# USB

The controllers of USB of a machine, its hub, and the devices of the bus. A controller and a device are two devices of the engine, each one with its own lock and its own state. They speak by the lines that join them, and `wire.rs` says how: an order goes with the places of the memory of the guest where its bytes are, and the answer comes later.

- `wire.rs`: the orders and the answers, and how a device is plugged.
- `gadget.rs`: what is common to all devices. A new device writes only what is of its own (`Gadget`).
- `describe.rs`: what a device says of itself, at each speed.
- `hid.rs`: the keyboard, the mouse and the tablet.
- `hub/`: the hub. `xhci/`, `nec/`, `ehci/`, `uhci/`, `ohci/`: the controllers. A UHCI or an OHCI can be the companion of an EHCI.
- `audio/`, `wacom/`, `network/`, `serial/`, `braille/`, `ccid/`, `mtp/`, `key/`, `emulated_key/`: what else can be plugged. Those with somebody at the other end ask it with a request, and who answers is the program: `player.rs` for a folder (`usb-mtp`), `fobs.rs` for a key of the node (`u2f-passthru`) and for one that the engine makes (`u2f-emulated`), and a `-chardev` for the rest.
- `redir/`: a device that is somewhere else (`usb-redir`), by the usbredir protocol. It describes itself: `Gadget::speeds` says that it does.
- `known.rs`: all of them, as a person sees them.

What is kept in all of them:

- **Nobody waits awake.** A tablet that has nothing to say has no timer, and its controller neither.
- **What the guest takes back is over when its device says so.** A command that stops an end, the halt and the reset of the controller have their answer when no device writes any more in the memory of the guest.
- **What the guest has in its memory is read once.** A copy is looked at, and it is the copy that is used.
- **A loop that the guest makes ends.** After 256 steps the rest of the machine has its turn.

Whoever takes a hub out of a machine takes out first what is behind it.

Not yet while the machine runs: a companion controller cannot be put in, and what has a `-chardev` (`usb-serial`, `usb-braille`, `usb-redir`, a reader with its card) cannot be taken out.

Not yet: the storage (`usb-storage`, `usb-bot`, `usb-uas`), a device of the node itself (`usb-host`), and a card of the engine for the reader (`ccid-card-emulated`).
