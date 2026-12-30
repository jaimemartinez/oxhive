# Hardening

[Español](es/55-hardening.md)

At the end of this chapter only what has to be open will be open, and you will know what protects your machines from each other and what does not. You need [Oxhive installed](01-install.md), and to know what [an address, a port](40-network-ideas.md) and [a firewall](43-firewall.md) are.

## The idea

Whoever has the node has everything: every machine, their disks, the users, the backups that are in it. There are three ways to get there, and each one is closed in a different way:

| The way | What closes it |
|---|---|
| Through the network, to something that listens on the node | Few open ports, and only for whoever needs them |
| With the password of a person | [A second factor](53-second-factor-and-passkeys.md), and [little permission for each one](50-people-and-roles.md) |
| From inside a machine that has already been taken | The walls between the machine and the node |

The last one is what is different here from any other server. A web server that is attacked every day is a machine of yours, in the same computer as your invoices.

![Between somebody inside a machine and the node are the machine, QEMU and the walls of Oxhive](img/55-walls.svg)

### What Oxhive closes by itself

- **The page only listens inside the node** until you say otherwise, and what you open to the others is encrypted.
- **Oxhive does not run as root.** It is the user `oxhive`, without privileges, and it can only write in its own folder. A few small services do need root, each one for one thing: networks, containers, the health of the drives, updates. The ones that only some people need come turned off.
- **Each machine is locked in.** Its QEMU can only touch its own disks. It cannot open the file of another machine, start a program, or see the users and the keys of Oxhive.

### What it does not close

Better to know it than to believe the opposite:

- **A flaw in the kernel or in KVM.** The walls are made by the kernel. If it fails, there are none. It is rare, it exists in every hypervisor, and it is corrected with updates.
- **A machine that is translated.** One for another processor, or any on a node without KVM. QEMU [gives no guarantee](https://www.qemu.org/docs/master/system/security.html) that its system stays inside. The confinement still holds its program, but it is one wall less: do not run in it something that you do not trust.
- **A machine with NAT reaches what the node reaches**, also what only listens inside the node. Step 6 says what to do.
- **The firewall of the node.** Who may come in is written by you. Oxhive can only close whole programs, one by one and when you say so, in [How it should be](74-how-the-node-should-be.md).
- **Whoever is root on the node** can do everything, and read everything that is not encrypted.

### What Oxhive changes in the kernel

One setting, and only on a node where a machine is or may be translated: one without KVM, or with the QEMU for another processor installed. When Oxhive starts, it lets the programs that ask for them have huge pages in their shared memory. With that, the QEMU of a translated machine never has memory that it writes to and runs by the same address, and is not slower. The setting is of the whole computer, so other programs that ask for such pages get them too. `journalctl -u oxhive` says when it was changed, and this shows what there is now:

```sh
cat /sys/kernel/mm/transparent_hugepage/shmem_enabled
```

The word in brackets is the one in use. If you had chosen another one than `never`, or your configuration names this setting, Oxhive leaves it alone. To put it back and keep it so:

```sh
echo 'w /sys/kernel/mm/transparent_hugepage/shmem_enabled - - - - never' >/etc/tmpfiles.d/shared-pages.conf
systemd-tmpfiles --create /etc/tmpfiles.d/shared-pages.conf
```

Translated machines then go on as fast as before, with one hindrance less for whoever takes control of their QEMU. It counts for each one from its next start.

## A real case: the node of the shop

There is a node at `192.0.2.10`. The people who administer it are in the office, `192.0.2.0/24`. Have a keyboard and a screen at hand for the first time: a mistake in the firewall or in SSH closes the door behind you.

### 1. Look at what is open

In the node:

```sh
ss -ltnup
```

Look at the column **Local Address:Port**. `127.0.0.1` means that only the node itself reaches it. `0.0.0.0`, `*` and `[::]` mean everybody. These are the doors that Oxhive can open to the others, and none is there until you ask for it:

| Port | What it is for | Who needs it |
|---|---|---|
| 22 TCP | SSH. It is of the system, not of Oxhive | Who administers the node |
| 8443 TCP | The page | People |
| 8445 TCP | [Other nodes](60-several-nodes.md) | Only the other nodes |
| 14790 UDP | [Networks between nodes](42-networks-between-nodes.md) | Only the other nodes |
| 14794 UDP | [Remote access](45-remote-access.md) | The Internet |
| 8190 TCP | [Keeping the copies of another server](32-far-copies.md) | Only that server |
| 80 TCP | The authority of [the certificate](01-install.md#which-certificate), if it checks like that | The authority |
| Those that you publish | A [machine](02-first-machine.md) or a [container](18-containers.md) with NAT | Whoever uses it |

In a node just installed, only 8443 is there, and the port 68 of UDP if the node asks for its address (DHCP). Anything else that listens to everybody is not of Oxhive. Ask yourself what it is, and if you do not need it, remove it.

> **Good to know.** With a machine with NAT, `qemu-system-x86` appears with many UDP ports. They are the conversations of that machine with the outside, and they come and go.

### 2. A firewall in the node

`ufw` is the simplest one. The order matters: first what is allowed, and then turn it on.

```sh
apt update
apt install -y ufw
ufw default allow routed
ufw allow from 192.0.2.0/24 to any port 22,8443 proto tcp
ufw --force enable
ufw status verbose
```

The line of `routed` lets through what **crosses** the node, which is the traffic of your machines. Who may talk to whom there is decided by [the firewall of Oxhive](43-firewall.md). Without that line, `ufw` stops the containers with NAT and [remote access](45-remote-access.md).

With other nodes, write one more line for each one, with its address, and with remote access one for everybody:

```sh
ufw allow from 192.0.2.11 to any port 8445 proto tcp
ufw allow from 192.0.2.11 to any port 14790 proto udp
ufw allow 14794/udp
```

Now try it from another computer: the page opens. And from one that is not of the office, it does not.

### 3. SSH only with a key

SSH is off until you [turn it on](01-install.md#a-terminal-in-the-node), and then `root` enters only with a key. Passwords are tried by machines, day and night. A key cannot be guessed. If somebody adds more users to the
node, close passwords for them too. First check that you enter **with your key**, and keep that session open. Then:

```sh
printf 'PasswordAuthentication no\nPermitRootLogin prohibit-password\n' > /etc/ssh/sshd_config.d/10-keys.conf
sshd -t && systemctl reload ssh
sshd -T | grep -E '^(passwordauthentication|permitrootlogin)'
```

The last command says what SSH really does. `without-password` is that root needs a key:

```text
permitrootlogin without-password
passwordauthentication no
```

[How it should be](74-how-the-node-should-be.md) does the same from the page.

Enter from another window before closing the first one.

### 4. Updates of the system

The kernel, QEMU and the libraries are of Debian, and so are their corrections. The node installs them by itself once a day: those of security, and those of the revisions of the same version, which bring the ones of QEMU. See that it is so:

```sh
apt-config dump | grep Periodic
```

```text
APT::Periodic "";
APT::Periodic::Update-Package-Lists "1";
APT::Periodic::Unattended-Upgrade "1";
```

Two things remain for you. A new **kernel** counts from the next restart of the node: [Maintenance](63-maintenance.md) says how to do it without stopping the machines. And a new **QEMU** counts for each machine when it is shut down and started. Restarting it from inside is not enough.

Oxhive itself is updated apart: [Updates](71-updates.md).

### 5. The walls of the machines

Open a machine that is running. In its hardware there is a line, **Confinement**:

| It says | It means |
|---|---|
| Full | All the walls are there |
| Partial | Something is missing, and it says what. Usually the kernel is older than Linux 6.2 |
| None | It is turned off, or that machine was started by a version that did not have it |

It says how the machine was **when it started**. After changing something, shut it down and start it.

By default Oxhive puts all the walls that the system offers. If you would rather have a machine not start than have it start with fewer, say so. In `/etc/oxhive/oxhive.toml`, in the module `vm`:

```toml
args = ["serve", "--confinement", "required"]
```

```sh
systemctl restart oxhive
```

The machines that are running do not notice.

Two walls depend on each machine. **Virtual machines inside it**, in **Edit**, is **No** in a new one: turn it on only where a system runs its own, because it opens one more part of the kernel of the node to that system.
Only an administrator of the whole node can turn it on, and what somebody else copies or restores comes with it off. The
machines from before keep it on, so look at them. And what a machine was made with cannot be taken out while it runs, which leaves nothing for its system to pull out. What you add while it runs can be: if a machine is of
somebody you do not trust, add its disks and cards when you make it.

### 6. Machines that strangers use

A machine with **NAT** goes out through its QEMU, as if it were a program of the node. That is why it reaches also what only listens inside the node, at the address `10.0.2.2`.

The page of Oxhive is there too. Nobody enters it without a password. But it is a door that should not be there for a machine that the whole Internet visits. For those:

1. Give them a card in [a network of Oxhive](41-networks-of-a-node.md), and none with NAT.
2. In [the firewall](43-firewall.md), let the others reach only the port that they serve, and do not let that network reach the others.
3. Do not put in them the passwords of the rest.
4. If the processor has Hyper-Threading, keep two machines from using the two halves of one core at once: turn it off in the setup of the server, where it may be called SMT. A full node gets slower. There is `"--cores-apart"` too, but the kernel of Debian 13 cannot do it: with step 5, the machines would not start.

[Containers](18-containers.md) are separated by less than a machine: they share the kernel of the node. What you do not trust goes in a machine.

### 7. Backups that whoever enters cannot delete

If somebody takes the node, they take the backups that are in it. A copy [in another computer](32-far-copies.md), with a key that can only add, is the only thing that they cannot delete. It is the most important line of this chapter. [After an attack](34-after-an-attack.md) says what to do on that day.

### 8. A drive that somebody takes away

The disks of the machines are files. If the computer or a drive is stolen, or thrown away without erasing it, they can be read, unless they are encrypted. There are two ways, and each one covers what the other does not:

| | What it covers | After a restart |
|---|---|---|
| Encrypt a second drive with LUKS, by hand, and put a [location](21-locations.md) in it. The installer does not encrypt that of the node | All that is in that drive | Somebody writes the password each time that the node starts |
| Encrypt the disks of a machine, in Oxhive | The disks of that machine, also in a [network drive](22-network-drives.md) that others can read | What you choose here |

The second one is done from the page, by an administrator of everything. This part was not pressed for the chapter. It was read in the program.

First, once in each node, on its own page:

1. In **Storage**, under the locations, at **Encrypted disks**, press **Set up…**.
2. In **What opens the disks after a restart**, choose:

   | It opens them | After a restart | It does not protect from |
   |---|---|---|
   | **The TPM of this node** | Its machines start alone | Whoever takes the whole server |
   | **A passphrase** | Machines with encrypted disks wait until somebody presses **Open…** there and writes it. The others start | Whoever takes the server while it is on |
   | **A file** | They start alone if the file is there, for example on a USB drive | Whoever takes the file too |

3. Press **Show the recovery key**. Print it or write it down, keep it away from the node, and type it from your copy. It is not shown again. Then **Prepare**.

Nothing is encrypted yet. That is chosen in each machine:

- **A new one**: mark **Encrypt the disk** when you create it.
- **One that you have**: on its page, under **Disks**, press **Encrypt…**. It can go on running. There has to be room for another copy of its largest disk. A template cannot be encrypted, nor a machine that depends on one, has snapshots, or has detached disks.

**How to know that it went well.** On the page of the machine, each disk says "encrypted".

> **Careful.** Without what opens the node and without the recovery key, the disks are lost: nobody can recover them. It is not the recovery key of the backups. **Check the recovery key…** tries your paper: do it today, and not on the day when you need it.

What you give up, in this version:

- An encrypted machine cannot move to another node, be protected by [high availability](62-high-availability.md), or be copied to [another site](33-another-site.md).
- It cannot be suspended, have a snapshot with its memory, be exported, or be copied while it runs. A template or a linked copy cannot be made from it.
- There is no button to go back.
- What there was before is deleted, and not erased. Parts of it may still be read in that drive. If that matters, encrypt the machine, move its disks to a drive that never had them open, and destroy the old one or erase it completely.
- **Its backups are open if their folder is not encrypted.** The page warns of it. [Encrypt them](30-backups.md#encrypted) too.
- The names and settings of the machines, their TPM, and what the node writes in its swap are not encrypted. The installer does not encrypt the drive of the node.

## The checklist

For the first day, and to read again twice a year:

| | How to see it |
|---|---|
| Only the necessary ports are open, and only for whoever needs them | `ss -ltnup` and `ufw status` |
| The page is not open to the Internet. From outside, [remote access](45-remote-access.md) | From a telephone without Wi-Fi |
| Networks of your own and containers are off, if nobody uses them | [The three dots](18-containers.md#prepare-the-node) of **Networks** and of **Container images** turn them off |
| SSH is off, or enters only with a key | `systemctl is-active ssh`, and `sshd -T` |
| Each person has their own user, and nobody has more than they need | **Users**, and **Access from** |
| Every administrator has a second factor | **Users**, column **Second factor**. [**Sign-in rules…**](53-second-factor-and-passkeys.md#require-it) requires it |
| A session that nobody uses ends | **Users**, **Sign-in rules…**. A node from before they existed has **Never** |
| The tokens have an end, and the least that they need | **My account** of each one |
| The system updates by itself, and the node has restarted since the last kernel | **How it should be**, **Kernel in use** and **QEMU of the machines** |
| The machines say **Confinement** Full | In the hardware of each one |
| The machines that strangers visit are in their own network, without NAT | **Networks**, and the card of each one |
| There is a copy of the backups in another computer, with a key that only adds, and it is encrypted | **Backups** |
| The recovery key of the backups is not in the node | On paper, or in your password manager |
| [The audit log](54-audit.md#send-it-to-another-computer) is sent to another computer, or [a line of it](54-audit.md#prove-it-later) is kept out of the node | **Audit** says where it is sent |
| The disks of the machines that matter are encrypted, if somebody could take the computer or a drive away | In the page of a machine, its disks say "encrypted" |
| The recovery key of the encrypted disks was tried, and is not in the node | **Storage**, **Encrypted disks** |

## Every setting

| Option of the module `vm` | What it does | If you say nothing |
|---|---|---|
| `--confinement available` | Puts all the walls that the system offers | This one |
| `--confinement required` | A machine does not start if one is missing. Those that are running go on | |
| `--confinement off` | None. Only for finding out if the walls are the cause of a fault | |
| `--cores-apart` | Two machines never use the two halves of one core at the same moment. The kernel of Debian 13 cannot do it | They may |

For the encrypted disks, in **Storage**, **Encrypted disks**:

| Button | What it does |
|---|---|
| **Set up…** | Prepares the node. Once |
| **Open…** | Opens the disks after a restart, with the passphrase or with the recovery key |
| **How they are opened…** | Changes between the TPM, a passphrase and a file. The machines go on running |
| **Check the recovery key…** | Says whether your copy is right |
| **Another recovery key…** | Makes a new one. The one of before still opens the copies of a drive that somebody made earlier |
| **A drive of another node…** | Reads the disks of a drive whose node was lost, with the recovery key of that node. Add it as a location first. Then they are imported in **Images** |

The rest is in its own chapter: `--https` and the certificates in [Install it](01-install.md), `--audit-mib` and `--audit-days` in [Audit](54-audit.md), the proxy in front in [who may do what](../ACCESS.md#behind-a-proxy), the port for the other nodes in [Several nodes](60-several-nodes.md).

In the API, `GET /vms/{id}` says in `confinement` the `level` (`full`, `partial` or `none`) and in `missing` what is missing.

## What goes wrong

| What you see | What it means | What to do |
|---|---|---|
| After `ufw enable`, the page does not open | Your computer is not in the network that you wrote | From the keyboard of the node, `ufw allow from YOUR_ADDRESS to any port 22,8443 proto tcp` |
| After `ufw enable`, the containers have no Internet | `ufw` stops what crosses the node | `ufw default allow routed` |
| `ufw` is on, and another node cannot be heard | 8445 TCP or 14790 UDP are missing | The lines of step 2, in both nodes |
| "Permission denied (publickey)" | SSH does not accept passwords now, and your key is not in the node | From the keyboard, add your public key to `/root/.ssh/authorized_keys` |
| **Confinement** Partial | An older kernel, or a QEMU that was built without its own filter | Update the system, restart the node, and shut down and start the machine |
| **The encrypted disks are closed** | The node restarted, and nobody has opened them, or its TPM or its file is not there | **Storage**, **Open…**. The recovery key also opens them |
| A machine does not start with `required` | A wall is missing, and the message says which one | The same. Meanwhile, `available` |

## Try it

**1.** The page is at the port 8443 of all the addresses of the node, and there is a router in front. Is it open to the Internet?

<details><summary>Answer</summary>

Only if the router sends that port to the node, or if the node has an address of IPv6 that is reached from outside. Do not suppose it: try it with a telephone without Wi-Fi.

</details>

**2.** Somebody enters the web server of the shop, which has a card with NAT, and becomes its administrator. What do they have, and what do they not have?

<details><summary>Answer</summary>

They have that machine and what is in it. They do not have the disks of the others or the node. But through NAT they reach everything that the node reaches: the printer, the other computers of the office, the page of Oxhive. In a network of its own, with rules, they would reach nothing.

</details>

**3.** Do step 1 in your node. Is there a line with `0.0.0.0` that you cannot explain?

<details><summary>Answer</summary>

The last column says the program. `dpkg -S` with the path of that program says which package it comes from.

</details>

## To know more

- [Confinement of the machines](../CONFINEMENT.md): each wall, and what is tried against it.
- [The package](../../packaging/README.md), with what each service may do.
- [Protection of data](../PROTECTION.md), for backups that cannot be deleted.
- [How the node should be](74-how-the-node-should-be.md): the page that looks at SSH, the updates and the open programs, and repairs them.
