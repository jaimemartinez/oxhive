# The tree of objects, and devices that come and go

**What it is.** All that a machine has is seen from outside as a tree of named things with a type and properties: QMP reads it (`qom-list`, `qom-get`), writes it (`qom-set`), and adds to it (`object-add`, `device_add`). libvirt and the tests of QEMU depend on it. **It is a view**: ours need not be built that way inside, and need not spend memory on it while nobody asks.

The texts of the errors are in [qmp.md](qmp.md#objects-by-their-name) and [command-line.md](command-line.md#devices). Names of types, their parents and their properties, with type and default, are data: the file of each architecture that `answers.py` makes.

## The tree

| Path | What is there |
|---|---|
| `/machine` | The machine, with the properties of `-machine` |
| `/machine/peripheral/ID` | A device with an `id` |
| `/machine/peripheral-anon/device[N]` | One of the user without it |
| `/machine/unattached/device[N]` | One that the machine made and gave no place to. N counts from 0 in the order in which they start |
| `/objects/ID` | What `-object` and `object-add` make |
| `/chardevs/ID`, `/backend` | Character devices; what is of the program and not of the machine |

**A path** that begins with `/` goes from the root, step by step; two `/` together count as one. A step may be a child or a link, and a link goes on in what it points at. One that does not begin so is looked for **from every place of the tree, through children only**: `peripheral/net0` is found, and so is `net0`. If two places fit, it is ambiguous: `qom-list` says so, while `qom-get` and `qom-set` say that it is not found. `device_del` is stricter: its `id` is looked for only from `/machine/peripheral`, unless it is a whole path.

**The type of a property**, as `qom-list` says it: `child<TYPE>`, `link<TYPE>`, `bool`, `string`, `str`, `int`, `uint8`..., `size`, or the name of a set of words. `qom-get` of a child or a link gives its whole path as a string; of an empty link, `""`. Every object has `type`. Every device has also `realized`, `hotpluggable`, `hotplugged` and `parent_bus`.

The lists come in no order that can be relied upon. No test asks for one.

## The orders

| Order | Gives |
|---|---|
| `qom-list` | `name` and `type` of each property. No more, although the schema has room for it |
| `qom-list-types` | `name`, `parent` if it has one, and `abstract` only when it is true. With `implements`, those that come from that type or have that interface. **Abstract ones come only with `abstract: true`** |
| `qom-list-properties` | Of a type: `name`, `type`, and `description` and `default-value` if there are. Of an abstract one, only what is of the type itself |
| `device-list-properties` | The same for a device that is not abstract, **without** `type`, `realized`, `hotpluggable`, `hotplugged`, `parent_bus`, nor those that begin with `legacy-` |

Asking about a type changes nothing in the machine.

## Making and removing an object

It is made, its properties are set, it takes its name, and then it is started. If anything fails nothing of it is left, and its name is free. It cannot be removed while somebody uses it.

## A device's life

1. **Its type and its place** are looked for: errors of these come first, and in the order of the table of [command-line.md](command-line.md#devices).
2. **Its properties** are set. After the start they can no longer be changed, but for the few that say so (`drive` is one: it changes the disk under a device that runs).
3. **It starts.** What it is plugged in may refuse it, before and after. With `-only-migratable`, one that cannot be moved is refused: `Device TYPE is not migratable, but --only-migratable was specified`.
4. If the machine runs, it is reset by itself as when power comes on.

**Taking it out** (`device_del`):

- Refused if its place or its type does not allow it, if something holds it, or if a move is going on.
- Where the guest has no say, it is gone before the answer. Where it has, **the answer comes at once and the device goes later**, or never: the guest decides.
- A second `device_del` meanwhile is refused for a time: 5 seconds in a PCI Express port, none in ACPI, where the second is taken at once (save in the first millisecond of the clock, in which QEMU refuses it until the first ends). It is counted in the time of the machine, which does not run while it is stopped. After it the order may be repeated, because a guest that was starting may have lost the first.
- **A reset of the machine finishes every removal that is waiting.**
- A PCI Express port refuses if its hot plug is off (`Hot-unplug failed: unsupported by the port device 'ID'`) or its power light blinks (`Hot-unplug failed: guest is busy (power indicator blinking)`). If the guest has the power of the slot off, the device goes at once.

`DEVICE_DELETED` has `path`, and `device` if it had an `id`. What a device has inside gives its own before it: one of VirtIO over PCI gives two, first that of `PATH/virtio-backend`, without `device`. **It comes when all of it is gone**, so its `id` and what it used are free: a client that waits for it can make another with the same name straight away. What was under it (the devices of a bridge) each say their own, before. `DEVICE_UNPLUG_GUEST_ERROR` comes when the guest says that it refuses.

## What the tests ask

| Program | What |
|---|---|
| `qom-test` | For every machine: from `/machine`, all that is under it, reading each property. A read may give an error; the program may not fall |
| `device-introspect-test` | Each type of device is asked for its properties, by QMP and by `device_add TYPE,help`, and **`info qom-tree` and `info qtree` are letter for letter the same before and after**. Every abstract type says so, and only those. Every one given for `object`, `device` or `sys-bus-device` has it among its parents. Every interface is abstract |
| `device-plug-test` | `device_del` with no guest running, then a reset, then `DEVICE_DELETED`: in `pc`; in `q35` behind a `pcie-pci-bridge`; with `-device` in its two grammars. Others in S390x and pseries |

`info qom-tree` and `info qtree` do need an order of their own: the same machine always gives the same text.

## Ours

- A type that nobody has made costs nothing but its line in a table.
- Any read that comes by `qom-get` answers or refuses, in every state of the machine, and never waits for the guest.

Described from: 2026-12-29, QEMU 10.0.16. Opened: `qom/qom-qmp-cmds.c`, `system/qdev-monitor.c`, `hw/core/qdev-properties-system.c`, `tests/qtest/device-introspect-test.c`, `tests/qtest/qom-test.c`, `tests/qtest/device-plug-test.c`; parts of `qom/object.c`, `qom/object_interfaces.c`, `hw/core/qdev.c`, `hw/pci/pcie.c`, `hw/acpi/pcihp.c`. **Not yet compared with the running program.**

## Compared

`packaging/engine/pages.py` asked this of a QEMU 10.0.16 that runs, and it is as this page says:

- where things are, and how a path is found
- types: abstract ones only if asked, and what each list leaves out
- making and removing an object
- device_del without a guest: a second one at once, the reset, and the event with path and device
- a PCI Express port holds a second device_del for 5 seconds

The rest was only read. Of weight: an unplug that a guest accepts or refuses, and the failover of a network card.
