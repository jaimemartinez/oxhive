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
- Of the interface (the orders of QMP, their arguments, options and properties) ours may have the names, types, what is optional, defaults, features, and what a program has to answer. The texts for people are our own, except one that a test or a client compares exactly and that a page gives. Each table of them says at its beginning where it came from, and it is noted here.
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
| 2026-12-30 | `hw/vfio/{pci,common,helpers,container}.c`; the rest of the folder, in the rows below | [vfio-pci.md](vfio-pci.md) |
| 2026-12-30 | Pieces of `hw/timer/hpet.c`, `hw/pci-host/q35.c`, `hw/i2c/smbus_ich9.c`, `hw/acpi/pcihp.c`, `system/{vl,qdev-monitor}.c`, `qapi/{opts,qobject-input}-visitor.c`, `util/qemu-option.c`, `target/i386/cpu-system.c` | To find why the running program did not answer as the pages said, and correct them |
| 2026-12-30 | `hw/i386/{intel_iommu,amd_iommu,x86-iommu}.c`, `hw/virtio/virtio-iommu*.c`, `tests/qtest/{intel-iommu,amd-iommu,virtio-iommu}-test.c`, `tests/functional/test_intel_iommu.py` | [iommus.md](iommus.md) |
| 2026-12-30 | `hw/arm/{smmuv3,smmu-common}.c` and their headers; the part of it in `hw/arm/{virt,virt-acpi-build,sbsa-ref}.c`; `tests/functional/test_aarch64_smmu.py` | [smmuv3.md](smmuv3.md) |
| 2026-12-30 | `tests/fp/{fp-test,fp-test-log2}.c`, `tests/fp/wrap.c.inc`, `tests/fp/meson.build`; of TestFloat and SoftFloat (BSD), `source/test_a*.c`, `genCases_*.c`, `verCases_common.c` | What each of the 18 tries, told to the writer of the floating point |
| 2026-12-30 | `linux-user/{syscall,mmap,signal}.c`, in the parts that the page says | [linux-calls.md](linux-calls.md) |
| 2026-12-30 | `linux-user/*/{cpu_loop.c,target_cpu.h,signal.c}` of all but ARM, `linux-user/elfload.c`, and the segments of x86 in `linux-user/syscall.c` | [linux-arches.md](linux-arches.md) |
| 2026-12-30 | How the programs of `tests/tcg` for machines without Linux start, write and end; `hw/tricore/tricore_test{board,device}.c`, `hw/xtensa/sim.c`, `target/xtensa/xtensa-semi.c` | [tcg-machines.md](tcg-machines.md) |
| 2026-12-30 | `tests/functional`: how they start, and the ten programs that need no guest; of the rest, the machines and files that they name | [functional.md](functional.md) |
| 2026-12-30 | `hw/ppc/{spapr_pci,spapr_rtc,pnv_i2c,pnv_xscom}.c`, parts of `hw/ppc/{spapr,spapr_rtas,pnv,pnv_core}.c`, and the tests that the page names | [ppc64-first.md](ppc64-first.md) |
| 2026-12-30 | Parts of `hw/s390x/{s390-virtio-ccw,css,ccw-device,virtio-ccw,css-bridge}.c`, and the tests that the page names | [s390x-first.md](s390x-first.md) |
| 2026-12-30 | `hmp-commands.hx`, `hmp-commands-info.hx` (names and arguments of the orders, which are the interface: the tables of the page were made from them; no text of help was taken), parts of `monitor/{hmp,qmp-cmds}.c`, `net/{net,stream,dgram,socket,slirp}.c`, `hw/core/machine-{hmp,qmp}-cmds.c`, `python/qemu/utils/__init__.py`, and the tests that the page names | [hmp.md](hmp.md) |
| 2026-12-30 | `hw/mips/{malta,bootloader,cps}.c`, `hw/misc/{mips_cpc,mips_cmgcr}.c`, `hw/intc/mips_gic.c`, `hw/timer/mips_gictimer.c` and their headers, one function of `target/mips/cpu.c`; `hw/block/pflash_cfi01.c` (read, nothing written from it: there is a page for the flash memory already); `tests/functional/test_mips{,el,64,64el}_malta.py` | [malta.md](malta.md) |
| 2026-12-30 | `hw/riscv/{virt,boot}.c`, `hw/intc/{riscv_aclint,sifive_plic}.c`, `hw/misc/{sifive_test,sifive_e_aon}.c`, `hw/rtc/goldfish_rtc.c` and their headers, parts of `hw/riscv/riscv_hart.c`, and the tests that the page names | [riscv-virt.md](riscv-virt.md) |
| 2026-12-30 | `hw/loongarch/{virt,boot,fw_cfg,virt-fdt-build,virt-acpi-build}.c`, `hw/intc/loongarch_{ipi,extioi,extioi_common,pch_pic,pic_common,pch_msi}.c`, `hw/intc/loongson_ipi_common.c`, `hw/rtc/ls7a_rtc.c` and their headers, how the models of `target/loongarch/cpu.c` begin, `hw/acpi/generic_event_device.c` (nothing written from it: it is in the pages of ARM and microvm), and the tests that the page names | [loongarch-virt.md](loongarch-virt.md) |
| 2026-12-30 | `hw/misc/macio/macio.c`, `include/hw/misc/macio/pmu.h`, `include/hw/ppc/openpic.h`; beside them, to see what is free, both boards and the files of LOOKED that use these. The lengths of the orders of the PMU are in a table of that header, which says no licence: here is what the chip does with each number, sorted in another way | [mac.md](mac.md) |
| 2026-12-30 | `hw/misc/ivshmem-pci.c`, `docs/specs/ivshmem-spec.rst`, `tests/qtest/ivshmem-test.c` | [ivshmem.md](ivshmem.md) |
| 2026-12-30 | `hw/net/sungem.c` (its header says no licence) | [sungem.md](sungem.md) |
| 2026-12-30 | `hw/avr/arduino.c`, `atmega.c`, `boot.c`, `hw/char/avr_usart.c`, `hw/timer/avr_timer16.c`, `target/avr/cpu.c`, `helper.c`, `machine.c`, `gdbstub.c`; `hw/misc/avr_power.c` (free) | [avr.md](avr.md) |
| 2026-12-30 | `hw/rx/rx-gdbsim.c`, `rx62n.c`, `hw/intc/rx_icu.c`, `hw/timer/renesas_tmr.c`, `renesas_cmt.c`, `hw/char/renesas_sci.c`, `target/rx/cpu.c`, `cpu.h`, `helper.c`, `gdbstub.c` | [rx.md](rx.md). The table of priorities is that of the manual, as numbers |
| 2026-12-30 | `hw/openrisc/openrisc_sim.c`, `virt.c`, `cputimer.c`, `boot.c`, `hw/intc/ompic.c`, `target/openrisc/cpu.c`, `cpu.h`, `sys_helper.c`, `interrupt.c`, `mmu.c`, `machine.c`, `gdbstub.c`; `hw/net/opencores_eth.c` (free) | [openrisc.md](openrisc.md) |
| 2026-12-30 | `hw/tricore/tricore_testboard.c`, `triboard.c`, `tc27x_soc.c`, `tricore_testdevice.c`, `target/tricore/cpu.c`, `helper.c`, `gdbstub.c`, `op_helper.c` (how a trap begins), `cpu.h` and `csfr.h.inc` in part | [tricore.md](tricore.md) |
| 2026-12-30 | `hw/alpha/dp264.c`, `pci.c`, `typhoon.c`, `hw/isa/i82378.c`, `target/alpha/cpu.c`, `cpu.h`, `helper.c`, `sys_helper.c`, `clk_helper.c`, `mem_helper.c`, `gdbstub.c`, `machine.c`; of `translate.c` only the calls and operations of the firmware and `AMASK` | [alpha.md](alpha.md) |
| 2026-12-30 | `hw/hppa/machine.c`, `hppa_hardware.h`, `hw/pci-host/dino.c`, `astro.c`, `hw/misc/lasi.c`, `hw/char/diva-gsp.c`, `hw/net/lasi_i82596.c`, `i82596.c`, `hw/input/lasips2.c` (MIT), `hw/display/artist.c`, `target/hppa/cpu.c`, `machine.c`, and part of `int_helper.c`, `mem_helper.c`, `gdbstub.c`, `cpu.h` | [hppa.md](hppa.md) |
| 2026-12-30 | `hw/timer/sh_timer.c`, `hw/intc/sh_intc.c`, `sh_intc.h`, `target/sh4/cpu.c`, `helper.c`, `op_helper.c`, `gdbstub.c`, `monitor.c`; and, with a permissive licence, `hw/sh4/r2d.c` and part of `sh7750.c` | [sh4.md](sh4.md) |
| 2026-12-30 | `hw/mips/boston.c`, `fuloong2e.c`, `loongson3_virt.c`, `loongson3_bootp.c`, `loongson3_bootp.h`, `bootloader.c`, `hw/pci-host/bonito.c`, `xilinx-pcie.c`, `hw/core/loader-fit.c`, `hw/intc/loongson_liointc.c`, `loongson_ipi.c`, `loongson_ipi_common.c` | [mips-boards.md](mips-boards.md) |
| 2026-12-30 | `hw/ppc/e500.c`, `e500.h`, `e500plat.c`, `mpc8544ds.c`, `ppce500_spin.c`, `mpc8544_guts.c`, `hw/pci-host/ppce500.c`, `hw/gpio/mpc8xxx.c`, `hw/i2c/mpc_i2c.c`, `hw/rtc/ds1338.c`, `hw/core/platform-bus.c`; and, with a permissive licence, part of `hw/ppc/ppc_booke.c` | [e500.md](e500.md) |
| 2026-12-30 | `hw/ppc/ppc440_bamboo.c`, `sam460ex.c`, `ppc440_uc.c`, `ppc4xx_sdram.c`, `hw/pci-host/ppc4xx_pci.c`, `ppc440_pcix.c`, `hw/ide/sii3112.c`, `hw/rtc/m41t80.c`; part of `hw/pci/pcie_host.c` | [ppc4xx-boards.md](ppc4xx-boards.md) |
| 2026-12-30 | `hw/ppc/pegasos2.c`, `amigaone.c`, `hw/pci-host/mv64361.c`, `mv643xx.h` (numbers of the registers), `articia.c`, part of `hw/i2c/bitbang_i2c.c`; and, with a permissive licence, part of `hw/i2c/smbus_eeprom.c` | [ppc-amiga.md](ppc-amiga.md) |
| 2026-12-30 | `hw/isa/vt82c686.c`, `hw/audio/via-ac97.c`, `hw/usb/vt82c686-uhci-pci.c`, part of `hw/isa/isa-superio.c`; and, with a permissive licence, `hw/ide/via.c` | [via-southbridge.md](via-southbridge.md) |
| 2026-12-30 | `hw/m68k/{an5206,mcf5206,mcf5208,mcf_intc,virt}.c`, `hw/m68k/bootinfo.h`, `hw/char/{mcf_uart,goldfish_tty}.c`, `hw/net/mcf_fec.c`, `hw/intc/{goldfish_pic,m68k_irqc}.c`, `hw/misc/virt_ctrl.c`, `util/fifo8.c`, the numbers of `standard-headers/asm-m68k/bootinfo*.h` | [m68k-boards.md](m68k-boards.md) |
| 2026-12-30 | `hw/m68k/next-cube.c` and its header | [next-cube.md](next-cube.md) |
| 2026-12-30 | `hw/misc/{mac_via,djmemc,iosb}.c`, `hw/nubus/{mac-nubus-bridge,nubus-bridge,nubus-bus,nubus-device,nubus-virtio-mmio}.c`, `hw/display/macfb.c`, `hw/block/swim.c`, `hw/net/dp8393x.c` and their headers | [q800-chips.md](q800-chips.md) |
| 2026-12-30 | `hw/s390x/{sclp,event-facility,sclpquiesce,sclpcpu,ipl,s390-hypercall,tod,tod-tcg,tod-kvm,s390-skeys,s390-skeys-kvm,s390-stattrib,s390-stattrib-kvm}.c`, the whole of `hw/s390x/s390-virtio-ccw.c`, `hw/char/sclpconsole{,-lm}.c`, `hw/intc/s390_flic.c`, `target/s390x/diag.c`, and their headers | [s390x-machine.md](s390x-machine.md) |
| 2026-12-30 | Parts of `target/i386/kvm/kvm.c` and `target/i386/cpu.c` about what the kernel offers | [cpu-models.md](cpu-models.md) |
| 2026-12-30 | The headers, about the first 25 lines, of `target/xtensa/core-dc232b/*` | They are GPL (from GDB and BFD): nobody opens them any more. The description of each core is to come from a source that is free, or from the running original |
| 2026-12-30 | `linux-user/{main,exit,linuxload,uname}.c`, parts of `linux-user/{elfload,signal,syscall}.c`, `linux-user/*/target_elf.h`, `linux-user/*/target_syscall.h`, `util/path.c`, `gdbstub/user.c`, `tests/guest-debug/run-test.py` | [linux-user.md](linux-user.md) |
| 2026-12-30 | `include/qemu/qemu-plugin.h`, `plugins/{loader,api,api-system,core}.c`, `tests/tcg/Makefile.target`, `tests/tcg/multiarch/Makefile.target`, `tests/tcg/plugins/*.c` | [plugins.md](plugins.md) |
| 2026-12-30 | The headers of `hw/usb/{dev-audio,dev-wacom}.c`, `hw/pci-host/gpex.c` | Whether they are free: what each is based on is free too |
| 2026-12-30 | The headers, not the rest, of the old `hw/{piix_pci,piix4,pc,pc_piix}.c` of QEMU 1.2 and `hw/{usb-net,usb-hid,usb-wacom}.c` of 0.12, in its public history | Whether what the files of LOOKED.tsv come from was free then: all are MIT |

Programs of ours have gone through every file to sort them by their header and to count lines. That shows nobody their contents.

### Who writes

Nobody has begun.
| 2026-12-30 | `hw/ppc/{spapr_vio,spapr_iommu,spapr_rng}.c`, `hw/char/spapr_vty.c`, `hw/net/spapr_llan.c`, `hw/nvram/spapr_nvram.c`, the partitions of `hw/nvram/chrp_nvram.c`, `hw/scsi/{spapr_vscsi.c,srp.h,viosrp.h}`, `hw/tpm/tpm_spapr.c`, and their headers | [pseries-vio.md](pseries-vio.md) |
| 2026-12-30 | `hw/ppc/{spapr_hcall,spapr_drc,spapr_rtas_ddw,spapr_numa,spapr_ovec,spapr_cpu_core,spapr_irq}.c` and their headers; and, free by their header, `hw/ppc/{spapr_rtas,spapr_vhyp_mmu}.c`, `hw/intc/xics_spapr.c` | [pseries-calls.md](pseries-calls.md) |
| 2026-12-30 | `hw/intc/{spapr_xive,xive}.c` and `include/hw/ppc/xive_regs.h` | [pseries-xive.md](pseries-xive.md) |
| 2026-12-30 | `hw/ppc/{spapr,spapr_vof,vof}.c`, `pc-bios/vof/{main,ci,bootmem}.c`, `pc-bios/vof/entry.S` | [pseries-machine.md](pseries-machine.md) |
| 2026-12-30 | `hw/ppc/pnv.c`, `hw/ppc/pnv_{lpc,adu,bmc,chiptod,core,homer,n1_chiplet,nest_pervasive,occ,pnor,psi,sbe,xscom}.c` and their headers | [powernv-machine.md](powernv-machine.md) |
| 2026-12-30 | `hw/ssi/pnv_spi.c`, `include/hw/ssi/pnv_spi_regs.h`, `tests/qtest/pnv-spi-seeprom-test.c` | [powernv-spi.md](powernv-spi.md) |
| 2026-12-30 | `hw/pci-host/pnv_phb.c`, `pnv_phb3.c`, `pnv_phb3_msi.c`, `pnv_phb3_pbcq.c`, `pnv_phb4.c`, `pnv_phb4_pec.c` and their headers | [powernv-pci.md](powernv-pci.md) |
| 2026-12-30 | `hw/intc/pnv_xive.c`, `hw/intc/pnv_xive_regs.h` | [powernv-xive.md](powernv-xive.md) |
| 2026-12-30 | `hw/intc/xive2.c`, `include/hw/ppc/xive2_regs.h`, `hw/intc/pnv_xive2.c`, `hw/intc/pnv_xive2_regs.h` | [powernv-xive2.md](powernv-xive2.md) |
| 2026-12-30 | `hw/ppc/spapr_nested.c`, `include/hw/ppc/spapr_nested.h`, the two capabilities of it in `hw/ppc/spapr_caps.c` | [pseries-nested.md](pseries-nested.md) |
| 2026-12-30 | `hw/ppc/pef.c`, `hw/ppc/rs6000_mc.c`, `hw/ppc/spapr_pci_vfio.c` | [power-small.md](power-small.md) |
| 2026-12-30 | `hw/intc/s390_flic_kvm.c`, and what `hw/s390x/css.c` does with it | [s390x-kvm-interrupts.md](s390x-kvm-interrupts.md) |
| 2026-12-30 | `hw/vfio/{pci-quirks,igd,display}.c` | [vfio-makers.md](vfio-makers.md) |
| 2026-12-30 | `hw/vfio/{iommufd,migration,migration-multifd,spapr,cpr,container-base}.c`, the count of written memory in `common.c` | [vfio-moves.md](vfio-moves.md) |
| 2026-12-30 | `gdbstub/{gdbstub,system,syscalls,user,user-target}.c`; of `gdb-xml/*.xml` only the headers | [gdb.md](gdb.md) |
| 2026-12-30 | `migration/{vmstate,vmstate-types,global_state}.c`, `migration/{multifd,savevm}.h`, of `migration/{multifd,migration}.c` the headers of the packets and of the way back; free: `migration/{savevm,ram}.c`; `docs/devel/migration/mapped-ram.rst` | [stream.md](stream.md) |
| 2026-12-30 | What saves the state in `hw/virtio/{virtio,virtio-pci,virtio-mmio,virtio-balloon,virtio-mem,virtio-iommu,vhost-user-fs,vhost}.c`, `hw/block/virtio-blk.c`, `hw/net/virtio-net.c`, `hw/char/virtio-serial-bus.c`, `hw/scsi/{virtio-scsi,scsi-bus,scsi-disk,scsi-generic}.c`, `hw/display/virtio-gpu.c`, `hw/pci/{msix,shpc}.c`, `hw/s390x/{virtio-ccw,s390-skeys,s390-stattrib,tod}.c`, `hw/ppc/spapr.c`, `migration/block-dirty-bitmap.c`, `target/*/machine.c` | [stream-kinds.md](stream-kinds.md) |
| 2026-12-30 | `tests/qtest/{npcm7xx_*,npcm_gmac,stm32l4x5_*,aspeed_*,aspeed-smc-utils,ast2700-*,tmp105,test-arm-mptimer}*.c`, `tests/qtest/libqos/arm-imx25-pdk-machine.c`: only which paths, names and numbers they ask for | [qtest.md](qtest.md) |
