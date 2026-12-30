# Android

[Español](es/28-android.md)

At the end of this chapter you will have an Android that you use from the browser, with your finger on a phone or with a mouse on a computer. Before it, read
[The first machine](02-first-machine.md). You need nothing else: no disc, no account and no licence to accept.

## What you get

Android is made for telephones, and a telephone has no installer. So Oxhive does not ask you for a disc: it downloads a system that is already installed, prepares it, and starts it.

![Your browser sends hands and gets pictures. The machine has a disk with the system, one with your files, and a screen](img/28-inside.svg)

- It is **LineageOS 24.0**, which is Android 17, built for virtual machines. It is not an official image of LineageOS: one person makes it, in the open.
- It is made only of free parts. It has **no Google Play and no Google services**, and applications that need them do not work.
- Its screen is drawn by the processors of the machine, because Oxhive does not lend it the graphics card of the node. That is why it asks for four.

## Make one

1. Press **New machine…**.
2. In **Install from**, choose **Android (LineageOS)**. The dialog fills in the rest.
3. In **Screen**, choose a shape. It cannot be changed later.

   | Shape | For |
   |---|---|
   | **Tablet, 1280 × 720** | Nearly everything. It is the one to begin with |
   | **Phone, 720 × 1280** | Applications that only look right on a phone, and using it from one |
   | **Computer, 1920 × 1080** | A large screen. It has twice as many points to draw, so films and games move more slowly |

4. Leave **Also run applications for ARM (experimental)** as it is, unless you know that you need it. [Below](#applications-for-arm) it is explained.
5. Press **Create and start**.

![The dialog of a new machine with Android chosen in Install from, and the shape of its screen](img/28-new-machine.png)

The first one on a node downloads 1.1 GiB, and the next ones use the same image. Then it takes less than a minute until its home screen. It has the language and the time zone of your
browser. Nobody has to touch a menu.

## Use it

| | From a computer | From a phone |
|---|---|---|
| Touch | Click. Hold the button for a long press | Your finger, or several |
| Move a list | The wheel, or drag it | Your finger |
| **Back** | The right button, `Esc` or **Back** | **Back** |
| **Home** | `Alt+H` or **Home** | **Home** |
| **Recent applications** | `Alt+S` or its button | Its button |
| Turn it | **Turn the screen** | **Turn the screen** |
| Write | Your keyboard, with its accents | **Keyboard** |

![The applications of the Android in the page of its machine, with the four buttons of a phone under the screen](img/28-used.png)

The buttons are under the screen. Android writes what you write: it does not matter which keyboard it believes to have.

### Copy and paste

From a computer, `Ctrl+C` inside the Android also leaves the text in your clipboard, and `Ctrl+V` pastes there what you copied on your computer. Nothing else is shared, unless you ask for it in **Clipboard**.

### Install an application

Drop its `.apk` file on the screen. When it says that it is installed, it is among its applications.

> **Careful.** An application from a page that you do not know can do inside that Android whatever you allow it. [F-Droid](https://f-droid.org) has free ones, checked by people.

### Files

Any other file that you drop ends in its downloads, in **Files**. To take one out, put it in the downloads of the Android, open **More about the screen** and choose **Take a file out…**.
It goes to the downloads of your computer. The machine cannot send you one by itself.

### Sound

Choose **Sound** in **More about the screen**.

## Applications for ARM

Telephones have ARM processors, and your node has another kind. Most applications do not mind. Some games and programs only have code for ARM, and Android refuses them.

With **Also run applications for ARM (experimental)**, a free translator called Digitalis is put in the system. We tried six applications that only have code for ARM. The six open and work, in less than a second each.
It is experimental because the translator is young. You choose it when you make the machine, and it cannot be added or taken away later.

## Keep it

- **Suspend** and **Snapshots** work as in any other machine. See [Suspend and memory](25-suspend-and-memory.md) and [Snapshots](24-snapshots.md).
- **Backups** too. An Android has no guest agent, so the copy is as after a power cut, and Android repairs itself when it starts. For one that is at rest, shut it down first.
- **Shut down** turns it off in a few seconds.
- It does not update itself. A new version of Oxhive may bring a newer image, for new machines.

## Every setting

| Setting | What Oxhive puts | Why |
|---|---|---|
| Processor | 4 cores | They draw the screen. With fewer it moves more slowly |
| Memory | 4 GiB, and 2 at least | Below that it closes applications to make room |
| Disk | 16 GiB for your things, and 5 GiB for the system | 8 GiB at least. The second one is added by itself |
| Disk and network card | VirtIO | It has their drivers |
| Firmware | UEFI, without Secure Boot | Its image is not signed |
| Video card | VirtIO | It is the one that it knows |
| Sound card | Yes | |
| **Clipboard and size** | Yes, always | The buttons, the text and the files go through it |

## What goes wrong

| What happens | Why | What to do |
|---|---|---|
| `Android did not install it: it only has code for ARM, and this machine has another processor` | The application has no code for this processor | Look for another version of it, or make an Android with the box for ARM |
| `Android did not install it: it is only one part of an application that comes in several` | It was taken from a shop that divides them | Look for its whole `.apk` |
| `Android did not install it: one with the same name and another signature is installed. Remove that one first` | Two people built the same application | Hold its icon, remove it, and drop the file again |
| An application says that it needs Google Play | There is none | Look for one that does not need it, for example in F-Droid |
| It moves slowly | Its processors are busy, or it has fewer than four | Look at **Use** in its page, and at the other machines of the node |

## Try it

**1.** Make an Android with the shape of a tablet, and install an application of F-Droid without opening its browser.

<details>
<summary>Answer</summary>

Download the `.apk` on your computer from the page of F-Droid, and drop it on the screen of the machine.

</details>

**2.** You want to see how your web page looks on a phone. Which shape do you choose, and which setting do you change?

<details>
<summary>Answer</summary>

**Phone, 720 × 1280**, and none. If you already have a tablet, make another machine: the image is there and it takes a minute. The shape cannot be changed later.

</details>

**3.** An application refuses to install and says that it only has code for ARM. What are your two ways?

<details>
<summary>Answer</summary>

Look for a version for x86_64, which goes faster. Or make another Android with **Also run applications for ARM (experimental)**. The one that you have cannot get it now.

</details>

## To know more

- [Android](../ANDROID.md): which image it is, its licence, what is changed in it and all the figures.
- [The screen](../SCREEN.md).
- [The screen and the keyboard](14-screen-and-keyboard.md) for the other systems.
