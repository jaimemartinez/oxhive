# Templates and cloud-init

[Español](es/11-templates-and-cloud-init.md)

At the end of this chapter you will be able to prepare a system once and make ten machines from it, each one with its own name, its own user and its own address. Before
it, read [Machines](10-machines.md).

This was done with Ubuntu 24.04 on a virtual server, asking through the API what the page asks: a copy, a template with a linked machine, a restored backup, and the network cards, start after start.

## Ways of having another one

You have a machine that works and you need one more like it.

| | What it does | When |
|---|---|---|
| **Copy…** | With the machine off. Copies its disks whole. The new one does not depend on the first | One more machine |
| **Copy it as it is now…** | With the machine running. Makes from 1 to 20 in seconds, which [share its disks](#a-copy-of-a-machine-that-runs) until you separate them | A rehearsal before a change, with the data of today |
| **Turn into template…** and **New machine…** | Freezes a prepared machine, and makes others that only keep what differs from it | Several equal machines |
| Restore its [backup](31-restore.md) as another machine | The same as a copy, but as it was that day | The first one is not here any more |

A **template** is a machine that no longer starts. It is only there for others to be made from it.

![Two full copies have all of the disk each. Two linked machines keep only their differences and read the rest from the template](img/11-linked.svg)

A **linked** machine is ready in a moment and is small. In exchange, it needs the disk of the template for ever. That is why Oxhive does not let you delete or change a template while a machine is linked to it.

> **Careful.** All the linked machines read the same disk of the template. If the drive under it fails, all of them fail. Their backups are complete, and are restored without the template.

## A system that sets itself up

Ten machines from the same disk would have the same name, the same password and the same keys. Something has to make each one different.

In Linux that is done by **cloud-init**, a small program inside the system that looks for instructions on the first start. Most distributions publish *cloud images*: disks with a system already installed that carry it. You do not install them. You start them and tell them who they are.

![You write the name, the user and the key. Oxhive puts them in a disc, and cloud-init reads it inside on the first start](img/11-cloud-init.svg)

In Oxhive those instructions are the **Initial configuration** of the machine. With a system that does not have cloud-init, such as one that you installed yourself from a disc or Windows, they do nothing.

The cloud images of FreeBSD have a program of their own for this. It sets the name, the user, the keys and the password. Three things are different there. Leave **Install the QEMU guest agent** on, because `sudo` comes with it. Leave the address in
**Automatic**, because a fixed one is left without its gateway. And a card that you add later has to be set up inside.

## A real case: three equal web servers

Ana needs three small web servers for three shops, with the same programs and different names.

### 1. The first one

1. In **Images**, open the tab **Disk images**. Press **From an address…** and give the address of the cloud image of Ubuntu, from its [own page](https://cloud-images.ubuntu.com/). Or download it on your computer and use **Upload image**.
2. Press **Create machine…** beside it. Name it `base`. In **Firmware** choose **UEFI**, and in **Disk bus**, **VirtIO, fastest**. Cloud images have the driver.
3. In **Initial configuration**, choose **Set by Oxhive** and write the user `ana` and your SSH public key. It is the line of a file that ends in `.pub`, such as `~/.ssh/id_ed25519.pub`.
4. Press **Import**. When it ends, start the machine.

After one or two minutes you can go in with `ssh ana@` and the address of the machine, without a password.

### 2. What the three will have

Inside `base`, install what is common to all:

```sh
sudo apt update && sudo apt upgrade
sudo apt install nginx
```

Do not put in it anything that has to be different or secret: no data of a customer, no password of a database, no certificate. Whatever is there will be in every machine.

### 3. Leave it as new

The system has already written down who it is. Make it forget that, so that each new machine decides again:

```sh
sudo cloud-init clean --logs --machine-id
sudo rm -f /etc/ssh/ssh_host_*
sudo poweroff
```

The first line has two effects. The next start will be a first start again. And the number in `/etc/machine-id`, by which Linux knows itself, is made again.

> **Careful.** Do not skip this. Two machines with the same `machine-id` can pass for the same one in a network where another device gives the addresses, and both get the same address. Then one works or the other does, never both.

Do not start `base` again after this. If you do, repeat it.

### 4. The template

In the menu of `base`, press **Turn into template…**. Read the notice and accept. The machine is now under **Templates** in the list, and **Start** is off.

### 5. The three machines

1. In the menu of the template, press **New machine…**.
2. Name it `shop-one`. In **Disks**, leave **Linked, stores only the differences**.
3. In **Configuration** leave **Same as the original, with a new host name**. The user and the key are the ones of `base`, and the name is that of the machine.
4. Press **Create**, and start it.

Do it again with `shop-two` and `shop-three`. If a word and a number are good names, make the three at once: name it `shop` and write 3 in **How many**, and they are `shop-1`, `shop-2` and `shop-3`. In **Hardware** of each one, **Linked to** says the template. In the template, **Linked machines** says the three.

Each machine gets its own network address (MAC). Published ports are not copied, because two machines cannot have the same port of the node. Give each one its own.

### 6. Next month

There are updates. The three machines are already on their own: each one is updated inside, as any other. The template does not change under them.

For the machines that you will make from now on, make a new template: **Full copy…** of the old one, start it, update it, leave it as new again, and turn it into a template. Delete the old one when no machine is linked to it.

## The initial configuration, field by field

| Field | What it is |
|---|---|
| **Configuration** | **None** leaves the system as it is. **Set by Oxhive** opens the rest |
| **Host name** | The name inside. If it is empty, that of the machine |
| **User** | Up to 32 lowercase letters, digits, `-` or `_`. Not `root`. It takes the place of the usual user of the image, with its permission to use `sudo` |
| **SSH public keys** | One in each line, up to 32. The public one, never the other |
| **Password** | **None, only SSH keys**, which is the best; **A new one**; or **Keep the current one** if it had one |
| **Address** | **Automatic (DHCP)**, or **Fixed** with its address and prefix (`192.0.2.10/24`), its **Gateway** and up to 4 **DNS servers** |
| **Install the QEMU guest agent** | Installs it on the first start. It needs the Internet then. [What it is for](10-machines.md#the-guest-agent) |

The password also serves to go in with the text console: without one you cannot, because a key is of no use there. If the network of a machine fails, a password is the only way in from the page.

**Address** is for the first network card. The others ask for theirs in their network. A card that you add later is set up on the next start.

We watched this in Ubuntu 24.04: a second card with a fixed address had it from the first start, and a third one, added later, had its own after the next. It was still the same system, and its first card kept its address.

A machine that was configured before Oxhive set up every card stays as it was: only its first card is set up, and nobody touches what you wrote by hand for the others. Save its **Initial configuration…** again and all its cards are set up. Read [Change it later](#change-it-later) before.

### Change it later

With the machine off, **Initial configuration…** is in its menu. The dialog says it clearly: *Saving makes the system configure itself again on the next start, as if it were new.* Think of three things:

- The keys by which SSH knows the machine may be made again. Your computer will warn you that the machine has changed.
- It does not undo anything. If you change the user, the earlier one stays inside, with its files and its key. Delete it by hand.
- What you wrote by hand in the network file of cloud-init is lost at each start. In Ubuntu that file is `/etc/netplan/50-cloud-init.yaml`. Write yours in another file beside it. We did both: what was in the first one was gone after the next start, and what was in the other stayed and counted.

### The password

Oxhive does not keep the password, only a hash: a figure that is made from it and does not lead back to it. The hash is in the settings of the machine and in its backups. Whoever is `root` inside the machine can read it. Do not use there a password that you use somewhere else.

## A copy of a machine that you installed

**Copy…** also works with a system without cloud-init, and with Windows. The copy is exact, and its system believes that it is the original. If both were on the same network, they could be given the same address.

So a copy without an initial configuration **starts apart**: it has its network cards, but they are connected to nothing. If its [guest agent](10-machines.md#the-guest-agent) answers and it is a Linux, Oxhive gives it another name and another identity, and starts it again on its networks. It takes two starts, and you do nothing.

In these cases it waits for you, and its page says why:

- It has no agent, or it is Windows.
- It has a fixed address. Change it from its screen first.

Then press **Connect to its networks…** on its page. A copy with an initial configuration, or with all its cards in NAT, is on its networks from the first start.

Think also of what else must not be twice:

- **Its place in a domain**, if it is in one.
- **Work that it does by itself.** A copy of the shop also sends the letters to the customers.
- **Windows** has numbers of its own and a licence. To make many from one, prepare it with the tool of Microsoft for it, [Sysprep](https://learn.microsoft.com/windows-hardware/manufacture/desktop/sysprep--system-preparation--overview), and look at what your licence allows.

If the machine has a TPM, the copy gets another one, empty. A disk encrypted with BitLocker will ask for its recovery key. Have it at hand, or decrypt the disk before you make a template. [Windows](15-windows.md) says more.

### A copy of a machine that runs

Ana wants to try an update on `shop` without stopping it, and with the orders of today.

1. In the menu of `shop`, press **Copy it as it is now…**.
2. Write the **Name** and **How many**. Leave **Start them** marked, and press **Copy**.

`shop` goes on running. The copy starts from the disks as they are at that instant, as after a power cut, and not from the memory. If the guest agent answers, its files are at rest first. Then the copy goes through what was said above: it starts apart, gets another name and identity, and starts again on its networks. With cloud images of 1 GiB of memory, one copy could be used after 36 to 63 seconds ([measures](../COPIES.md#the-identity)).

The copy takes up almost nothing, because it reads from the disks of `shop` what it has not changed. While it does:

- `shop` cannot be deleted or moved, and what it rewrites is kept for the copy. Its page says how much that is.
- The copy cannot be backed up, copied, moved or protected, and has no snapshots.

If you are going to keep it, press **Give it disks of its own…** on its page, or **Separate it…** on that of `shop`. Everything is copied in the background, and both go on running. You can also ask for it from the beginning, with **Give them disks of their own**. If you are not going to keep it, delete it.

A machine that is protected by [high availability](62-high-availability.md) cannot be copied while it runs.

### A backup restored as another machine

It is the same case: the restored machine believes that it is the original. Oxhive looks for the original on this node and on the ones paired with it.

| The original | The restored machine |
|---|---|
| Is not there any more | Is on its networks from its first start. Nobody asks you anything |
| Is there, and you chose **A new one** in **Network address** | Starts apart, and its agent connects it as with a copy. Without an agent, you connect it |
| Is there, and you left **The one it had** | Starts apart until you connect it. Only one of the two can use that address at once |
| Is not known, because a node does not answer | Starts apart, and its page says which node |

If you lost a machine and restore it, you are in the first line. If a node is switched off and you know that the original is not there, press **Connect to its networks…**.

## What goes wrong

**You cannot go in, and the machine asks for a password that you never set.** cloud-init did not do its work. Open the [text console](14-screen-and-keyboard.md) and read the start. The usual causes are an image without cloud-init, and a system that had already done its first start: go back to *Leave it as new*.

**Invalid SSH public key: paste one whole line of a .pub file for each key.** Usually the line was cut in two when it was copied, or it is the private key. If you pasted the private one, nothing was saved, but do not leave it in the clipboard.

**The address must include its prefix length, such as 192.0.2.10/24.** The figure after the bar says how large the network is. At home it is almost always 24. See [The ideas of networks](40-network-ideas.md).

**The gateway must be another address of the same kind.** The gateway is your router, and not the machine. Both have to be IPv4, or both IPv6.

**The original has a fixed network address: give the copy its own initial configuration.** Two machines cannot have it. Choose **Set by Oxhive** and write another address.

**Shut it down first.** Only a machine that is off can be made a template, or get another initial configuration. To copy one that must not stop, use [a copy of a machine that runs](#a-copy-of-a-machine-that-runs).

**While there are machines linked to a template, it cannot be deleted or changed.** See who they are in **Linked machines**. To be free of the template, make a **Copy…** of each one, which is whole, and delete the linked one when the copy works.

**Not enough free space: … MiB are needed and there are … MiB.** It is said before anything is copied. Choose another [location](21-locations.md), or a linked machine.

**It makes another machine, and you cannot create any.** Being administrator of one machine is not enough: a copy takes room of the node. See [People and roles](50-people-and-roles.md).

## Try it

**1.** You make three linked machines from a template of 3 GiB and write 1 GiB in each one. How much of the drive do they use, with the template? And with full copies?

<details><summary>Answer</summary>

About 6 GiB: 3 of the template and 1 of each one. With full copies, about 15: 3 of the template and 4 of each one.

</details>

**2.** You find a serious fault in the system of the template, with three machines linked to it. Is it enough to correct the template?

<details><summary>Answer</summary>

No, and Oxhive does not let you. Each machine has to be updated inside. If the disk of the template changed under them, their differences would no longer fit and all three would break. Make a new template for the next ones.

</details>

**3.** Make a machine from a cloud image with a key and without a password. Take its network card out and try to go in from the page. What do you need?

<details><summary>Answer</summary>

A password. Shut it down, open **Initial configuration…**, and choose **A new one** in **Password**. On the next start you can go in with it from the text console.

</details>

## Every function

| Function | Where | What it is for, and its limits | Who may use it |
|---|---|---|---|
| **Copy…**, **Full copy…** | Menu of a machine that is off, or of a template | Whole disks. Without snapshots or published ports | Administrator of all, or whoever may make machines |
| **Copy it as it is now…** | Menu of a machine that runs | From 1 to 20, which share its disks. Not of one that is protected, or that still shares the disks of another | Administrator of all, or whoever may make machines |
| **Give it disks of its own…**, **Separate it…** | The page of the copy, and that of the original | Then neither needs the other | Administrator of the machine. For all the copies of one, administrator of all |
| **Cancel copy** | The same menu, while it copies | Stops it and deletes what was copied | Administrator of the machine |
| **Turn into template…** | Menu of a machine that is off, with disks | It no longer starts or changes, and loses its automatic start | Administrator of the machine |
| **New machine…** | Menu of a template | **Linked** or **Full copy**, with its place and its initial configuration | Administrator of all, or whoever may make machines |
| **Turn back into machine** | Menu of a template | Only without linked machines | Administrator of the machine |
| **Initial configuration…** | Menu of a machine that is off | [Field by field](#the-initial-configuration-field-by-field) | Administrator of the machine |
| **Connect to its networks…** | The page of a copy, or of a restored machine, that is apart | From then on it is as any other | Administrator of the machine |
| **Linked to**, **Linked machines** | **Hardware** | Who depends on whom | Whoever sees the machine |

For programs:

| Call | |
|---|---|
| `POST /vms/{id}/clone` | Make another one: `name`, `linked`, and if you want `id`, `guest` and `locations` |
| `POST /vms/{id}/clone/cancel` | Stop it |
| `POST /vms/{id}/copies` | Copy one that runs: `name`, `count`, `start`, `separate` and `locations` |
| `POST /vms/{id}/separate`, `POST /vms/{id}/copies/separate` | Separate a copy, or all those of a machine |
| `PUT /vms/{id}/template` | `{"active": true}` or `false` |
| `GET /vms/{id}/links` | Its template, and the machines linked to it |
| `POST /vms/{id}/connect` | Connect one that is apart to its networks |
| `PUT /vms/{id}/guest` | The initial configuration, or `null` to take it away |

[Automation](72-automation.md) makes ten machines with a few lines.

## To know more

- [Storage](../STORAGE.md): what linked disks are, and in which locations they can be.
- [Copies](../COPIES.md): how a machine is copied while it runs, and what each one can do meanwhile.
- [Import](16-import.md): all the kinds of image that can be uploaded.
- [cloud-init](https://cloudinit.readthedocs.io/): its own documentation, for what goes beyond these fields.
