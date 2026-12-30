# The Oxhive guide

[Español](es/README.md)

From the first machine at home to a cluster that a company depends on. It begins with nothing taken for granted: if you can
use a computer, you can start at the first page. Each chapter says what to know before, and links it.

> **Careful.** Oxhive is at an early stage. Learn with it, try it, and do not put on it anything that you cannot lose.
> What it does not do yet, or does in a way that you would not expect, is in the [known limits](../LIMITS.md).

![Three routes: at home, a small company leaves out several nodes, and a cluster reads every part](img/00-way.svg)

## Which way is yours

**At home, one computer.** Read [First steps](#first-steps) in order. Then [Machines](10-machines.md) and
[Templates](11-templates-and-cloud-init.md), and [Backups](30-backups.md) before you keep there anything that matters.
The rest can wait until you need it.

**A small company, one or two nodes.** The same, and then storage, networks and people whole. Fill in the sheet of
[A plan of backups](35-a-plan-of-backups.md) before the first machine that somebody works with, and do the list of
[Hardening](55-hardening.md) before others can reach the page.

**A cluster, three nodes or more.** Everything, in order. Read [How to design it](82-design.md) before buying anything, and
rehearse [Disasters](81-disasters.md) before the first real one.

**You come from Proxmox or VMware.** Begin at [the page of equivalences](90-from-proxmox-and-vmware.md). It says how each thing is called
here, and which chapter has it.

**Something is broken now.** Go to [Find a fault](80-find-a-fault.md), or to [Disasters](81-disasters.md) if it does not start at all.

## The map

The time is for reading, without the exercises.

### First steps

| Chapter | You will be able to | |
|---|---|---|
| [00 The ideas](00-ideas.md) | Say what a machine, a container, a node, a network and a backup are | 9 min |
| [01 Install it](01-install.md) | Turn an empty computer into a node, and have its page open, safely | 23 min |
| [02 The first machine](02-first-machine.md) | Go from an empty page to a Linux that you can enter | 12 min |
| [03 The page](03-the-page.md) | Find anything in it, also with the keyboard | 9 min |

### Machines and containers

| Chapter | You will be able to | |
|---|---|---|
| [10 Machines](10-machines.md) | Understand and change every part of a machine | 19 min |
| [11 Templates and cloud-init](11-templates-and-cloud-init.md) | Make ten equal machines without installing ten times | 15 min |
| [12 Change it while it runs](12-change-while-running.md) | Give memory, disks and cards without turning it off | 14 min |
| [13 Priorities, guarantees and limits](13-priorities-and-limits.md) | Keep one machine from slowing the others | 14 min |
| [14 The screen and the keyboard](14-screen-and-keyboard.md) | Work inside a machine from the browser | 14 min |
| [15 Windows](15-windows.md) | Install a Windows that is well prepared | 20 min |
| [16 Import](16-import.md) | Bring machines from another platform | 9 min |
| [17 Folders of the node](17-folders-of-the-node.md) | Let a machine see a folder of the node | 7 min |
| [18 Containers](18-containers.md) | Run a web with its database in two containers | 25 min |
| [19 A container or a machine](19-container-or-machine.md) | Choose between them, and say why | 6 min |
| [28 Android](28-android.md) | Use an Android from the browser, with a finger or a mouse | 6 min |

### Storage

| Chapter | You will be able to | |
|---|---|---|
| [20 The ideas of storage](20-storage-ideas.md) | Know what happens between a machine and the drive | 8 min |
| [21 Locations](21-locations.md) | Choose where disks are kept, and move them | 12 min |
| [22 Network drives](22-network-drives.md) | Use the storage of another computer | 15 min |
| [23 The health of the drives](23-health-of-the-drives.md) | Know that a drive is failing before it does | 7 min |
| [24 Snapshots](24-snapshots.md) | Try something risky and go back | 9 min |
| [25 Suspend and memory](25-suspend-and-memory.md) | Switch a machine off without closing anything, and go back to an instant with it running | 10 min |
| [26 Devices of the node](26-devices.md) | Give a USB device or a card of the node to a machine | 8 min |
| [27 Take a machine away](27-take-a-machine-away.md) | Leave with a machine as OVA, qcow2 or raw, and check that it arrived whole | 6 min |
| [28 A drive of the system has failed](28-the-drives-of-the-system.md) | Change one of the two drives of the node with the machines running, or add the second one | 9 min |

### Backups

| Chapter | You will be able to | |
|---|---|---|
| [30 Backups](30-backups.md) | Have copies made, checked and encrypted by themselves | 25 min |
| [31 Restore](31-restore.md) | Choose the right way back for each disaster | 18 min |
| [32 Copies far away](32-far-copies.md) | Survive the loss of the whole node | 17 min |
| [33 Another site](33-another-site.md) | Have machines ready in another place | 16 min |
| [34 After an attack](34-after-an-attack.md) | Come back without bringing the attacker with you | 10 min |
| [35 A plan of backups](35-a-plan-of-backups.md) | Decide how much can be lost, and rehearse it | 8 min |

### Networks

| Chapter | You will be able to | |
|---|---|---|
| [40 The ideas of networks](40-network-ideas.md) | Read an address, a mask, a router, a VLAN | 12 min |
| [41 Networks of a node](41-networks-of-a-node.md) | Join machines and take them to your network | 17 min |
| [42 Networks between nodes](42-networks-between-nodes.md) | Have one network over several nodes | 12 min |
| [43 The firewall](43-firewall.md) | Say who may reach whom | 18 min |
| [44 IPv6](44-ipv6.md) | Use it where it is worth it | 9 min |
| [45 Remote access](45-remote-access.md) | Get in from a laptop or a phone | 9 min |
| [46 The map of the networks](46-map-of-the-networks.md) | Know what is left without network if a cable fails | 7 min |

### People and security

| Chapter | You will be able to | |
|---|---|---|
| [50 People and roles](50-people-and-roles.md) | Give each person what they need, and nothing else | 14 min |
| [51 Projects](51-projects.md) | Let a team make its own machines, up to a limit | 11 min |
| [52 Company accounts](52-company-accounts.md) | Use the accounts that people already have | 13 min |
| [53 Second factor and passkeys](53-second-factor-and-passkeys.md) | Keep out whoever steals a password | 11 min |
| [54 Audit](54-audit.md) | Know who did what | 11 min |
| [55 Hardening](55-hardening.md) | Close what does not have to be open | 14 min |
| [56 A catalogue of machines](56-a-catalogue-of-machines.md) | Let anybody ask for a machine that is already prepared, until a day | 11 min |

### Several nodes

| Chapter | You will be able to | |
|---|---|---|
| [60 Several nodes](60-several-nodes.md) | Join nodes and manage them from one page | 9 min |
| [61 Move machines](61-moving-machines.md) | Take a running machine to another node | 9 min |
| [62 High availability](62-high-availability.md) | Have a machine start elsewhere when its node is lost | 16 min |
| [63 Maintenance](63-maintenance.md) | Empty a node, repair it and bring it back | 7 min |

### Running it, and becoming an expert

| Chapter | You will be able to | |
|---|---|---|
| [70 Every day](70-every-day.md) | Know what to look at each day, week and month | 18 min |
| [71 Updates](71-updates.md) | Change the version without stopping the machines | 9 min |
| [72 Automation](72-automation.md) | Do with a script what you do with the page | 9 min |
| [73 Rules](73-rules.md) | Have machines on only when they are used, and be told of what matters | 13 min |
| [74 How the node should be](74-how-the-node-should-be.md) | Correct the system under Oxhive without being left outside | 14 min |
| [80 Find a fault](80-find-a-fault.md) | Go from the symptom to the cause | 42 min |
| [81 Disasters](81-disasters.md) | Keep calm when a node, a drive or a key is lost | 14 min |
| [82 How to design it](82-design.md) | Size nodes, networks and drives | 9 min |
| [83 How it works inside](83-how-it-works.md) | Know what goes on if each part dies | 6 min |

### To look things up

| Chapter | What is in it | |
|---|---|---|
| [90 From Proxmox and VMware](90-from-proxmox-and-vmware.md) | What each thing is called here | 10 min |
| [91 Words](91-words.md) | Every word that this guide explains | 18 min |
| [92 Exercises](92-exercises.md) | Longer practice, that joins several chapters | 5 min |

## How a chapter is made

First the idea, with a drawing. Then a real case, step by step, with how to know that it went well. Then every function, with a table at the
end. Then the messages of what goes wrong. The last part is to try it yourself, with the answers folded.

Examples use invented names, and addresses such as `192.0.2.10` that belong to nobody. Put yours in their place.

The technical pages, in [docs](../), say how each part is made and what was tried. The guide links them at the end of each chapter.
If you write or correct a chapter, read [how this guide is written and drawn](STYLE.md) first.
