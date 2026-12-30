# The tests of QEMU

Written by `packaging/engine/inventory.py`: do not change it by hand.

**Ours passes 0 of 19,237.** That is the only total. It is of QEMU 10.0.16, with everything that it can emulate and in the thorough mode of its tests.

| Kind | All | Ours passes | Run as they are |
|---|---:|---:|---:|
| Devices and machines, by its own protocol (`qtest`) | 7,659 | 0 | yes |
| Of its functions, from inside (`unit`) | 1,883 | 0 | no: one of ours beside each |
| The language of its schemas (`qapi-schema`) | 208 | 0 | no: one of ours beside each |
| Its reader of instructions (`decodetree`) | 44 | 0 | no: one of ours beside each |
| Floating point (`softfloat`) | 18 | 0 | no: one of ours beside each |
| Whole systems started (`functional`) | 408 | 0 | yes |
| Instructions and programs (`tcg`) | 6,166 | 0 | yes |
| Disks (`iotests`) | 2,851 | 0 | yes |

How each one is counted:

- `qtest` and `unit`: each case that its programs say that they have in their thorough mode, once for each architecture.
- `functional`: each function of a file whose name begins with `test`, once for each architecture. One that a class takes from another is not seen.
- `tcg`: each program that would be built if there were a compiler for each architecture. Those of QEMU build fewer in most computers.
- `iotests`: each file, with each format and each protocol that it accepts by its own declaration. The cache, the way of reading and the options of an image
  do not multiply. QEMU registers with `meson` the same files for five of its formats, also those that they do not accept: those are not counted again.

Two that QEMU itself does not always pass, and it is not its fault: `bios-tables-test` of `i386` and `x86_64`, in the cases with 54 processors or more. In some
runners of GitHub (Intel Xeon 6975P-C, themselves machines) KVM refuses now and then the first entry of a processor that is well, with the error 7 of Intel.
`packaging/engine/manycpus.c` gets the same refusal there without any engine: 4 machines of 4,240, all with 200 processors and the interrupts in the kernel. QEMU
gets it far more often: about half of its machines with 130 processors, whatever its options. In three other runners (AMD EPYC, Intel Xeon 8573C) QEMU did not
get it in any of 300, and in an AMD EPYC those tests passed 48 of 48 times. What is wrong below, the kernel or what is under it, was not found. So that failure
counts only if it is repeated in a computer of another kind. Without KVM those cases do not exist.

## By parts

The parts are those of [the design](../ENGINE.md#the-parts). A test is in the part after which it can pass whole, so one that goes over every device is late.

| Part | qtest | unit | schema | decode | float | func | tcg | disk | All | Ours passes |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| 1. The disk tools | 0 | 248 | 0 | 0 | 0 | 0 | 0 | 2,851 | 3,099 | 0 |
| 2. The ground | 156 | 980 | 208 | 0 | 0 | 4 | 0 | 0 | 1,348 | 0 |
| 3. A Linux that starts | 352 | 590 | 0 | 0 | 0 | 35 | 0 | 0 | 977 | 0 |
| 4. All that Oxhive gives to a machine | 548 | 0 | 0 | 0 | 0 | 15 | 0 | 0 | 563 | 0 |
| 5. Moves, sleep, copies | 22 | 29 | 0 | 0 | 0 | 6 | 0 | 0 | 57 | 0 |
| 6. Windows and what comes from others | 2 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 2 | 0 |
| 7. Translation | 0 | 0 | 0 | 44 | 18 | 0 | 2,061 | 0 | 2,123 | 0 |
| 8. ARM machines | 1,785 | 0 | 0 | 0 | 0 | 101 | 0 | 0 | 1,886 | 0 |
| 9. Old PCs and their devices | 729 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 729 | 0 |
| 10. The other architectures | 4,018 | 0 | 0 | 0 | 0 | 231 | 4,105 | 0 | 8,354 | 0 |
| 11. The rest of the tools | 47 | 36 | 0 | 0 | 0 | 16 | 0 | 0 | 99 | 0 |

## Each program

### 1. The disk tools

| Program | Kind | Architectures | Cases | Ours passes |
|---|---:|---:|---:|---:|
| `file` | disk |  | 867 | 0 |
| `fuse` | disk |  | 481 | 0 |
| `nbd` | disk |  | 382 | 0 |
| `nfs` | disk |  | 376 | 0 |
| `rbd` | disk |  | 379 | 0 |
| `ssh` | disk |  | 366 | 0 |
| `check-block-qdict` | unit |  | 10 | 0 |
| `test-aio` | unit |  | 27 | 0 |
| `test-aio-multithread` | unit |  | 6 | 0 |
| `test-bdrv-drain` | unit |  | 30 | 0 |
| `test-bdrv-graph-mod` | unit |  | 5 | 0 |
| `test-block-accounting` | unit |  | 1 | 0 |
| `test-block-backend` | unit |  | 2 | 0 |
| `test-block-iothread` | unit |  | 22 | 0 |
| `test-blockjob` | unit |  | 9 | 0 |
| `test-blockjob-txn` | unit |  | 7 | 0 |
| `test-bufferiszero` | unit |  | 1 | 0 |
| `test-coroutine` | unit |  | 13 | 0 |
| `test-crypto-block` | unit |  | 27 | 0 |
| `test-hbitmap` | unit |  | 40 | 0 |
| `test-image-locking` | unit |  | 2 | 0 |
| `test-iov` | unit |  | 6 | 0 |
| `test-nested-aio-poll` | unit |  | 1 | 0 |
| `test-replication` | unit |  | 13 | 0 |
| `test-thread-pool` | unit |  | 6 | 0 |
| `test-throttle` | unit |  | 17 | 0 |
| `test-timed-average` | unit |  | 1 | 0 |
| `test-write-threshold` | unit |  | 2 | 0 |

### 2. The ground

| Program | Kind | Architectures | Cases | Ours passes |
|---|---:|---:|---:|---:|
| `empty_cpu_model` | func | 2 | 2 | 0 |
| `version` | func | 2 | 2 | 0 |
| `machine-none-test` | qtest | 2 | 2 | 0 |
| `qmp-cmd-test` | qtest | 2 | 132 | 0 |
| `qmp-test` | qtest | 2 | 8 | 0 |
| `readconfig-test` | qtest | 2 | 14 | 0 |
| `QAPI firmware.json regression tests` | schema |  | 1 | 0 |
| `QAPI schema regression tests` | schema |  | 207 | 0 |
| `check-qdict` | unit |  | 16 | 0 |
| `check-qjson` | unit |  | 31 | 0 |
| `check-qlist` | unit |  | 4 | 0 |
| `check-qlit` | unit |  | 2 | 0 |
| `check-qnull` | unit |  | 2 | 0 |
| `check-qnum` | unit |  | 8 | 0 |
| `check-qobject` | unit |  | 7 | 0 |
| `check-qom-interface` | unit |  | 2 | 0 |
| `check-qom-proplist` | unit |  | 9 | 0 |
| `check-qstring` | unit |  | 4 | 0 |
| `rcutorture` | unit |  | 2 | 0 |
| `test-authz-list` | unit |  | 6 | 0 |
| `test-authz-listfile` | unit |  | 5 | 0 |
| `test-authz-simple` | unit |  | 1 | 0 |
| `test-base64` | unit |  | 4 | 0 |
| `test-bitcnt` | unit |  | 4 | 0 |
| `test-bitmap` | unit |  | 2 | 0 |
| `test-bitops` | unit |  | 6 | 0 |
| `test-char` | unit |  | 40 | 0 |
| `test-clone-visitor` | unit |  | 7 | 0 |
| `test-crypto-afsplit` | unit |  | 4 | 0 |
| `test-crypto-akcipher` | unit |  | 16 | 0 |
| `test-crypto-cipher` | unit |  | 17 | 0 |
| `test-crypto-der` | unit |  | 4 | 0 |
| `test-crypto-hash` | unit |  | 6 | 0 |
| `test-crypto-hmac` | unit |  | 4 | 0 |
| `test-crypto-ivgen` | unit |  | 9 | 0 |
| `test-crypto-pbkdf` | unit |  | 19 | 0 |
| `test-crypto-secret` | unit |  | 16 | 0 |
| `test-crypto-tlscredsx509` | unit |  | 39 | 0 |
| `test-crypto-tlssession` | unit |  | 18 | 0 |
| `test-cutils` | unit |  | 179 | 0 |
| `test-div128` | unit |  | 2 | 0 |
| `test-envlist` | unit |  | 5 | 0 |
| `test-error-report` | unit |  | 6 | 0 |
| `test-fifo` | unit |  | 10 | 0 |
| `test-forward-visitor` | unit |  | 7 | 0 |
| `test-int128` | unit |  | 11 | 0 |
| `test-interval-tree` | unit |  | 6 | 0 |
| `test-io-channel-buffer` | unit |  | 1 | 0 |
| `test-io-channel-command` | unit |  | 4 | 0 |
| `test-io-channel-file` | unit |  | 5 | 0 |
| `test-io-channel-null` | unit |  | 1 | 0 |
| `test-io-channel-socket` | unit |  | 7 | 0 |
| `test-io-channel-tls` | unit |  | 1 | 0 |
| `test-io-channel-websock` | unit |  | 7 | 0 |
| `test-io-task` | unit |  | 6 | 0 |
| `test-keyval` | unit |  | 13 | 0 |
| `test-logging` | unit |  | 4 | 0 |
| `test-mul64` | unit |  | 2 | 0 |
| `test-opts-visitor` | unit |  | 33 | 0 |
| `test-qapi-util` | unit |  | 2 | 0 |
| `test-qdev-global-props` | unit |  | 4 | 0 |
| `test-qdist` | unit |  | 8 | 0 |
| `test-qemu-opts` | unit |  | 19 | 0 |
| `test-qgraph` | unit |  | 23 | 0 |
| `test-qht` | unit |  | 2 | 0 |
| `test-qmp-cmds` | unit |  | 10 | 0 |
| `test-qmp-event` | unit |  | 6 | 0 |
| `test-qobject-input-visitor` | unit |  | 42 | 0 |
| `test-qobject-output-visitor` | unit |  | 16 | 0 |
| `test-qtree` | unit |  | 4 | 0 |
| `test-rcu-list` | unit |  | 3 | 0 |
| `test-rcu-simpleq` | unit |  | 3 | 0 |
| `test-rcu-slist` | unit |  | 3 | 0 |
| `test-rcu-tailq` | unit |  | 3 | 0 |
| `test-shift128` | unit |  | 2 | 0 |
| `test-string-input-visitor` | unit |  | 8 | 0 |
| `test-string-output-visitor` | unit |  | 14 | 0 |
| `test-util-filemonitor` | unit |  | 1 | 0 |
| `test-util-sockets` | unit |  | 9 | 0 |
| `test-uuid` | unit |  | 6 | 0 |
| `test-virtio-dmabuf` | unit |  | 5 | 0 |
| `test-visitor-serialization` | unit |  | 156 | 0 |
| `test-yank` | unit |  | 6 | 0 |
| `xml-preprocess` | unit |  | 1 | 0 |

### 3. A Linux that starts

| Program | Kind | Architectures | Cases | Ours passes |
|---|---:|---:|---:|---:|
| `acpi_bits` | func | 1 | 1 | 0 |
| `cpu_queries` | func | 1 | 1 | 0 |
| `i386_tuxrun` | func | 1 | 1 | 0 |
| `linux_initrd` | func | 1 | 2 | 0 |
| `mem_addr_space` | func | 1 | 15 | 0 |
| `pc_cpu_hotplug_props` | func | 1 | 1 | 0 |
| `virtio_version` | func | 1 | 2 | 0 |
| `x86_64_tuxrun` | func | 1 | 1 | 0 |
| `x86_cpu_model_versions` | func | 1 | 11 | 0 |
| `bios-tables-test` | qtest | 2 | 115 | 0 |
| `boot-order-test` | qtest | 2 | 2 | 0 |
| `device-plug-test` | qtest | 2 | 6 | 0 |
| `endianness-test` | qtest | 2 | 6 | 0 |
| `fw_cfg-test` | qtest | 2 | 24 | 0 |
| `i440fx-test` | qtest | 2 | 8 | 0 |
| `i82801b11-test` | qtest | 2 | 2 | 0 |
| `ioh3420-test` | qtest | 2 | 2 | 0 |
| `lpc-ich9-test` | qtest | 2 | 2 | 0 |
| `numa-test` | qtest | 2 | 15 | 0 |
| `pvpanic-pci-test` | qtest | 2 | 6 | 0 |
| `pvpanic-test` | qtest | 2 | 6 | 0 |
| `q35-test` | qtest | 2 | 14 | 0 |
| `rtc-test` | qtest | 2 | 30 | 0 |
| `tco-test` | qtest | 2 | 22 | 0 |
| `test-x86-cpuid-compat` | qtest | 2 | 84 | 0 |
| `vmcoreinfo-test` | qtest | 2 | 2 | 0 |
| `vmgenid-test` | qtest | 2 | 6 | 0 |
| `ptimer-test` | unit |  | 576 | 0 |
| `test-resv-mem` | unit |  | 3 | 0 |
| `test-smp-parse` | unit |  | 10 | 0 |
| `test-x86-topo` | unit |  | 1 | 0 |

### 4. All that Oxhive gives to a machine

| Program | Kind | Architectures | Cases | Ours passes |
|---|---:|---:|---:|---:|
| `info_usernet` | func | 2 | 2 | 0 |
| `netdev_ethtool` | func | 1 | 4 | 0 |
| `virtio_balloon` | func | 1 | 1 | 0 |
| `virtio_gpu` | func | 1 | 2 | 0 |
| `vnc` | func | 1 | 4 | 0 |
| `x86_64_hotplug_blk` | func | 1 | 1 | 0 |
| `x86_64_hotplug_cpu` | func | 1 | 1 | 0 |
| `ahci-test` | qtest | 2 | 166 | 0 |
| `cdrom-test` | qtest | 2 | 14 | 0 |
| `cpu-plug-test` | qtest | 2 | 122 | 0 |
| `display-vga-test` | qtest | 2 | 12 | 0 |
| `drive_del-test` | qtest | 2 | 24 | 0 |
| `fuzz-virtio-scsi-test` | qtest | 2 | 2 | 0 |
| `hd-geo-test` | qtest | 2 | 46 | 0 |
| `intel-hda-test` | qtest | 2 | 6 | 0 |
| `netdev-socket` | qtest | 2 | 18 | 0 |
| `pxe-test` | qtest | 2 | 16 | 0 |
| `test-filter-mirror` | qtest | 2 | 2 | 0 |
| `test-filter-redirector` | qtest | 2 | 4 | 0 |
| `test-netfilter` | qtest | 2 | 8 | 0 |
| `tpm-crb-swtpm-test` | qtest | 2 | 4 | 0 |
| `tpm-crb-test` | qtest | 2 | 2 | 0 |
| `tpm-tis-swtpm-test` | qtest | 2 | 4 | 0 |
| `tpm-tis-test` | qtest | 2 | 10 | 0 |
| `usb-hcd-ehci-test` | qtest | 2 | 12 | 0 |
| `usb-hcd-uhci-test` | qtest | 2 | 6 | 0 |
| `usb-hcd-xhci-test` | qtest | 2 | 16 | 0 |
| `virtio-balloon-test` | qtest | 2 | 4 | 0 |
| `virtio-net-failover` | qtest | 2 | 48 | 0 |
| `vnc-display-test` | qtest | 2 | 2 | 0 |

### 5. Moves, sleep, copies

| Program | Kind | Architectures | Cases | Ours passes |
|---|---:|---:|---:|---:|
| `migration` | func | 2 | 6 | 0 |
| `migration-test` | qtest | 2 | 22 | 0 |
| `test-vmstate` | unit |  | 23 | 0 |
| `test-xbzrle` | unit |  | 6 | 0 |

### 6. Windows and what comes from others

| Program | Kind | Architectures | Cases | Ours passes |
|---|---:|---:|---:|---:|
| `fuzz-e1000e-test` | qtest | 2 | 2 | 0 |

### 7. Translation

| Program | Kind | Architectures | Cases | Ours passes |
|---|---:|---:|---:|---:|
| `err_argset1` | decode |  | 1 | 0 |
| `err_argset2` | decode |  | 1 | 0 |
| `err_field1` | decode |  | 1 | 0 |
| `err_field10` | decode |  | 1 | 0 |
| `err_field2` | decode |  | 1 | 0 |
| `err_field3` | decode |  | 1 | 0 |
| `err_field4` | decode |  | 1 | 0 |
| `err_field5` | decode |  | 1 | 0 |
| `err_field6` | decode |  | 1 | 0 |
| `err_field7` | decode |  | 1 | 0 |
| `err_field8` | decode |  | 1 | 0 |
| `err_field9` | decode |  | 1 | 0 |
| `err_init1` | decode |  | 1 | 0 |
| `err_init2` | decode |  | 1 | 0 |
| `err_init3` | decode |  | 1 | 0 |
| `err_init4` | decode |  | 1 | 0 |
| `err_overlap1` | decode |  | 1 | 0 |
| `err_overlap2` | decode |  | 1 | 0 |
| `err_overlap3` | decode |  | 1 | 0 |
| `err_overlap4` | decode |  | 1 | 0 |
| `err_overlap5` | decode |  | 1 | 0 |
| `err_overlap6` | decode |  | 1 | 0 |
| `err_overlap7` | decode |  | 1 | 0 |
| `err_overlap8` | decode |  | 1 | 0 |
| `err_overlap9` | decode |  | 1 | 0 |
| `err_pattern_group_empty` | decode |  | 1 | 0 |
| `err_pattern_group_ident1` | decode |  | 1 | 0 |
| `err_pattern_group_ident2` | decode |  | 1 | 0 |
| `err_pattern_group_nest1` | decode |  | 1 | 0 |
| `err_pattern_group_nest2` | decode |  | 1 | 0 |
| `err_pattern_group_nest3` | decode |  | 1 | 0 |
| `err_pattern_group_overlap1` | decode |  | 1 | 0 |
| `err_width1` | decode |  | 1 | 0 |
| `err_width2` | decode |  | 1 | 0 |
| `err_width3` | decode |  | 1 | 0 |
| `err_width4` | decode |  | 1 | 0 |
| `succ_argset_type1` | decode |  | 1 | 0 |
| `succ_function` | decode |  | 1 | 0 |
| `succ_ident1` | decode |  | 1 | 0 |
| `succ_named_field` | decode |  | 1 | 0 |
| `succ_pattern_group_nest1` | decode |  | 1 | 0 |
| `succ_pattern_group_nest2` | decode |  | 1 | 0 |
| `succ_pattern_group_nest3` | decode |  | 1 | 0 |
| `succ_pattern_group_nest4` | decode |  | 1 | 0 |
| `fp-test-add` | float |  | 1 | 0 |
| `fp-test-div` | float |  | 1 | 0 |
| `fp-test-eq_signaling` | float |  | 1 | 0 |
| `fp-test-float-to-float` | float |  | 1 | 0 |
| `fp-test-float-to-int` | float |  | 1 | 0 |
| `fp-test-float-to-uint` | float |  | 1 | 0 |
| `fp-test-int-to-float` | float |  | 1 | 0 |
| `fp-test-le` | float |  | 1 | 0 |
| `fp-test-le_quiet` | float |  | 1 | 0 |
| `fp-test-log2` | float |  | 1 | 0 |
| `fp-test-lt_quiet` | float |  | 1 | 0 |
| `fp-test-mul` | float |  | 1 | 0 |
| `fp-test-mulAdd` | float |  | 1 | 0 |
| `fp-test-rem` | float |  | 1 | 0 |
| `fp-test-round-to-integer` | float |  | 1 | 0 |
| `fp-test-sqrt` | float |  | 1 | 0 |
| `fp-test-sub` | float |  | 1 | 0 |
| `fp-test-uint-to-float` | float |  | 1 | 0 |
| `aarch64-linux-user` | tcg |  | 239 | 0 |
| `aarch64-softmmu` | tcg |  | 38 | 0 |
| `aarch64_be-linux-user` | tcg |  | 1 | 0 |
| `arm-linux-user` | tcg |  | 238 | 0 |
| `arm-softmmu` | tcg |  | 31 | 0 |
| `armeb-linux-user` | tcg |  | 229 | 0 |
| `i386-linux-user` | tcg |  | 252 | 0 |
| `i386-softmmu` | tcg |  | 28 | 0 |
| `riscv64-linux-user` | tcg |  | 234 | 0 |
| `riscv64-softmmu` | tcg |  | 2 | 0 |
| `x86_64-linux-user` | tcg |  | 248 | 0 |
| `x86_64-softmmu` | tcg |  | 28 | 0 |
| `xtensa-linux-user` | tcg |  | 227 | 0 |
| `xtensa-softmmu` | tcg |  | 39 | 0 |
| `xtensaeb-linux-user` | tcg |  | 227 | 0 |

### 8. ARM machines

| Program | Kind | Architectures | Cases | Ours passes |
|---|---:|---:|---:|---:|
| `aarch64_aspeed` | func | 1 | 2 | 0 |
| `aarch64_raspi3` | func | 1 | 1 | 0 |
| `aarch64_raspi4` | func | 1 | 2 | 0 |
| `aarch64_replay` | func | 1 | 1 | 0 |
| `aarch64_reverse_debug` | func | 1 | 1 | 0 |
| `aarch64_rme_sbsaref` | func | 1 | 1 | 0 |
| `aarch64_rme_virt` | func | 1 | 1 | 0 |
| `aarch64_sbsaref` | func | 1 | 1 | 0 |
| `aarch64_sbsaref_alpine` | func | 1 | 5 | 0 |
| `aarch64_sbsaref_freebsd` | func | 1 | 5 | 0 |
| `aarch64_smmu` | func | 1 | 6 | 0 |
| `aarch64_tcg_plugins` | func | 1 | 2 | 0 |
| `aarch64_tuxrun` | func | 1 | 2 | 0 |
| `aarch64_virt` | func | 1 | 3 | 0 |
| `aarch64_virt_gpu` | func | 1 | 3 | 0 |
| `aarch64_xen` | func | 1 | 3 | 0 |
| `aarch64_xlnx_versal` | func | 1 | 1 | 0 |
| `arm_aspeed_ast1030` | func | 1 | 2 | 0 |
| `arm_aspeed_ast2500` | func | 1 | 2 | 0 |
| `arm_aspeed_ast2600` | func | 1 | 3 | 0 |
| `arm_aspeed_bletchley` | func | 1 | 1 | 0 |
| `arm_aspeed_palmetto` | func | 1 | 1 | 0 |
| `arm_aspeed_rainier` | func | 1 | 2 | 0 |
| `arm_aspeed_romulus` | func | 1 | 1 | 0 |
| `arm_aspeed_witherspoon` | func | 1 | 1 | 0 |
| `arm_bflt` | func | 1 | 1 | 0 |
| `arm_bpim2u` | func | 1 | 4 | 0 |
| `arm_canona1100` | func | 1 | 1 | 0 |
| `arm_collie` | func | 1 | 1 | 0 |
| `arm_cubieboard` | func | 1 | 3 | 0 |
| `arm_emcraft_sf2` | func | 1 | 1 | 0 |
| `arm_integratorcp` | func | 1 | 2 | 0 |
| `arm_microbit` | func | 1 | 1 | 0 |
| `arm_orangepi` | func | 1 | 5 | 0 |
| `arm_quanta_gsj` | func | 1 | 2 | 0 |
| `arm_raspi2` | func | 1 | 2 | 0 |
| `arm_replay` | func | 1 | 3 | 0 |
| `arm_smdkc210` | func | 1 | 1 | 0 |
| `arm_sx1` | func | 1 | 3 | 0 |
| `arm_tuxrun` | func | 1 | 3 | 0 |
| `arm_vexpress` | func | 1 | 1 | 0 |
| `arm_virt` | func | 1 | 1 | 0 |
| `empty_cpu_model` | func | 2 | 2 | 0 |
| `info_usernet` | func | 2 | 2 | 0 |
| `migration` | func | 2 | 6 | 0 |
| `multiprocess` | func | 1 | 1 | 0 |
| `version` | func | 2 | 2 | 0 |
| `arm-cpu-features` | qtest | 2 | 4 | 0 |
| `aspeed_fsi-test` | qtest | 1 | 4 | 0 |
| `aspeed_gpio-test` | qtest | 1 | 2 | 0 |
| `aspeed_hace-test` | qtest | 1 | 16 | 0 |
| `aspeed_smc-test` | qtest | 1 | 34 | 0 |
| `ast2700-gpio-test` | qtest | 1 | 2 | 0 |
| `ast2700-smc-test` | qtest | 1 | 8 | 0 |
| `bcm2835-dma-test` | qtest | 1 | 1 | 0 |
| `bcm2835-i2c-test` | qtest | 1 | 3 | 0 |
| `bcm2835-ic-test` | qtest | 1 | 2 | 0 |
| `bios-tables-test` | qtest | 1 | 8 | 0 |
| `boot-serial-test` | qtest | 2 | 4 | 0 |
| `cdrom-test` | qtest | 2 | 18 | 0 |
| `cmsdk-apb-dualtimer-test` | qtest | 1 | 2 | 0 |
| `cmsdk-apb-timer-test` | qtest | 1 | 1 | 0 |
| `cmsdk-apb-watchdog-test` | qtest | 1 | 7 | 0 |
| `device-introspect-test` | qtest | 2 | 342 | 0 |
| `dm163-test` | qtest | 1 | 3 | 0 |
| `fuzz-xlnx-dp-test` | qtest | 1 | 1 | 0 |
| `hexloader-test` | qtest | 1 | 1 | 0 |
| `machine-none-test` | qtest | 2 | 2 | 0 |
| `microbit-test` | qtest | 1 | 6 | 0 |
| `migration-test` | qtest | 1 | 9 | 0 |
| `netdev-socket` | qtest | 2 | 18 | 0 |
| `npcm7xx_adc-test` | qtest | 1 | 6 | 0 |
| `npcm7xx_emc-test` | qtest | 1 | 6 | 0 |
| `npcm7xx_gpio-test` | qtest | 1 | 18 | 0 |
| `npcm7xx_pwm-test` | qtest | 1 | 24 | 0 |
| `npcm7xx_rng-test` | qtest | 1 | 2 | 0 |
| `npcm7xx_sdhci-test` | qtest | 1 | 3 | 0 |
| `npcm7xx_smbus-test` | qtest | 1 | 40 | 0 |
| `npcm7xx_timer-test` | qtest | 1 | 180 | 0 |
| `npcm7xx_watchdog_timer-test` | qtest | 1 | 15 | 0 |
| `npcm_gmac-test` | qtest | 1 | 2 | 0 |
| `numa-test` | qtest | 1 | 5 | 0 |
| `pflash-cfi02-test` | qtest | 1 | 4 | 0 |
| `qmp-cmd-test` | qtest | 2 | 130 | 0 |
| `qmp-test` | qtest | 2 | 8 | 0 |
| `qom-test` | qtest | 2 | 220 | 0 |
| `qos-test` | qtest | 2 | 255 | 0 |
| `readconfig-test` | qtest | 2 | 4 | 0 |
| `sse-timer-test` | qtest | 1 | 3 | 0 |
| `stm32l4x5_exti-test` | qtest | 1 | 9 | 0 |
| `stm32l4x5_gpio-test` | qtest | 1 | 14 | 0 |
| `stm32l4x5_rcc-test` | qtest | 1 | 5 | 0 |
| `stm32l4x5_syscfg-test` | qtest | 1 | 10 | 0 |
| `stm32l4x5_usart-test` | qtest | 1 | 7 | 0 |
| `test-arm-mptimer` | qtest | 1 | 61 | 0 |
| `test-hmp` | qtest | 2 | 222 | 0 |
| `tpm-tis-device-swtpm-test` | qtest | 1 | 2 | 0 |
| `tpm-tis-device-test` | qtest | 1 | 5 | 0 |
| `tpm-tis-i2c-test` | qtest | 2 | 12 | 0 |
| `vnc-display-test` | qtest | 2 | 2 | 0 |
| `xlnx-can-test` | qtest | 1 | 5 | 0 |
| `xlnx-canfd-test` | qtest | 1 | 3 | 0 |
| `xlnx-versal-trng-test` | qtest | 1 | 5 | 0 |

### 9. Old PCs and their devices

| Program | Kind | Architectures | Cases | Ours passes |
|---|---:|---:|---:|---:|
| `am53c974-test` | qtest | 1 | 11 | 0 |
| `device-introspect-test` | qtest | 2 | 34 | 0 |
| `erst-test` | qtest | 2 | 2 | 0 |
| `fdc-test` | qtest | 2 | 30 | 0 |
| `fuzz-lsi53c895a-test` | qtest | 2 | 6 | 0 |
| `fuzz-megasas-test` | qtest | 2 | 4 | 0 |
| `fuzz-sb16-test` | qtest | 2 | 6 | 0 |
| `fuzz-sdcard-test` | qtest | 2 | 6 | 0 |
| `ide-test` | qtest | 2 | 38 | 0 |
| `ipmi-bt-test` | qtest | 2 | 8 | 0 |
| `ipmi-kcs-test` | qtest | 2 | 10 | 0 |
| `qom-test` | qtest | 2 | 130 | 0 |
| `qos-test` | qtest | 2 | 300 | 0 |
| `rtl8139-test` | qtest | 2 | 4 | 0 |
| `test-hmp` | qtest | 2 | 132 | 0 |
| `wdt_ib700-test` | qtest | 2 | 8 | 0 |

### 10. The other architectures

| Program | Kind | Architectures | Cases | Ours passes |
|---|---:|---:|---:|---:|
| `alpha_clipper` | func | 1 | 1 | 0 |
| `alpha_replay` | func | 1 | 1 | 0 |
| `avr_mega2560` | func | 1 | 1 | 0 |
| `empty_cpu_model` | func | 25 | 25 | 0 |
| `hppa_seabios` | func | 1 | 2 | 0 |
| `info_usernet` | func | 25 | 25 | 0 |
| `loongarch64_virt` | func | 1 | 1 | 0 |
| `m68k_mcf5208evb` | func | 1 | 1 | 0 |
| `m68k_nextcube` | func | 1 | 2 | 0 |
| `m68k_q800` | func | 1 | 1 | 0 |
| `m68k_replay` | func | 1 | 2 | 0 |
| `m68k_tuxrun` | func | 1 | 1 | 0 |
| `microblaze_replay` | func | 1 | 1 | 0 |
| `microblaze_s3adsp1800` | func | 1 | 1 | 0 |
| `microblazeel_s3adsp1800` | func | 1 | 1 | 0 |
| `migration` | func | 7 | 21 | 0 |
| `mips64_malta` | func | 1 | 1 | 0 |
| `mips64_tuxrun` | func | 1 | 1 | 0 |
| `mips64el_fuloong2e` | func | 1 | 2 | 0 |
| `mips64el_loongson3v` | func | 1 | 1 | 0 |
| `mips64el_malta` | func | 1 | 6 | 0 |
| `mips64el_replay` | func | 1 | 2 | 0 |
| `mips64el_tuxrun` | func | 1 | 1 | 0 |
| `mips_malta` | func | 1 | 3 | 0 |
| `mips_replay` | func | 1 | 2 | 0 |
| `mips_tuxrun` | func | 1 | 1 | 0 |
| `mipsel_malta` | func | 1 | 5 | 0 |
| `mipsel_replay` | func | 1 | 3 | 0 |
| `mipsel_tuxrun` | func | 1 | 1 | 0 |
| `or1k_replay` | func | 1 | 1 | 0 |
| `or1k_sim` | func | 1 | 1 | 0 |
| `ppc64_e500` | func | 1 | 1 | 0 |
| `ppc64_hv` | func | 1 | 3 | 0 |
| `ppc64_mac99` | func | 1 | 1 | 0 |
| `ppc64_powernv` | func | 1 | 8 | 0 |
| `ppc64_pseries` | func | 1 | 6 | 0 |
| `ppc64_replay` | func | 1 | 3 | 0 |
| `ppc64_reverse_debug` | func | 1 | 2 | 0 |
| `ppc64_tuxrun` | func | 1 | 2 | 0 |
| `ppc_40p` | func | 1 | 4 | 0 |
| `ppc_74xx` | func | 1 | 12 | 0 |
| `ppc_amiga` | func | 1 | 1 | 0 |
| `ppc_bamboo` | func | 1 | 1 | 0 |
| `ppc_mac` | func | 1 | 2 | 0 |
| `ppc_mpc8544ds` | func | 1 | 1 | 0 |
| `ppc_replay` | func | 1 | 2 | 0 |
| `ppc_sam460ex` | func | 1 | 1 | 0 |
| `ppc_tuxrun` | func | 1 | 1 | 0 |
| `ppc_virtex_ml507` | func | 1 | 1 | 0 |
| `riscv32_tuxrun` | func | 1 | 2 | 0 |
| `riscv64_tuxrun` | func | 1 | 3 | 0 |
| `riscv_opensbi` | func | 2 | 6 | 0 |
| `rx_gdbsim` | func | 1 | 2 | 0 |
| `s390x_ccw_virtio` | func | 1 | 2 | 0 |
| `s390x_replay` | func | 1 | 1 | 0 |
| `s390x_topology` | func | 1 | 10 | 0 |
| `s390x_tuxrun` | func | 1 | 1 | 0 |
| `sh4_r2d` | func | 1 | 1 | 0 |
| `sh4_tuxrun` | func | 1 | 1 | 0 |
| `sh4eb_r2d` | func | 1 | 1 | 0 |
| `sparc64_sun4u` | func | 1 | 1 | 0 |
| `sparc64_tuxrun` | func | 1 | 1 | 0 |
| `sparc_replay` | func | 1 | 1 | 0 |
| `sparc_sun4m` | func | 1 | 1 | 0 |
| `version` | func | 25 | 25 | 0 |
| `xtensa_lx60` | func | 1 | 1 | 0 |
| `xtensa_replay` | func | 1 | 1 | 0 |
| `bios-tables-test` | qtest | 1 | 2 | 0 |
| `boot-order-test` | qtest | 2 | 4 | 0 |
| `boot-serial-test` | qtest | 11 | 25 | 0 |
| `cdrom-test` | qtest | 25 | 48 | 0 |
| `cpu-plug-test` | qtest | 2 | 46 | 0 |
| `device-introspect-test` | qtest | 25 | 403 | 0 |
| `device-plug-test` | qtest | 2 | 8 | 0 |
| `display-vga-test` | qtest | 7 | 38 | 0 |
| `drive_del-test` | qtest | 2 | 16 | 0 |
| `endianness-test` | qtest | 9 | 42 | 0 |
| `ivshmem-test` | qtest | 1 | 5 | 0 |
| `m48t59-test` | qtest | 1 | 2 | 0 |
| `machine-none-test` | qtest | 25 | 25 | 0 |
| `migration-test` | qtest | 2 | 18 | 0 |
| `netdev-socket` | qtest | 25 | 225 | 0 |
| `numa-test` | qtest | 2 | 10 | 0 |
| `pnv-host-i2c-test` | qtest | 1 | 4 | 0 |
| `pnv-spi-seeprom-test` | qtest | 1 | 1 | 0 |
| `pnv-xive2-test` | qtest | 1 | 1 | 0 |
| `pnv-xscom-test` | qtest | 1 | 8 | 0 |
| `prom-env-test` | qtest | 4 | 9 | 0 |
| `pxe-test` | qtest | 1 | 6 | 0 |
| `qmp-cmd-test` | qtest | 25 | 1,625 | 0 |
| `qmp-test` | qtest | 25 | 100 | 0 |
| `qom-test` | qtest | 25 | 195 | 0 |
| `qos-test` | qtest | 4 | 720 | 0 |
| `readconfig-test` | qtest | 25 | 50 | 0 |
| `riscv-csr-test` | qtest | 1 | 2 | 0 |
| `rtas-test` | qtest | 1 | 2 | 0 |
| `sifive-e-aon-watchdog-test` | qtest | 1 | 10 | 0 |
| `test-filter-mirror` | qtest | 15 | 15 | 0 |
| `test-filter-redirector` | qtest | 15 | 30 | 0 |
| `test-hmp` | qtest | 25 | 220 | 0 |
| `test-netfilter` | qtest | 15 | 60 | 0 |
| `usb-hcd-uhci-test` | qtest | 1 | 3 | 0 |
| `usb-hcd-xhci-test` | qtest | 1 | 8 | 0 |
| `virtio-ccw-test` | qtest | 1 | 7 | 0 |
| `vnc-display-test` | qtest | 25 | 25 | 0 |
| `alpha-linux-user` | tcg |  | 232 | 0 |
| `alpha-softmmu` | tcg |  | 24 | 0 |
| `hexagon-linux-user` | tcg |  | 269 | 0 |
| `hppa-linux-user` | tcg |  | 228 | 0 |
| `loongarch64-linux-user` | tcg |  | 222 | 0 |
| `loongarch64-softmmu` | tcg |  | 24 | 0 |
| `m68k-linux-user` | tcg |  | 229 | 0 |
| `microblaze-linux-user` | tcg |  | 227 | 0 |
| `mips-linux-user` | tcg |  | 228 | 0 |
| `mips64-linux-user` | tcg |  | 227 | 0 |
| `mips64el-linux-user` | tcg |  | 227 | 0 |
| `mipsel-linux-user` | tcg |  | 227 | 0 |
| `ppc-linux-user` | tcg |  | 227 | 0 |
| `ppc64-linux-user` | tcg |  | 232 | 0 |
| `ppc64le-linux-user` | tcg |  | 232 | 0 |
| `s390x-linux-user` | tcg |  | 288 | 0 |
| `s390x-softmmu` | tcg |  | 56 | 0 |
| `sh4-linux-user` | tcg |  | 231 | 0 |
| `sparc-linux-user` | tcg |  | 227 | 0 |
| `sparc64-linux-user` | tcg |  | 227 | 0 |
| `tricore-softmmu` | tcg |  | 21 | 0 |

### 11. The rest of the tools

| Program | Kind | Architectures | Cases | Ours passes |
|---|---:|---:|---:|---:|
| `i386_replay` | func | 1 | 1 | 0 |
| `intel_iommu` | func | 1 | 4 | 0 |
| `multiprocess` | func | 1 | 1 | 0 |
| `x86_64_kvm_xen` | func | 1 | 7 | 0 |
| `x86_64_replay` | func | 1 | 2 | 0 |
| `x86_64_reverse_debug` | func | 1 | 1 | 0 |
| `amd-iommu-test` | qtest | 2 | 2 | 0 |
| `cxl-test` | qtest | 2 | 24 | 0 |
| `dbus-display-test` | qtest | 2 | 8 | 0 |
| `intel-iommu-test` | qtest | 2 | 2 | 0 |
| `ivshmem-test` | qtest | 2 | 11 | 0 |
| `qga-ssh-test` | unit |  | 1 | 0 |
| `test-qga` | unit |  | 28 | 0 |
| `test-xs-node` | unit |  | 7 | 0 |

## Without cases

These said none when they were asked, so they are not in the total:

- `qtest-alpha/qos-test: 1..0`
- `qtest-avr/qos-test: 1..0`
- `qtest-hppa/qos-test: 1..0`
- `qtest-m68k/qos-test: 1..0`
- `qtest-microblaze/qos-test: 1..0`
- `qtest-microblazeel/qos-test: 1..0`
- `qtest-mips/qos-test: 1..0`
- `qtest-mips64/qos-test: 1..0`
- `qtest-mips64el/qos-test: 1..0`
- `qtest-mipsel/qos-test: 1..0`
- `qtest-or1k/qos-test: 1..0`
- `qtest-ppc/qos-test: 1..0`
- `qtest-rx/qos-test: 1..0`
- `qtest-s390x/qos-test: 1..0`
- `qtest-sh4/qos-test: 1..0`
- `qtest-sh4eb/qos-test: 1..0`
- `qtest-sparc/qos-test: 1..0`
- `qtest-sparc64/qos-test: 1..0`
- `qtest-tricore/qos-test: 1..0`
- `qtest-xtensa/qos-test: 1..0`
- `qtest-xtensaeb/qos-test: 1..0`
- `qtest-x86_64/am53c974-test: 1..0`
- `test-seccomp: 1..0`
