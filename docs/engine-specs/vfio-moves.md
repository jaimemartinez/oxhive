# Cards of the node: the newer way to the kernel, moves, and POWER

Goes with [vfio-pci.md](vfio-pci.md). Read, not seen running: each needs its card.

## 1. By `iommufd`

`-object iommufd,id=I` (with `fd=` if somebody else opens it) and `iommufd=I` in the card. There are no groups: each card has a file of its own.

1. Its file is found in its folder of `/sys`: `vfio-dev/vfioN`, that has its major and minor in `dev`, and it is `/dev/vfio/devices/vfioN`. It is looked at that what is opened has those numbers. With `fd=` it is already open.
2. The card is given to the `kvm` device of VFIO, and after that bound to the `iommufd`, that gives it a number.
3. The cards of the same view of memory and the same `iommufd` share one space of addresses, which is where the memory is mapped, once for all. For each kind of IOMMU behind it there is one table: a card tries those that there are; "not for this card" (`EINVAL`) is not a fault, and if none will do, another is made, with the count of written pages if its IOMMU has it. A mediated one goes to the space itself, without a table.
4. The addresses that can be used and the size of page are asked. If they cannot be known: a warning, all 64 bits and the page of the node.

When the last card with a table goes, the table goes; with the last of the space, the space. What is done is undone the other way round.

**Reset of the bus**: the kernel says which cards it touches and whether all are ours; no groups are given. If one is not: `vfio: Cannot reset device NAME, depends on device DDDD:BB:DD.F which is not owned.` and it cannot be done.

## 2. When the machine moves

`enable-migration`: off, never; auto, if the card can do it all; on, it has to be able or it does not start. When it cannot, the card does not stop the machine from starting, it stops it from moving, and the text of the move says why:

| | |
|---|---|
| Off | `NAME: Migration is disabled for VFIO device` |
| The kernel does not have it | `NAME: VFIO migration is not supported in kernel` |
| Nobody can say what the card has written, neither it nor its IOMMU | `NAME: VFIO device doesn't support device and IOMMU dirty tracking`. With `on` it is only a warning, and all of the memory counts as written |
| Several cards, and one of them cannot stop in two steps (P2P) | `Multiple VFIO devices migration is supported only if all of them support P2P migration` |
| The machine has an IOMMU inside | `NAME: Migration is currently not supported with vIOMMU enabled` |

Neither with postcopy nor with a snapshot in the background: the move does not begin. With `cpr-reboot`, only if the guest is suspended.

**The states of the card** are those of `include/uapi/linux/vfio.h`, and this is when each is asked for:

| When | State |
|---|---|
| The move begins, if the card can send while it runs | From running to previous copy |
| The machine is about to stop, if the card can | Without reaching other cards (P2P). First **all** the cards do this, and only then does any of them stop |
| It has stopped | Stop and copy, if it was in the previous copy and it is a move or a pause; if not, stopped |
| What is left is sent | Stop and copy |
| It has ended | Stopped. After the end, because it can take long |
| On the other side | Receiving, from the beginning; running when the machine goes on |
| The move fails | Running again |

If the kernel refuses a change, the one that is left as a way out is asked for; if there is none or it is refused also, the card is reset and left running. Each change that is made is told with the event `VFIO_MIGRATION` (`device-id`, `qom-path`, `device-state`), with `migration-events=on`.

**What goes.** What the kernel gives in its file, in pieces of up to 1 MiB and not greater than what it says that there is; then the configuration space as the guest sees it, MSI-X, and `ramfb` if it was asked. While running: each round sends one piece; "nothing now" is not the end. How much is left is what the kernel says for a stopped card, or 100 GiB if it does not say, so that the machine does not stop for longer than what was allowed. With `switchover-ack`, when the first part has gone it is told to the other side, which says that it may stop; a word of that kind that nobody asked for is an error.

On the other side what comes is written in the file of the kernel as it comes. After the configuration: the command register is written in the card, the small BARs find their place, and the interrupts, MSI or MSI-X, are opened again.

**By several channels** (`x-migration-multifd-transfer`; auto, if there are several and the other side is told of the stop): a thread for each card reads, and sends pieces with a number, one after another from 0, and the last is that of the configuration. They come in any order; the other side keeps them and writes them in order, in a thread that begins at the stop. The number is of who sends, so it is not to be believed: only so many pieces ahead as were agreed, none twice, none after the last or before what has been written; anything else ends the move with an error.

**What was written by the card.** Two ways: the card itself, if every card of that view can (`x-device-dirty-page-tracking=off` takes it away), or the IOMMU. The card is told up to three ranges: what is under 4 GiB, what is over, and the BARs of other cards that are over, so that a hole does not count; by the page of the node. It is asked at each round for each piece of RAM, and what it says is added to what the processors have written. Without either, all of it is written always. When memory is unmapped during a move, what was written there is asked for **before**. With `x-pre-copy-dirty-page-tracking=off`, nothing is asked while the card runs: all counts as written until it stops. A question that fails ends the move, not the machine.

`query-migrate` gives the bytes of all the cards as `vfio.transferred`, that begins at 0 with each move.

## 3. In pseries, on POWER

The IOMMU of POWER maps by windows, that the guest makes and takes out. With the first kind (`VFIO_SPAPR_TCE_IOMMU`) there is one, with pages of 4 KiB, and what the guest wants has to be inside. With the second (`v2`):

- All the RAM of the machine is given to the kernel before, by whole pages (`REGISTER_MEMORY`), and taken out when it goes. A failure at the start does not let it start; while it runs, the machine ends.
- The window that comes made is taken out. For each one of the guest one is made: its size, and the greatest page that the node has and that is neither greater than that of the guest nor than that of the memory behind. Its table can have levels: first as few as can be, by 8 bits over those of the page, and one more each time that the kernel says no, up to all that fit. If it does not begin where the guest wants, it is taken out and it is an error. None can lie over another.
- With KVM, the table of the guest is joined to each group, so that the kernel changes the map without going out.
