# The first machine

[Español](es/02-first-machine.md)

At the end of this chapter you will have a machine with Ubuntu Server that you installed yourself, and you will enter it from its screen and
over the network. You need [Oxhive installed](01-install.md) and the page open. Count on half an hour, most of it waiting.

## What is going to happen

![You upload a disc and make a machine with an empty disk. Its installer copies the system to the disk. Then you log in](img/02-steps.svg)

A new machine is like a computer just out of its box: it has parts and no system. To put one in, you give it an **installation disc**. It is
a file that ends in `.iso`, with the same content that you would write to a USB stick for a real computer. The machine starts from it, an installer
asks you a few things, and it leaves the system on the disk of the machine. From then on the disc is not needed.

## Get the disc

Download Ubuntu Server from its page, [ubuntu.com/download/server](https://ubuntu.com/download/server), to the computer where you have the browser.
The file of this chapter is `ubuntu-26.04-live-server-amd64.iso`, 2.7 GiB. Another version will do, and its questions may come in another order.

`amd64` is what nearly every PC and server uses, also those with an Intel processor.

## Make the machine

Press **New machine…**. While there are no discs in the node, it offers to take one from your computer.

![The dialog New machine: the disc, a name, the system, and how much processor, memory and disk](img/02-new.png)

1. Press **Choose…** and pick the file, or drop it on the dialog. It begins to go up to the node at once.
2. Oxhive sees "ubuntu" in the name of the file, chooses **Ubuntu Server** in **System**, and fills in the rest: a name and what suits that system.
3. Change **Name** to `web`. The name is for you, and you can change it later.
4. Leave **Processor** at 2 cores and **Memory** at 3 GiB.
5. Put 20 GiB in **Disk**.
6. Press **Create and start**. You need not wait for the upload: the button does it, and the machine is created when the disc has arrived.

What you give is not all taken away from the node. The disk grows as the machine writes on it, so an empty one takes up nearly
nothing. Processors are shared out among all the machines. Memory is the one to count: what this machine uses is not there for others.

If a figure does not fit, the dialog says so under it before you accept. In the node of these pictures it said this about a disk of 32 GiB:

```text
Only 26.3 GiB are free where the disk goes. It takes up space as it is written to, and the machine is paused if none is left.
```

It is a warning, and you can go on. Here it is a good reason for asking for 20.

## Its page

When it is created, its page opens. The screen in the middle is the one that a monitor would show.

![The page of the machine as it starts: its screen, and at the right its hardware, with the disc in the drive](img/02-boot.png)

At the right is what you gave it. **Boots from** says that its disk goes first, and then the disc. The disk is still empty, so this time it has started from
the disc. Once the disk has a system, it is the disk that starts, without changing anything.

Below the screen you see how much it uses. **Guest** says "Not answering", and that is right for now. It will change at the end of the chapter.

## Install the system

Click the screen. From then on, what you type goes to the machine, and the line below the screen says so.

> **Good to know.** This installer has no mouse. The arrows and `Tab` move, the space bar ticks a box, and `Enter` accepts.

The first screen, after a minute or two, asks for a language.

![The first question of the installer, with the list of languages](img/02-language.png)

These are the questions, and what to answer this time:

| It asks | Answer |
|---|---|
| Language | Yours. The rest of this table has the words in English |
| Installer update available | **Continue without updating**. It appears only if there is a newer one |
| Keyboard configuration | The layout of the keyboard that you have in front of you. **Done** |
| Type of installation | **Ubuntu Server**, which is already chosen. **Done** |
| Network configuration | It has found a card and got an address, `10.0.2.15`. **Done** |
| Proxy configuration | Leave it empty. **Done** |
| Ubuntu archive mirror | Wait until it says "This mirror location passed tests". **Done**. If it says "Mirror check still running", **Cancel** and wait a bit more |
| Guided storage configuration | **Use an entire disk**, already chosen. Go down to **Done** with `Tab` |
| Storage configuration | A summary. **Done**, and then **Continue** |
| Profile configuration | Your name, `web` as the name of the server, a user and a password |
| Upgrade to Ubuntu Pro | **Skip for now**. **Continue** |
| SSH configuration | Tick **Install OpenSSH server** with the space bar. **Done** |
| Featured server snaps | None. **Done** |

Two of them deserve a word.

![The storage question. The only disk that it sees is /dev/vda, of 20 GiB](img/02-disk.png)

The storage question offers to use an entire disk, and later warns that you will lose what is in it. In a real computer that is a moment to
stop and read. Here the disk is `/dev/vda`, of 20 GiB: the one that you have just made. The installer cannot see the drives of the
node, nor those of other machines.

The other one is SSH. It is the way of entering a server from another computer with a terminal. Without that tick you would only have the screen.

Now it copies and installs. If you leave the page, the machine goes on: it does not need your browser. The title of the screen says where it is:
"Installing system", then "Updating system" while it downloads the security updates, and at the end "Installation complete!". The updates can take
longer than all the rest.

When it has finished, go down to **Reboot Now** with `Tab` and press `Enter`.

## Take the disc out

The installer does not restart yet. It stops at a black screen with one line:

```text
Please remove the installation medium, then press ENTER:
```

At the right, in **Hardware**, press **Change or eject…**, choose **No disc** and **Save**. When **Disc in the drive** says "None", click the screen
and press `Enter`. The machine restarts, now from its disk. If a system still has its disc in use, Oxhive says so and offers to take it out anyway.

## Log in

It begins with a black screen, which on a busy node can last some minutes. Then many lines go by. The last ones are the new keys of SSH, with little drawings, and
they come after the question that you are looking for. When the screen is still, press `Enter` and it asks again:

```text
web login:
```

Write your user, `Enter`, and the password. It does not show anything while you type it, not even dots. That is how it is on Linux.

You are inside. Ask it who it is:

```sh
hostname
ip -brief address
```

## Let the machine and Oxhive talk

Oxhive sees a machine from outside: how much processor it uses, what it writes. What happens inside, it does not know, and so
**Guest** says "Not answering". A small program inside the machine, the **guest agent**, tells it.

```sh
sudo apt update
sudo apt install qemu-guest-agent
```

`sudo` asks for your password, and `apt` asks whether to continue: `Enter`. Before it has ended, **Guest** changes by itself. It has the system, its name and its address. It is not only to look at: with the agent, a backup of
a machine that is on can have its files [at rest](30-backups.md), and not as after a power cut.

## Enter over the network

`10.0.2.15` is an address that only exists between this machine and its node. The machine goes out to the Internet through the node, as the devices of
a house go out through its router. This is called **NAT**, and it is what a new machine has. From outside nobody can
begin a conversation with it, until you publish a port.

A **port** is the number of a door. SSH listens at door 22. **Published ports** joins a door of the node with one of the machine.

1. In **Hardware**, press **Edit…**.
2. In **Network**, write `2222:22` in **Published ports**: first the port of the node, then that of the machine.
3. Below, the dialog says "From its next start", and why: a machine that runs is confined, and it can only publish the ports it started with. Press **Save**.
4. Above the screen it now says "From its next start: other published ports in network card 1." Press **Restart now…**, and confirm it.

When it has started again, **Network** says "Port 2222 to 22 in the machine".

Now, in a terminal of the node, which you open at its own screen or [by SSH](01-install.md#a-terminal-in-the-node):

```sh
ssh -p 2222 ana@127.0.0.1
```

The first time it asks whether you trust that computer. Answer `yes`, and give the password.

> **Careful.** A port of a machine is published only for the node itself. From another computer, `ssh -p 2222` to the address of the node does not
> answer, and it is meant to be so. For a machine that others have to reach, put it in a [network](40-network-ideas.md).

## Turn it off

Above, press **Shut down**. It is like touching the power button of a computer: the system closes its files and turns off. The place of the
screen then says who asked for it and when.

**Force stop…**, in the three dots, is pulling the plug. It is for a system that no longer answers.

You can leave this machine there. Off, it only takes up the space of its disk, and the next chapters use it.

## All the fields of New machine

| Field | What it is |
|---|---|
| **Node** | Where it is made. Only if the page shows several |
| **Install from** | A disc of the node, a [template](11-templates-and-cloud-init.md), a disc of your computer, a machine [from another platform](16-import.md), or nothing for now |
| **File** | The disc that is uploaded. It stays in **Images** for the next machine |
| **Name** | Letters, digits, dot, hyphen or underscore, up to 63 |
| **Project** | Whose machine it is. Only if your user [makes machines in projects](51-projects.md) |
| **Made for** | The processor that the disc is for, PC or ARM. Only when it is not known and has to be asked |
| **System** | What you are going to install. Write a part of its name, such as `deb`, and choose it in the list. It changes the proposed size and what is under **More settings**. If the name of the disc does not tell, it asks you to choose it |
| **Processor** | Cores, from 1 to 128 |
| **Memory** | GiB. A part is valid: 0.5 is half a GiB |
| **Disk** | GiB, up to 16384. It can [grow later](20-storage-ideas.md) |
| **Start it when it is created** | Without the tick it is only created |

What **System** proposes, for some of them:

| System | Cores | Memory | Disk | Besides |
|---|---|---|---|---|
| **Debian, without a desktop** | 2 | 2 GiB | 32 GiB | The fastest disk, network card and screen |
| **Ubuntu Desktop** | 2 | 4 GiB | 32 GiB | Sound. With less memory its installer stops halfway |
| **Windows 11** | 4 | 8 GiB | 80 GiB | Secure Boot, TPM and sound. Its installer refuses less |
| **Windows Server 2025** | 4 | 8 GiB | 80 GiB | Secure Boot |
| **Debian 12 and older, 32 bits** | 2 | 2 GiB | 32 GiB | Legacy BIOS |
| **FreeDOS** | 1 | 0.125 GiB | 2 GiB | A disk, a network card and a mouse that it knows |
| **Another, or not known** | 1 | 1 GiB | 16 GiB | Legacy BIOS, a SATA disk and an Intel network card, which almost any system knows |

There are more than sixty, with their [figures and where they come from](../SYSTEMS.md). You can change every value. If you do, **Back to what is recommended** appears under them.

It never proposes more cores than the node has, nor more than half of its memory. Windows has [a chapter of its own](15-windows.md).

### More settings

The line beside **More settings** says what they are now. For a usual Linux there is nothing to touch.

<details><summary>Every field</summary>

![More settings, open: how the disk is connected, how it starts and what its screen is](img/02-more.png)

| Field | What it is | When to change it |
|---|---|---|
| **Connected as** | **VirtIO, fastest**, made for virtual machines, or **SATA, most compatible**, like a real drive | SATA if the installer does not see any disk |
| **Location** | On which drive of the node the disk is. Only if there are [several](21-locations.md) | |
| **Boot first from** | **Disk** or **Installation disc** | The disc, to start from it when the disk already has a system |
| **Firmware** | **UEFI**, the present one, or **Legacy BIOS** | BIOS, for old systems. Decide it before installing: the system is prepared for one of them |
| **Secure Boot** | Only signed systems start | When the system asks for it, as Windows 11 does |
| **TPM 2.0** | A chip that keeps keys | The same |
| **Video card** | **VirtIO**, which follows the size of the window; **Standard**; or **Cirrus** | Standard, if the screen stays black |
| **Pointer** | **Exact position**, or **Mouse, for systems without USB** | Mouse, if a very old system ignores it |
| **Clipboard and size** | Whether you can copy and paste with a machine that has a desktop | Off, if nothing should pass between them |
| **Sound card** | **None**, or one that is heard in the page | For a machine with a desktop |
| **Card** | Which one the system sees: [the models](10-machines.md#network-cards) | If the system finds no network card |
| **Connection** | How the card reaches the rest: **NAT**, a **Network** or a **Bridge** | See [networks](40-network-ideas.md) |
| **Published ports** | With NAT, pairs such as `2222:22, 8000:80` | |
| **Add card**, **Remove** | Up to 8 cards, or none | |
| **Start** | **By hand**, or **Together with the node** | For servers, together with the node |
| **Order**, **Then wait** | Which one starts before, and how many seconds until the next | If one needs another: first the database, then the web |
| **Tags** | Words to group and find machines, separated by commas | When there are many |

</details>

## When something is not right

| What you see | What to do |
|---|---|
| "… is not an ISO file" | The file has to end in `.iso`. A disk of another platform, such as `.vmdk` or `.qcow2`, is brought in [another way](16-import.md) |
| "Choose the file of the disc first" | You asked for a disc of your computer and have not chosen it |
| "…: the upload was interrupted" | The connection was cut. Choose the file again |
| "Only … of memory are free now." | It is a warning. If there is not enough when it starts, turn another one off or give this one less |
| "The node has … of memory: with more than that it will not start." | Ask for less |
| "Host port 2222 is in use" | Another machine or program of the node has that port. Choose another number |
| The installer comes back after installing | It started from the disc again. Take the disc out, and see that **Boot first from** says **Disk** |
| The installer does not see any disk | Turn the machine off. In **Disks**, open the menu of the disk, choose **Change to SATA…**, and start it again |
| **Guest** says "Not answering" with the agent installed | See inside whether it runs: `systemctl status qemu-guest-agent`. If the page says that the machine was started without the connection for it, restart it from the page and not from inside |
| "It stopped by itself" | It was turned off from inside, or it failed. [When something fails](80-find-a-fault.md) says where to look |

## Try it

**1.** Make another machine from the same disc. Do you have to wait for the upload again?

<details><summary>Answer</summary>

No. The disc is already in the node, and **Install from** offers it by its name.

</details>

**2.** The machine will have a web on port 80, and you want to see it from the node at port 8000. What do you write, and where?

<details><summary>Answer</summary>

`2222:22, 8000:80` in **Published ports**. Then, in the node, `curl http://127.0.0.1:8000`, after `apt update && apt install curl`. Until there is a program inside that listens on port 80,
nothing useful answers.

</details>

**3.** A colleague tries `ssh -p 2222 ana@192.0.2.10`, where 192.0.2.10 is your node, and cannot enter. You can, from the node. What is wrong?

<details><summary>Answer</summary>

Nothing. A published port of a machine is only for the node itself. If your colleague has to enter, the machine needs a [network](40-network-ideas.md).

</details>

## To know more

- [The page](03-the-page.md), the next chapter.
- [Templates and copies](11-templates-and-cloud-init.md): how not to answer the installer ever again.
- [The API](../API.md), for whoever wants to do this with a program.
