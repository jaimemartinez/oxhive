# How the node should be

[Español](es/74-how-the-node-should-be.md)

At the end of this chapter you will know whether the system under Oxhive is well set up: its clock, who enters by SSH, what answers to the network. You will correct it from the page, seeing the exact change before, and without being left outside. You need
[Oxhive installed](01-install.md), and to know what [an address and a port](40-network-ideas.md) are. [Hardening](55-hardening.md) does a part of this by hand, and says why.

The pictures are of a node with two things that are not right. A [trial](../../packaging/trial/setup.py) makes the changes of SSH, of the firewall and of the time zone with the real service and a real SSH, also when nobody confirms them. The two cards have [their own trial](../../packaging/trial/way.py). The servers of names, KSM and the definition were read in the program.

## The idea

A node is a computer with Linux, and Oxhive runs on it. If its clock is wrong, or anybody may try passwords by SSH, the machines are in danger although Oxhive itself is well. Nobody looks at those things again after the first day.

The page **How it should be** looks at them for you. Of each one it says how it is, how it should be, since when it differs and why it matters. There is no mark out of a hundred. And **it repairs nothing by itself**: somebody may have changed it on purpose.

When you do want to repair something, this is what happens:

![You see the exact change and accept it. The node writes how it was, makes it and waits. If you confirm that it works, it stays. If nobody does in 3 minutes, it is undone](img/74-change.svg)

The waiting is for the changes that can close the door behind you: SSH, the firewall, the servers of names and the cards. If you are left outside, you cannot confirm. So you do nothing, and the door opens again by itself.

## A real case: a node with two things to correct

### 1. Look

You have to be an administrator of everything. Open **Nodes**, and its tab **How it should be**.

![Two things differ: entering by SSH with a password is possible, and the program old-shop is open to the network. The updates are not known, and the rest is as it should](img/74-page.png)

What differs is above. **Overview** says it too: "2 things of the node are not as they should be".

| State | What it means |
|---|---|
| **Differs** | It is not as it should be. **Since** is since it was first seen so |
| **Not known** | It could not be read, and **Details** says why. It is neither good nor bad. In the picture it is the updates: they are only looked at if the system is Debian |
| **Kept so** | It differs, and somebody decided that it stays, with a reason |
| **As it should** | Nothing to do |

**Details** has the why of each thing. Read it before repairing: you may find that it is so on purpose.

### 2. Turn off the passwords of SSH

First check that you enter with your key, from your computer. Leave that connection open. Then press **Repair…** in "Entering by SSH with a password":

![The repair: a new file of three lines, SSH reads its settings again, ana has a key and can become root, and 3 minutes to confirm it](img/74-repair.png)

- In green is what is written, line by line. Here it is a new file. No file of yours is changed.
- Below is what to know before. The first line says who can still enter with a key and look after the node. If you are not there, stop.
- **Time to confirm it** goes from 3 to 15 minutes.

If you have a [second factor](53-second-factor-and-passkeys.md), it is asked for here. Press **Make this change**.

### 3. Prove that you can enter, and confirm

![A change waits: it is undone alone in 2:59. Below, the buttons It works: keep it, and Undo it now](img/74-waiting.png)

The page still answers, but that says nothing of SSH. Open **another** connection by SSH, without closing the first one. If it lets you in, press **It works: keep it**. If it does not, press **Undo it now**, or wait.

Nothing else can be changed while one change waits.

**How to know that it went well.** The line says **As it should**, and "Not possible: only with a key". Under **Changed from here** there is a line, SSH, with **Undo…**.

### 4. Close a program that nobody uses from outside

`old-shop` is a program of this node that somebody left there years ago. It answers to the whole network at the port 8099. Press **Repair…**. It says what is lost: nobody reaches it any more from outside of the node, nor from its machines and containers. Inside the node it goes on answering, and what is already connected stays connected.

This change waits for you too. Before confirming, try whatever else you use of this node.

What is closed is that program at that port, and not the port for everybody. If another program takes the port 8099 tomorrow, it is not closed, and the page tells you about it.

> **Careful.** This does not say who may come in. It only closes whole programs, and it never offers those of Oxhive nor SSH. To let in only the office, you need [a firewall in the node](55-hardening.md#2-a-firewall-in-the-node). With `ufw` or another one there, the open programs are **Not known** here, and nothing is offered: decide it in that firewall.

### 5. Or say that it is so on purpose

Perhaps the printer of the office needs `old-shop`. Then open **Details**, press **Keep it so…** and write the reason. It does not count as a difference any more. Whoever looks sees the reason, and in **Details** who decided it and when.

It is only for how it is today. If the program opens another port, it is told again. **Tell it again** takes back what you decided.

## The time zone

A system begins in UTC, which is the hour of no place. If you asked for the backups from 22:00 on, they may begin in the middle of your day. That is why it says "UTC, chosen by nobody" until you choose. If your place does use UTC, choose UTC.

1. In "Time zone", press **Change…**.
2. In **City or country**, write yours. Each answer has the hour that it is there now.
3. Read what happens with the backups, and press **Change the time zone**.

No machine stops, and this change does not wait to be confirmed. The machines keep their own hour, and [each rule](73-rules.md) the zone that was chosen for it. The page shows the other hours by the clock of your computer.

The clock itself is another line, "The clock". If no server keeps it in time, **Overview** says that before the rest. With a wrong hour, certificates and the codes of the second factor fail.

## What your site decides

Most of it is the same for everybody. Three things are yours, and they are in **Definition…**:

| | What it is |
|---|---|
| **Servers of time** | With the same ones in all the nodes, they agree on the hour. Empty is the ones that there are |
| **Servers of names (DNS)** | Whom the node asks for the address of a name. Empty is the ones that there are |
| **Equal memory kept once (KSM)** | If two machines have the same thing in memory, the node keeps it once. It saves memory and costs processor, and one machine can find out what another one has. Do not turn it on if you do not trust all of them |

Below, tick the other nodes that get the same. **Save** changes nothing in the system. Each node then says what differs, and it is repaired there. The reasons for what is kept, and the time zone, are of each node.

After changing the servers of names, the node looks up the names that it needs: where its updates come from, its servers of time and the nodes that it is [paired](60-several-nodes.md) with. If it does not find one that it found before, everything is put back at once.

## Two cards for the way to the node

If the card or the cable by which you reach the node breaks, you do not reach it. Below the list, **The way to the node** says which card it is. With another free card, **Use two cards…** joins both:

- **One, and the other waits.** The switch needs no settings. Connect both to the same network.
- **Both at once (LACP).** The switch needs both ports in one group before you begin.

The address of the node does not change. This is confirmed from another computer, at the address of the node itself. In a cluster, it says before what would happen to the protected machines, and offers **Empty this node first…**. [The technical page](../NETWORKS-NODE.md) has each case. **Go back to one card…** undoes it.

## Go back

**Undo…**, under **Changed from here**, leaves a thing as it was before the **first** change that was made from here. It shows the exact change too, and the button is **Put it back**. For the servers of names and the two cards, going back also waits for you to confirm it. In the firewall, it opens everything that was closed from here, and not only the last program.

And from the console of the node, if you do not reach the page:

```sh
/usr/lib/oxhive/oxhive-keeper undo
/usr/lib/oxhive/oxhive-keeper look
/usr/lib/oxhive/oxhive-keeper log
```

The first one undoes the change that waits for a confirmation. The second one shows how the node is. The third one, everything that was changed, with who asked for it.

A small service does all this, `oxhive-keeper`. It is apart from the rest of Oxhive because it has the permissions of root. It can only make the changes of this page, restart the node or switch it off, and turn [networks](41-networks-of-a-node.md#the-first-time) and [containers](18-containers.md#prepare-the-node) on and off. It closes programs only while it runs: if you stop it, what it closed is open again.

## Everything that is looked at

| Thing | It should be | From here |
|---|---|---|
| **Time** | In time with a server, and with the servers of your definition | It is repaired, if `systemd-timesyncd` keeps the time. With `chrony` or another one, it is only looked at |
| **Time**, the zone | The one of your place, chosen by somebody | It is changed at any moment |
| **Name and DNS** | The same name now and after a restart. At least one server of names, or those of your definition | The servers, if `systemd-resolved` is used. Not the name |
| **SSH** | Nobody with a password. Root only with a key, or not at all | It is repaired |
| **Updates of Debian** | The fixes of your version of Debian install themselves, those of security and those of its revisions, which bring the ones of QEMU. Never another version. The node does not restart by itself | It is repaired, if `unattended-upgrades` is installed |
| **Kernel** | KVM is ready. KSM, as you decided. The node runs the newest kernel that is installed, and each machine the QEMU that is installed. No known fault of the processor is open. `runc`, which starts the containers, is the last one that your version of Debian offers | Only KSM. For the rest, **Details** says what to restart, which machines, or what to look at in the firmware |
| **Certificate** | Valid, and renewed in time | On its page, with **Open certificate** |
| **Services** | Three of Oxhive are on: the one that shuts the machines down in order, the one that reads the drives and the one of the updates. Old ones without encryption, such as `telnet`, are off | It is repaired |
| **Firewall of the node** | Only Oxhive and SSH answer to the network | Each program is closed by itself |
| **Way to the node** | If you use two cards, both with a cable | **Use two cards…** |
| **Users of the system** | Nobody else is root under another name, and nobody is without a password. It also says who can become root | No. The users of the system are yours |

The node looks every quarter of an hour, and when somebody opens the page.

An update is not in use only because it is installed. **Kernel in use** differs until the node restarts, and **QEMU of the machines** until each machine is shut down and started from the page, or moved to a node that is up to
date. **Known faults of the processor** repeats what Linux says of them. Without the microcode of the maker, or an old firmware of the server, some stay open.

**runc, which starts the containers** differs when there is a newer one for your system and it is not installed. **Details** has the command. It is not there if the node has no `runc`.

## Every function

| In the page | What it does | In the API |
|---|---|---|
| **Details** | Why it matters, since when, and why it cannot be repaired from here | `GET /setup` |
| **Repair…**, **Make this change** | Shows the exact change, and makes it | `POST /setup/show`, `POST /setup/make` |
| **It works: keep it** | Confirms the one that waits | `POST /setup/confirm` |
| **Undo it now** | Undoes the one that waits | `POST /setup/drop` |
| **Keep it so…** | It stays as it is today, with a reason of up to 300 characters | `PUT /setup/kept/{point}` |
| **Tell it again** | Takes that back | `DELETE /setup/kept/{point}` |
| **Change…** | The time zone | The same as **Repair…** |
| **Definition…** | What your site decides | `PUT /setup/definition` |
| **Undo…**, **Put it back** | How it was before the first change | `POST /setup/back/show`, `POST /setup/back` |

All of it is for an administrator of everything. Changes are made and undone in the browser: a token cannot. For another node, choose it above, in **Node**. Everything is in [the audit log](54-audit.md).

## When something is not right

| It says | What it means, and what to do |
|---|---|
| "SSH: nobody confirmed the change in time, so it was undone" | It is as before. If you could enter, do it again and confirm it. If you could not, look at your key first |
| "It is not repaired from here: only ana can enter and look after the node, with a password, and there is no key that sshd would accept. …" | Without passwords nobody would get in. Add your public key to `~/.ssh/authorized_keys` in the node, enter with it, and come back |
| "The node is not as when this change was shown. Look at it again" | Something changed since you opened the window. Nothing was done |
| "… is still not as it should be (…): something else in the node decides it" | Another file says the opposite and counts more. All was put back. Look for that file |
| "Another change waits for somebody to confirm it. Confirm it or undo it first" | One at a time |
| "… was written by somebody else, and it is where Oxhive would write" | There is a file with that name that is not of Oxhive. Look at it, and move it if nobody needs it |
| "Somebody changed … after Oxhive did, so it is not touched" | It is not undone from here any more. Do it by hand |
| "it listens at TCP 8099, and the node has other rules (…) that may close it. Decide it there" | There is another firewall, such as `ufw`. Decide it there |
| "… cannot be written yet by the service that repairs" | A program was installed a moment ago. Wait half a minute and try again |
| "Nobody looks at how the node is set up" | The service is off. The page has the line that starts it: `systemctl enable --now oxhive-keeper` |

## Try it

**1.** You turn off the passwords of SSH, and at that moment the power of your house goes. Nobody confirms it. How is the node ten minutes later?

<details><summary>Answer</summary>

As before: with passwords. It does not depend on your browser. After 3 minutes the node undoes it by itself. If the power of the node went too, it is undone when the node is back.

</details>

**2.** The page says that a program called `cups` is open to the network. What do you do first?

<details><summary>Answer</summary>

Find out what it is, before pressing anything. It is the one that prints. If the node does not print, the best is to remove it. If you need it only inside the node, **Repair…**. If other computers print through it, **Keep it so…**, with that reason.

</details>

**3.** You have three nodes and want the same servers of time in all of them. How many times do you press **Repair…**?

<details><summary>Answer</summary>

Three, one in each node. The definition is saved once, with the other two ticked, but it only says how it should be. Each repair is seen and accepted in its node.

</details>

## To know more

- [How the node should be](../SETUP.md), in the technical page: how each change is made, and what the service may do.
- [Hardening](55-hardening.md): the same with commands, and what this page does not look at.
- [The way to the node](../NETWORKS-NODE.md), for the two cards.
- When something has already failed: [Find a fault](80-find-a-fault.md).
