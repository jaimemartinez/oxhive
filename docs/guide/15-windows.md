# Windows

[Español](es/15-windows.md)

At the end of this chapter you will have a machine with Windows Server or Windows 11 whose network, screen, clipboard and backups
work as they should, and you will know why each piece is needed. Before it, read [Machines](10-machines.md). You also need
two discs, which Oxhive does not include: that of Windows, with a licence or for evaluation, and that of the VirtIO drivers.

## What is different about Windows

A Linux of today already knows that it can run in a virtual machine. It carries the drivers for the disks and the network
cards that a node makes for it. Windows does not. Its installer knows the hardware of ordinary computers, and what
it lacks is brought by you, in a second disc.

There are two halves, and each one is done by somebody else.

![Four pieces go inside Windows: network driver, screen driver, SPICE agent and guest agent. The node does the rest](img/15-pieces.svg)

**Inside the machine** you install four pieces. All of them are in the VirtIO disc.

- The **network driver**. Windows is installed with an Intel card, which it knows. With this driver it can have the VirtIO one, which is faster.
- The **screen driver**, and a small helper, `vgpusrv`. With both, the desktop takes the size of your window.
- The **SPICE agent**. It shares the clipboard and receives the files that you drop on the screen.
- The **guest agent**. It tells the node the name of the system and its addresses, and is asked to put the files at rest before a backup.

**Outside the machine**, the node tells Windows that it runs in a virtual machine. Then Windows waits, reads the clock and wakes its
processors in a way that costs the node much less. In Oxhive this comes with choosing a Windows in **System**, and
a new machine for Windows has it already.

![Prepared for Windows, a start uses 117 and 127 seconds of processor. Not prepared, 433 and 466](img/15-prepared.svg)

These are two starts of each kind, of Windows Server 2025 with 3 cores and 3 GiB, always from the same disk. Take them as approximate. The node was
itself a virtual machine and others were working on it. The disk did not become faster, and the network was not
measured. [Machines with Windows](../WINDOWS.md) has all the figures.

## Get the two discs

1. **Windows.** Download the ISO file from Microsoft. The evaluation of Windows Server and of Windows 11 Enterprise is enough to learn. It ends
   after some months.
2. **VirtIO.** Download the ISO called `virtio-win` from [the page of its authors](https://github.com/virtio-win/virtio-win-pkg-scripts).
   Oxhive neither carries it nor downloads it: it has its own licences, and its page wants people and not programs.

Upload both in **Images**, **Installation discs**. If the author publishes a SHA-256, write it there: a file that arrives with another one is not kept.

## Create the machine

Press **New machine…** and choose the disc of Windows in **Install from**. Look at **System** before going on. Oxhive guesses it from the name of
the file, and the names of some evaluation discs do not say which system they are. If it says another one, write `windows` there and choose the right one.

![The dialog of a new machine for Windows Server, with a SATA disk, UEFI and Secure Boot chosen by the system](img/15-new-machine.png)

**System** fills in the rest:

| | Windows 11 | Windows Server | Windows 10 |
|---|---|---|---|
| Processor | 4 cores | 4 cores | 2 cores |
| Memory | 8 GiB | 8 GiB | 4 GiB |
| Disk | 80 GiB, SATA | 80 GiB, SATA | 64 GiB, SATA |
| Firmware | UEFI | UEFI | UEFI |
| Secure Boot | On | On | Off |
| TPM 2.0 | On | Off | Off |
| Network card | Intel e1000e | Intel e1000e | Intel e1000e |
| Sound card | Yes | No | Yes |

If the node has less than that, the dialog offers what there is. These are good values to begin with, not the least that works. Microsoft asks for
[2 cores, 4 GB of memory, 64 GB of disk, Secure Boot and TPM 2.0](https://learn.microsoft.com/en-us/windows/whats-new/windows-11-requirements) for Windows 11, and for
[2 GB of memory and 32 GB of disk](https://learn.microsoft.com/en-us/windows-server/get-started/hardware-requirements) for Windows Server 2025, with 4 GB of memory recommended if it has a desktop (both pages read in December 2026).

### Why SATA, and what it costs

The disk of a machine can be connected in two ways. **VirtIO** is the fast one, made for virtual machines. **SATA** is that of an ordinary computer.
The installer of Windows has no driver for VirtIO, so with a VirtIO disk it finds nothing to install on. With SATA it works at once, and that is
what the dialog proposes.

For most uses, leave SATA for the system. It [can go to VirtIO later](#move-the-system-to-virtio). If the machine will work hard with its disk, as a database does, add a second disk for the
data, connected as VirtIO, once the drivers are installed. Oxhive adds and takes away disks like that while a machine runs: see [A data disk while it runs](#a-data-disk-while-it-runs).

## Install Windows

1. Press **Create and start**. The screen of the machine opens.
2. Click on the screen and wait for this line. Then press a key, once.

   ```text
   Press any key to boot from CD or DVD......
   ```

   You have a few seconds. If they pass, the screen ends in `BdsDxe: No bootable option or device was found.` Nothing is broken: choose
   **Reset…** in the menu of the machine and be ready this time.

   If you press more than once, a menu called **Windows Boot Manager** may appear. Press Enter in it.
3. The disc loads. On a busy node it can take several minutes, first with a bar and then with a logo.
4. Choose the language and then the keyboard. The keyboard has to be that of the machine, and it should be the one that you have in your hands: Oxhive sends
   which key you pressed, and Windows decides what it writes.
5. In **Select setup option** leave **Install Windows Server** and tick **I agree everything will be deleted**. It speaks of the disk of this
   machine, which is empty. It cannot reach the drives of the node, nor those of other machines.
6. Then come the edition, the licence of Microsoft and the disk. For a server with a desktop, choose an edition that says **Desktop
   Experience**: without those words there is only a command line. In the list of disks there is one, with the size that you gave it.
7. Windows copies its files and restarts by itself. It goes on from the disk, because a new machine tries the disk first and the disc after it. If it offers again to
   boot from the disc, press nothing.

We watched steps 1 to 5 with Windows Server 2025, in a machine that tried the disc first. We have not pressed our way through steps 6 and 7. What comes after them
was done with Windows 10 and 11 and with Windows Server 2016, 2019, 2022 and 2025, installed from their evaluation discs on a SATA disk with a file of answers in place of a person.
[Machines with Windows](../WINDOWS.md#from-their-disc) says what was tried in each one.

### Windows 11 asks for a network

The installer of Windows 11 wants to be connected. With the card that the dialog proposes, Intel e1000e, it is: Windows brings its driver. If you chose VirtIO, press **Change or eject…** in **Hardware**, beside
**Disc in the drive**, and put in the VirtIO disc. In the installer, choose to install a driver and look in the folder `NetKVM\w11\amd64` of the disc.

The Windows 11 that we installed had a file of answers that told it not to wait for a network, so we have not seen that question.

## Install the four pieces

1. In the page of the machine, under **Hardware**, press **Change or eject…** and choose the `virtio-win` disc.

   There is also a way that does it whole. Two minutes after starting, a line under the screen says what the machine lacks. When it says that the SPICE agent does not
   answer, its button **Get its tools** asks for the disc, takes it from your computer if the node does not have it, and puts it in the drive.
2. Inside Windows, open the disc in the file explorer and run `virtio-win-guest-tools`. It installs the drivers and the two agents.
3. In Oxhive, press **Edit…** in **Hardware**. In **Screen**, change **Video card** to **VirtIO, follows the size of the window**. A machine for Windows is created with the standard card,
   because Windows has a driver for that one from the first moment.
4. The page says that this waits for the next start. Press **Restart now…**. Restarting from inside Windows is not enough: the
   machine has to be shut down and started again for its hardware to change.

> **Careful.** Do it in this order. First the driver and then the card. With the card changed and no driver, the screen may stay at one size, and you
> would have to change the card back. We changed it both ways on Windows 10 and 11 and on Windows Server 2016 to 2025, with the drivers of the disc installed.

### Change the network card to VirtIO

Once the drivers are in, the page of the machine says that its network card is a slow one. Press **See what would change…** and **Apply**. If the machine is running, the change waits: shut it down and start it from
the page.

For Windows it is a new card. With an address by DHCP nothing more is needed. A fixed one has to be written again. If there is no network afterwards, choose in **Edit…** the card that it had: Windows remembers it.

The disk is apart, because it [needs an order](#move-the-system-to-virtio).

### Make the desktop follow your window

The installer of the drivers leaves out the helper of the screen. If after a while the screen does not take the size of your window, Oxhive notices it, and
under the screen appears a line with a button.

```text
Here the screen does not take the size of the window: the helper of its driver, vgpusrv, is not running.
```

1. Leave the `virtio-win` disc in the drive.
2. Press **Repair it**, and then **Send the file**. A file, `screen-size.cmd`, appears on the desktop of Windows. **Read all that it does** shows its whole text before you send it.
3. Open it inside Windows with a double click and accept the question about the administrator.
4. It ends with `Done. The screen follows the size of the window now.`

Change the size of your browser. The desktop follows it.

## Know that it went well

Look at these five things. Together they take a minute.

| Where | What you should see |
|---|---|
| **Guest**, in the page of the machine | The name of Windows, its addresses, and **Guest agent: Answering** |
| **Hardware**, **Prepared for** | **Windows** |
| Under the screen | No line that begins with "Here" |
| The menu **Clipboard**, above the screen | **Copy mine to the machine** works, and the text can be pasted inside |
| The next backup | It does not say **Consistent as after a power cut**. It did not in any of the six that we installed. If it says so with the agent answering, [Backups](30-backups.md) explains what that copy is worth |

Then take the disc out: **Change or eject…**, **No disc**. A machine that depends on a disc cannot start where that disc is missing.

## A Windows that you already had

It may come from another platform ([Import](16-import.md)), or have been made with an older Oxhive. If its guest agent answers, **Hardware** says **Prepared for**, **Any system**, and below:
**It has Windows inside. Choose it in Edit, System, and it will cost the node less**.

Press **Edit…**, and in **System** choose which Windows it is. If it is running, it goes on as it is and the change waits for its next start from Oxhive.
Its disks, its network cards and its identity do not change.

We do not know if Windows asks to be activated again after this change. It was only tried with an evaluation copy. If the activation of that machine
matters to you, try it first with a copy that has no network, and have the key at hand.

You can go back in the same place, with **Linux, BSD or another**.

## A data disk while it runs

We did this with Windows Server 2025, with the VirtIO drivers and the guest agent, and Windows did not restart once.

1. Add a disk connected as **VirtIO**, as in [Change a machine while it runs](12-change-while-running.md). It took up to one minute to appear inside, in a node with a slow drive.
2. Windows Server leaves a new disk **Offline**, and that is a rule of its own and not a fault. As administrator, in PowerShell, look at its number and put it online. The number
   in these examples is 1:

   ```powershell
   Get-Disk
   Set-Disk -Number 1 -IsOffline $false
   Initialize-Disk -Number 1 -PartitionStyle GPT
   New-Partition -DiskNumber 1 -UseMaximumSize -AssignDriveLetter | Format-Volume -FileSystem NTFS -NewFileSystemLabel DATA
   ```

   Only the first two are for a disk that already has something. The last two are for an empty one.
3. If you make it bigger in Oxhive, Windows sees the new size by itself, but its partition stays as it was. For the one with the letter T:

   ```powershell
   Resize-Partition -DriveLetter T -Size (Get-PartitionSupportedSize -DriveLetter T).SizeMax
   ```

To take it out, put it offline first, and then detach it in Oxhive:

```powershell
Set-Disk -Number 1 -IsOffline $true
```

If you detach it without that, Oxhive refuses: `Its system is using it in T:\. What it has not written yet would be lost: unmount it there first`. When you connect it again,
Windows Server leaves it offline again: put it online, and its files are there.

If it is offline and Windows still does not let it go, some program is looking at the disk. With us it was the Task Manager. The event viewer says which: **Windows Logs**, **System**, event 225 of
**Kernel-PnP**. Close it and detach the disk again.

## Move the system to VirtIO

Windows only loads the driver of its first disk early enough if it has already used a VirtIO disk. And if it once had one and then started without it, it stops loading
the driver so early and does not go back to it by itself. So show it a small one first, and undo that:

1. Install the drivers, as above, with the system still on SATA. If the disk has BitLocker, have its recovery key at hand.
2. Shut Windows down from inside, with `shutdown /s /t 0`. The usual **Shut down** can leave it half asleep.
3. Add a disk of 1 GiB connected as **VirtIO**, and start. In the device manager it has to appear without a warning.
4. With the small disk there, open a console as administrator and run this. If it says that it cannot find the key, nothing was wrong:

   ```text
   reg delete HKLM\SYSTEM\CurrentControlSet\Services\viostor\StartOverride /f
   ```

5. Shut it down again in the same way. In the menu of the first disk, press **Change to VirtIO…**. The dialog repeats these steps, offers **Back up now**, and says if the machine has no other VirtIO disk. Confirm with **Change to VirtIO**, and start.
6. When it has started, take the small disk out and delete it.

Done like this, Windows 10 and 11 and Windows Server 2016, 2019, 2022 and 2025 started from VirtIO with all that they had, and they also started after changing them back to SATA. Without the small disk, a
Windows Server 2025 did not start: after some minutes its screen says **Choose an option**. Without the command, three of the others did not start when they had had a VirtIO disk before. Nothing is lost then. Stop the machine, press **Change to SATA…** in the menu of the disk, confirm it, and it starts as before.

They were just installed, on SATA from the beginning. BitLocker was not tried.

The steps are the same for a Windows that [came from VMware](16-import.md#straight-from-the-other-platform) with its disk on **VMware PVSCSI**: where they say SATA, read the one that it has. If it does not start afterwards, the menu of
the disk takes it back to that one. If it did start, and you want to go back later, first run inside the command that the dialog shows; without it, our Windows Server 2022 did not start again.

## Secure Boot, TPM and BitLocker

**Secure Boot** lets only signed systems start. **TPM 2.0** is a chip that keeps keys; here it is a file in the folder of the
machine, and a program of the node acts as the chip. Windows 11 asks for both.

While you create the machine they are in **More settings**. Once it has started for the first time they move to the menu of the machine, **Firmware
security…**, because changing them has consequences.

**BitLocker** encrypts the disk from inside, with a key that is in the TPM. It may be on without you having chosen it, so look in the settings of Windows. You have
to know what happens to that key:

| What you do | What happens to the TPM | Will it ask for the recovery key? |
|---|---|---|
| Restore a backup | It comes back with it | No |
| Move the machine to another node | It goes with it | No |
| Copy the machine, or make one from a template | The copy gets an empty one | Yes |
| Change Secure Boot or TPM | Its contents are kept, but the start is not the same | Yes |

The table says how Oxhive treats the TPM. We have not encrypted a Windows with BitLocker to see each case.

> **Careful.** Save the recovery key of BitLocker outside the machine before you need it. Without it, a copy cannot be opened by anybody.

Whoever has the backup also has the TPM, and with it can open the disk. If you use BitLocker to protect the data, [encrypt the backups](30-backups.md) too.

## Ten equal machines with Windows

A template works with Windows, with one step more than with Linux. Each Windows has an identity of its own, and Microsoft asks to
[remove it before making copies](https://learn.microsoft.com/en-us/windows-hardware/manufacture/desktop/sysprep--generalize--a-windows-installation).

1. Prepare a machine with all of this chapter done, its updates and its programs. Decrypt BitLocker if it is on.
2. Inside, as administrator, run what Microsoft says. Windows forgets who it is and shuts down.

   ```text
   %WINDIR%\system32\sysprep\sysprep.exe /generalize /shutdown /oobe
   ```

3. Do not start it again. In its menu choose **Turn into template…**.
4. Make each machine from it with **New machine…**. In its first start, each Windows asks its first questions.

**Initial configuration…**, which gives a Linux its user and its address, is read by cloud-init. Windows does not have it, so leave it empty.
We have not made this whole way in Oxhive.

## What goes wrong

**BdsDxe: No bootable option or device was found.** Nobody pressed a key in time, or the disc cannot be started from. Reset the machine and press one when it asks.

**The installer starts again after it had finished.** The machine tries the disc before the disk, and somebody pressed a key. Reset the machine and press none. Then choose **Disk**
in **Boot first from**, or take the disc out.

**The Windows 11 installer will refuse this machine: this node cannot provide Secure Boot or a TPM.** The node lacks a package. **More settings** says which; for the TPM it is `swtpm`, and Oxhive
has to be restarted after installing it.

**The installer finds no disk.** The disk is connected as VirtIO. While nothing is installed, the quickest way is to delete the machine and create it with SATA. The other is to change the disc for the VirtIO one
while the installer waits and load the driver from its folder `viostor\2k25\amd64`, or `viostor\w11\amd64` for Windows 11, and then put back the disc of Windows. We have not tried that one.

**Windows has no network.** Open its device manager. A card with a warning sign means that the driver is not installed: see [Install the four pieces](#install-the-four-pieces). If
the driver is there, the fault is in the network and not in Windows: see [Networks of a node](41-networks-of-a-node.md).

**`the clipboard is not shared: the SPICE agent does not answer inside (it is missing or stopped)`.** Install the pieces. If they are installed, restart the service of
the SPICE agent in the services of Windows. We saw it stop once, without finding out why.

**`the clipboard is not shared: the machine has no port for it (Hardware, Edit)`.** **Clipboard and size** is off. Turn it on and restart the machine from Oxhive.

**`Its system is using the disc and does not let it out: eject it there first, or take it out by force`.** A window or a program inside has the disc open. Eject it inside Windows. By force, whatever was
reading it fails, and the disks of the machine are not affected.

**It does not start after its disk was changed to VirtIO.** Change it back to SATA, start it, and do [all the steps](#move-the-system-to-virtio), also the command: it is the one that is forgotten.

**Windows Server 2016 shows one device with a warning, "HID Button over Interrupt Driver".** It is how the machine says that processors can be added to it, and that Windows takes it for something else.
No disc has a driver for it, and nothing that we tried depends on it. Leave it.

**It shows a blue menu, "Choose an option", instead of starting.** Windows opens it after two or three starts that were cut. If you know why they were cut, such as a node without current,
choose **Continue**: ours started as always.

**Windows asks for the recovery key of BitLocker.** Its TPM is empty or its start changed. Write the key. If you do not have it, restore a backup of the machine from before the change: it
brings its TPM with it.

**`Its Oxhive is older and does not know machines for Windows: update it, or take that from the settings of the machine`.** You are moving it to a node with an older version. Update that node.

**It uses processor and nobody is using it.** Look inside, in the task manager. After the first start Windows works for a good while, and later when it updates or examines its
files. Once it is quiet, a Windows Server 2025 of ours, with 2 cores and
3 GiB and nobody at its screen, used about a third of a core of the node (0.31 to 0.33, on a node that was itself a virtual machine). If yours goes on using much
more after some hours, look at **Prepared for** in **Hardware**.

## Try it

**1.** Marta has created a machine for Windows Server with a VirtIO disk, and the installer shows an empty list of disks. What happened, and what are the
two ways out?

<details><summary>Answer</summary>

The installer has no driver for VirtIO disks. One way is to delete the machine, which is still empty, and create it with a SATA disk. The other is to put
the VirtIO disc in the drive while the installer waits, load the driver from there, and put the disc of Windows back.

</details>

**2.** In a machine with Windows, turn off **Clipboard and size** and restart it from Oxhive. What stops working, and how does the page say it? Turn it on
again.

<details><summary>Answer</summary>

The clipboard, and sending files. Two minutes after the start, a line under the screen says that the machine has no port for it, and where to change
it. The network and the guest agent do not depend on this.

</details>

**3.** You restart Windows from its own menu after changing **Video card**, and nothing is different. Why?

<details><summary>Answer</summary>

Restarting from inside does not turn the machine off, and its hardware is only made when it starts. The page still says that the change waits. **Restart now…** shuts it
down and starts it again.

</details>

## Every setting that matters to Windows

| Setting | Where | For Windows | When not |
|---|---|---|---|
| **System** | Edit, System | Which Windows it is. The node spends less, and the page knows what is recommended for it | Any other system: it would take itself for one on Hyper-V. It does nothing in machines for ARM |
| **Virtual machines inside it** | Edit, System | **Yes** if you use Hyper-V, WSL 2, Windows Sandbox, Docker Desktop, or the memory integrity and Credential Guard of Windows: without it they do not start | You use none of them. It opens one more part of the kernel of the node to Windows, so a new machine does not have it |
| **Firmware** | Edit, Startup | **UEFI** | An installed system that started with legacy BIOS |
| **Secure Boot** | More settings; later, Firmware security… | **On** in Windows 11 and Server | Drivers without signature |
| **TPM 2.0** | The same | **On** in Windows 11 | If nothing uses it, it is one file more to protect |
| **Connected as** (disk) | New machine, Add disk | **SATA** for the system, **VirtIO** for data | VirtIO in the first disk while Windows does not have [its driver ready](#move-the-system-to-virtio) |
| **Video card** | Edit, Screen | **Standard** to install, **VirtIO** afterwards | Before its driver is inside |
| **Pointer** | Edit, Screen | **Exact position** | Systems without USB |
| **Clipboard and size** | Edit, Screen | **Through the tools of its system** | If nobody should paste into that machine |
| **Sound card** | Edit, Screen | Only if somebody will listen. It is heard when asked for, in the menu of the screen | Servers |
| **Disc in the drive** | Hardware | Windows, then VirtIO, then none | |
| **Get its tools** | Under the screen | Puts the VirtIO disc in the drive | Windows only |
| **Repair it** | Under the screen | Makes the desktop follow the window | Windows with the VirtIO card only |

What is said to Windows by the node is one set of twelve things, and it is not chosen one by one. [Machines with Windows](../WINDOWS.md) lists them. When a machine moves while
it runs, the other node gives it exactly the same ones.

The [kind of processor](10-machines.md#kind-of-processor) is chosen, and Windows notices when it changes: have the recovery key of BitLocker at hand before.

## To know more

- [Machines with Windows](../WINDOWS.md): what the node says to Windows, and all the measures.
- [The screen of the machines](../SCREEN.md): clipboard, files, sound and size, from inside.
- [Known limits](../LIMITS.md): among them, those of the TPM.
- Next chapter: [Import](16-import.md).
