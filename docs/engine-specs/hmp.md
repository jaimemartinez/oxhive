# The monitor for people

`-monitor DEVICE`, and the order `human-monitor-command` of QMP, take orders of one line each. `test-hmp` starts every machine, runs all the information orders and some 50 others, and **looks only at whether the program goes on answering**: an order that says that it cannot is good. It is 574 cases of qtest with that alone. A few others look at the text ("What is looked at").

The orders and what they take are given below, because scripts use them. The texts of the help and of the errors are ours to write.

## The line

- An order, a space and its arguments. An empty line does nothing. Two names separated in the table are the same order.
- `human-monitor-command` has `command-line`, and `cpu-index` for the orders that look at a processor (the first one if it is not given; one that there is not is `GenericError`). It gives back all that the order wrote, as a string. **An order that fails is not an error of QMP**: its text is in the answer.
- **Each end of line is written `\r\n`.**
- An order that there is not: it says so, and names what was written. One that is not for `--preconfig`, given then: that it is not available until the machine is made. Arguments that are missing, wrong or too many: what is wrong with them, and how to ask for the help of that order.
- `help` lists all; `help ORDER`, one; `help info`, all the information orders; `help info ITEM`, one. `info` with nothing after it is `help info`. **Each line of `help info` is `info `, the name, a space, and the rest**, and there are no other lines: `test-hmp` takes the names from there.
- An order of the table that this program cannot do is still in the list, and says so when it is given.

## The arguments

- A string goes up to the next space, or between double quotes, with `\n`, `\r`, `\\`, `\'` and `\"`.
- `[-x]` is an option of one letter, before the others, in any order.
- A size takes the endings `K`, `M`, `G`..., and with none it is MiB.
- `on` and `off`, and no other word.
- A number is an expression: decimal, `0x`, or octal with a 0 before it; `'c'` is the character; `$name` is a register of the processor of the monitor, and `$pc` its address; `+ - ~` before a value and brackets. **What binds most is `* / %`, then `& | ^`, then `+ -`**, and within each of them from left to right. Spaces are allowed after a value. To divide by zero is an error. A number of 32 bits that does not fit is an error.
- Format, for `x`, `xp`, `print`, `i` and `o`: `/`, how many, a letter for how (`x` hexadecimal, `d` signed, `u` unsigned, `o` octal, `c` character, `i` instructions) and one for the size (`b` 1, `h` 2, `w` 4, `g` 8). What is not given is as in the last order; at first `x` and `w`.

## What is looked at

| Order | What has to be there |
|---|---|
| `info numa` | For each node, `node N cpus:` and its processors in order, each with a space before |
| `info block` | The name of the file of each disk |
| `info network` | For a card that joins a socket, all of its line: `NAME: index=I,type=T,` and how it is: `listening`, `tcp:ADDRESS:PORT`, `unix:PATH`, `udp=LOCAL/REMOTE`, `mcast=ADDRESS:PORT`, or `error: ` and what happened |
| `info usernet` | A line for each port that is sent on, with the protocol `TCP[HOST_FORWARD]`, the descriptor, the address and port of the host, and those of the guest |
| `info qtree`, `info qom-tree` | The same before and after asking for the properties of a type |
| `drive_add 0 if=none,...` | `OK` and the end of line, and nothing else |
| `drive_del ID` | Nothing |
| `qemu-io DEVICE "ORDER"` | What `qemu-io` itself writes. The disk tests use it most |
| `savevm`, `loadvm`, `delvm`, `info snapshots`, `commit`, `info migrate_parameters` | The disk tests compare all of it with their own copy: [TESTS.md](TESTS.md) |

## The orders

The third column says that it can be given before the machine is made (`--preconfig`); the fourth, where there is one only for some.

| Order | Takes | Before | Only |
|---|---|---|---|
| `help`, `?` | `[name]` | yes |  |
| `commit` | `<device>` |  |  |
| `quit`, `q` |  | yes |  |
| `exit_preconfig` |  | yes |  |
| `block_resize` | `<device> <size: size>` | yes |  |
| `block_stream` | `<device> [speed: size] [base]` | yes |  |
| `block_job_set_speed` | `<device> <speed: size>` | yes |  |
| `block_job_cancel` | `[-f] <device>` | yes |  |
| `block_job_complete` | `<device>` | yes |  |
| `block_job_pause` | `<device>` | yes |  |
| `block_job_resume` | `<device>` | yes |  |
| `eject` | `[-f] <device>` |  |  |
| `drive_del` | `<id>` |  |  |
| `change` | `<device> [-f] <target: file> [arg] [read-only-mode]` |  |  |
| `screendump` | `<filename: file> [-f format] [device] [head: 32 bits]` |  |  |
| `logfile` | `<filename: file>` |  |  |
| `trace-event` | `<name> <option: on or off> [vcpu: 32 bits]` |  |  |
| `trace-file` | `[op] [arg: file]` |  |  |
| `log` | `<items>` |  |  |
| `savevm` | `[name]` |  |  |
| `loadvm` | `<name>` |  |  |
| `delvm` | `<name>` |  |  |
| `one-insn-per-tb` | `[option]` |  |  |
| `stop`, `s` |  |  |  |
| `cont`, `c` |  |  |  |
| `system_wakeup` |  |  |  |
| `gdbserver` | `[device]` |  |  |
| `x` | `[/format] <addr: 64 bits>` |  |  |
| `xp` | `[/format] <addr: 64 bits>` |  |  |
| `gpa2hva` | `<addr: 64 bits>` |  |  |
| `gpa2hpa` | `<addr: 64 bits>` |  | Linux |
| `gva2gpa` | `<addr: 64 bits>` |  |  |
| `print`, `p` | `[/format] <val: 64 bits>` |  |  |
| `i` | `[/format] <addr: 32 bits> [. index: 32 bits]` |  |  |
| `o` | `[/format] <addr: 32 bits> <val: 32 bits>` |  |  |
| `sendkey` | `<keys> [hold-time: 32 bits]` |  |  |
| `sync-profile` | `[op]` |  |  |
| `system_reset` |  |  |  |
| `system_powerdown` |  |  |  |
| `sum` | `<start: 32 bits> <size: 32 bits>` |  |  |
| `device_add` | `<device: key=value,...>` |  |  |
| `device_del` | `<id>` |  |  |
| `cpu` | `<index: 32 bits>` |  |  |
| `mouse_move` | `<dx> <dy> [dz]` |  |  |
| `mouse_button` | `<button_state: 32 bits>` |  |  |
| `mouse_set` | `<index: 32 bits>` |  |  |
| `wavcapture` | `<path: file> <audiodev> [freq: 32 bits] [bits: 32 bits] [nchannels: 32 bits]` |  |  |
| `stopcapture` | `<n: 32 bits>` |  |  |
| `memsave` | `<val: 64 bits> <size: 32 bits> <filename>` |  |  |
| `pmemsave` | `<val: 64 bits> <size: 32 bits> <filename>` |  |  |
| `boot_set` | `<bootdevice>` |  |  |
| `nmi` |  |  |  |
| `ringbuf_write` | `<device> <data>` |  |  |
| `ringbuf_read` | `<device> <size: 32 bits>` |  |  |
| `announce_self` | `[interfaces] [id]` |  |  |
| `migrate` | `[-d] [-r] <uri>` |  |  |
| `migrate_cancel` |  |  |  |
| `migrate_continue` | `<state>` |  |  |
| `migrate_incoming` | `<uri>` |  |  |
| `migrate_recover` | `<uri>` |  |  |
| `migrate_pause` |  |  |  |
| `migrate_set_capability` | `<capability> <state: on or off>` |  |  |
| `migrate_set_parameter` | `<parameter> <value>` |  |  |
| `migrate_start_postcopy` |  |  |  |
| `x_colo_lost_heartbeat` |  |  |  |
| `client_migrate_info` | `<protocol> <hostname> [port: 32 bits] [tls-port: 32 bits] [cert-subject]` |  |  |
| `dump-guest-memory` | `[-p] [-d] [-w] [-z] [-l] [-s] [-R] <filename: file> [begin: 64 bits] [length: 64 bits]` |  |  |
| `dump-skeys` | `<filename: file>` |  | s390x |
| `migration_mode` | `<mode: 32 bits>` |  | s390x |
| `snapshot_blkdev` | `[-n] <device> [snapshot-file] [format]` |  |  |
| `snapshot_blkdev_internal` | `<device> <name>` |  |  |
| `snapshot_delete_blkdev_internal` | `<device> <name> [id]` |  |  |
| `drive_mirror` | `[-n] [-f] <device> <target> [format]` |  |  |
| `drive_backup` | `[-n] [-f] [-c] <device> <target> [format]` |  |  |
| `drive_add` | `[-n] <pci_addr> <opts>` |  |  |
| `pcie_aer_inject_error` | `[-a] [-c] <id> <error_status> [header0: 32 bits] [header1: 32 bits] [header2: 32 bits] [header3: 32 bits] [prefix0: 32 bits] [prefix1: 32 bits] [prefix2: 32 bits] [prefix3: 32 bits]` |  |  |
| `netdev_add` | `<netdev: key=value,...>` | yes |  |
| `netdev_del` | `<id>` | yes |  |
| `object_add` | `<object>` | yes |  |
| `object_del` | `<id>` | yes |  |
| `hostfwd_add` | `<arg1> [arg2]` |  |  |
| `hostfwd_remove` | `<arg1> [arg2]` |  |  |
| `balloon` | `<value: MiB>` |  |  |
| `set_link` | `<name> <up: on or off>` |  |  |
| `watchdog_action` | `<action>` |  |  |
| `nbd_server_start` | `[-a] [-w] <uri>` | yes |  |
| `nbd_server_add` | `[-w] <device> [name]` | yes |  |
| `nbd_server_remove` | `[-f] <name>` | yes |  |
| `nbd_server_stop` |  | yes |  |
| `mce` | `[-b] <cpu_index: 32 bits> <bank: 32 bits> <status: 64 bits> <mcg_status: 64 bits> <addr: 64 bits> <misc: 64 bits>` |  | x86 |
| `getfd` | `<fdname>` | yes |  |
| `closefd` | `<fdname>` | yes |  |
| `block_set_io_throttle` | `<device> <bps: 64 bits> <bps_rd: 64 bits> <bps_wr: 64 bits> <iops: 64 bits> <iops_rd: 64 bits> <iops_wr: 64 bits>` | yes |  |
| `set_password` | `<protocol> <password> [-d display] [connected]` |  |  |
| `expire_password` | `<protocol> <time> [-d display]` |  |  |
| `chardev-add` | `<args>` |  |  |
| `chardev-change` | `<id> <args>` |  |  |
| `chardev-remove` | `<id>` |  |  |
| `chardev-send-break` | `<id>` |  |  |
| `qemu-io` | `[-d] <device> <command>` |  |  |
| `qom-list` | `[path]` | yes |  |
| `qom-get` | `<path> <property>` | yes |  |
| `qom-set` | `[-j] <path> <property> <value>` | yes |  |
| `replay_break` | `<icount: 64 bits>` |  |  |
| `replay_delete_break` |  |  |  |
| `replay_seek` | `<icount: 64 bits>` |  |  |
| `calc_dirty_rate` | `[-r] [-b] <second: 64 bits> [sample_pages_per_GB: 64 bits]` |  |  |
| `set_vcpu_dirty_limit` | `<dirty_rate: 64 bits> [cpu_index: 64 bits]` |  |  |
| `cancel_vcpu_dirty_limit` | `[cpu_index: 64 bits]` |  |  |
| `info` | `[item]` | yes |  |
| `dumpdtb` | `<filename: file>` |  |  |
| `xen-event-inject` | `<port: 32 bits>` |  | x86 with Xen |
| `xen-event-list` |  |  | x86 with Xen |

## `info`

| Item | Takes | Before | Only |
|---|---|---|---|
| `version` |  | yes |  |
| `network` |  |  |  |
| `chardev` |  | yes |  |
| `block` | `[-n] [-v] [device]` |  |  |
| `blockstats` |  |  |  |
| `block-jobs` |  |  |  |
| `registers` | `[-a] [vcpu: 32 bits]` |  |  |
| `lapic` | `[apic-id: 32 bits]` |  | x86 |
| `cpus` |  |  |  |
| `history` |  | yes |  |
| `irq` |  |  |  |
| `pic` |  |  |  |
| `pci` |  |  |  |
| `tlb` |  |  | x86, SuperH, SPARC, PowerPC, Xtensa, m68k |
| `mem` |  |  | x86, RISC-V |
| `mtree` | `[-f] [-d] [-o] [-D]` |  |  |
| `jit` |  |  | with the translator |
| `opcount` |  |  | with the translator |
| `sync-profile` | `[-m] [-n] [max: 32 bits]` |  |  |
| `kvm` |  |  |  |
| `numa` |  |  |  |
| `usb` |  |  |  |
| `usbhost` |  |  |  |
| `capture` |  |  |  |
| `snapshots` |  |  |  |
| `status` |  | yes |  |
| `mice` |  |  |  |
| `vnc` |  |  |  |
| `spice` |  |  |  |
| `name` |  | yes |  |
| `uuid` |  | yes |  |
| `usernet` |  |  |  |
| `migrate` |  |  |  |
| `migrate_capabilities` |  |  |  |
| `migrate_parameters` |  |  |  |
| `balloon` |  |  |  |
| `qtree` | `[-b]` |  |  |
| `qdm` |  |  |  |
| `qom-tree` | `[path]` | yes |  |
| `roms` |  |  |  |
| `trace-events` | `[name] [vcpu: 32 bits]` |  |  |
| `tpm` |  |  |  |
| `memdev` |  | yes |  |
| `memory-devices` |  |  |  |
| `iothreads` |  | yes |  |
| `rocker` | `<name>` |  |  |
| `rocker-ports` | `<name>` |  |  |
| `rocker-of-dpa-flows` | `<name> [tbl_id: 32 bits]` |  |  |
| `rocker-of-dpa-groups` | `<name> [type: 32 bits]` |  |  |
| `skeys` | `<addr: 64 bits>` |  | s390x |
| `cmma` | `<addr: 64 bits> [count: 64 bits]` |  | s390x |
| `dump` |  |  |  |
| `ramblock` |  |  |  |
| `hotpluggable-cpus` |  | yes |  |
| `vm-generation-id` |  |  |  |
| `memory_size_summary` |  |  |  |
| `sev` |  |  | x86 |
| `replay` |  |  |  |
| `dirty_rate` |  |  |  |
| `vcpu_dirty_limit` |  |  |  |
| `sgx` |  |  | x86 |
| `via` |  |  | with a VIA |
| `stats` | `<target> [names] [provider]` |  |  |
| `virtio` |  | yes |  |
| `virtio-status` | `<path>` | yes |  |
| `virtio-queue-status` | `<path> <queue: 32 bits>` | yes |  |
| `virtio-vhost-queue-status` | `<path> <queue: 32 bits>` | yes |  |
| `virtio-queue-element` | `<path> <queue: 32 bits> [index: 32 bits]` | yes |  |
| `cryptodev` |  | yes |  |

Some of them depend on what was built in: `usernet`, `hostfwd_add` and `hostfwd_remove` on the user network, `spice` on Spice, `vnc` on VNC, `screendump` on pictures.

## Proposed, better than theirs

The orders in one table of data, from which come the help, the reading of the arguments and the completion, and each of them made with that of QMP where there is one: so there is one behaviour, and what is new in QMP is had here at once. An order for people that only copies one of QMP costs a line of the table.

Nothing of this page was run.

Described from: 2026-12-30, QEMU 10.0.16. Opened: `hmp-commands.hx`, `hmp-commands-info.hx`, parts of `monitor/{hmp,qmp-cmds}.c`, `net/{net,stream,dgram,socket,slirp}.c`, `hw/core/machine-hmp-cmds.c`; `tests/qtest/test-hmp.c` and parts of `{numa,drive_del,cdrom}-test.c` and `netdev-socket.c`.
