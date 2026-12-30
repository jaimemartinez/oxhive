#!/usr/bin/env python3
"""The tables that a QEMU that runs gives to its firmware, for each machine of CASES: tables.py QEMU FOLDER [CASE...]

`tables.py ours PROGRAM FOLDER` writes ours for those of OURS, and `tables.py compare ORIGINAL OURS` compares two folders byte by byte.
`our-bios` and `compare-bios` do the same with SMBIOS, for the machines of BIOS.

They are read as the firmware reads them, by the ports of fw_cfg, with the qtest protocol and the processors stopped; the cases with `boot` start with SeaBIOS too, and
their tables are read from the memory of the guest. FOLDER/CASE has the files; `machine.json`, the arguments and what is in the bus. With `iasl` in the computer,
each table is written also as text. Nothing here has been taken from the tests of QEMU: these cases are of our own."""
import concurrent.futures, difflib, json, os, re, select, shutil, struct, subprocess, sys, tempfile, time

Q35, PC = ["-M", "q35"], ["-M", "pc"]
BARE = ["-nodefaults"]
PORT = "pcie-root-port,id=r{0},chassis={0},slot={0},bus=pcie.0,addr={1}"
CASES = {
    # What Oxhive starts, more or less.
    "q35-ours": Q35 + BARE + ["-m", "1G", "-smp", "2", "-serial", "null", "-device", PORT.format(1, "2.0"), "-device", "virtio-blk-pci,drive=d", "-device", "virtio-net-pci"],
    "q35": Q35, "q35-bare": Q35 + BARE, "pc": PC, "pc-bare": PC + BARE,
    "q35-smp4": Q35 + BARE + ["-smp", "4"], "q35-smp-plug": Q35 + BARE + ["-smp", "3,maxcpus=8,sockets=2,cores=2,threads=2"], "pc-smp-plug": PC + BARE + ["-smp", "1,maxcpus=9"],
    "q35-smp300": Q35 + BARE + ["-smp", "1,maxcpus=300"],
    "q35-3g": Q35 + BARE + ["-m", "3G"], "q35-6g": Q35 + BARE + ["-m", "6G"], "pc-3g": PC + BARE + ["-m", "3G"], "pc-6g": PC + BARE + ["-m", "6G"], "q35-300g": ["-M", "q35,memory-backend=big"] + BARE + ["-m", "300G", "-object", "memory-backend-ram,id=big,size=300G,reserve=off"],
    "q35-memplug": Q35 + BARE + ["-m", "1G,slots=3,maxmem=8G"], "pc-memplug": PC + BARE + ["-m", "1G,slots=3,maxmem=8G"],
    "q35-dimm": Q35 + BARE + ["-m", "1G,slots=3,maxmem=8G", "-object", "memory-backend-ram,id=m1,size=1G", "-device", "pc-dimm,memdev=m1"],
    "q35-numa": Q35 + BARE + ["-m", "4G,slots=2,maxmem=8G", "-smp", "4"] + [a for n in "01" for a in ("-object", f"memory-backend-ram,id=n{n},size=2G", "-numa", f"node,nodeid={n},memdev=n{n},cpus={int(n) * 2}-{int(n) * 2 + 1}")] + ["-numa", "dist,src=0,dst=1,val=21"],
    "pc-numa": PC + BARE + ["-m", "256M", "-smp", "2"] + [a for n in "01" for a in ("-object", f"memory-backend-ram,id=n{n},size=128M", "-numa", f"node,nodeid={n},memdev=n{n}")],
    "q35-hmat": ["-M", "q35,hmat=on"] + BARE + ["-m", "2G", "-smp", "2,sockets=2", "-object", "memory-backend-ram,id=a,size=1G", "-object", "memory-backend-ram,id=b,size=1G", "-numa", "node,nodeid=0,memdev=a", "-numa", "node,nodeid=1,memdev=b,initiator=0",
                 "-numa", "cpu,node-id=0,socket-id=0", "-numa", "cpu,node-id=0,socket-id=1", "-numa", "hmat-lb,initiator=0,target=0,hierarchy=memory,data-type=access-latency,latency=1",
                 "-numa", "hmat-lb,initiator=0,target=0,hierarchy=memory,data-type=access-bandwidth,bandwidth=65534M", "-numa", "hmat-lb,initiator=0,target=1,hierarchy=memory,data-type=access-latency,latency=65534",
                 "-numa", "hmat-lb,initiator=0,target=1,hierarchy=memory,data-type=access-bandwidth,bandwidth=32767M", "-numa", "hmat-cache,node-id=0,size=10K,level=1,associativity=direct,policy=write-back,line=8"],
    "q35-usb": ["-M", "q35,usb=on"] + BARE, "pc-usb": ["-M", "pc,usb=on"] + BARE, "q35-xhci": Q35 + BARE + ["-device", "qemu-xhci"],
    "q35-nosmm": ["-M", "q35,smm=off"] + BARE, "pc-nosmm": ["-M", "pc,smm=off"] + BARE, "q35-nohpet": ["-M", "q35,hpet=off"] + BARE, "q35-nopic": ["-M", "q35,pic=off"] + BARE, "q35-nosata": ["-M", "q35,sata=off,smbus=off"] + BARE,
    "q35-noi8042": ["-M", "q35,i8042=off,vmport=off"] + BARE, "q35-oem": ["-M", "q35,x-oem-id=OXHIVE,x-oem-table-id=OXHIVEPC"] + BARE,
    "q35-serial1": Q35 + BARE + ["-serial", "null"], "q35-serial4": Q35 + BARE + ["-serial", "null"] * 4, "q35-parallel": Q35 + BARE + ["-parallel", "null"], "q35-floppy": Q35 + BARE + ["-device", "isa-fdc,id=f"],
    "pc-floppy": PC + ["-drive", "if=floppy,format=raw,file=null-co://"],
    "q35-vmgenid": Q35 + BARE + ["-device", "vmgenid,guid=324e6eaf-d1d1-4bf6-bf41-b9bb6c91fb87"], "q35-vmclock": Q35 + BARE + ["-device", "vmclock"], "q35-pvpanic": Q35 + BARE + ["-device", "pvpanic"],
    "q35-port": Q35 + BARE + ["-device", PORT.format(1, "3.0")], "q35-ports": Q35 + BARE + [a for n in range(1, 5) for a in ("-device", PORT.format(n, f"2.{n - 1}") + (",multifunction=on" if n == 1 else ""))] + ["-device", "virtio-net-pci,bus=r2"],
    "q35-net": Q35 + BARE + ["-device", "virtio-net-pci"], "q35-index": Q35 + BARE + ["-device", "virtio-net-pci,acpi-index=7"], "q35-port-index": Q35 + BARE + ["-device", PORT.format(1, "3.0"), "-device", "virtio-net-pci,bus=r1,acpi-index=9"],
    "q35-bridge": Q35 + BARE + ["-device", "pci-bridge,chassis_nr=1,id=b"], "q35-dmi": Q35 + BARE + ["-device", "pcie-pci-bridge,id=b", "-device", "e1000,bus=b,addr=1"], "pc-bridge": PC + BARE + ["-device", "pci-bridge,chassis_nr=1,id=b", "-device", "e1000,bus=b,addr=3"],
    "pc-net": PC + BARE + ["-device", "virtio-net-pci,acpi-index=3", "-device", "virtio-blk-pci,drive=d"], "q35-many": Q35 + BARE + [a for d in range(1, 0x1f) for a in ("-device", f"virtio-rng-pci,addr={d:x}")],
    "pc-many": PC + BARE + [a for d in range(2, 0x20) for a in ("-device", f"virtio-rng-pci,addr={d:x}")], "q35-vga": Q35 + BARE + ["-vga", "std"], "pc-vga": PC + BARE + ["-vga", "std"], "q35-cirrus": Q35 + BARE + ["-vga", "cirrus"],
    "q35-native": Q35 + BARE + ["-global", "ICH9-LPC.acpi-pci-hotplug-with-bridge-support=off", "-device", PORT.format(1, "3.0")],
    "pc-nobridge": PC + BARE + ["-global", "PIIX4_PM.acpi-pci-hotplug-with-bridge-support=off", "-device", "pci-bridge,chassis_nr=1,id=b"], "pc-noroot": PC + BARE + ["-global", "PIIX4_PM.acpi-root-pci-hotplug=off", "-device", "pci-bridge,chassis_nr=1,id=b"],
    "pc-noplug": PC + BARE + ["-global", "PIIX4_PM.acpi-root-pci-hotplug=off", "-global", "PIIX4_PM.acpi-pci-hotplug-with-bridge-support=off"],
    "q35-nosleep": Q35 + BARE + ["-global", "ICH9-LPC.disable_s3=1", "-global", "ICH9-LPC.disable_s4=1"], "pc-nosleep": PC + BARE + ["-global", "PIIX4_PM.disable_s3=1", "-global", "PIIX4_PM.disable_s4=1"],
    "q35-pxb": Q35 + BARE + ["-device", "pxb-pcie,id=p,bus_nr=128,bus=pcie.0", "-device", "pcie-root-port,id=q,bus=p,chassis=9"], "pc-pxb": PC + BARE + ["-device", "pxb,id=p,bus_nr=128", "-device", "e1000,bus=p,addr=1"],
    "q35-vtd": Q35 + BARE + ["-machine", "kernel-irqchip=split", "-device", "intel-iommu,intremap=on,device-iotlb=on"], "q35-amdvi": Q35 + BARE + ["-device", "amd-iommu"], "q35-viot": Q35 + BARE + ["-device", "virtio-iommu-pci"],
    "q35-ipmi": Q35 + BARE + ["-device", "ipmi-bmc-sim,id=b", "-device", "isa-ipmi-kcs,bmc=b"], "q35-erst": Q35 + BARE + ["-object", "memory-backend-ram,id=e,size=64K", "-device", "acpi-erst,memdev=e"],
    "q35-nvdimm": ["-M", "q35,nvdimm=on"] + BARE + ["-m", "1G,slots=2,maxmem=4G", "-object", "memory-backend-ram,id=n,size=128M", "-device", "nvdimm,memdev=n"], "q35-tis": Q35 + BARE + ["TPM", "tpm-tis"], "q35-crb": Q35 + BARE + ["TPM", "tpm-crb"],
    "q35-acpitable": Q35 + BARE + ["-acpitable", "sig=OXHV,rev=2,data=TABLE", "-acpitable", "file=TABLE", "-acpitable", "file=TABLE,sig=AB,rev=3,oem_id=ABCDEFGH,oem_table_id=XY,oem_rev=16,asl_compiler_id=ZZZZZZ,asl_compiler_rev=5"], "q35-slic": Q35 + BARE + ["-acpitable", "sig=SLIC,oem_id=OXHIVE,oem_table_id=OXHIVEPC,oem_rev=7,data=TABLE", "-acpitable", "sig=OTHR,oem_id=NOBODY,data=TABLE"], "q35-sgx-no": Q35 + BARE + ["-cpu", "qemu64"], "q35-1.0": ["-M", "pc-q35-7.2"] + BARE, "pc-7.2": ["-M", "pc-i440fx-7.2"] + BARE, "pc-5.1": ["-M", "pc-i440fx-5.1"] + BARE, "q35-5.1": ["-M", "pc-q35-5.1"] + BARE,
    "q35-9.0": ["-M", "pc-q35-9.0,memory-backend=big"] + BARE + ["-m", "40G", "-object", "memory-backend-ram,id=big,size=40G,reserve=off"],
    # Buses in buses, and functions in the same place.
    "q35-order": Q35 + BARE + ["-device", PORT.format(5, "5.0"), "-device", PORT.format(2, "2.0"), "-device", PORT.format(7, "7.0"), "-device", PORT.format(3, "3.0"), "-device", "virtio-net-pci,bus=r2,acpi-index=5"],
    "q35-nest": Q35 + BARE + ["-device", PORT.format(1, "2.0"), "-device", PORT.format(2, "3.0"), "-device", "pcie-pci-bridge,id=p,bus=r2", "-device", "pci-bridge,id=q,bus=p,addr=3,chassis_nr=8", "-device", "e1000,bus=q,addr=4,acpi-index=12", "-device", "pci-bridge,id=s,bus=p,addr=1,chassis_nr=9", "-device", PORT.format(9, "4.0")],
    "q35-switch": Q35 + BARE + ["-device", PORT.format(1, "2.0"), "-device", "x3130-upstream,id=u,bus=r1", "-device", "xio3130-downstream,id=a,bus=u,chassis=20,slot=0,addr=0", "-device", "xio3130-downstream,id=b,bus=u,chassis=21,slot=1,addr=1", "-device", "virtio-net-pci,bus=b"],
    "pc-nest": PC + BARE + ["-device", "pci-bridge,id=a,chassis_nr=1,addr=5", "-device", "pci-bridge,id=b,chassis_nr=2,addr=4", "-device", "pci-bridge,id=c,bus=a,addr=2,chassis_nr=3", "-device", "e1000,bus=c,addr=6", "-device", "pci-bridge,id=d,bus=a,addr=7,chassis_nr=4"],
    "pc-multi": PC + BARE + [a for f in (0, 1, 3) for a in ("-device", f"virtio-rng-pci,addr=5.{f},multifunction=on")] + ["-device", "virtio-rng-pci,addr=7.2,multifunction=on", "-device", "virtio-rng-pci,addr=8.0,multifunction=on,acpi-index=22", "-device", "virtio-rng-pci,addr=8.1,acpi-index=23"],
    "q35-multi": Q35 + BARE + [a for f in (0, 1, 3) for a in ("-device", f"virtio-rng-pci,addr=5.{f},multifunction=on")] + ["-device", "virtio-rng-pci,addr=6.0,acpi-index=8"],
    "q35-portoff": Q35 + BARE + ["-device", PORT.format(1, "3.0") + ",hotplug=off", "-device", PORT.format(2, "4.0") + ",hotplug=off", "-device", "virtio-net-pci,bus=r1,acpi-index=3", "-device", "pci-bridge,id=b,chassis_nr=9,shpc=off"],
    "pc-floppies": PC + BARE + ["-device", "floppy,unit=0,drive-type=144", "-device", "floppy,unit=1,drive-type=120"], "pc-floppy288": PC + BARE + ["-device", "floppy,unit=1,drive-type=288"],
    "q35-isa": Q35 + BARE + ["-device", "pvpanic", "-serial", "null", "-device", "isa-fdc", "-device", "isa-parallel,chardev=n", "-chardev", "null,id=n", "-device", "isa-serial,chardev=n2,iobase=0x2f0,irq=5,index=2", "-chardev", "null,id=n2", "-device", "isa-debugcon,chardev=n3", "-chardev", "null,id=n3"],
    "q35-ipmis": Q35 + BARE + ["-device", "ipmi-bmc-sim,id=b", "-device", "isa-ipmi-bt,bmc=b,irq=0"], "q35-pcipanic": Q35 + BARE + ["-device", "pvpanic-pci"], "q35-ipmism": Q35 + BARE + ["-device", "ipmi-bmc-sim,id=b", "-device", "smbus-ipmi,bmc=b"], "q35-applesmc": Q35 + BARE + ["-device", "isa-applesmc"],
    "q35-pxbs": Q35 + BARE + ["-m", "256M", "-smp", "2"] + [a for n in "01" for a in ("-object", f"memory-backend-ram,id=n{n},size=128M", "-numa", f"node,nodeid={n},memdev=n{n}")] + ["-device", "pxb-pcie,id=p,bus_nr=128,bus=pcie.0,numa_node=1", "-device", "pxb-pcie,id=q,bus_nr=64,bus=pcie.0", "-device", "pcie-root-port,id=qr,bus=q,chassis=19", "-device", "virtio-net-pci,bus=qr",
                 "-device", "pcie-root-port,id=pr,bus=p,chassis=9", "-device", "nvme,serial=x,bus=pr"],
    "pc-pxbs": PC + BARE + ["-device", "pxb,id=p,bus_nr=128", "-device", "pxb,id=q,bus_nr=64,bus=pci.0", "-device", "pci-bridge,id=x,bus=q,addr=1,chassis_nr=5", "-device", "e1000,bus=x,addr=1"], "q35-cxl": ["-M", "q35,cxl=on"] + BARE + ["-m", "1G,slots=2,maxmem=4G", "-device", "pxb-cxl,id=c,bus_nr=12,bus=pcie.0", "-device", "cxl-rp,id=cr,bus=c,chassis=3,slot=2", "-M", "cxl-fmw.0.targets.0=c,cxl-fmw.0.size=4G"],
    "q35-init": Q35 + BARE + ["-m", "256M", "-object", "memory-backend-ram,id=a,size=256M", "-numa", "node,nodeid=0,memdev=a,cpus=0", "-numa", "node,nodeid=1", "-device", "virtio-net-pci,id=v", "-object", "acpi-generic-initiator,id=g,pci-dev=v,node=1"],
    "q35-vmbus": Q35 + BARE + ["-cpu", "qemu64,hv-synic,hv-vpindex", "-device", "vmbus-bridge,irq=7"], "q35-qxl": Q35 + BARE + ["-device", "qxl-vga"], "q35-smi": Q35 + BARE + ["-smp", "1,maxcpus=2"], "q35-dmar": Q35 + BARE + ["-device", "intel-iommu", "-device", PORT.format(1, "3.0"), "-device", "virtio-net-pci,bus=r1", "-device", "e1000"],
    "q35-dmar48": Q35 + BARE + ["-m", "6G", "-machine", "kernel-irqchip=split", "-device", "intel-iommu,intremap=on,aw-bits=48,snoop-control=on", "-device", "pxb-pcie,id=p,bus_nr=128,bus=pcie.0", "-device", "pcie-root-port,id=pr,bus=p,chassis=9", "-device", "virtio-net-pci,bus=pr"],
    "q35-ivrs": Q35 + BARE + ["-device", "amd-iommu,intremap=on,xtsup=on", "-device", PORT.format(1, "3.0"), "-device", "virtio-net-pci,bus=r1", "-device", "pcie-pci-bridge,id=b", "-device", "e1000,bus=b,addr=1", "-device", "pcie-root-port,id=z,chassis=8,addr=9.0"], "q35-ivrs0": Q35 + BARE + ["-device", "amd-iommu"],
    "q35-viots": Q35 + BARE + ["-device", "pxb-pcie,id=p,bus_nr=128,bus=pcie.0,bypass_iommu=on", "-device", "pxb-pcie,id=q,bus_nr=64,bus=pcie.0", "-device", "virtio-iommu-pci,bus=pcie.0"], "q35-pxbnone": Q35 + BARE + ["-device", "pxb-pcie,id=p,bus_nr=128,bus=pcie.0"], "q35-tpm12": Q35 + BARE + ["TPM", "tpm-tis12"], "q35-noppi": Q35 + BARE + ["TPM", "tpm-tis,ppi=off"], "q35-crbnoppi": Q35 + BARE + ["TPM", "tpm-crb,ppi=off"],
    "pc-4.0": ["-M", "pc-i440fx-4.0"] + BARE + ["-smp", "2,maxcpus=3"], "q35-4.0": ["-M", "pc-q35-4.0"] + BARE + ["-smp", "2,maxcpus=3"], "pc-2.6": ["-M", "pc-i440fx-2.6"] + BARE + ["-smp", "2,maxcpus=3"], "q35-2.4": ["-M", "pc-q35-2.4"] + BARE + ["-smp", "2,maxcpus=3"], "pc-tpm": PC + BARE + ["TPM", "tpm-tis"], "pc-nofwdma": PC + BARE + ["-global", "fw_cfg_io.dma_enabled=off"],
    "q35-sparse": Q35 + BARE + ["-smp", "5,sockets=2,cores=3,maxcpus=6", "-m", "256M", "-object", "memory-backend-ram,id=a,size=256M", "-numa", "node,nodeid=0,memdev=a,cpus=0-2", "-numa", "node,nodeid=1,cpus=3-5"],
    "pc-indexed": PC + BARE + ["-device", "VGA,acpi-index=3", "-device", "pci-bridge,id=b,chassis_nr=9,acpi-index=4", "-device", "e1000,acpi-index=5"],
    "q35-indexed": Q35 + BARE + ["-device", "VGA,acpi-index=3", "-device", PORT.format(1, "2.0") + ",multifunction=on,acpi-index=4", "-device", PORT.format(2, "2.1") + ",acpi-index=6", "-device", "virtio-rng-pci,bus=r1,addr=0.1", "-device", "virtio-rng-pci,bus=r1,addr=0.0,multifunction=on,acpi-index=9"],
    "q35-portfunction": Q35 + BARE + ["-device", PORT.format(1, "2.0"), "-device", "virtio-rng-pci,bus=r1,addr=0.2,multifunction=on"],
    "microvm": ["-M", "microvm"], "microvm-bare": ["-M", "microvm"] + BARE, "microvm-pcie": ["-M", "microvm,pcie=on"] + BARE, "microvm-usb": ["-M", "microvm,usb=on,rtc=on,ioapic2=off"] + BARE, "microvm-smp": ["-M", "microvm"] + BARE + ["-smp", "4", "-serial", "null"], "isapc": ["-M", "isapc"],
    "microvm-all": ["-M", "microvm,pcie=on,usb=on,rtc=on"] + BARE + ["-serial", "null", "-device", "virtio-rng-device", "-device", "virtio-rng-device,bus=virtio-mmio-bus.3"],
    "microvm-erst": ["-M", "microvm,pcie=on"] + BARE + ["-object", "memory-backend-ram,id=e,size=64K", "-device", "acpi-erst,memdev=e"], "microvm-old": ["-M", "microvm,acpi=off"] + BARE + ["-serial", "null", "-device", "virtio-rng-device"],
    "microvm-net": ["-M", "microvm"] + BARE + ["-device", "virtio-net-device", "-device", "virtio-blk-device,drive=d"],
    "bios-types": Q35 + BARE + ["-uuid", "11223344-5566-7788-99aa-bbccddeeff00", "-smbios", "type=0,vendor=Ox,version=1.2,date=01/02/2026,release=3.4,uefi=on", "-smbios", "type=1,manufacturer=M,product=P,version=V,serial=S,sku=K,family=F", "-smbios", "type=2,manufacturer=M,product=P,version=V,serial=S,asset=A,location=L",
                   "-smbios", "type=3,manufacturer=M,version=V,serial=S,asset=A,sku=K", "-smbios", "type=4,manufacturer=M,version=V,serial=S,asset=A,part=P,max-speed=3000,current-speed=2500", "-smbios", "type=8,internal_reference=I,external_reference=E,connector_type=1,port_type=2",
                   "-smbios", "type=11,value=one,value=two", "-smbios", "type=17,manufacturer=M,serial=S,asset=A,part=P,speed=3200,loc_pfx=D,bank=B", "-device", "virtio-net-pci,id=n", "-smbios", "type=41,designation=LAN,instance=2,kind=ethernet,pcidev=n"],
    "bios-32": ["-M", "q35,smbios-entry-point-type=32"] + BARE + ["-m", "6G", "-smp", "6,sockets=3,cores=2"], "bios-64": ["-M", "q35,smbios-entry-point-type=64"] + BARE + ["-m", "6G", "-smp", "12,sockets=1,cores=6,threads=2"],
    "bios-300": ["-M", "q35,smbios-entry-point-type=64"] + BARE + ["-smp", "1,maxcpus=300,sockets=1,cores=300"], "bios-slot": Q35 + BARE + ["-device", PORT.format(1, "3.0"), "-smbios", "type=9,slot_designation=X,slot_type=0xaa,slot_id=5"],
}
BOOTS = ["q35-ours", "q35", "q35-bare", "pc", "pc-bare", "q35-6g", "pc-6g", "q35-300g", "q35-smp-plug", "pc-smp-plug", "q35-memplug", "q35-ports", "q35-pxb", "pc-pxb", "q35-pxbs", "pc-pxbs", "q35-nest", "q35-vga", "pc-bridge", "q35-crb", "microvm-pcie", "microvm"]


# With `qemu-system-aarch64`: the tables, and the tree of devices.
ARM = {
    "virt": ["-M", "virt", "-nic", "none"], "virt-bare": ["-M", "virt"] + BARE, "virt-v3": ["-M", "virt,gic-version=3"] + BARE, "virt-v3-its": ["-M", "virt,gic-version=3,its=off"] + BARE, "virt-smp": ["-M", "virt,gic-version=3"] + BARE + ["-cpu", "cortex-a57", "-smp", "4,sockets=1,clusters=2,cores=2,maxcpus=4"],
    "virt-secure": ["-M", "virt,secure=on"] + BARE, "virt-virt": ["-M", "virt,virtualization=on,gic-version=3"] + BARE, "virt-smmu": ["-M", "virt,gic-version=3,iommu=smmuv3"] + BARE, "virt-numa": ["-M", "virt,gic-version=3"] + BARE + ["-m", "256M", "-smp", "2", "-object", "memory-backend-ram,id=a,size=128M",
        "-object", "memory-backend-ram,id=b,size=128M", "-numa", "node,nodeid=0,memdev=a,cpus=0", "-numa", "node,nodeid=1,memdev=b,cpus=1", "-numa", "dist,src=0,dst=1,val=20"],
    "virt-memplug": ["-M", "virt,gic-version=3"] + BARE + ["-m", "1G,slots=2,maxmem=4G"], "virt-low": ["-M", "virt,highmem=off"] + BARE, "virt-ras": ["-M", "virt,ras=on"] + BARE, "virt-mte": ["-M", "virt,mte=on"] + BARE + ["-cpu", "max"], "virt-tpm": ["-M", "virt"] + BARE + ["TPM", "tpm-tis-device"],
    "virt-port": ["-M", "virt,gic-version=3"] + BARE + ["-device", "pcie-root-port,id=r1,chassis=1", "-device", "virtio-rng-pci,bus=r1"], "virt-pxb": ["-M", "virt,gic-version=3"] + BARE + ["-device", "pxb-pcie,id=p,bus_nr=128"], "virt-9.0": ["-M", "virt-9.0"] + BARE,
    # Only their trees are looked at.
    "tree-serial": ["-M", "virt", "-nodefaults", "-serial", "null", "-serial", "null"], "tree-virt2": ["-M", "virt,virtualization=on,gic-version=2"] + BARE + ["-cpu", "cortex-a57"], "tree-virtmax": ["-M", "virt,virtualization=on,gic-version=3"] + BARE + ["-cpu", "max"],
    "tree-8.2": ["-M", "virt-8.2,virtualization=on,gic-version=3"] + BARE + ["-cpu", "max"], "tree-9": ["-M", "virt"] + BARE + ["-cpu", "cortex-a57", "-smp", "9"], "tree-17": ["-M", "virt,gic-version=3"] + BARE + ["-cpu", "cortex-a57", "-smp", "17"],
    "tree-130": ["-M", "virt,gic-version=3"] + BARE + ["-cpu", "cortex-a57", "-smp", "130"], "tree-threads": ["-M", "virt,gic-version=3"] + BARE + ["-cpu", "cortex-a57", "-smp", "4,sockets=2,cores=1,threads=2"], "tree-6.1": ["-M", "virt-6.1"] + BARE + ["-cpu", "cortex-a57", "-smp", "2"],
    "tree-2.8": ["-M", "virt-2.8"] + BARE + ["-cpu", "cortex-a57"], "tree-2.6": ["-M", "virt-2.6"] + BARE + ["-cpu", "cortex-a57"], "tree-6g": ["-M", "virt"] + BARE + ["-cpu", "cortex-a57", "-m", "6G"], "tree-secure3": ["-M", "virt,secure=on,virtualization=on,gic-version=3"] + BARE + ["-cpu", "cortex-a57", "-smp", "2"],
    "tree-kernel": ["-M", "virt"] + BARE + ["-cpu", "cortex-a57", "-kernel", "KERNEL", "-append", "a=b", "-initrd", "KERNEL"],
    "tree-kernel-secure": ["-M", "virt,secure=on"] + BARE + ["-cpu", "cortex-a57", "-kernel", "KERNEL"], "tree-kernel-virt": ["-M", "virt,virtualization=on"] + BARE + ["-cpu", "cortex-a57", "-kernel", "KERNEL"],
}
FIRM = BARE + ["-bios", "FIRMWARE", "-cpu", "cortex-a57"]
MEM2 = [a for n in "01" for a in ("-object", f"memory-backend-ram,id=n{n},size=128M", "-numa", f"node,nodeid={n},memdev=n{n},cpus={n}")]
# With a firmware the machine has more in its tables.
ARM |= {f"fw-{n}": ["-M", m] + FIRM + more for n, m, more in [
    ("bare", "virt", []), ("9.0", "virt-9.0", []), ("6.1", "virt-6.1", ["-smp", "2"]), ("4.1", "virt-4.1", []), ("2.11", "virt-2.11", []), ("2.8", "virt-2.8", []), ("2.6", "virt-2.6", ["-smp", "2"]),
    ("serial", "virt", ["-serial", "null", "-serial", "null"]), ("secure", "virt,secure=on", ["-serial", "null", "-serial", "null"]), ("ras", "virt,ras=on", []), ("tpm", "virt", ["TPM", "tpm-tis-device"]), ("nopmu", "virt", ["-cpu", "cortex-a57,pmu=off"]),
    ("memplug", "virt,gic-version=3", ["-m", "1G,slots=2,maxmem=4G"]), ("dimm", "virt,gic-version=3", ["-m", "1G,slots=2,maxmem=4G", "-object", "memory-backend-ram,id=d,size=1G", "-device", "pc-dimm,memdev=d"]),
    ("nvdimm", "virt,gic-version=3,nvdimm=on", ["-m", "1G,slots=2,maxmem=4G", "-object", "memory-backend-ram,id=d,size=1G", "-device", "nvdimm,memdev=d"]),
    ("sockets", "virt,gic-version=3", ["-smp", "4,sockets=2,cores=2"]), ("threads", "virt,gic-version=3", ["-smp", "8,sockets=2,clusters=1,cores=2,threads=2"]), ("clusters", "virt,gic-version=3", ["-smp", "8,sockets=2,clusters=2,cores=2"]),
    ("9", "virt", ["-smp", "9"]), ("130", "virt,gic-version=3", ["-smp", "130"]), ("300g", "virt,gic-version=3", ["-m", "300G"]), ("6g", "virt", ["-m", "6G"]), ("oem", "virt,x-oem-id=ABCDEF,x-oem-table-id=GHIJKLMN", []),
    ("gic4", "virt,gic-version=4,virtualization=on", ["-cpu", "max"]), ("compact", "virt,gic-version=3,highmem-ecam=off", []), ("nommio", "virt,gic-version=3,highmem-mmio=off", []),
    ("numa", "virt,gic-version=3", ["-m", "256M", "-smp", "2", *MEM2]), ("numa-plug", "virt,gic-version=3", ["-m", "256M,slots=2,maxmem=2G", "-smp", "2", *MEM2]),
    ("pxb", "virt,gic-version=3", ["-device", "pxb-pcie,id=p,bus_nr=128", "-device", "pcie-root-port,id=r,bus=p,chassis=3", "-device", "virtio-rng-pci,bus=r"]),
    ("pxbs", "virt,gic-version=3", ["-m", "256M", "-smp", "2", *MEM2, "-device", "pxb-pcie,id=p,bus_nr=128,numa_node=1", "-device", "pxb-pcie,id=q,bus_nr=64,bus=pcie.0", "-device", "pcie-root-port,id=r,bus=q,chassis=3"]),
    ("smmu-pxb", "virt,gic-version=3,iommu=smmuv3", ["-device", "pxb-pcie,id=p,bus_nr=128", "-device", "pxb-pcie,id=q,bus_nr=64,bypass_iommu=on,bus=pcie.0", "-device", "pcie-root-port,id=r,chassis=3,bus=pcie.0"]),
    ("smmu-past", "virt,gic-version=3,iommu=smmuv3,default-bus-bypass-iommu=on", ["-device", "pxb-pcie,id=p,bus_nr=128"]), ("viot", "virt,gic-version=3", ["-device", "virtio-iommu-pci", "-device", "pxb-pcie,id=p,bus_nr=128"]),
    ("hmat", "virt,gic-version=3,hmat=on", ["-m", "256M", "-smp", "2", *MEM2, "-numa", "hmat-lb,initiator=0,target=0,hierarchy=memory,data-type=access-latency,latency=5"]),
    ("initiator", "virt,gic-version=3", ["-m", "256M", "-object", "memory-backend-ram,id=a,size=256M", "-numa", "node,nodeid=0,memdev=a,cpus=0", "-numa", "node,nodeid=1", "-device", "virtio-rng-pci,id=v", "-object", "acpi-generic-initiator,id=g,pci-dev=v,node=1"]),
]}
# The trees of the same machines in the words of crates/oxhive-engine-tables/examples/arm.rs.
A57, V3 = "model=arm,cortex-a57 ", "gic=3 "
TREES = {
    "virt": "", "virt-bare": "", "virt-v3": V3, "virt-v3-its": "gic=3-", "virt-smp": V3 + A57 + "cpu=0:0.0.0.0 cpu=1:0.0.1.0 cpu=2:0.1.0.0 cpu=3:0.1.1.0", "virt-secure": "secure=on untold=on",
    "virt-virt": V3 + "hypervisor=on calls=smc", "virt-smmu": V3 + "smmu=on", "virt-numa": V3 + "cpu=0:0.0.0.0:0 cpu=1:0.0.1.0:1 memory=0x40000000+0x8000000:0 memory=0x48000000+0x8000000:1 distances=10,20,20,10",
    "virt-memplug": V3 + "cpu=0:0.0.0.0:0 memory=0x40000000+0x40000000:0", "virt-low": "high=off config=0x3f000000+0x1000000", "virt-mte": A57, "virt-tpm": "", "virt-port": V3, "virt-pxb": V3, "virt-9.0": "",
    "tree-serial": "serial=on", "tree-virt2": A57 + "hypervisor=on calls=smc", "tree-virtmax": V3 + A57 + "hypervisor=on calls=smc timer=on", "tree-8.2": V3 + A57 + "hypervisor=on calls=smc",
    "tree-9": V3 + A57 + " ".join(f"cpu={n}:0.0.{n}.0" for n in range(9)), "tree-17": V3 + A57 + " ".join(f"cpu={n % 16 + n // 16 * 256}:0.0.{n}.0" for n in range(17)),
    "tree-130": V3 + A57 + "redistributors=0x4000000000+0x4000000 " + " ".join(f"cpu={n % 16 + n // 16 * 256}:0.0.{n}.0" for n in range(130)), "tree-threads": V3 + A57 + "cpu=0:0.0.0.0 cpu=1:0.0.0.1 cpu=2:1.0.0.0 cpu=3:1.0.0.1",
    "tree-6.1": A57 + "topology=off " + "cpu=0:0.0.0.0 cpu=1:1.0.0.0", "tree-2.8": A57 + "topology=off edges=on config=0x3f000000+0x1000000", "tree-2.6": "model=arm,cortex-a57 counters=off topology=off edges=on config=0x3f000000+0x1000000",
    "tree-6g": A57 + "memory=0x40000000+0x180000000", "tree-secure3": V3 + A57 + "secure=on hypervisor=on calls=smc untold=on cpu=0:0.0.0.0 cpu=1:0.0.1.0",
    "tree-kernel": A57 + "line=a=b initrd=0x44000000+0x1040", "tree-kernel-secure": A57 + "secure=on", "tree-kernel-virt": A57 + "hypervisor=on calls=smc",
}
# What their tables say besides.
ARM_TABLES = {n: "" for n in ("virt", "virt-bare", "virt-v3", "virt-v3-its", "virt-secure", "virt-virt", "virt-smmu", "virt-numa", "virt-low", "virt-mte", "virt-port", "virt-9.0")} | {
    "virt-smp": "clusters=on", "virt-memplug": "area=0x80000000+0x140000000", "virt-pxb": "root=128-128", "virt-tpm": "tpm=0xc000000",
}
LOW = "config=0x3f000000+0x1000000 "
TWO = V3 + A57 + "cpu=0:0.0.0.0:0 cpu=1:0.0.1.0:1 memory=0x40000000+0x8000000:0 memory=0x48000000+0x8000000:1 "
ONE = V3 + A57 + "cpu=0:0.0.0.0:0 memory=0x40000000+0x40000000:0 "
SMP = lambda count, place: " ".join(f"cpu={n}:{place(n)}" for n in range(count))
FIRMWARE = {n: (words, more) for n, words, more in [
    ("bare", "", ""), ("9.0", "", ""), ("6.1", "topology=off cpu=0:0.0.0.0 cpu=1:1.0.0.0", ""), ("4.1", "topology=off", "old"), ("2.11", LOW + "topology=off", "old"), ("2.8", LOW + "topology=off edges=on", "old"),
    ("2.6", LOW + "counters=off topology=off edges=on cpu=0:0.0.0.0 cpu=1:1.0.0.0", "old routes=off"), ("serial", "serial=on", ""), ("secure", "secure=on untold=on calls=none", ""), ("ras", "", "errors=on"), ("tpm", "", "tpm=0xc000000"), ("nopmu", "counters=off", ""),
    ("memplug", ONE, "slots=2 area=0x80000000+0x140000000"), ("dimm", ONE, "slots=2 area=0x80000000+0x140000000"), ("nvdimm", ONE, "slots=2 area=0x80000000+0x140000000 nvdimms=2 module=0:0:0x80000000-0xbfffffff"),
    ("sockets", V3 + SMP(4, lambda n: f"{n // 2}.0.{n % 2}.0"), ""), ("threads", V3 + SMP(8, lambda n: f"{n // 4}.0.{n // 2 % 2}.{n % 2}"), "clusters=on"), ("clusters", V3 + SMP(8, lambda n: f"{n // 4}.{n // 2 % 2}.{n % 2}.0"), "clusters=on"),
    ("9", TREES["tree-9"], ""), ("130", TREES["tree-130"], ""), ("6g", "memory=0x40000000+0x180000000", ""), ("oem", "", "maker=ABCDEF table=GHIJKLMN"), ("gic4", "gic=4 " + "hypervisor=on calls=smc timer=on", ""),
    ("compact", V3 + LOW, ""), ("nommio", V3 + "high=off", ""), ("numa", TWO, ""), ("numa-plug", TWO, "slots=2 area=0x80000000+0xf0000000"), ("pxb", V3, "root=128-128"), ("pxbs", TWO, "root=64-64 root=128-128:1"),
    ("smmu-pxb", V3 + "smmu=on guarded=0-0xff,0x8000-0x80ff", "root=64-64 root=128-128"), ("smmu-past", V3 + "smmu=on guarded=0x8000-0x80ff", "root=128-128"), ("viot", V3 + "iommu=8", "root=128-128 behind=0-0,128-128"),
    ("hmat", TWO, "near=0,0 near=1,1 asks=0,1 asked=0,1 speed=0,0,1000,5,0,0,0"), ("initiator", V3 + "cpu=0:0.0.0.0:0 memory=0x40000000+0x10000000:0", "initiator=1,8"),
]}
TREES |= {f"fw-{n}": A57 + words + ("" if more.startswith("old") else " events=on") for n, (words, more) in FIRMWARE.items()}
ARM_TABLES |= {f"fw-{n}": more.replace("old", "flash=on", 1) if more.startswith("old") else more for n, (_, more) in FIRMWARE.items()}


class Wrong(Exception):
    pass


# The same machines in the words of crates/oxhive-engine-tables/examples/tables.rs. Those that are not here have something that ours does not write yet.
NOWHERE, HIGH = "0xffffffffffffffff", "pci=0xc000000000-0xffffffffff"
SMALL = {n: "microvm " + w for n, w in {
    "microvm-bare": "", "microvm-smp": "cpus=4 isa=clock,serial1", "microvm-usb": "ioapic2=off usb=on", "microvm-pcie": HIGH, "microvm-net": "virtio=22,23",
    "microvm-all": HIGH + " usb=on isa=clock,serial1 virtio=3,23", "microvm-erst": f"{HIGH} errors={NOWHERE}", "microvm-old": "acpi=off ioapic2=off isa=clock,serial1 virtio=7",
}.items()}
GIB1, GIB2 = "low=0x40000000-0xfebfffff", "low=0x80000000-0xfebfffff"
PLUGGED = " slots=3 node=0x0-0x3fffffff area=0x100000000-0x37fffffff"
OURS = {n: "q35 " + w for n, w in {
    "q35-bare": "", "q35-smp4": "cpus=4", "q35-3g": GIB2 + " high=0x140000000-0x93fffffff", "q35-6g": GIB2 + " high=0x200000000-0x9ffffffff", "q35-300g": GIB2 + " high=0x4b80000000-0x537fffffff",
    "q35-9.0": GIB2 + " high=0xa80000000-0x127fffffff", "q35-1.0": "", "q35-5.1": "uid=1 plug=off", "q35-4.0": "uid=1 plug=off cpus=2 cpu=2,0,off",
    "q35-smp-plug": "cpus=3 " + " ".join(f"cpu={n},0,off" for n in range(3, 8)), "q35-smp300": " ".join(f"cpu={n},0,off" for n in range(1, 300)),
    "q35-sparse": "cpus=0 cpu=0,0,on cpu=1,0,on cpu=2,0,on cpu=4,1,on cpu=5,1,on cpu=6,1,off low=0x10000000-0xfebfffff node=0x0-0xfffffff node=",
    "q35-memplug": GIB1 + " high=0x380000000-0xb7fffffff" + PLUGGED, "q35-dimm": GIB1 + " high=0x380000000-0xb7fffffff" + PLUGGED,
    "q35-numa": GIB2 + " high=0x300000000-0xaffffffff slots=2 cpus=0 cpu=0,0,on cpu=1,0,on cpu=2,1,on cpu=3,1,on node=0x0-0x7fffffff node=0x100000000-0x17fffffff distances=10,21,21,10 area=0x180000000-0x2ffffffff",
    "q35-usb": "dev=29.0:fixed dev=29.1:fixed dev=29.2:fixed dev=29.7:fixed", "q35-xhci": "dev=1.0:fixed", "q35-net": "dev=1.0:fixed", "q35-index": "dev=1.0:fixed:7", "q35-cirrus": "dev=1.0:fixed", "q35-vga": "dev=1.0:vga", "q35-qxl": "dev=1.0:fixed", "q35-pcipanic": "dev=1.0:fixed",
    "q35-nosmm": "smm=off", "q35-nohpet": "hpet=off", "q35-nopic": "pic=off", "q35-nosata": "without=fa,fb", "q35-noi8042": "isa=clock", "q35-nosleep": "s3=off s4=off", "q35-native": "plug=off dev=3.0:port",
    "q35-serial1": "isa=clock,serial1,keyboard", "q35-serial4": "isa=clock,serial1,serial2,serial3,serial4,keyboard", "q35-parallel": "isa=clock,parallel,keyboard", "q35-floppy": "isa=clock,keyboard,floppy", "q35-pvpanic": "isa=clock,keyboard,panic",
    "q35-port": "dev=3.0:port", "q35-port-index": "dev=3.0:port dev=3.0/0.0:plugs:9", "q35-ports": "dev=2.0:port dev=2.1:port dev=2.2:port dev=2.3:port dev=2.1/0.0:plugs",
    "q35-bridge": "dev=1.0:bridge", "q35-many": " ".join(f"dev={n}.0:fixed" for n in range(1, 31)), "q35-ours": GIB1 + " cpus=2 isa=clock,serial1,keyboard dev=1.0:fixed dev=2.0:port dev=3.0:fixed",
    "q35-tis": "tpm=tis isa=clock,keyboard,tpm", "q35-crb": "tpm=crb", "q35-tpm12": "tpm=old isa=clock,keyboard,tpm", "q35-noppi": "tpm=tis ppi=off isa=clock,keyboard,tpm", "q35-crbnoppi": "tpm=crb ppi=off",
    "q35-vmgenid": "generation=on", "q35-vmclock": "clock=0xfeffb000", "q35-oem": "maker=OXHIVE model=OXHIVEPC", "q35-sgx-no": "", "q35-smi": "smi=on cpu=1,0,off",
    "q35-order": "dev=5.0:port dev=2.0:port dev=7.0:port dev=3.0:port dev=2.0/0.0:plugs:5",
    "q35-nest": "dev=2.0:port dev=3.0:port dev=3.0/0.0:bridge dev=3.0/0.0/3.0:bridge dev=3.0/0.0/3.0/4.0:plugs:12 dev=3.0/0.0/1.0:bridge dev=4.0:port",
    "q35-switch": "dev=2.0:port dev=2.0/0.0:port dev=2.0/0.0/0.0:port dev=2.0/0.0/1.0:port dev=2.0/0.0/1.0/0.0:plugs",
    "q35-multi": "dev=5.0:fixed dev=5.1:fixed dev=5.3:fixed dev=6.0:fixed:8", "q35-portoff": "dev=3.0:oldport dev=4.0:oldport dev=3.0/0.0:fixed:3 dev=1.0:bridge",
    "q35-indexed": "dev=1.0:vga:3 dev=2.0:port:4 dev=2.1:port:6 dev=2.0/0.1:plugs dev=2.0/0.0:plugs:9", "q35-portfunction": "dev=2.0:port dev=2.0/0.2:plugs",
}.items()} | {n: "pc " + w for n, w in {
    "pc-bare": "", "pc-3g": GIB2.replace("8", "c", 1) + " high=0x100000000-0x17fffffff", "pc-7.2": "", "pc-5.1": "uid=1", "pc-4.0": "uid=1 cpus=2 cpu=2,0,off",
    "pc-6g": GIB2.replace("8", "c", 1) + " high=0x1c0000000-0x23fffffff", "pc-smp-plug": " ".join(f"cpu={n},0,off" for n in range(1, 9)),
    "pc-nosmm": "smm=off", "pc-nosleep": "s3=off s4=off", "pc-noroot": "rootplug=off dev=2.0:bridge", "pc-noplug": "plug=off", "pc-vga": "dev=2.0:vga", "pc-usb": "dev=1.2:plugs",
    "pc-bridge": "dev=2.0:bridge dev=2.0/3.0:plugs", "pc-many": " ".join(f"dev={n}.0:plugs" for n in range(2, 32)), "pc-floppies": "isa=clock,floppy42,keyboard", "pc-floppy288": "isa=clock,floppy-8,keyboard",
    "pc-nest": "dev=5.0:bridge dev=4.0:bridge dev=5.0/2.0:bridge dev=5.0/2.0/6.0:plugs dev=5.0/7.0:bridge",
    "pc-multi": "dev=5.0:plugs dev=5.1:plugs dev=5.3:plugs dev=7.2:plugs dev=8.0:plugs:22 dev=8.1:plugs:23", "pc-indexed": "dev=2.0:vga:3 dev=3.0:bridge:4 dev=4.0:plugs:5",
    "pc-tpm": "tpm=tis isa=clock,floppy,keyboard,tpm",
}.items()}

OURS |= {n: "q35 " + w for n, w in {
    "q35-acpitable": "table=from:TABLE:sig:OXHV:rev:2 table=whole:from:TABLE table=whole:from:TABLE:sig:AB:rev:3:oem_id:ABCDEFGH:oem_table_id:XY:oem_rev:16:asl_compiler_id:ZZZZZZ:asl_compiler_rev:5",
    "q35-slic": "table=from:TABLE:sig:SLIC:oem_id:OXHIVE:oem_table_id:OXHIVEPC:oem_rev:7 table=from:TABLE:sig:OTHR:oem_id:NOBODY",
    "q35-ipmi": "isa=clock,keyboard,kcs", "q35-ipmis": "isa=clock,keyboard,bt", "q35-ipmism": "without=fb dev=31.3:ipmi", "q35-applesmc": "isa=clock,keyboard,smc", "q35-vmbus": "vmbus=7",
    "q35-vtd": "iommu=intel:48:remaps:ports seen=0x0 seen=0xf8 seen=0xfa seen=0xfb", "q35-amdvi": "dev=1.0:fixed iommu=amd:8:remaps seen=0x0 seen=0x8 seen=0xf8 seen=0xfa seen=0xfb", "q35-ivrs0": "dev=1.0:fixed iommu=amd:8:remaps seen=0x0 seen=0x8 seen=0xf8 seen=0xfa seen=0xfb",
    "q35-dmar": "dev=3.0:port dev=3.0/0.0:plugs dev=1.0:fixed iommu=intel:48:remaps seen=0x0 seen=0x8 seen=0x18:port,0,0 seen=0xf8 seen=0xfa seen=0xfb",
    "q35-dmar48": GIB2 + " high=0x200000000-0x9ffffffff root=128-128 dev=1.0:fixed iommu=intel:48:remaps seen=0x0 seen=0x8 seen=0xf8 seen=0xfa seen=0xfb seen=0x8000:port,0,0",
    "q35-ivrs": "dev=1.0:fixed dev=3.0:port dev=3.0/0.0:plugs dev=2.0:bridge dev=2.0/1.0:plugs dev=9.0:port iommu=amd:8:remaps:wide seen=0x0 seen=0x8 seen=0x10:old,0,0 seen=0x18:port,0,0 seen=0x48:port,0,0 seen=0xf8 seen=0xfa seen=0xfb",
    "q35-viot": "dev=1.0:fixed iommu=virtio:8:0-0", "q35-viots": "dev=1.0:fixed dev=2.0:fixed dev=3.0:fixed root=64-64 root=128-128 iommu=virtio:0x18:0-0:64-64",
    "q35-nvdimm": GIB1 + " high=0x240000000-0xa3fffffff slots=2 node=0x0-0x3fffffff area=0x100000000-0x23fffffff nvdimms=2 module=0:0:0x100000000-0x107ffffff",
    "q35-cxl": GIB1 + " high=0x380000000-0xb7fffffff slots=2 node=0x0-0x3fffffff area=0x100000000-0x23fffffff dev=1.0:fixed bridge=12,0x240000000 window=0x250000000-0x34fffffff:256:12",
    "q35-hmat": GIB2 + " cpus=2 node=0x0-0x3fffffff node=0x40000000-0x7fffffff near=0,0 near=1,0 asks=0 asked=0,1 speed=0,0,1000,1,65534 speed=0,3,1,65534,32767 cache=0,10240,1,1,1,1,8",
    "q35-init": "low=0x10000000-0xfebfffff dev=1.0:fixed node=0x0-0xfffffff node= initiator=1,8",
}.items()}


# The machines whose SMBIOS is compared, in the words of `examples/smbios.rs`. What is asked with -smbios and -uuid is taken from CASES.
HALVES = "area=0x0-0x7fffffff area=0x100000000-"
BIOS = {
    "q35-bare": "", "bios-types": "card=n,8", "bios-slot": "", "bios-32": "entry=32 sockets=3 cores=2 features=0x178bfbfd memory=6144 " + HALVES + "0x1ffffffff",
    "bios-64": "entry=64 cores=6 threads=2 features=0x178bfbfd memory=6144 " + HALVES + "0x1ffffffff", "bios-300": "entry=64 cores=300 features=0x178bfbfd",
    "q35-300g": "memory=307200 " + HALVES + "0x4b7fffffff", "q35-9.0": "version=pc-q35-9.0 module=16384 memory=40960 " + HALVES + "0xa7fffffff",
    "q35-ipmi": "ipmi=1,0xca2,on,5", "q35-ipmis": "ipmi=3,0xe4,on,0", "q35-ipmism": "ipmi=4,0,off,0", "q35-numa": "cores=4 features=0x178bfbfd memory=4096 " + HALVES + "0x17fffffff", "q35-memplug": "memory=1024",
    "pc-bare": "version=pc-i440fx-10.0", "pc-5.1": "version=pc-i440fx-5.1 signature=0x663",
}


class Guest:
    """One machine, with QMP by its input and output and, if nothing runs in it, qtest by a socket."""

    def __init__(self, program, args, at, boot):
        import socket
        self.rest, self.at, self.qt = b"", at, None
        args = list(args)
        if "TPM" in args:
            n = args.index("TPM")
            os.makedirs(f"{at}/tpm", exist_ok=True)
            self.tpm = subprocess.Popen(["swtpm", "socket", *(["--tpm2"] if "12" not in args[n + 1] else []), "--tpmstate", f"dir={at}/tpm", "--ctrl", f"type=unixio,path={at}/tpm.sock"], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
            time.sleep(1)
            args[n:n + 2] = ["-chardev", f"socket,id=ct,path={at}/tpm.sock", "-tpmdev", "emulator,id=t,chardev=ct", "-device", args[n + 1].replace("12", "") + ",tpmdev=t"]
        if any("drive=d" in a for a in args):
            args += ["-blockdev", "null-co,node-name=d,read-zeroes=on"]
        how = ["-accel", "kvm" if os.path.exists("/dev/kvm") else "tcg"] if boot else ["-accel", "tcg", "-S", "-qtest", f"unix:{at}/qt"]
        if not boot:
            s = socket.socket(socket.AF_UNIX)
            s.bind(f"{at}/qt")
            s.listen(1)
            s.settimeout(60)
        self.p = subprocess.Popen([program, *how, "-display", "none", "-qmp", "stdio", *([] if "-serial" in args or "-nodefaults" in args else ["-serial", "null"]), "-monitor", "none", *args], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=open(f"{at}/said", "wb"))
        if not boot:
            while True:
                if self.p.poll() is not None:
                    raise Wrong(open(f"{at}/said").read()[-600:])
                if select.select([s], [], [], 0.2)[0]:
                    break
            self.qt = s.accept()[0].makefile("rwb")
        self.line()
        self("qmp_capabilities")

    def line(self):
        while b"\n" not in self.rest:
            if not select.select([self.p.stdout], [], [], 60)[0]:
                raise Wrong("it did not answer in time")
            new = os.read(self.p.stdout.fileno(), 1 << 20)
            if not new:
                raise Wrong(open(f"{self.at}/said").read()[-600:])
            self.rest += new
        line, self.rest = self.rest.split(b"\n", 1)
        return json.loads(line)

    def __call__(self, order, **arguments):
        self.p.stdin.write(json.dumps({"execute": order, "arguments": arguments}).encode() + b"\n")
        self.p.stdin.flush()
        while True:
            a = self.line()
            if "error" in a:
                raise Wrong(a["error"]["desc"])
            if "return" in a:
                return a["return"]

    def q(self, words):
        self.qt.write(words.encode() + b"\n")
        self.qt.flush()
        while True:
            a = self.qt.readline().decode().split()
            if not a:
                raise Wrong(open(f"{self.at}/said").read()[-600:])
            if a[0] != "IRQ":
                if a[0] != "OK":
                    raise Wrong(f"{words}: {a}")
                return a[1] if len(a) > 1 else ""

    def end(self):
        self.p.kill()
        self.p.wait()
        if hasattr(self, "tpm"):
            self.tpm.kill()


def agree(g):
    """As the firmware does: it writes what it wants of the SMI, and reads whether it is well."""
    def order(key, control, size, data):
        g.q(f"write 0x1000 16 0x{struct.pack('>IIQ', key << 16 | 8 | control, size, data).hex()}")
        g.q(f"outl 0x518 {struct.unpack('<I', struct.pack('>I', 0x1000))[0]:#x}")

    order(0x19, 2, 4 + 64 * 64, 0x100000)
    listed = bytes.fromhex(g.q(f"read 0x100004 {64 * 64}")[2:])
    keys = {listed[n + 8:n + 64].split(b"\0")[0]: struct.unpack_from(">H", listed, n + 4)[0] for n in range(0, len(listed), 64)}
    order(keys[b"etc/smi/supported-features"], 2, 8, 0x200000)
    order(keys[b"etc/smi/requested-features"], 0x10, 8, 0x200000)
    order(keys[b"etc/smi/features-ok"], 2, 1, 0x200000)
    if g.q("read 0x200000 1") != "0x01":
        raise Wrong("what was asked of the SMI was refused")


def firmware_files(g, mmio):
    """Every file of fw_cfg, by its DMA."""
    order, data = (0x40001000, 0x40100000) if mmio else (0x1000, 0x100000)

    def read(key, size):
        g.q(f"write {order:#x} 16 0x{struct.pack('>IIQ', key << 16 | 0xA, size, data).hex()}")
        g.q(f"writeq {mmio + 16:#x} {struct.unpack('<Q', struct.pack('>Q', order))[0]:#x}" if mmio else f"outl 0x518 {struct.unpack('<I', struct.pack('>I', order))[0]:#x}")
        if g.q(f"read {order:#x} 4") != "0x00000000":
            raise Wrong(f"key {key:#x} was not read")
        return bytes.fromhex(g.q(f"read {data:#x} {size:#x}")[2:])

    many = struct.unpack(">I", read(0x19, 4))[0]
    listed = read(0x19, 4 + many * 64)[4:]
    out = {}
    for n in range(many):
        size, key, _, name = struct.unpack(">IHH56s", listed[n * 64:][:64])
        name = name.split(b"\0")[0].decode()
        if 0 < size <= 1 << 22 and not name.startswith(("vgaroms", "genroms")):
            out[name] = read(key, size)
    for key, size in ((3, 8), (5, 2), (0xD, 8), (0xF, 2), (0x8000, 16), (0x8001, 512), (0x8002, 4), (0x8004, 121)):
        out[f"key-{key:04x}"] = read(key, size)
    return out


def in_memory(g, at):
    """The tables that the firmware left in the memory: {name: bytes}, with their addresses in `where`."""
    def read(where, size):
        g("pmemsave", val=where, size=size, filename=f"{at}/piece")
        return open(f"{at}/piece", "rb").read()

    end = time.monotonic() + 90
    while True:
        low = read(0xE0000, 0x20000)
        at_ = next((n for n in range(0, len(low), 16) if low[n:n + 8] == b"RSD PTR " and sum(low[n:n + 20]) & 255 == 0), None)
        if at_ is not None:
            break
        if time.monotonic() > end:
            raise Wrong("the firmware left no tables")
        time.sleep(0.5)
    # Until it has gone on to look for something to start.
    time.sleep(3)
    out, where = {}, {}
    root = low[at_:at_ + 36]
    out["RSDP"] = root[:20 if root[15] == 0 else 36]
    first, wide = (struct.unpack_from("<Q", root, 24)[0], 8) if root[15] else (struct.unpack_from("<I", root, 16)[0], 4)

    def table(a):
        head = read(a, 8)
        body = read(a, struct.unpack_from("<I", head, 4)[0])
        name = head[:4].decode("latin-1")
        n = sum(k.split(".")[0] == name for k in out)
        name += f".{n}" if n else ""
        out[name], where[name] = body, a
        return body

    whole = table(first)[36:]
    for a in struct.unpack(f"<{len(whole) // wide}{'Q' if wide == 8 else 'I'}", whole):
        body = table(a)
        if body[:4] == b"FACP":
            for place in (36, 40):
                if other := struct.unpack_from("<I", body, place)[0]:
                    table(other)
    return out, where


def split(tables):
    """The tables that are one after another in a file."""
    out, n = {}, 0
    while n + 8 <= len(tables):
        size = struct.unpack_from("<I", tables, n + 4)[0]
        if not tables[n:n + 4].strip(b"\0"):
            n += 64 - n % 64 if tables[n:].strip(b"\0") else len(tables)
            continue
        name = tables[n:n + 4].decode("latin-1").replace("\0", "_")
        k = sum(x.split(".")[0] == name for x in out)
        out[name + (f".{k}" if k else "")] = tables[n:n + size]
        n += max(size, 8)
    return out


def text(folder):
    if shutil.which("iasl"):
        for f in sorted(os.listdir(folder)):
            if f.endswith(".aml"):
                subprocess.run(["iasl", "-vs", "-d", f], cwd=folder, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)


def kernel(at):
    """Something that is taken for a kernel: a header of Linux and nothing."""
    with open(f"{at}/kernel", "wb") as f:
        f.write(struct.pack("<IIQQQQQQII", 0x14000000, 0, 0, 0x10000, 0, 0, 0, 0, 0x644D5241, 0) + bytes(4096))
    return f"{at}/kernel"


def own_table(at):
    """A table of the user, with a header that says less than what there is."""
    with open(f"{at}/table", "wb") as f:
        f.write(b"MINE" + struct.pack("<IBB", 40, 7, 0) + b"MAKER.MODEL..." + struct.pack("<I4sI", 9, b"WHO.", 8) + bytes(range(16)))
    return f"{at}/table"


def trees(program, folder):
    """Our device trees of those machines, and whether they say the same in the same order."""
    import tree
    same = 0
    for name, words in TREES.items():
        try:
            theirs = tree.show(open(f"{folder}/{name}/tree.dtb", "rb").read())
        except OSError:
            print(f"{name}: the original did not give any")
            continue
        subprocess.run([program, f"{folder}/{name}/ours.dtb", *words.split()], check=True)
        mine = tree.show(open(f"{folder}/{name}/ours.dtb", "rb").read())
        same += theirs == mine
        if theirs != mine:
            print(f"{name}: DIFFERENT")
            for line in list(difflib.unified_diff(theirs, mine, "original", "ours", n=1, lineterm=""))[2:26]:
                print("  " + line[:300])
    print(f"{same} of {len(TREES)} machines have the same tree")
    for name, more in ARM_TABLES.items():
        subprocess.run([program, "/dev/null", *TREES.get(name, "").split(), *more.split(), f"tables={folder}/ours/{name}"], check=True)
    compare(folder, f"{folder}/ours", ARM_TABLES)


OURS |= SMALL | {
    "q35-erst": f"q35 dev=1.0:fixed errors={NOWHERE}", "q35-pxb": "q35 root=128-128 dev=1.0:fixed", "q35-pxbnone": "q35 root=128-128 dev=1.0:fixed", "pc-pxb": "pc root=128-128 dev=2.0:fixed",
    "q35-pxbs": "q35 cpus=2 node=0x0-0x7ffffff node=0x8000000-0xfffffff low=0x10000000-0xfebfffff root=64-64 root=128-128:1 dev=1.0:fixed dev=2.0:fixed", "pc-pxbs": "pc root=64-64 root=128-128 dev=2.0:fixed dev=3.0:fixed",
}


def case(program, folder, name, boot):
    out = f"{folder}/{name}{'.boot' if boot else ''}"
    os.makedirs(out, exist_ok=True)
    with tempfile.TemporaryDirectory() as at:
        g = None
        try:
            arm = "aarch64" in program
            tree = name.startswith("tree-")
            args = [kernel(at) if a in ("KERNEL", "FIRMWARE") else a for a in (ARM if arm else CASES)[name]]
            args = [a.replace("=TABLE", "=" + own_table(at)) if "=TABLE" in a else a for a in args]
            if arm:
                subprocess.run([program, "-display", "none", "-serial", "null", "-monitor", "none", *args[:1], args[1] + f",dumpdtb={out}/tree.dtb", *[a for a in args[2:] if a not in ("TPM", "tpm-tis-device")]], stdin=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=60)
            if tree:
                return f"{name}: {'its tree' if os.path.exists(f'{out}/tree.dtb') else 'WRONG, no tree'}"
            g = Guest(program, args, at, boot)
            more = {}
            if boot:
                tables, more["where"] = in_memory(g, at)
                files = {}
            else:
                if name.startswith("q35") or name.startswith("bios"):
                    g.q("outl 0xcf8 0x80000060")
                    g.q("outl 0xcfc 0xb0000001")
                if name.endswith("-smi"):
                    # The firmware takes the three things that it is offered about SMI.
                    agree(g)
                files = firmware_files(g, 0x09020000 if arm else 0)
                tables = split(files.get("etc/acpi/tables", b""))
            for n, b in files.items():
                open(f"{out}/{n.replace('/', '_')}", "wb").write(b)
            for n, b in tables.items():
                open(f"{out}/{n}.aml", "wb").write(b)
            for what in ("query-pci", "query-hotpluggable-cpus", "query-memory-size-summary"):
                try:
                    more[what] = g(what)
                except Wrong:
                    pass
            for what in ("info mtree -f", "info qtree"):
                more[what] = g("human-monitor-command", **{"command-line": what}).replace("\r", "")
            json.dump({"args": args, **more}, open(f"{out}/machine.json", "w"), indent=1)
            text(out)
            return f"{name}{' (boot)' if boot else ''}: " + " ".join(f"{n}:{len(b)}" for n, b in tables.items())
        except (Wrong, OSError, subprocess.SubprocessError) as e:
            open(f"{out}/wrong", "w").write(str(e))
            return f"{name}: WRONG {str(e).strip()[-300:]}"
        finally:
            if g:
                g.end()


def ours(program, folder):
    """Our tables for those machines, by `examples/tables.rs`."""
    for name, words in OURS.items():
        os.makedirs(folder, exist_ok=True)
        kind, *words = words.replace(":TABLE", ":" + own_table(folder)).split()
        said = subprocess.run([program, f"{folder}/{name}", kind, *words], capture_output=True, text=True)
        if said.returncode:
            sys.exit(f"{name}: {said.stderr}")


def our_bios(program, folder):
    """Our SMBIOS for those machines, by `examples/smbios.rs`."""
    for name, words in BIOS.items():
        args = CASES[name]
        asked = [("uuid=" if a == "-uuid" else "") + b for a, b in zip(args, args[1:]) if a in ("-uuid", "-smbios")]
        product = ["product=Standard PC (i440FX + PIIX, 1996)"] if name.startswith("pc") else []
        said = subprocess.run([program, f"{folder}/{name}", *words.split(), *product, *asked], capture_output=True, text=True)
        if said.returncode:
            sys.exit(f"{name}: {said.stderr}")


def compare_bios(original, folder):
    """Byte by byte, and where the first difference is."""
    wrong = 0
    for name in BIOS:
        said = "equal"
        for f in ("etc_smbios_smbios-anchor", "etc_smbios_smbios-tables"):
            if not os.path.exists(f"{original}/{name}/{f}"):
                said = "the original did not give any"
                break
            a, b = (open(f"{d}/{name}/{f}", "rb").read() for d in (original, folder))
            if a != b:
                n = next((n for n, (x, y) in enumerate(zip(a, b)) if x != y), min(len(a), len(b)))
                n = max(n - 8, 0)
                said = f"DIFFERENT\n  {f} from {n:#x}\n  original {a[n:n + 64].hex()}\n  ours     {b[n:n + 64].hex()}"
                break
        print(f"{name}: {said}")
        wrong += said != "equal"
    print(f"{len(BIOS) - wrong} of {len(BIOS)} machines have the same SMBIOS")
    sys.exit(wrong > 0)


# Where the original is wrong and ours is not equal on purpose.
BETTER = {
    "virt-v3-its": "the original tells an ITS that the machine does not have",
    "q35-cxl": "the original tells a range under 4 GiB that ends before it begins",
}


def compare(original, folder, only=OURS):
    """Byte by byte, and of the first table that differs, its first pieces that do."""
    import aml
    wrong = better = 0
    for name in only:
        found = []
        if os.path.exists(f"{folder}/{name}/etc_fdt") and os.path.exists(f"{original}/{name}/etc_fdt"):
            import tree
            a, b = (tree.show(open(f"{d}/{name}/etc_fdt", "rb").read()) for d in (original, folder))
            found += list(difflib.unified_diff(a, b, "original", "ours", n=1, lineterm=""))[:24]
        elif os.path.exists(f"{folder}/{name}/etc_fdt"):
            found.append("the original did not give its tree")
        if name.endswith("-old"):
            print(f"{name}: " + ("equal" if not found else "\n  ".join(["DIFFERENT", *found])))
            wrong += bool(found)
            continue
        if not os.path.exists(f"{original}/{name}/etc_acpi_tables"):
            print(f"{name}: the original did not give any")
            wrong += 1
            continue
        for f in ("etc_acpi_tables", "etc_acpi_rsdp", "etc_table-loader"):
            a, b = (open(f"{d}/{name}/{f}", "rb").read() for d in (original, folder))
            if a == b:
                continue
            found.append(f)
            if f != "etc_acpi_tables":
                continue
            x, y = split(a), split(b)
            for t in dict.fromkeys([*x, *y]):
                if x.get(t) == y.get(t):
                    continue
                if t[:4] in ("DSDT", "SSDT") and t in x and t in y:
                    found += [d for d in difflib.unified_diff("\n".join(aml.show(x[t])).split("\n"), "\n".join(aml.show(y[t])).split("\n"), "original " + t, "ours", lineterm="", n=1)][:24]
                else:
                    found += [f"{t}", "  original " + x.get(t, b"").hex(), "  ours     " + y.get(t, b"").hex()]
                break
        why = BETTER.get(name)
        print(f"{name}: " + ("equal" if not found else "\n  ".join([f"ours is better: {why}" if why else "DIFFERENT", *found])))
        better += bool(found and why)
        wrong += bool(found and not why)
    print(f"{len(only) - wrong - better} of {len(only)} machines have the same bytes" + (f", and in {better} ours is better" if better else ""))
    sys.exit(wrong > 0)


def main():
    if sys.argv[1] == "names":
        return print(*dict.fromkeys([*OURS, *BIOS]), sep="\n")
    if sys.argv[1] == "ours":
        return ours(*sys.argv[2:])
    if sys.argv[1] == "compare":
        return compare(*sys.argv[2:])
    if sys.argv[1] == "trees":
        return trees(*sys.argv[2:])
    if sys.argv[1] == "our-bios":
        return our_bios(*sys.argv[2:])
    if sys.argv[1] == "compare-bios":
        return compare_bios(*sys.argv[2:])
    program, folder, *only = sys.argv[1:]
    jobs = [(n, False) for n in ARM] if "aarch64" in program else [(n, False) for n in CASES] + [(n, True) for n in BOOTS]
    with concurrent.futures.ThreadPoolExecutor(os.cpu_count()) as pool:
        for said in pool.map(lambda j: case(program, folder, *j), [j for j in jobs if not only or j[0] in only]):
            print(said, flush=True)


if __name__ == "__main__":
    main()
