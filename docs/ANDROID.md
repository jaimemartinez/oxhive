# Android

An Android is one more system in **New machine**: it is chosen in "Install from", its image is downloaded once and its sum is checked,
and it reaches its home screen without anybody touching a menu. Nothing has to be accepted, and there is nothing closed in what is
downloaded. [The guide](guide/28-android.md) says how it is used. This page says which one it is, why, and what was measured.

## Which one, and why

LineageOS 24.0, which is Android 17, built for virtual machines by [jqssun/android-lineage-qemu](https://github.com/jqssun/android-lineage-qemu).

| | |
|---|---|
| Who makes it | One person, in the open, from the source of LineageOS. It is not an official image of LineageOS, and says so |
| Licence | The scripts are GPL-3.0; Android and LineageOS, mostly Apache-2.0; its kernel, GPL-2.0 |
| Closed parts | None were found: no Google applications or services, and no firmware |
| How it is known to be the same one | Its address and two SHA-256 are written in `src/manager/android.rs`: that of the file and that of the disk inside it |
| How it is updated | It is not updated by itself here. Another version of Oxhive may bring another image, for new machines |

The others: Android-x86 has had no version for years. Bliss OS is paused, and may carry closed parts. The images of the Android SDK
are closed and ask for terms to be accepted. Those of Cuttlefish, which Google publishes, do not say their terms.

## What is changed in it

The image is not opened with a mount: the files are changed inside the disk, in a confined process, before the first start.

- The menu: no wait, the size of the screen, its density, and llvmpipe to draw.
- Language and time zone of the browser of whoever makes it. The assistant of the first start is skipped.
- The port of its debugger, 5555, which that image opens to its whole network, is closed.
- Its shell is in the first console, which is a channel of QEMU that only this node reaches. By it a small program of ours
  (`src/screen/phone/`, 21 kB, built from the source beside it) gives the fingers, the buttons, the text, the clipboard and the files.
  It is not on the network, and only whoever has the keyboard of the screen uses it.
- With ARM, the translator is put in its system.

## Kept and brought back

Suspended and back twelve times in two trials, just started, after it was used, with its sound, and after some minutes alone: 7 s to come back, with what it had open. A snapshot, a backup while it ran, and the machines that come from them, too.
It is off 6 s after it is asked. When it comes back it asks the network for the time, because its clock stopped with it. That it is right to the second was not looked at.

SELinux stays enforcing. The system is not verified when it starts (this image has no signature of its volumes), and Secure Boot is off, because it is not signed.

## How fast it is

There is no 3D of the node in it: its processors draw everything. Measured on 28 and 29 December 2026 (UTC) in a container of Debian 13 with QEMU 10.0 and KVM,
on the computers of GitHub, with 4 processors and 4 GiB, at 1280 × 720. `.github/workflows/android.yml` does it again.

| | Started | Applications | A list | A list, slowly | Processors |
|---|---|---|---|---|---|
| llvmpipe, the one that is used | 30 s | 27 pictures/s | 33 | 33 | 1.6 to 2.2 |
| SwiftShader, the one that the image brings chosen | 43 s | 28 | 33 | 33 | 2.4 to 3.3 |
| The same Android for ARM, translated whole | 788 s | 0.6 | 0.7 | 1.2 | 3.9 |

QEMU looks at the screen every 30 ms, so 33 is the most that arrives. Inside, that list is drawn 60 times each second.

Those are of QEMU alone. The next two are of Oxhive, from `.github/workflows/android-used.yml`: a machine made in the page of a node with Debian 13, on the same kind of computer.
From one time to another they change by 5 pictures or so, because those computers are shared.

**What leaves Oxhive**, counted by somebody that takes each picture at once and draws nothing, while a finger goes up and down. The rests of the finger at each end count too:

| | Applications | A list | A list, slowly | Processors of the machine | Of Oxhive |
|---|---|---|---|---|---|
| Tablet, 1280 × 720 | 25 pictures/s | 23 | 23 | 1.1 to 3.3 | 0.1 |
| Phone, 720 × 1280 | 30 | 26 | 23 | 3.1 to 3.2 | 0.1 to 0.2 |
| Computer, 1920 × 1080 | 24 | 24 | 27 | 1.9 to 3.5 | 0.1 |

**What a browser draws**, counted in it once each picture is whole, used with a mouse. First in the page (657 × 370), and then in full screen at 1920 × 1080:

| | Applications | A list, with the wheel | A list, dragged | An animation | A film |
|---|---|---|---|---|---|
| Tablet | 28 and 30 pictures/s | 31 and 31 | 32 and 31 | 32 and 32 | 41 and 39 |
| Phone | 32 and 32 | 33 and 32 | 33 and 32 | 33 and 33 | |
| Computer | 27 and 28 | 32 and 32 | 31 and 32 | 31 and 31 | 34 and 34 |

The film is one of 30 pictures each second. More than 33 is because QEMU sometimes gives a picture in two parts, and each one is counted.

That browser runs in the same four processors as the machine and takes from 0.1 to 0.6 of one, which the Android then does not have. It has no graphics card.
On a computer of its own, Chrome drew the 33 pictures each second of a list and of applications at 1920 × 1080, with 2 to 6 ms of work for each one. Those pictures were made from
the ones of the trial, without a machine behind.

From a key until it is seen in the browser it takes 50 to 60 ms, and 75 at most. From a click on a list until something changes, 130 to 160 ms, and once 0.6 s.

What limits the applications is the drawing: the processors of the machine are busy. A film at 1920 × 1080 also uses 3.2 of the four, and Oxhive takes 8 ms to make each of its pictures. It had 15 to 18 each
second until the limit of bytes of a film grew with the size of the screen, and the making of each picture counted as part of its time.

### Why not 3D of the node

VirGL and Venus would let it use the graphics card of the node: more pictures in games and maps, and fewer processors. In exchange, what an application inside sends to the card is read by
a large library in the process of QEMU, and then by the driver of the card in the kernel of the node. Both have had faults that let a guest out. It is off, and there is no setting for it.

## Applications for ARM

Most applications have code for both, or no code of their own. For those that only have code for ARM there is a box, **Also run applications for ARM (experimental)**, when the machine is made.
It puts [Digitalis](https://github.com/DigitalisX64/digitalis_prebuilts) in its system: Apache-2.0, made on Berberis, the translator of the Android project, whose own version only
translates RISC-V.

Six free applications of F-Droid that only have code for ARM were installed. The six open, draw and stay open.

| Application | Opens in |
|---|---|
| Square Chess | 818 ms |
| phiola | 678 ms |
| Maid | 662 ms |
| TIC-80, with a game running | 592 ms, and 2 processors |
| Calculator M3 | 583 ms |
| Whisper | 477 ms |

These are with the translator built by us from its source, which `.github/workflows/android-translator.yml` does in 25 minutes. The one that Oxhive downloads is that of its authors, and takes 7 to 50 % longer to open them.
Seven of its libraries for ARM come from builds of Android that Google publishes without saying their terms. In ours they come from the ARM image of the same LineageOS.

What was not tried: applications that look for a changed system, with payment or protected films, and heavy games.

## What does not work

- Google Play, its services, and applications that need them.
- Camera, telephone, Bluetooth and Wi-Fi. It has a network by cable.
- Another size of screen once it is made: it does not follow the window. The page makes it larger or smaller, and it can be turned.
- The guest agent: its addresses are not seen in the page, and in a backup its files are as after a power cut. Both of its file systems are made for that.
- A node for ARM: the image that is prepared here is for x86_64.
