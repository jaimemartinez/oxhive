# Interrupts for any processor, on s390x with KVM

Type `kvm-s390-flic`: the same work as that of [s390x-machine.md](s390x-machine.md), but the kernel keeps what waits and gives it. Read, not seen running. Public: `Documentation/virt/kvm/devices/s390_flic.rst` in Linux, where the numbers and shapes of the orders are.

It begins by making the kernel's device `KVM_DEV_TYPE_FLIC`. If it cannot be made, the machine does not start: `Creating the KVM device failed` and why.

| What happens | What the kernel is asked |
|---|---|
| The service processor has something | Put in the queue, kind service, with its word |
| A channel ends | Put in the queue, kind of I/O, with the number of the channel, its word and the word of the interrupt. The kind says also the class of the channel; if the word has the bit of adapters, the kind is that of adapters |
| A change in the channels | Put in the queue, a machine check: channel report waiting, with every register said to be good |
| A channel is cleaned | Take out what it had waiting. Whether the kernel has the order is asked first (`KVM_HAS_DEVICE_ATTR`, with the address of the question). One that does not is not a fault: it is not asked again, and what waited is given |
| An adapter comes in | It is told, with its number, its class, whether it can be masked and whether its bits go the other way round |
| An indicator of an adapter | Mapped, and later let go |
| SIC, the mode of a class | 0 all of them, 1 only one. Another mode is an operand exception; without the facility of holding back the interrupts of adapters, operation exception |
| An adapter interrupts | Told with its number, so that the kernel holds it back or not |

If the kernel does not know the order of putting in the queue, each one goes by the old way, `KVM_S390_INTERRUPT`; once is enough to know it.

**Routes.** For VirtIO with `irqfd`, each queue has a route of the kind of s390 adapters: address of the summary and its bit, address of the indicators and the bit of the queue, that go one after another, and the number of the adapter. If one cannot be made, those that were made before it are taken out and it answers with the error. Without routes in the kernel, adapters and indicators are not told either, and there is no `irqfd`.

**Reset.** The waits for pages that are not there are turned off and what waits is dropped; each class goes back to mode 0; the queue is emptied; the waits are turned on again.

**When the machine moves.** First the waits for pages are turned off. The whole queue is asked for in a buffer that begins with one page and grows to twice while the kernel says that it is too small, up to 32 MiB. It goes as a number of interrupts and then each one in the shape of the kernel; if it could not be had, the move fails, and it is told to the other side too, so that it does not go on without them. With the facility, also the two masks of the classes: those of mode 1 and those that are held back.

On the other side they go into the queue in the same order, and the waits are turned on. What comes is not to be believed: the number is measured against the greatest there can be (32 MiB) before making room for it. If the masks come and this machine does not have the facility, the move is refused.
