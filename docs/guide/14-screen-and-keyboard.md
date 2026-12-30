# The screen and the keyboard

[Español](es/14-screen-and-keyboard.md)

At the end of this chapter you will work inside a machine from the browser as if you sat in front of it: type in any language, copy and paste, send files, and enter when it has no network. Before it,
read [Machines](10-machines.md).

The screen, the keyboard, **Type text** and the text console were looked at with an Ubuntu 24.04 for this chapter. What is said of the clipboard, files, sound, the phone, passing the keyboard and the boot menu comes from the program and
from [its document](../SCREEN.md), which says how each one was tried.

## When to use it

The screen of the page shows what a monitor would show, from the first message of the firmware. It needs nothing inside the machine. That is why it is for these moments:

- To install a system.
- To repair one that does not start, or that has lost its network.
- To use a desktop now and then.

For daily work in a Linux, `ssh` is better, and in a Windows, its own Remote Desktop. They are made for that. This screen is the door that is always there.

## How it works

![Keys go from your browser to Oxhive and to the machine, and pictures come back by the same way](img/14-way.svg)

Many systems open a port for the screen of each machine. Here there is none: Oxhive gives the machine one end of a connection, and speaks to your browser through the page where you are already logged in. If your permission or your session ends, the
screen closes within a few seconds, also if it was open.

When nothing moves, nothing is sent. When you hide the page, it stops too.

### Keys travel by their place

This is the idea that explains most surprises.

![The key beside L writes ñ in a machine set to Spanish, and a semicolon in one set to English](img/14-places.svg)

Your browser does not say "ñ". It says "the key beside L". The system inside decides which letter that key has, as with a real keyboard. So:

- If the machine is set to the same keyboard as yours, everything comes out as you press it, also `@`, `~` and AltGr.
- If not, some signs change their place. The letters are nearly all right, and the signs are not.

The cure is inside the machine: set its keyboard to yours. In Debian and Ubuntu:

```sh
sudo dpkg-reconfigure keyboard-configuration
```

> **Careful.** Installers begin in English. If you write a password with signs before choosing the keyboard, it may not be the one that you believe. Type it once where you can see it.

## Use it

![The page of a machine, with its screen at the left and its state, its system and its hardware at the right](img/14-page.png)

1. Open the page of the machine. Its screen is there, and connects by itself.
2. Click on it. A frame shows that it has the keyboard. Now everything that you type goes to the machine.
3. To leave, click anywhere else in the page. Without a mouse, press `Ctrl` and `Alt` together, those at the left, and let them go: `Tab` goes to the machine too, but after that it goes on through the page.

Some old systems want the movements of a mouse and not its position. There the line below says **Click the screen to use its mouse. Esc gives it back**. You also see it for a moment
in any other system, until its driver has started.

### Keys that the browser keeps

`Ctrl+Alt+Del`, `Alt+Tab` or `Ctrl+W` do not reach the machine: your own computer uses them first. There are two ways:

- **Keys** has them in a menu: `Ctrl+Alt+Del`, `Ctrl+Shift+Esc`, `Alt+Tab`, `Alt+F4`, `Ctrl+W`, the Windows key alone, with R and with L, `Print Screen`, and `Ctrl+Alt+F1` to `F3`.
- **Full screen** gives the machine nearly all of them directly, in Chrome and Edge and with the page in HTTPS. `Ctrl+Alt+Del` always needs the menu.

### Paste where there is no clipboard

The first screen of a system, an installer or a text console have no clipboard. **Type text** writes for you, key by key.

1. Click in the machine where the text has to go.
2. Press **Type text** and paste it there. **Hide what I write** is for passwords.
3. In **Keyboard set in the machine**, choose the one that is set inside, and not yours.
4. **Type it**.

If that keyboard cannot write a character, nothing is typed, and it says which one. The text is not kept anywhere, nor in the audit log. It takes up to 20,000 keys. For more, send a file.

There are nine keyboards: English (US and UK), Spanish (Spain and Latin America), German, French, Italian and Portuguese (Portugal and Brazil).

### Clipboard

It needs a program inside, the same that other systems use: `spice-vdagent` in a Linux with a desktop, and the [VirtIO tools](15-windows.md) in Windows. When it answers, a button **Clipboard** appears:

- **Copy mine to the machine**. Then paste there.
- **Copy the one of the machine**. It can be pressed when something was copied inside.
- **Share it while I use this machine** does both by itself. It is remembered in this browser, for this machine.

Only text, up to 1 MiB. Nothing is copied until you ask for it. That is on purpose: your clipboard may have a password that is not for that machine.

### Send a file

Drop it on the screen, or choose **Send a file…** in the **More about the screen** menu, at the end of the bar. It needs the same program inside, and somebody logged in to its desktop. It goes one at a time, up to 4 GiB, and arrives on the desktop or in the downloads.

There is no way in the other direction, also on purpose. A machine that has been attacked must not be able to leave a file in your computer. To take files out, use the network, or
[browse a backup](31-restore.md). Only an [Android](28-android.md) has a way out, for one file that you choose.

### Size

**Fit in its place** makes the picture larger or smaller to fill its space. **Point by point** shows it in its real size.

It is better that the machine changes its own size. With the **VirtIO** video card and the program of the clipboard, a desktop takes the size of your window by itself, and the letters are sharp. If the program is missing, choose **The machine takes this size**. A
text screen of Linux does not do it by itself, because it would lose its last lines.

### Sound

It is off. Choose **Sound** in the menu. The machine needs a **Sound card** in its settings, which it gets at its next start.

### From a phone

- A tap is a click. A long one is the other button. Two fingers scroll or enlarge.
- **Larger** makes the picture fill the height, to read it. One finger then moves it.
- **Keyboard** opens that of the phone, with a row for the keys that a phone does not have. `Ctrl`, `Alt`, `Shift` and `Win` stay pressed until the next key.
- The first key of that row, for example **US**, is the keyboard that is set in the machine. It is a guess. If signs come out wrong, change it.

## Several people

Up to eight people can look at the same machine. Only one has the keyboard. The others read **ana has the keyboard. You are only looking**, and can press **Ask for it**.

Whoever has it sees the question and chooses **Give it** or **Keep it**. If there is no answer in 15 seconds, it changes hands. Nobody can leave the keyboard blocked by going to lunch.

It is a good way to teach: one works, the other looks, and then they change.

## The boot menu

The firmware can ask from where to start, once, without changing any setting. It is for a repair disc.

1. Switch the machine off.
2. In its menu, choose **Start in its boot menu**.
3. The firmware waits for 20 seconds. Below the screen there is a button, **Open the boot menu**. Press it.
4. Choose with the arrows and Enter.

## The text console

Besides the screen, each machine has a serial port, as old computers had. What goes through it is text and not a picture: you can select it, search in it and save it. It keeps the last 256 KiB, also from before you opened it. Choose
**Text console** in the menu, and **Screen** to come back. `Ctrl` and `Alt` together leave it, as they leave the screen.

It is the best tool for a server that does not start, because the messages do not go away.

A Linux writes there if it is told to. The images made for the cloud are already told. In another one, edit `/etc/default/grub`, add `console=tty0 console=ttyS0` to `GRUB_CMDLINE_LINUX`, and run `sudo update-grub`. The last one named gets the
messages of the start.

![The text console with the messages of a Linux that has just started and asks who is there](img/14-text-console.png)

| Button | |
|---|---|
| **Search** | Look for a word in everything that it keeps |
| **Fit** | Types an order, `stty`, that tells the system the size of this window. Use it when long lines are cut, with the system waiting for an order |
| **Save** | All the text, in a file |
| **Screen** | Back to the picture |

## How long a key takes

![A key takes 38 ms to be seen without delay in the network, 58 with 20 ms and 121 with 80 ms](img/14-key-to-picture.svg)

It is the time from pressing a key to seeing its letter, with a guest in text mode. Server and browser were in one busy computer, and the delay of the network was added to see its effect. The figures are from [SCREEN.md](../SCREEN.md#numbers), which has more.

What you notice most is the network. With 20 ms there and back, as inside a country, it is comfortable. With 80, as over an ocean, it can be used and you notice it.

A film in a window can be watched, with about 14 pictures each second. When you type, the film waits and the letters do not. For full screen video or games, use a program made for that inside the machine.

## What is recorded

The [audit log](54-audit.md) notes who opened a screen, for how long, whether something was typed or clicked, who changed the keyboard, and the names and sizes of files. It never has what was typed, nor what was in the clipboard.

## What goes wrong

**Connecting…** that does not end, or **The connection was cut. Trying again…** The page works and the screen does not. Between you and the node there is usually a proxy that does not let WebSockets through. Open the page of the node directly to
know. If it works there, configure the proxy.

**Pictures, about 4 a second.** Instead of the live screen there are photographs of it. The reason comes next in the same line. If it was started by an older version, shut the machine down and start it from the page. If the browser is too old, update it.

**The machine shows other signs.** The keyboard inside is not yours. See [above](#keys-travel-by-their-place).

**Nothing was typed: that keyboard does not have …** In **Type text**, that character does not exist in the chosen keyboard. Look at which one is set inside.

**Here the clipboard is not shared: spice-vdagent does not answer inside.** It is a note, two minutes after the start, about what this machine could have and does not. If it is a server without a desktop, forget it. The other notes are similar:

| It says | What to do |
|---|---|
| **the machine has no port for it (Hardware, Edit)** | In **Clipboard and size**, choose **Through the tools of its system** |
| **spice-vdagent does not answer inside** | Install it: `sudo apt install spice-vdagent`, and enter the desktop again |
| **its driver is missing** | It has the VirtIO card and its system does not know it. In Windows, install the [VirtIO tools](15-windows.md) |
| **the video card cannot (Hardware, Edit)** | The card is **Standard** or **Cirrus**. Change it to **VirtIO** if its system has the driver |

**You do not have the keyboard of the machine.** Somebody else has it. Ask for it.

**… was not sent. Nobody is logged in inside.** The file needs a desktop with a person in it. **The session inside is locked: unlock it first** and **There is no room for it inside** say the rest.

**The connection was cut before the file was whole. Send it again.** It does not go on from where it was.

**Too many people are looking at this machine.** There are eight already.

**Your permission to see this machine has ended.** Somebody has changed your role, or your session has ended.

**The screen is black.** Click on it and press a key: many systems switch the picture off to save. If it stays black after the start, look in the text console, and at whether the system has a driver for its video card. **Standard** is the one that every system knows.

**Nothing was written yet. Press Enter: if the system uses this port, it answers**, in the text console. The system does not use the serial port. See [how to tell it](#the-text-console).

## Try it

**1.** You are in France, with a French keyboard. You type `azerty` in a machine that has just been installed in English. What does it write?

<details><summary>Answer</summary>

`qwerty`. Your A is where an English keyboard has the Q, and your Z where it has the W. The other four are in the same place.

</details>

**2.** Open the same machine in two windows of the browser. Which one has the keyboard? Pass it to the other.

<details><summary>Answer</summary>

The one that you opened first. The second says who has it, and that you are only looking. Press **Ask for it** there, and **Give it** in the first. Or wait 15 seconds.

</details>

**3.** A server was restarted last night by itself, and you want to read what it said when it started. Where do you look?

<details><summary>Answer</summary>

In the text console, if its Linux writes there. It has the last 256 KiB, with nobody looking at the time. The picture only has the last screen. If the text has gone out of it, the log of the system inside has more: `journalctl -b`.

</details>

## Every function

What is below the screen:

| Function | What it is for |
|---|---|
| **Keys** | Combinations that the browser or your system keep |
| **Type text** | Write a text key by key |
| **Clipboard** | [Copy and paste](#clipboard). Only with the program inside |
| **Full screen**, **Leave full screen** | More room, and nearly all the keys |
| **Keyboard**, **Larger**, **Whole** | [On a phone](#from-a-phone) |
| **Ask for it**, **Give it**, **Keep it** | [The keyboard, among several](#several-people) |
| **Open the boot menu** | After **Start in its boot menu** |
| **Get its tools**, **Repair it** | Only in [Windows](15-windows.md) |

In the menu **More about the screen**:

| Function | What it is for |
|---|---|
| **Fit in its place**, **Point by point** | How the picture is seen |
| **The machine takes this size** | Tell the machine the size of your window |
| **Always exact, even if it is slower** | Photographs that move are also sent without loss. For design, with a good network |
| **Sound** | Hear it. It needs a sound card |
| **Send a file…** | [To the machine](#send-a-file) |
| **Text console** | [The serial port](#the-text-console) |
| **Open in its own window** | The screen alone, in another window |
| **Small, over other windows** | A small picture that stays in view while you do other things |
| **Save a picture of it** | A PNG file, in your computer |

In the settings of the machine, group **Screen**. They are used from its next start:

| Setting | Values |
|---|---|
| **Video card** | **VirtIO**, that follows the size of the window. **Standard**, that works with any system. **Cirrus**, for systems from before 2000 |
| **Pointer** | **Exact position**, or **Mouse** for systems without USB |
| **Clipboard and size** | **Through the tools of its system**, or **Off** |
| **Sound card** | **None**, or **Heard in the page when it is asked for** |

> **Good to know.** A system that is already installed may need another driver after changing the video card. If the screen stays black, put back the one that it had.

All of it is for whoever is Operator of the machine. The settings are for its Administrator.

For programs: `GET /vms/{id}/screen` gives a PNG with what is on the screen, `POST /vms/{id}/input` presses keys and moves the pointer, and `GET /vms/{id}/console` and `GET /vms/{id}/serial` are the live screen and the text. With the first two a script can take a machine through
its installation.

## To know more

- [The screen of the machines](../SCREEN.md): how pictures are made, what is sent, and all the figures.
- [Windows](15-windows.md) has its own drivers and tools.
- [Find a fault](80-find-a-fault.md), when the machine does not even show its firmware.
