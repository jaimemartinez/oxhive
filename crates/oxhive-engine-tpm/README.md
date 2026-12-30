# The TPM

The registers of a TPM as a PC has them, and the way to a TPM that does the work: `swtpm`, or the one of the node.

- `crb`, `tis`: the two sets of registers of the TCG platform profile. They are devices of the base: the guest writes an order, the device asks for it (`Request::Tpm`), and the answer comes back when it comes. No processor of the guest waits.
- `ppi`: the memory by which the guest asks its firmware for changes in the TPM, and for its own memory to be cleared.
- `Worker` (`emulator`, `passthrough`): one thread that does what the device asks, one thing after another. `take`, `put` and `goes_on` are for a move: the keys are in `swtpm` and not in the state of the device.

What is said between the machine and the TPM is of nobody else: it is in a `Secret`, that is wiped when it is let go and never printed. What a `swtpm` answers is looked at before it is used; if it makes no sense the way to it is closed, the guest gets the answer "failed", and at its next start the machine calls again.

`tests/real.rs` is with the real `swtpm`. `packaging/engine/tpm.py` is with OVMF and a Linux, beside QEMU.
