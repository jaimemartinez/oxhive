# s390x: what the tests touch before any instruction

210 cases of qtest are of `qemu-system-s390x`; some 145 are those that every architecture has. Of the other 65, only 7 run instructions (`boot-serial` and six of `cdrom-test`): **the others can pass without a translator**. This page has what they need. The machine that starts Linux, with its orders of channel, its console and its firmware, needs another page.

Public document: "z/Architecture Principles of Operation" (IBM SA22-7832), chapters 13 to 17, for the channels.

## The machine

- `s390-ccw-virtio`, the default one, is the newest of its versions, `s390-ccw-virtio-10.0`. The others are 2.9 to 9.2.
- Memory from 0, in multiples of 1 MiB: if not, `ram size must be multiples of 1 MiB` and 1. What can be plugged begins at the end of it, rounded up to 1 GiB.
- Processor `qemu`, and at most 248. One thread for each core: more is `S390 does not support more than 1 threads.` and 1. The old versions of the machine take more. Its topology has drawers and books above sockets: `-smp cpus=,drawers=,books=,sockets=,cores=`. They are filled in order: first the cores of a socket, then the sockets of a book, and so on.
- `query-hotpluggable-cpus` gives for each one the type (`qemu-s390x-cpu`), 1, and `core-id`, `socket-id`, `book-id` and `drawer-id`. They are plugged with `device_add qemu-s390x-cpu,core-id=N`; the first ones, up to `cpus`, are there. **They are not unplugged**: `CPU hot unplug not supported on this machine`.
- `cpu-plug-test` does it in each version, with 1 of 3.
- No CD, floppy nor parallel port by default. A disk given with `-drive` and no more is virtio by channel, and a network card `virtio-net-ccw`.
- The first `-serial` is the console `sclpconsole`, and the second one `sclplmconsole`. No other serial port.
- Options of its own: `aes-key-wrap`, `dea-key-wrap`, and `loadparm`, of up to 8 letters, digits, dots and spaces, that are made capital.
- There is always a bridge of PCI, `s390-pcihost`, and a bus of channels, `virtual-css`. The firmware is `s390-ccw.img`.

## The devices by channel

- A device has a number `CC.S.DDDD` in hexadecimal: which system of channels (`fe` for what is virtual), which set (0 to 3), and its number. The option is `devno`; `dev_id` and `subch_id` are only to be read, and say what it got.
- Without `devno`, it takes the first subchannel that is free in `fe`, from set 0, and as its number that of the subchannel, or the next one that is free. So the devices of a machine, in the order in which they are made, are `fe.0.0000`, `fe.0.0001`...
- With one that is taken: `Device fe.0.0001 already exists`. With more sets than there are: `Invalid cssid or ssid: cssid fe, ssid 4`. When it is written in another way, it is the common error of a value that is not valid.
- `virtio-serial-ccw`, `virtio-rng-ccw`, `virtio-scsi-ccw`, `virtio-balloon-ccw`, `virtio-blk-ccw`, `virtio-net-ccw`...: for each device of virtio, one with the ending `-ccw`, with the options of the device itself, and `devno`, `ioeventfd` and `max_revision`; the disk and the network card have `loadparm` too. The buses that they have are called in the same way (`vser0.0`).
- `virtserialport` in a `virtio-serial-ccw`, and `scsi-hd` in a `virtio-scsi-ccw`, are plugged and unplugged at once.
- **`device_del` of a device by channel does not wait for the guest**: it goes at once, and `DEVICE_DELETED` comes with no reset. Those of PCI do wait, and a reset finishes them.

## What to do first

The machine as an object with these properties and processors, the bus of channels with the numbers, and virtio on it with no order of channel yet. That is enough for `cpu-plug-test`, `virtio-ccw-test`, `device-plug-test` and `drive_del-test`, and gives the machine that the common tests start in this architecture.

Nothing of this page was run.

Described from: 2026-12-30, QEMU 10.0.16. Opened: parts of `hw/s390x/{s390-virtio-ccw,css,ccw-device,virtio-ccw,css-bridge}.c`, `hw/core/qdev-properties-system.c`; `tests/qtest/{virtio-ccw,cpu-plug,device-plug}-test.c`.
