# Who read what

The engine of the machines (`crates/oxhive-engine`, see [ENGINE.md](../ENGINE.md)) is Apache-2.0 and is made without the parts of QEMU that are
GPL or LGPL. This page says how that is kept, and who opened which files. It is written as the work goes, not afterwards.

## The rules

- [TAKE.tsv](TAKE.tsv) has the files of QEMU 10.0.16 that are free by their own header (MIT, BSD, ISC, CC0). They may be taken over to Rust with
  their notices. [LOOKED.tsv](LOOKED.tsv) has a few more that were in doubt and are used too. **The describer looked at them, not a person**: whoever
  reviews the licences before anything is published begins there. If one comes to be in doubt it is GPL again, its part goes by two hands, and its writer is told at once.
  [ASK.tsv](ASK.tsv) has those still in doubt, which count as GPL, and [REST.txt](REST.txt) everything
  else, which is GPL, LGPL, or says nothing, and then it is GPL-2.0-or-later as the LICENSE of QEMU says. `packaging/engine/licences.py` writes the four.
- What is in the last two is written with two hands. **One describes**: it may open them, and writes a page here, in [this form](README.md), with what they do seen from
  outside: registers, states, orders, answers, limits. No code, no names of its inside, nor how it is divided. **The other writes** the Rust from that page, the
  public documents of the hardware and what the tests answer, and does not open them.
- Who describes writes no Rust of the engine, not even for a part that it did not describe.
- Who writes gets a folder with only the files of TAKE.tsv and LOOKED.tsv (`licences.py clean`), the descriptions, the public documents and the answers of the tests. No other
  source of QEMU, and no network.
- Each module says at its beginning where it comes from. `licences.py check` refuses one that does not, or that names a file that is not in TAKE.tsv.
- The tests of QEMU are GPL. They stay outside this repository and are run as they are.

## What this does not assure

Both hands are language models. QEMU is public, and its source was probably in what they were trained on. "Has never opened those files" can be made
true of a session and of what it was given; it cannot be made true of the training. So:

- Each module is compared by machine with the source of QEMU, by `packaging/engine/alike.py`: words, strange numbers, and the shape of the functions. What it
  finds is looked at by who described that part, not by who wrote it.
- Whether this is enough is a question for a lawyer. Nobody has answered it yet, and nothing here says that somebody has.

## Who opened what

Everything of release 10.0.16 unless it says another thing.

### The describer and designer

It has written no Rust of the engine.

| When | Files | What for |
|---|---|---|
| 2026-12-29 | `LICENSE` (its first 40 lines), `VERSION`, `rust/Cargo.toml`, `rust/hw/char/pl011/Cargo.toml` | Licences, and how far the Rust of QEMU goes. Before the rule of the two hands |
| 2026-12-29 | The headers of `hw/i386/pc_q35.c`, `hw/isa/lpc_ich9.c`, `hw/pci-host/q35.c`, `hw/ide/core.c`, `system/vl.c`, `tcg/tcg.c`, all MIT, with the few lines that follow them | To decide what was in doubt |
| 2026-12-29 | `tests/meson.build`, `tests/Makefile.include`, `tests/tcg/Makefile.target`, `tests/qemu-iotests/meson.build`, parts of `tests/qtest/meson.build`, `tests/functional/meson.build` and `tests/unit/meson.build`, some lines of `configure` | How the tests are registered, for the inventory |
| 2026-12-29 | `system/qtest.c`, parts of `tests/qtest/libqtest.c` | [qtest.md](qtest.md) |
| 2026-12-29 | `qobject/json-{lexer,streamer,parser,writer}.c`, `qapi/{qmp-dispatch,qmp-registry,qobject-input-visitor,qapi-visit-core,qapi-util}.c`, `qapi/{introspect,compat,error}.json`, `util/{unicode,id}.c`, `docs/interop/qmp-spec.rst`, `tests/qtest/{qmp-test,qmp-cmd-test}.c`; the texts of error of `qom/*.c`, `system/qdev-monitor.c`, `monitor/{qmp-cmds,qemu-config-qmp}.c` | [qmp.md](qmp.md) |
| 2026-12-29 | `util/{keyval,cutils,error-report,qemu-config}.c`, `hw/core/{machine-smp,bus}.c`, `tests/qtest/readconfig-test.c`; parts of `hw/core/{machine,qdev,qdev-hotplug,qdev-properties,qdev-properties-system}.c`, `system/{qdev-monitor,vl}.c`; the names of the options of `qemu-options.hx` | [command-line.md](command-line.md) |
| 2026-12-29 | `target/i386/cpu.c` but for its tables of models and caches; parts of `target/i386/host-cpu.c`, `target/i386/cpu-system.c`, `target/i386/kvm/kvm-cpu.c` | [cpu-models.md](cpu-models.md) |
| 2026-12-29 | `hw/intc/{ioapic,ioapic_common,apic,apic_common}.c`, `hw/i386/kvm/{apic,i8259,ioapic}.c`, `target/i386/cpu-apic.c`, parts of `hw/i386/{x86-common,x86,pc}.c` | [interrupts.md](interrupts.md) |
| 2026-12-29 | `hw/timer/hpet.c`, `include/hw/timer/hpet.h`, parts of `hw/i386/{pc,acpi-build}.c` | [hpet.md](hpet.md) |
| 2026-12-29 | Parts of `accel/kvm/kvm-all.c`, `target/i386/kvm/kvm.c` and `target/i386/kvm/hyperv.c`; `hw/i386/kvm/clock.c` | [kvm.md](kvm.md) |
| 2026-12-29 | Parts of `system/{memory,physmem,ioport}.c`, `hw/pci/pci_host.c`; `tests/qtest/boot-serial-test.c`, parts of `tests/qtest/libqtest.c` and `tests/qtest/migration/framework.c` | [memory.md](memory.md) |
| 2026-12-29 | `qom/qom-qmp-cmds.c`, `system/qdev-monitor.c`, `hw/core/qdev-properties-system.c`, `tests/qtest/{device-introspect,qom,device-plug}-test.c`; parts of `qom/{object,object_interfaces}.c`, `hw/core/qdev.c`, `hw/pci/pcie.c`, `hw/acpi/pcihp.c` | [objects.md](objects.md) |
| 2026-12-29 | `hw/i386/fw_cfg.c`, `hw/i2c/{pm_smbus,smbus_ich9}.c`, `include/hw/pci-host/{q35,i440fx}.h`, `include/hw/southbridge/ich9.h`, `tests/qtest/q35-test.c`; parts of `hw/core/machine.c`, `include/hw/pci/pci_ids.h`, `hw/ide/ich.c`, `hw/acpi/piix4.c`, `tests/qtest/{i440fx,boot-order,lpc-ich9,fw_cfg}-test.c` | [pc-machines.md](pc-machines.md) |
| 2026-12-29 | Parts of `tests/qemu-iotests/{testenv.py,common.rc,iotests.py,check}`, and of the tests 226, 251, 308 and `file-io-error` | How many tests of disks there are |
| 2026-12-30 | `hw/vfio/{pci,common,helpers,container}.c`; not yet `pci-quirks.c`, `igd.c`, `display.c`, `migration*.c`, `iommufd.c` | [vfio-pci.md](vfio-pci.md) |
| 2026-12-30 | Pieces of `hw/timer/hpet.c`, `hw/pci-host/q35.c`, `hw/i2c/smbus_ich9.c`, `hw/acpi/pcihp.c`, `system/{vl,qdev-monitor}.c`, `qapi/{opts,qobject-input}-visitor.c`, `util/qemu-option.c`, `target/i386/cpu-system.c` | To find why the running program did not answer as the pages said, and correct them |
| 2026-12-30 | `hw/i386/{intel_iommu,amd_iommu,x86-iommu}.c`, `hw/virtio/virtio-iommu*.c`, `tests/qtest/{intel-iommu,amd-iommu,virtio-iommu}-test.c`, `tests/functional/test_intel_iommu.py` | [iommus.md](iommus.md) |
| 2026-12-30 | `hw/arm/{smmuv3,smmu-common}.c` and their headers; the part of it in `hw/arm/{virt,virt-acpi-build,sbsa-ref}.c`; `tests/functional/test_aarch64_smmu.py` | [smmuv3.md](smmuv3.md) |
| 2026-12-30 | `linux-user/{main,exit,linuxload,uname}.c`, parts of `linux-user/{elfload,signal,syscall}.c`, `linux-user/*/target_elf.h`, `linux-user/*/target_syscall.h`, `util/path.c`, `gdbstub/user.c`, `tests/guest-debug/run-test.py` | [linux-user.md](linux-user.md) |
| 2026-12-30 | `linux-user/{syscall,mmap,signal}.c`, in the parts that the page says | [linux-calls.md](linux-calls.md) |
| 2026-12-30 | `linux-user/*/{cpu_loop.c,target_cpu.h,signal.c}` of all but ARM, `linux-user/elfload.c`, and the segments of x86 in `linux-user/syscall.c` | [linux-arches.md](linux-arches.md) |
| 2026-12-30 | `include/qemu/qemu-plugin.h`, `plugins/{loader,api,api-system,core}.c`, `tests/tcg/Makefile.target`, `tests/tcg/multiarch/Makefile.target`, `tests/tcg/plugins/*.c` | [plugins.md](plugins.md) |
| 2026-12-30 | The headers of `hw/usb/{dev-audio,dev-wacom}.c`, `hw/pci-host/gpex.c` | Whether they are free: what each is based on is free too |
| 2026-12-30 | The headers, not the rest, of the old `hw/{piix_pci,piix4,pc,pc_piix}.c` of QEMU 1.2 and `hw/{usb-net,usb-hid,usb-wacom}.c` of 0.12, in its public history | Whether what the files of LOOKED.tsv come from was free then: all are MIT |
| 2026-12-30 | `hmp-commands.hx`, `hmp-commands-info.hx` (names and arguments of the orders, which are the interface: the tables of the page were made from them; no text of help was taken), parts of `monitor/{hmp,qmp-cmds}.c`, `net/{net,stream,dgram,socket,slirp}.c`, `hw/core/machine-{hmp,qmp}-cmds.c`, `python/qemu/utils/__init__.py`, and the tests that the page names | [hmp.md](hmp.md) |

### Who wrote what must not be done

It writes nothing of the engine.

| When | Files | What for |
|---|---|---|
| 2026-12-30 | None for this page: the published descriptions of the faults of 2026 and the messages of their corrections. For other work, the corrections of the QEMU in C, it has read much of `hw/` and `block/`, which is GPL | [must-not.md](must-not.md) |

Programs of ours have gone through every file to sort them by their header and to count lines. That shows nobody their contents.

### Who writes

None of them has opened a file of ASK.tsv or REST.txt, nor of the tests.

| When | Who | Files of TAKE.tsv | What for |
|---|---|---|---|
| 2026-12-29 | The writer of the base | `hw/char/serial.c`, `hw/char/serial-isa.c`, `include/hw/char/serial.h` | `oxhive-engine-chips/src/serial`. The base itself comes from no file of QEMU |
| 2026-12-29 | The writer of the part of KVM | `hw/nvram/fw_cfg.c`, `include/standard-headers/linux/qemu_fw_cfg.h`, `hw/i386/x86-common.c`, `hw/i386/e820_memory_layout.c`, `hw/i386/kvm/i8254.c` | `oxhive-engine-boot/src/fw_cfg`, from the first two, and `given.rs`, from the third. The others were read and nothing comes from them; `oxhive-engine-kvm` and the start of a kernel come from no file of QEMU |
| 2026-12-29 | The same | `monitor/qmp.c`, `monitor/qmp-cmds-control.c`; of `monitor/monitor.c`, the list of the events that are limited | `oxhive-engine-talk/src/qmp.rs` |
| 2026-12-30 | `gdbstub/{gdbstub,system,syscalls,user,user-target}.c`; of `gdb-xml/*.xml` only the headers | [gdb.md](gdb.md) |
