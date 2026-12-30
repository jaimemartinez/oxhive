# Three small pieces of POWER

Read, not seen running.

## 1. Protected machines (`pef-guest`)

An object without properties, given with `-object pef-guest,id=X` and `-machine confidential-guest-support=X`, for a [pseries](pseries-machine.md) in KVM on a host with an ultravisor. It only opens the door: it is the guest that asks to be protected, and the kernel that does it.

- Without KVM: `PEF requires KVM`. A kernel that cannot (its capability 181 says 0): it does not start, and the text says that secure machines are not supported and asks whether there is an ultravisor. If it cannot be turned on: `Error enabling PEF with KVM`.
- The machine cannot move while it has it; with `-only-migratable` it does not start.
- In each reset the kernel is asked to take the protection off (`KVM_PPC_SVM_OFF`). A kernel that does not know the order is not a fault; another error is told and the reset fails.

Public: the documentation of Linux on the ultravisor (`Documentation/arch/powerpc/ultravisor.rst`) and on the KVM API.

## 2. The controller of memory of the 40p (`rs6000-mc`)

In the ISA bus. Six sockets, that are filled by pairs: while 64 MiB or more are left, two of 32; if not, while 16 or more are left, two of 8. If something is left over, with all of them full or because it is less than 16, it does not start, and the error says how much would do: `RAM size incompatible with this board. Try again with something else, like N MB`.

Properties: `ram-size` in bytes, 0; `auto-configure`, on: the memory is one after another from 0, by the order of the sockets. Off, the firmware places it.

| Port | A byte |
|---|---|
| 0x803 | Read: a bit for each socket with one of 32 MiB |
| 0x804 | Read: 0xFF without the bit of each socket that is full. The next read of 0x820 begins at 0 |
| 0x820 | Written: bits 5–7 which, 0–4 where it ends, in units of 8 MiB. Read: the ends, one after another, from 0 to 7 and again |
| 0x841 | Read: 1, no fault of parity |

In the write, 1 to 6 are sockets 0 to 5. The first begins at 0 and each other one where the one before it ends. If it ends where it begins, or before, it is not there. The memory of a socket is never larger than what is in it. 0 and 7 are only kept.

When the machine moves: the place of the next read, and the ends too, because with them the memory is placed again on the other side.

## 3. Errors of the bus of a card of the host (EEH)

For `vfio-pci` in pseries on a POWER host: when the bridge of the host cuts off a card after an error, the guest sees it and brings it back. The guest asks with the RTAS calls of PAPR; here is what is done in the host with each one.

Only if all the cards of that bridge are in one container of VFIO with one group. If not, or without cards, the calls answer -3, that it is not supported.

| The guest asks | The kernel is asked (`VFIO_EEH_PE_OP`) | If the kernel says no |
|---|---|---|
| Option 0 | Off | -1 |
| Option 1 | On, if there is a card of the host in the bus that it says (bits 16–23 of the address); if there is none, -3. The rest of the address is not looked at: guests with Linux 5.9 and older give that of the card and not that of the group | -1 |
| Options 2 and 3 | Let the registers go on; let the memory go on | -1 |
| State | State, as the kernel gives it | -3 |
| Reset 0, 1 and 3 | End of the reset; hot; complete. Before the last two, in each card of the host MSI-X is turned off and its table emptied | -1 |
| Configure | Configure | -3 |
| Another option or reset | Nothing | -3 |

In a reset of the machine it is turned on again, so that a card that was cut off works.

Public: PAPR, and `Documentation/arch/powerpc/eeh-pci-error-recovery.rst` in Linux.
