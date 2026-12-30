# The command line

**What it is.** How a machine is asked for: options, their keys and values, the file that may hold them, the names of devices and of what they are plugged in, and how a fault is told.
Oxhive makes a command line for each machine; the tests of the disks compare many of its errors word by word.

## Free files, and what the program says of itself

- `system/vl.c` may be taken over, and settles **what each option does, in which order they are applied, what a short one stands for and which exclude each other**. It includes a list of options that is not free: it is below.
- `util/qemu-option.c`, `chardev/*`, `net/net.c`, `hw/core/numa.c`, `system/runstate.c`, `audio/audio.c`, also free: the older grammar of options, and those of `-chardev`, `-netdev`, `-nic`, `-net`, `-numa`, `-audiodev`.
- `answers.py` has, for each architecture: the keys that the options with several values know (`options`), those of `-machine` for each machine, of `-object`, of `-device` for each device with its type and what it has by itself (`types`), and
  the members of `-blockdev`, `-netdev`, `-chardev` and the like (`schema`).
- Not here: `-drive` and its short forms (the disks), `-smbios` and `-acpitable` (tables), `-cpu` (models of processors).

## The options

One dash or two mean the same. An option that takes a value takes the next word, even if it begins with a dash. A word without a dash is the first disk. Each repeats or replaces as `system/vl.c` says.

**With a value:** `machine` `M` `cpu` `accel` `smp` `numa` `add-fd` `set` `global` `boot` `m` `mem-path` `k` `audio` `audiodev` `device` `name` `uuid` `fda` `fdb` `hda` `hdb` `hdc` `hdd` `cdrom` `blockdev` `drive` `mtdblock` `sd`
`fsdev` `virtfs` `iscsi` `usbdevice` `display` `spice` `vga` `vnc` `netdev` `nic` `net` `chardev` `tpmdev` `bios` `pflash` `kernel` `shim` `append` `initrd` `dtb` `compat` `fw_cfg` `serial` `parallel` `monitor` `qmp` `qmp-pretty` `mon`
`debugcon` `pidfile` `overcommit` `gdb` `d` `D` `dfilter` `seed` `L` `action` `loadvm` `option-rom` `rtc` `icount` `watchdog-action` `echr` `incoming` `sandbox` `readconfig` `trace` `plugin` `qtest` `qtest-log` `run-with` `msg` `dump-vmstate` `object`.

**Without one:** `help` (also `h`) `version` `mem-prealloc` `snapshot` `usb` `nographic` `full-screen` `preconfig` `S` `s` `no-reboot` `no-shutdown` `daemonize` `only-migratable` `nodefaults` `no-user-config` `enable-sync-profile` `perfmap` `jitdump`.

**Only in some architectures.** In the others the option exists and is refused. With a value: `g` (PowerPC, SPARC, m68k), `acpitable` (x86), `smbios` (x86, ARM, LoongArch, RISC-V), `xen-domid` (ARM, x86), `prom-env` (PowerPC, SPARC),
`semihosting-config` (ARM, m68k, Xtensa, MIPS, RISC-V). Without one: `win2k-hack` and `no-fd-bootchk` (x86), `enable-kvm` (ARM, x86, MIPS, PowerPC, RISC-V, S390x), `xen-attach` and `xen-domid-restrict` (ARM, x86),
`semihosting` (as `semihosting-config`), `old-param` (ARM).

## Keys and values

Some options take JSON as well (they begin with `{`), and then it is the JSON of QMP with its checks: see [qmp.md](qmp.md). Otherwise it is `key=value,key=value`:

- A comma in a value is written `,,`. One comma may be left at the end.
- Where an option has a first key that may be left out (`-device virtio-net-pci,...`), the first value goes alone if it has neither `=` nor `,`.
- `help` or `?` in any place asks for help. If there is none: `Help is not available for this option`.

There are two grammars, and `system/vl.c` says which one each option has. **The older one** (`-device`, `-drive`, `-chardev`...) is that of `util/qemu-option.c`. **The newer one**
(`-blockdev`, `-machine`, `-audiodev`, `-display`, `-netdev` of `stream` and `dgram`...):

- A key is made of parts with `.` between: each one goes one level down. A part of only digits is a place in a list, from 0. In any order, but without gaps. A part has from 1 to 127 characters.
- The same key twice: the last one counts.
- Values are texts, and are turned into what the member is: whole numbers in tens, eights with `0` or sixteens with `0x`; `on` `yes` `true` `y`, `off` `no` `false` `n`; sizes as below. An empty list or an empty object cannot be written.
- Then its members are checked as in QMP, with the same texts, but a place in a list is `.2` and not `[2]`.

| | Text |
|---|---|
| A key that cannot be one | `Invalid parameter 'KEY'` |
| Too long | `Parameter 'KEY' is too long`, or `Parameter fragment 'PART' is too long` |
| No `=` | `Expected '=' after parameter 'KEY'` |
| One is a value in one place and has parts in another | `Parameters 'KEY.*' used inconsistently` |
| A list with a gap | `Parameter 'KEY.2' missing` |
| Not a yes or no | `Parameter 'KEY' expects 'on' or 'off'` |
| Not a whole number | `Parameter 'KEY' expects integer`, or `expects uint64` |
| Not a size | `Parameter 'KEY' expects size` |

`-object`, `-numa`, `-acpitable` and the other `-netdev` are of **the older one with types**: the text is cut as in the older grammar, and then each key is checked against the members of the schema.

- A key without `=` is `KEY=on`, or `KEY=off` if it begins with `no`, with the warning `short-form boolean option 'KEY' deprecated` and a second line `Please use KEY=on instead`.
- A list is the same key several times (`host-nodes=0,host-nodes=2`), and one of whole numbers takes also a range, `0-3`, of up to 65,536.
- Texts: `Invalid parameter 'KEY'` for one that is not there, `Parameter 'KEY' is missing`, `Parameter 'KEY' expects 'on' or 'off'`, `expects a size value`, `expects an int64 value`, `expects a uint64 value`; in a list these last two end with ` or range`.

**Sizes.** A whole number, or one with decimals, and maybe one letter: `B`, `K`, `M`, `G`, `T`, `P`, `E`, large or small, each 1024 times the one before. `.5G` and `1.k` are valid. With decimals the letter has to be there, unless the option
has a unit of its own, which is that of a number without a letter (M in `-m`). A half is rounded up. `0x` is accepted only for whole numbers without a letter; there `B` and `E` are digits. `e` is the letter and never an exponent.
Negative ones are refused, `-0` included, and what does not fit in 64 bits also.

## The file of options

`-readconfig FILE`, or `fd:N`:

- Lines `[group]` or `[group "id"]`, and below each one lines `key = "value"`. The quotes are needed; between the quotes there is no way to write a quote.
- A line that begins with `#` and an empty line are skipped. One of only blanks is an error, and so is `#` after a blank.
- Lines of up to 1,022 characters, and names of groups and keys of up to 63.
- Each group is as if its option had been given there, with its keys. All the groups of `query-command-line-options` are valid, and also those that are only here and in options with the newer grammar: `machine`, `object`, `memory`, `smp-opts`, `boot-opts`, `accel`...
- Faults say `NAME-OF-THE-PROGRAM: FILE:LINE: ` and then `no group defined`, `parse error`, or that of the option. A file that cannot be read says so with the text of the system.

`readconfig-test` starts a machine with `-machine none -nodefaults -readconfig FILE` and looks at what there is:

- `[memory]` with `size = "200"`: `query-memdev` has only one, `ram`, of 200 MiB. `[object]` with `qom-type` and `id`: it is in `/objects`. `[spice]`, if there is SPICE: `query-spice` says that it is on.
- The files of examples of QEMU, `docs/config/{ich9-ehci-uhci,q35-emulated,q35-virtio-graphical,q35-virtio-serial}.cfg`: every device that they name is in `/machine/peripheral` with its type, and the memory is `pc.ram` of 1 GiB. So `[machine]` in the
  file counts more than the `-machine none` that came before. They ask for `ioh3420`, `i82801b11-bridge`, the seven USB 1 and 2 controllers of ICH9, `ide-hd`, `ide-cd`, `e1000`, `VGA`, `ich9-intel-hda`, `hda-duplex`; and `pcie-root-port`, `virtio-scsi-pci`,
  `scsi-hd`, `scsi-cd`, `virtio-net-pci`, `nec-usb-xhci`, `usb-tablet`, `qxl-vga`. If a device is missing the test is skipped, and that does not count as passed.

## How a fault is told

On the error output, in one line: the name with which the program was started, `: `, the option and its value as they were given, `: `, the text. For example `qemu-system-x86_64: -device x: 'x' is not a valid device model name`. A fault of a file has the
file and the line in place of the option, and one that belongs to no option has neither. Then maybe more lines that help. The program ends with 1.

A warning has `warning: ` before its text, and what is only told, `info: `. With `-msg timestamp=on` the time goes first, in ISO 8601 with microseconds and `Z`, and a blank; with `-msg guest-name=on` and a name in `-name guest=`, that name and a blank after it. In an order by QMP or by the
monitor there is nothing before the text.

## What it may ask of the system

`-sandbox on|off,obsolete=allow|deny,elevateprivileges=allow|deny|children,spawn=allow|deny,resourcecontrol=allow|deny`, from the manual of the program for people. Without the option nothing is filtered. With `on` the old calls are denied unless `obsolete=allow`;
the other three are allowed unless denied. Which calls are of each group is ours (`sandbox.rs`), and so is what follows, on purpose. It has not been compared with the lists of the original:

- With `on` also those that no machine needs are denied: to mount, to load modules, to look into other programs, to set the clock.
- Nobody can gain privileges by starting a program (`no_new_privs`), with `elevateprivileges=allow` too.
- It covers all the threads, and it begins before the first order and the first instruction of a guest.
- What an order may ask for, a program or another priority, fails with an error and the machine goes on. The rest ends the program: it is not ours who asks.

## Processors and their places

`-smp cpus=,maxcpus=,drawers=,books=,sockets=,dies=,clusters=,modules=,cores=,threads=`; the first alone is `cpus`. What is missing:

1. `drawers`, `books`, `dies`, `clusters` and `modules` are 1.
2. With neither `cpus` nor `maxcpus`, the others that are missing are 1 and both are the product.
3. With one of the two, `maxcpus` is it (`maxcpus` before `cpus`). If `cores` is missing, it is what is left after dividing `maxcpus` by all the rest, with `sockets` and `threads` as 1 if they are missing. If only `sockets` is missing, the same with it. Then `threads`. Before the machines 6.2 `sockets` goes before
   `cores`. Divisions are of whole numbers and lose what is left over.
4. `cpus` is `maxcpus` if it is missing.

| | Text |
|---|---|
| A 0 | `Invalid CPU topology: CPU topology parameters must be greater than zero` |
| More than 1 of what the machine does not have | `dies > 1 not supported by this machine's CPU topology` |
| It does not come out | `Invalid CPU topology: product of the hierarchy must match maxcpus: sockets (2) * dies (1) * modules (1) * cores (2) * threads (1) != maxcpus (5)` |
| `maxcpus` under `cpus` | `Invalid CPU topology: maxcpus must be equal to or greater than smp: sockets (1) * ... == maxcpus (1) < smp_cpus (2)` |
| Out of what the machine takes | `Invalid SMP CPUs 300. The max CPUs supported by machine 'pc-q35-10.0' is 288`, and `The min CPUs` |

The two that show the product name only the levels that the machine has, always `sockets`, `cores` and `threads`, in the order `drawers books sockets dies clusters modules cores threads`.

## Memory of the machine

`-m size=,slots=,maxmem=`; the first alone is `size`, in M if there is no letter. `ram size N exceeds permitted maximum N`; `invalid value of maxmem: maximum memory size (0xN) must be at least the initial memory size (0xN)`; `slots specified but no max-size`;
`invalid value of maxmem: memory slots were specified but maximum memory size (0xN) is equal to the initial memory size (0xN)`; `Machine memory size does not match the size of the memory backend`. With a `memory-backend` in `-machine`, its size is that of the machine unless `-m` says the same.

## Devices

`-device TYPE,bus=,id=,...`, and `device_add` by QMP.

**Its type** is its name, or one of these short ones: `ahci` = `ich9-ahci`, `lsi` = `lsi53c895a`, `e1000-82540em` = `e1000`, `ac97` = `AC97`, `es1370` = `ES1370`; and for VirtIO, the name without its ending is the one with `-pci` (or `-ccw` in S390x,
`-device` in m68k): `virtio-9p`, `-balloon`, `-blk`, `-gpu`, `-gpu-gl`, `-gpu-rutabaga`, `-input-host`, `-iommu` (only PCI), `-keyboard`, `-mouse`, `-net`, `-rng`, `-scsi`, `-serial`, `-sound`, `-tablet`. In S390x there are none for `-gpu-gl`, `-gpu-rutabaga` and `-sound`.

**The name of a bus** is the one that its device gives it; if it gives none, `ID.N` with the `id` of the device and N the place among its buses from 0; and if it has no `id`, the type of bus in small letters and `.N`, counting all those of its type in the machine: `pci.0`, `ide.0`, `scsi.1`.

**Where it is plugged.** `bus=` with a name is the first one with that name, going down from the root and along the branches in the order in which they were made. With `/` it is a way: device, bus, device... from the root if it begins with `/`, or else from a bus with that name. A device in a way is its `id`, or its type, or its short
name, in that order. If the way ends in a device with one bus, it is that one. Without `bus=`, the first of the right type that is not full.

| | Text |
|---|---|
| | `'TYPE' is not a valid device model name` |
| | `Parameter 'driver' expects a non-abstract device type`; `expects a pluggable device type`; `expects a dynamic sysbus device type for the machine` |
| | `Bus 'NAME' not found`; `Device 'NAME' not found` (class `DeviceNotFound`), both with a second line that lists what there is; `Device 'NAME' has multiple child buses`; `has no child bus`; `Bus 'WAY' is full` |
| | `Device 'TYPE' can't go on BUS bus`; `No 'BUS' bus found for device 'TYPE'` |
| | `Duplicate ID 'ID' for device` when it is another `-device`, and `Duplicate device ID 'ID'` in `device_add` |
| While it runs | `Bus 'NAME' does not support hotplugging`; `Device 'TYPE' does not support hotplugging`; `device_add not allowed while migrating`; `device_del not allowed while migrating`; `Device ID is already in the process of unplug` |

A device with an `id` is seen in `/machine/peripheral/ID`; one without, in `/machine/peripheral-anon/device[N]`, N from 0 in the order in which they were made. If a device cannot be made, nothing of it is left. Taking one out either is done before the answer, or is asked of the guest and `DEVICE_DELETED` comes when it has let it go: it depends on what it is plugged in.

**Its properties.** Types and what each has by itself are in `types`. How they are written:

| Type | As |
|---|---|
| `bool`, `uint8`... `int64`, `size`, `str` | As above |
| `OnOffAuto` and the others with words | One of their words |
| A PCI address (`addr`) | `SLOT` or `SLOT.FUNCTION`, in sixteens, up to `1f.7`; or in JSON a number from -1 (any) to 255 |
| One of the node (`host`) | `DOMAIN:BUS:SLOT.FUNCTION` or `BUS:SLOT.FUNCTION`; all in sixteens but the function |
| `mac` | Six pairs in sixteens with `:` or `-` between |
| `uuid` | In its usual form, or `auto` for a new one |
| A region (`reserved-regions`) | `FROM:TO:KIND`, the first two in sixteens, the last in tens |
| `drive`, `netdev`, `chardev`, and what is of another object | Its name |
| A list | In JSON, or `NAME.0=`, `NAME.1=` in options that take it |

`Property 'TYPE.NAME' not found`; `doesn't take value 'X'`; `can't find value 'X'`; `can't take value 'X', it's in use`; `Drive 'X' is already in use by another device`, or `Drive 'X' is already in use because it has been automatically connected to another device (did you need 'if=none' in the drive options?)`;
`Attempt to set property 'NAME' on device 'ID' (type 'TYPE') after it was realized`, `on anonymous device (type 'TYPE')`.

`-global TYPE.NAME=VALUE` changes what every device of that type, and of those made from it, has by itself. It counts more than what the version of the machine changes, and less than what is said in the device. For a property that is not there, or a type that nobody used, there is a warning and the program goes on.

## Known faults

- With `sockets`, `cores` and `threads` that do not divide `maxcpus`, the text shows numbers that the person did not give. It is kept: `test-smp-parse` and people's searches expect it.

Described from: 2026-12-29, QEMU 10.0.16. Opened: `util/keyval.c`, `util/cutils.c` (sizes), `util/error-report.c`, `qapi/qapi-util.c`, `hw/core/machine-smp.c`, `hw/core/bus.c`, `tests/qtest/readconfig-test.c`; parts of `util/qemu-config.c`, `system/qdev-monitor.c`,
`hw/core/qdev-properties.c`, `hw/core/qdev-properties-system.c`, `hw/core/qdev-hotplug.c`, `hw/core/machine.c`, `system/vl.c`; of `qemu-options.hx` only the names of the options, whether they take a value and for which architectures, taken out by a program.

## Compared

`packaging/engine/pages.py` asked this of a QEMU 10.0.16 that runs, and it is as this page says:

- faults of -device and where they are told
- the newer grammar
- the older grammar with types
- sizes
- the shapes of -smp
- -m

The rest was only read. Of weight: `-readconfig`, `-set`, `-global` with faults, `-boot`, `-numa`, `-drive`, and the texts of the table of buses that the lines above do not give.
