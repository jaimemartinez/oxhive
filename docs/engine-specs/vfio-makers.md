# Cards of the node that need something of their own

Goes with [vfio-pci.md](vfio-pci.md). Read, not seen running: each needs its card. The numbers of vendor and device are those that the guest sees, after `x-pci-*`.

## 1. Second doors to the configuration space

Many cards let their own configuration space be read through their BARs or ports. There the driver of the guest would see the addresses of the node, so those doors have to give what the guest sees in the configuration space itself, and what is written there has to go the same way as a write to it. Three shapes:

- **Mirror**: a piece of a BAR that is the space. A read is also made on the card, and what it gives is dropped.
- **Window**: an address and a data register. A write of the address goes to the card too; if it falls in the range, the data register is the space at that offset, until another address is written. The data register is always read on the card.
- What is in no range goes to the card as it is.

| Card | Where | What |
|---|---|---|
| AMD (0x1002), with VGA given and BAR 2 of 64 bits | BAR 2 + 0x4000, 256 bytes | Mirror |
| AMD, with VGA given and BAR 4 of ports | BAR 4: address 0, data 4 | Window: 0x4000 and up, as long as the space is |
| AMD, with VGA given and BAR 4 of ports, 256 bytes or more | Port 0x3C3, only read | The second byte of BAR 4 as the guest sees it |
| NVIDIA (0x10DE), a screen card (class 0x0300) | BAR 0 + 0x88000, as long as the space is | Mirror |
| The same, with VGA given | BAR 0 + 0x1800, 256 bytes | Mirror |
| NVIDIA, with VGA given and BAR 5 of ports | BAR 5: address 8, data 0xC | Window: 0x1800 (256) and 0x88000 (all). Only while bit 0 of both registers 0 and 4 is 1; those two also go to the card |
| NVIDIA, with VGA given and a BAR 1 | Ports 0x3D4 and 0x3D0 | In order: 0x338 to 0x3D4; the offset to 0x3D0; 0x538 (will read) or 0x738 (will write) to 0x3D4; then 0x3D0 is the data, if the offset is 0x1800 to 0x18FF. Any other step begins again. The steps go to the card too |

`x-no-geforce-quirks` takes away those of NVIDIA.

**The end of an interrupt in NVIDIA.** Its driver says that it has attended to an MSI with a write in a mirror, at the first two bytes of the capability of MSI: those writes go also to the card. Because it does so at every interrupt, a write that repeats (the same place past byte 0x40, size and value, ten times running) is handed to KVM with an `ioeventfd`, that goes straight to the card if the kernel can (`VFIO_DEVICE_IOEVENTFD`), or else through us. Up to ten for each mirror; beyond, one warning and no more are made. In a reset all of them are taken out and the count begins again. `x-no-kvm-ioeventfd` and `x-no-vfio-ioeventfd` turn it off.

**Realtek 0x10EC:0x8168.** BAR 2 has a door to its MSI-X table: 0x74 is the address and 0x70 the data, of 4 bytes. If bits 16–30 of the address are 1, it is the table: bits 0–11 are the offset. With bit 31 it writes there what 0x70 last had; without, 0x70 then reads from there. Until another address is written, 0x74 reads what was written with bit 31 the other way round, which is how the card says that it is done. It has to be the table of the guest and never that of the card; a write of it does not go to the card. Only whole words of 4 inside the table that there is: outside, a write does nothing and a read gives 0.

## 2. Capabilities that are added

**`x-nv-gpudirect-clique`**, 0 to 15, for NVIDIA cards of any screen class: cards with the same number can reach each other. A capability of the vendor (id 9) of 8 bytes: length 8, `P2P`, the number in bits 3–6 of the next, and 0. At 0xC8, or at 0xD4 if there is already one there; with both taken, or in another card, the machine does not start. It goes by the public paper of NVIDIA on virtual P2P.

**Intel VMD** 0x201D, 0x467F, 0x4C3D and 0x9A0B: a capability of the vendor at 0xE8 of 24 bytes: length 24, version 1, `0x53484457`, and the 16 bytes of BARs 2 to 5 as the node has them, because its driver has to put them in the bridges behind it. This gives the guest addresses of the node, on purpose; no other card does.

## 3. Reset of some AMD

Bonaire (0x6649, 0x6650, 0x6651, 0x6658, 0x665C, 0x665D) and Hawaii (0x67A0, 0x67A1, 0x67A2, 0x67A8, 0x67A9, 0x67AA, 0x67B0, 0x67B1, 0x67B8, 0x67B9, 0x67BA, 0x67BE) do not come back from a reset of the bus. If the kernel has no reset for them, a special one is tried first, that the driver `radeon` of Linux documents: through the pair of registers 0x200 (which) and 0x204 (value) of BAR 5. Only memory is on in the command register meanwhile, and at the end nothing is.

1. If its small processor is not running (0x80000004 with bit 0, or 0x80000370 under 0x20100), this way is not possible and the others are tried.
2. Only the graphics have to be reset: if bit 1 of 0xC0000010 is the same as bit 6 of 0xC00C0000, the first is turned round.
3. 0x39D5E86B at 0x7C of the configuration space; 100 µs; then until 0x5428 of BAR 5 is not all ones, at most 100,000 times at 1 µs. That wait must not hold back the rest of the machine.
4. Bit 0 of 0x80000000 is set, and that of 0x80000004.

**Broadcom 0x14E4:0x168E**: its ROM is not shown, because the guest hangs in it, unless `romfile` or `rombar=1` is given.

## 4. The screen inside Intel's processors

Vendor 0x8086, class 0x0300. The generation comes from the device:

| Device | |
|---|---|
| 0x0A84, 0x1A84, 0x1A85, 0x5A84, 0x5A85 | 9 (looked at first) |
| 0x01xx | 6 |
| 0x04xx, 0x0Axx, 0x0Cxx, 0x0Dxx, 0x0Fxx | 7 |
| 0x16xx, 0x22xx | 8 |
| 0x19xx, 0x31xx, 0x59xx, 0x3Exx, 0x9Bxx | 9 |
| 0x8Axx, 0x45xx, 0x4Exx | 11 |
| 0x9Axx, 0x4Cxx, 0x46xx, 0xA7xx | 12 |
| Another | Nothing of this section, with a warning |

**Its own memory.** It uses a piece that the firmware sets apart. The guest's firmware does it: the file `etc/igd-bdsm-size` of `fw_cfg` has the size, 8 bytes little endian, and it writes where it has put it, aligned to 1 MiB and under 4 GiB, at 0x5C (4 bytes; from generation 11, 0xC0 and 8 bytes). That register begins at 0 and is ours. The size is in 0x50, that the guest only reads: bits 3–7 up to generation 7, 8–15 from 8 on, in units of 32 MiB; from 9 on, 0xF0 and more are (N − 0xEF) × 4 MiB. `x-igd-gms=N` puts another, up to 0x10 and 0x40; more is told and left as it was.

0x50 and that register are also mirrored in BAR 0, at 0x108040 (2 bytes) and 0x1080C0 (4 or 8).

**What tells the driver which outputs there are** (OpRegion): with `x-igd-opregion=on`, the kernel gives it as a region of the card, and goes in the file `etc/igd-opregion`; the firmware copies it into memory and writes the address at 0xFC, that begins at 0 and is ours. Not in a card put in while it runs. The same for a mediated one of Intel, and it is all that those get.

**The bridge.** With `x-igd-lpc=on`, a `vfio-pci-igd-lpc-bridge` at 00:1f.0 (it can be made before by who starts the machine; anywhere else it is refused) takes from that of the node vendor, device, revision and the two of the subsystem; and the host bridge of the machine takes revision and those of the subsystem. If 1f.0 has another thing, as in q35, it is an error; also if the kernel does not give them.

**The old way** (`x-igd-legacy-mode`: auto, on, off): everything to start from its own BIOS ROM: the three above and the VGA addresses. It needs `pc`, the card at 00:02.0, a ROM (its own or `romfile`), and VGA not turned off (bit 1 of 0x50). In auto it is done if it is `pc` and the place is that; what is missing is told and it goes on without. With `on`, what is missing does not let it start.

**Its ROM**, generations 6 to 9 with VGA given, when it is an old one (0xAA55, and `PCIR` with code 0): it keeps in itself the address of the memory of the node. The place is found by the routine that uses it, 19 bytes: `66 2E 83 3E LL HH 00 74 07 66 2E A1 LL HH EB 0F B8 5E 10`, with the same HHLL twice. If there is exactly one, the 4 bytes at HHLL become 0 and byte 6 is put right for the sum.

## 5. The screen of a mediated card

`display=on` or `auto`. The kernel is asked (`VFIO_DEVICE_QUERY_GFX_PLANE`) which way it has, in this order: buffers of the graphics card (`dmabuf`), and memory. Without any, `auto` goes on without a screen and `on` is an error.

- **Buffers.** At each refresh the main plane and that of the pointer are asked for. A buffer that was seen before, by its number, is used again; a new one is asked for. The last five are kept and the older ones closed. The pointer has its place and its hot point; 0xFFFFFFFF in it is that there is none. The console has to be able to show such buffers; if not, it is an error at the start.
- **Memory.** The plane says region, size, format and bytes in a line. It is mapped and shown; if the region changes it is mapped again. What the plane says has to fit in the region. The whole screen is given as changed each time.
- **While there is no plane**, with `ramfb=on`, that is what is seen, until the driver of the guest starts.
- In a reset what is shown is taken away and all the buffers closed.

**The monitor**, if the kernel has the region of EDID: `xres` and `yres` are the size that is preferred, by itself the greatest that the card has. At each change of size of the window: the link goes down, a new EDID is written with its size, not over what the card says nor longer than its place, and 100 ms later the link goes up. A window of 0 leaves it down.

When the machine moves, only `ramfb` goes from here.
