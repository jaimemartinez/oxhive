# Machines with Windows

Windows waits, keeps the time and wakes its processors in a cheaper way if it knows that it runs on
a hypervisor, and it only understands the words of Hyper-V. A machine whose **System inside** is
Windows gets them. The dialog for a new machine fills it in from the system that is chosen there;
for the others it is in *Edit*. If the guest agent says that there is Windows inside and nobody
chose it, the page of the machine says so.

## What it changes

Its processor is still `-cpu max`, with twelve things more: `hv-relaxed`, `hv-vapic`,
`hv-spinlocks=8191`, `hv-time`, `hv-vpindex`, `hv-runtime`, `hv-synic`, `hv-stimer`,
`hv-frequencies`, `hv-reset`, `hv-tlbflush` and `hv-ipi`. The QEMU of Ubuntu 24.04 (8.2), of Debian 13 and of Debian unstable know them all, and its documentation
does not tie any of them to one host. The ones that do prevent a move, or need more from the other
node, are not used (`hv-passthrough`, `hv-no-nonarch-coresharing`, `hv-reenlightenment`).

- Only with KVM, and only in machines for Intel and AMD. Those for ARM have none.
- Never in a machine for another system, which would take itself for one on Hyper-V.
- Nothing is chosen for a machine that exists. A machine that runs does not change: what is chosen
  waits for its next start, and its page says so.
- A machine that is moved while it runs has on the other node exactly what it was started with, which
  is asked to QEMU and not read from its settings. A node with an Oxhive from before this refuses
  the machine, and the reason says that it is older.
- It belongs to the machine and not to its disks: going back to a snapshot or to a backup keeps it.
  A new machine made from a backup is as the machine was in that backup.
- With [high availability](HA.md) it starts on the other node with the same.

We do not know if Windows asks to be activated again after this change. The identity of the machine,
its disks and its network cards are the same, but it was only tried with an evaluation copy.

## What it gives

Windows Server 2025, 3 cores and 3 GiB, always from the same disk, on QEMU 8.2.2. Six rounds: two
without, two with the twelve, and two with a part of them.

| | Without | With the twelve |
|---|---|---|
| Processor of the node until its agent answers | 466 and 433 s | 127 and 117 s |
| Time until its agent answers | 185 and 167 s | 109 and 103 s |
| Processor of the node later, for 5 minutes | 194 and 179 % of a core | 123 and 142 % |
| Readings of the clock, inside | 12 and 14 per ms | 32 and 37 per ms |

With only the first four it took 296 s of processor and no less time than without them (201 s), so most of the
time saved comes with the rest; without `hv-tlbflush` and `hv-ipi` it took 156 s. Each of those two was measured once.
The disk did not get faster.

Take the figures as approximate. The node was itself a virtual machine, where each exit of a guest costs more than on a
real one, and others were working on it, with a load of up to 14. Nobody was using Windows in the
five minutes, but it was busy with something of its own, so that is not what it costs at rest. The
network was not measured, nor a real server, nor another Windows, nor each of the twelve by itself.
