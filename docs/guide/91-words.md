# Words

[Español](es/91-words.md)

Every word that this guide explains, in one or two lines, and the chapter that has the rest. You do not have to read it in order. When a word stops you in another chapter, look for it here.

<!-- pending: the word for the memory that a machine takes besides its own, when chapter 13 has it -->

## Where each one lives

![A node holds machines and containers. Below them are locations and networks. Outside are another node and another place for backups](img/91-where.svg)

A word almost always belongs to one of these boxes. If you do not know what something is, first ask in which box it is.

## Those that are easily confused

| These | How to tell them apart |
|---|---|
| Disk and drive | A drive can be touched. A disk is what a machine sees, and it is a file or a volume on a drive |
| Snapshot and backup | If the drive burns, the snapshot is gone and the backup is not |
| Paired nodes and cluster | Paired nodes trust each other. Those of a cluster also vote, and need to be three |
| Shut down and force stop | The first asks the system inside. The second cuts the power |
| Restart and reset | The same difference |
| NAT and network | With NAT a machine goes out alone. In a network it is with others |
| Password and passphrase | The password lets you in. The passphrase opens the encrypted backups, and nobody can give you another one |
| Published port and rule | A port is published for a machine with NAT. A rule is for a machine on a network of Oxhive |
| Machine and container | A machine has a kernel of its own. A container uses that of the node |
| Group of people, of machines and of cards | People receive roles, machines share rules of the firewall, and cards share the work of the cable |
| Network between nodes and VXLAN | The first is agreed by the nodes and encrypted. The second is written by hand in each one, and is not |
| Limit of a machine and of a project | One says how much a machine may use. The other, how much all the machines with a tag may have together |
| Linked machine and copy | A linked machine needs its template for ever. A copy needs nobody |

## From A to Z

### A

| Word | What it is | Chapter |
|---|---|---|
| Accepted, of a tag | An administrator has said that this tag gives access to that machine. Until then it is only a label | [People and roles](50-people-and-roles.md) |
| ACME | The way in which a node asks an authority for its certificate, and renews it, by itself | [Install it](01-install.md) |
| Activity | The list of what was asked in Oxhive and how it ended | [The page](03-the-page.md) |
| Agreement | What the nodes of a cluster have decided together. Each one that votes writes it on its disk | [High availability](62-high-availability.md) |
| Alert | A message that something is wrong, or about to be. It is told once when it begins and once when it ends | [Every day](70-every-day.md) |
| API | The address through which programs ask the node for the same things as the page | [Automation](72-automation.md) |
| Audit | The record of who did what, and when | [Audit](54-audit.md) |
| Authority | Whoever signs certificates, and is known by the browsers | [Install it](01-install.md) |

### B

| Word | What it is | Chapter |
|---|---|---|
| Backup | A whole copy of a machine at one instant, that does not need the original | [Backups](30-backups.md) |
| Boot menu | The question of the firmware, once, of where to start from | [The screen and the keyboard](14-screen-and-keyboard.md) |
| Bridge | A switch made by the Linux of the node, where machines and a real card are joined | [Machines](10-machines.md) |
| Bucket | The place in S3 where files are kept | [Copies far away](32-far-copies.md) |

### C

| Word | What it is | Chapter |
|---|---|---|
| Can be off | How long something may be stopped until it works again | [A plan of backups](35-a-plan-of-backups.md) |
| Can lose | How much work may be lost: what goes between the last backup and the fault | [A plan of backups](35-a-plan-of-backups.md) |
| Capacity | The page that says what will run out, and when | [Every day](70-every-day.md) |
| Card, of the catalogue | A machine that an administrator described beforehand, for others to ask for | [A catalogue of machines](56-a-catalogue-of-machines.md) |
| Catalogue | The list of those cards | [A catalogue of machines](56-a-catalogue-of-machines.md) |
| Certificate | What proves to your browser which node it speaks with | [Install it](01-install.md) |
| Claim | One of the things that the provider says of a person, such as their groups | [Company accounts](52-company-accounts.md) |
| Clean room | To start a backup without network and look at it before anybody can use it | [After an attack](34-after-an-attack.md) |
| Cloud image | A disk with a system already installed, that sets itself up on its first start | [Templates and cloud-init](11-templates-and-cloud-init.md) |
| Cloud-init | The program inside those images that reads who the machine has to be | [Templates and cloud-init](11-templates-and-cloud-init.md) |
| Cluster | Three nodes or more, or two with a third vote, that agree on which one runs each protected machine | [High availability](62-high-availability.md) |
| Confinement | The walls that keep the program of a machine away from the rest of the node | [Hardening](55-hardening.md) |
| Consistent as after a power cut | Said of a copy made without asking the system inside. It starts as if the power had failed | [Backups](30-backups.md) |
| Container | Programs kept apart from the others, which use the Linux of the node | [Containers](18-containers.md) |
| Copy, of a machine | Another machine made from one, with its own disks | [Templates and cloud-init](11-templates-and-cloud-init.md) |
| Core | A thread of work of the processor | [Machines](10-machines.md) |

### D

| Word | What it is | Chapter |
|---|---|---|
| Data folder | The location that is always there, where Oxhive keeps its settings | [Locations](21-locations.md) |
| Detached disk | A disk taken out of its machine and kept, not deleted | [Change it while it runs](12-change-while-running.md) |
| Device of the node | A real card or USB device that is given to one machine | [Devices of the node](26-devices.md) |
| DHCP | The service that gives an address to whoever arrives in a network | [The ideas of networks](40-network-ideas.md) |
| Directory | The server of the company that has the people and their groups. It is asked with LDAP | [Company accounts](52-company-accounts.md) |
| Disk | What a machine sees as a drive. For the node it is a file or a volume | [The ideas of storage](20-storage-ideas.md) |
| DNS | The service that says which address a name has | [The ideas of networks](40-network-ideas.md) |
| Drive | The real piece where the node keeps things | [The ideas of storage](20-storage-ideas.md) |
| Drive of blocks | A drive lent over the network without files. Whoever connects it decides what is in it | [Network drives](22-network-drives.md) |

### E

| Word | What it is | Chapter |
|---|---|---|
| Export, of a machine | A file with a machine or its disks, to take them away | [Take a machine away](27-take-a-machine-away.md) |
| Export, of NFS | The line in which an NFS server says which folder it shares, and with whom | [Network drives](22-network-drives.md) |

### F

| Word | What it is | Chapter |
|---|---|---|
| Fingerprint | A long number that belongs to one certificate and to no other | [Install it](01-install.md) |
| Firewall | What decides which calls reach a machine. Here it is in the node, at each card | [The firewall](43-firewall.md) |
| Firmware | The first program that runs in a machine. It looks for a system and starts it | [Machines](10-machines.md) |
| Fixed address | One that is written in the card of a machine, and the only one that it may use | [Networks of a node](41-networks-of-a-node.md) |
| Flush | The order "write it now, and tell me when it cannot be lost" | [The ideas of storage](20-storage-ideas.md) |
| Folder of the node | A folder that a machine sees from inside, because the node allows it | [Folders of the node](17-folders-of-the-node.md) |
| Force stop | To cut the power of a machine, without asking its system | [Machines](10-machines.md) |

### G

| Word | What it is | Chapter |
|---|---|---|
| Group, of cards | Several cards of the node that work as one, so that a cable can fail | [Networks of a node](41-networks-of-a-node.md) |
| Group, of machines | Machines with the same work, to write one rule for all | [The firewall](43-firewall.md) |
| Group, of people | People who receive the same roles | [People and roles](50-people-and-roles.md) |
| Guarantee | What a node promises to one machine, whatever the others ask for | [Priorities, guarantees and limits](13-priorities-and-limits.md) |
| Guest agent | A small program inside the machine, which tells its addresses, puts its files at rest and shuts it down | [Machines](10-machines.md) |

### H

| Word | What it is | Chapter |
|---|---|---|
| High availability | That a machine starts by itself in another node when its own is lost | [High availability](62-high-availability.md) |
| Hypervisor | The program that makes machines possible: here, KVM with QEMU | [The ideas](00-ideas.md) |

### I

| Word | What it is | Chapter |
|---|---|---|
| Image, of a container | The files of a program or of a small Linux, with a note of what to run | [Containers](18-containers.md) |
| Image, of a disk | A disk in a file, ready to make a machine | [Import](16-import.md) |
| Importance | The word that says which machine goes first when the node has not enough for all | [Priorities, guarantees and limits](13-priorities-and-limits.md) |
| Initial configuration | The name, the user and the key that a new machine takes on its first start | [Templates and cloud-init](11-templates-and-cloud-init.md) |
| Installation disc | The file with which a system is installed. It is also called ISO | [The first machine](02-first-machine.md) |
| IOMMU | The part of the processor that keeps a card given to a machine inside the memory of that machine. It is turned on in the firmware of the node | [Devices of the node](26-devices.md) |
| IOPS | How many operations a drive does in a second | [The ideas of storage](20-storage-ideas.md) |
| IP address | The numbers by which a machine is found in a network | [The ideas of networks](40-network-ideas.md) |
| IPv6 | The addresses that are longer, and that many machines give themselves | [IPv6](44-ipv6.md) |
| iSCSI | A whole drive lent over the network, to one node at a time | [Network drives](22-network-drives.md) |
| Isolated | Started without network, until a person connects it | [After an attack](34-after-an-attack.md) |

### J

| Word | What it is | Chapter |
|---|---|---|
| Journal | What a file system was about to write. It is applied when it starts again | [Restore](31-restore.md) |

### K

| Word | What it is | Chapter |
|---|---|---|
| Kernel | The part of a system that speaks with the hardware. A machine has its own; a container uses that of the node | [A container or a machine](19-container-or-machine.md) |
| KSM | The node keeps once what several machines have equal in memory | [How the node should be](74-how-the-node-should-be.md) |
| KVM | The part of Linux with which a machine uses the real processor | [The ideas](00-ideas.md) |

### L

| Word | What it is | Chapter |
|---|---|---|
| LACP | The way in which a node and a switch agree to use several cables at once. The switch has to be set up too | [Networks of a node](41-networks-of-a-node.md) |
| Latency | How long one operation waits | [The ideas of storage](20-storage-ideas.md) |
| LDAP | The way to ask a directory, such as Active Directory, who somebody is | [Company accounts](52-company-accounts.md) |
| Leader | The node of a cluster that writes the agreement at this moment | [High availability](62-high-availability.md) |
| Limit | The most that a machine may use, even if the node is free | [Priorities, guarantees and limits](13-priorities-and-limits.md) |
| Linked machine | One that keeps only its differences, and reads the rest from its template | [Templates and cloud-init](11-templates-and-cloud-init.md) |
| Loan | The right of a node to run a protected machine for the next seconds. It is renewed all the time | [High availability](62-high-availability.md) |
| Location | A place of the node where disks can be | [Locations](21-locations.md) |
| Lock | The sign that a machine has a disk in use, so that nobody else opens it | [Network drives](22-network-drives.md) |

### M

| Word | What it is | Chapter |
|---|---|---|
| MAC address | The number of a network card | [The ideas of networks](40-network-ideas.md) |
| Machine | A computer made by a program, with a system of its own | [The ideas](00-ideas.md) |
| Maintenance | The state of a node that is being emptied, or is already empty | [Maintenance](63-maintenance.md) |
| Majority | More than half of the nodes that vote | [High availability](62-high-availability.md) |
| Mark, of a location | A small file that shows that the right drive is there | [Locations](21-locations.md) |
| Mask | What says how much of an address is the network. It is written as `/24` | [The ideas of networks](40-network-ideas.md) |
| Migration | To move a machine to another node | [Move machines](61-moving-machines.md) |
| Mirror | Two drives with the same data. It is not a backup | [The drives of the system](28-the-drives-of-the-system.md) |
| Move here | To turn a machine off in one site and start it in the other, without losing anything | [Another site](33-another-site.md) |
| MTU | The largest packet that a network takes. Almost always 1500 bytes | [The ideas of networks](40-network-ideas.md) |

### N

| Word | What it is | Chapter |
|---|---|---|
| NAT | A connection that goes out with the address of the node, and lets nobody in | [The first machine](02-first-machine.md) |
| Network | What joins machines, and them with the rest | [The ideas](00-ideas.md) |
| Network between nodes | One network that is the same in several nodes, encrypted between them | [Networks between nodes](42-networks-between-nodes.md) |
| Network drive | A drive of another computer, used through the network | [Network drives](22-network-drives.md) |
| Next start | A start asked for in the page. A restart from inside does not count | [Change it while it runs](12-change-while-running.md) |
| NFS | A way of sharing a folder over the network, usual in Linux and in storage devices | [Network drives](22-network-drives.md) |
| Node | A real computer with Oxhive | [The ideas](00-ideas.md) |
| NVMe | The fastest kind of drive, and the way of speaking with it | [The ideas of storage](20-storage-ideas.md) |
| NVMe over TCP | The same idea as iSCSI, newer and with less waiting | [Network drives](22-network-drives.md) |

### O

| Word | What it is | Chapter |
|---|---|---|
| OIDC | The way in which the provider of the company says who somebody is | [Company accounts](52-company-accounts.md) |
| OVA | A file with the disks of a machine and its description, to take it to another platform | [Import](16-import.md) |

### P

| Word | What it is | Chapter |
|---|---|---|
| Packet | A piece of what is sent, with who it is from and who it is for | [The ideas of networks](40-network-ideas.md) |
| Paired nodes | Two that trust each other to move machines | [Several nodes](60-several-nodes.md) |
| Passkey | A key kept by your phone or your computer, which takes the place of the password | [Second factor and passkeys](53-second-factor-and-passkeys.md) |
| Passphrase | The sentence that opens the encrypted backups | [Backups](30-backups.md) |
| Paused | Stopped in time, with its memory. What it was writing waits | [The ideas of storage](20-storage-ideas.md) |
| Piece, of a backup | A part of a disk. Equal ones are kept once | [Backups](30-backups.md) |
| Plan, of another site | Which machines of another site start here, in what order and with which networks | [Another site](33-another-site.md) |
| Port | The number that says which program of a computer a connection is for | [Install it](01-install.md) |
| Private address | One that is only good inside a house or an office | [The ideas of networks](40-network-ideas.md) |
| Processor | What does the calculations of a computer | [Machines](10-machines.md) |
| Project | A group of machines with limits, inside which people make their own | [Projects](51-projects.md) |
| Prometheus | A program that asks for figures all the time, and keeps them | [Automation](72-automation.md) |
| Protected backup | One that nobody can delete from Oxhive before its date | [Backups](30-backups.md) |
| Protected machine | One that has high availability | [High availability](62-high-availability.md) |
| Provider | The service with which the company signs people in. Oxhive asks it with OIDC | [Company accounts](52-company-accounts.md) |
| Published port | A port of the node that leads to one of a machine or a container | [The first machine](02-first-machine.md) |

### Q

| Word | What it is | Chapter |
|---|---|---|
| qcow2 | The format of the file of a disk, from QEMU | [The ideas of storage](20-storage-ideas.md) |
| QEMU | The program that is each machine | [The ideas](00-ideas.md) |

### R

| Word | What it is | Chapter |
|---|---|---|
| RAID | Several drives that work as one, so that one can fail | [The ideas of storage](20-storage-ideas.md) |
| Ransomware | A program that encrypts your files and asks for money | [After an attack](34-after-an-attack.md) |
| Recovery codes | Words that let you in once each, without the phone | [Install it](01-install.md) |
| Recovery key | A long key, on paper, that also opens the encrypted backups | [Backups](30-backups.md) |
| Registry | A server of images of containers | [Containers](18-containers.md) |
| Rehearsal | To start the copies without network, or to do a disaster on purpose, before the real one | [Another site](33-another-site.md) |
| Remote access | To reach the machines from a laptop or a phone, by an encrypted tunnel | [Remote access](45-remote-access.md) |
| Repository | The folder where the backups are | [Backups](30-backups.md) |
| Reset | To press the button of a machine, without asking its system | [Machines](10-machines.md) |
| Role | A list of what may be done | [People and roles](50-people-and-roles.md) |
| Router | What joins two networks. It is also called gateway | [The ideas of networks](40-network-ideas.md) |
| Rule, of the backups | Which ones stay, and for how long | [Backups](30-backups.md) |
| Rule, of the firewall | The sentence that allows one group to reach another | [The firewall](43-firewall.md) |
| Rule, of the machines | What is done by itself with them, at an hour or when something happens | [Rules](73-rules.md) |

### S

| Word | What it is | Chapter |
|---|---|---|
| S3 | A way of keeping files through the network that many providers speak | [Copies far away](32-far-copies.md) |
| SATA | A way of connecting a disk that every system knows | [Machines](10-machines.md) |
| Second copy | The backups, again, in another place | [Copies far away](32-far-copies.md) |
| Second factor | Something that you have, asked for besides the password | [Second factor and passkeys](53-second-factor-and-passkeys.md) |
| Secret | A setting whose value is not shown again | [Containers](18-containers.md) |
| Secure Boot | That only systems with a known signature start | [Machines](10-machines.md) |
| Serial port | The way out of a machine that is only text | [The screen and the keyboard](14-screen-and-keyboard.md) |
| Service | One of the programs of Oxhive in a node. Also, what a machine offers to others | [How it works inside](83-how-it-works.md) |
| Session | The time between signing in and signing out | [People and roles](50-people-and-roles.md) |
| Share | What a network drive offers with a name | [Network drives](22-network-drives.md) |
| Shut down | To ask the system inside to end in order | [Machines](10-machines.md) |
| Signs of an attack | What a backup shows when many files were encrypted at once | [After an attack](34-after-an-attack.md) |
| Silence | An alert that is not told until an hour that you choose | [Every day](70-every-day.md) |
| Site | A place with its own servers, such as a shop and an office | [Another site](33-another-site.md) |
| SMART | What a drive says of its own health | [The health of the drives](23-health-of-the-drives.md) |
| SMB | The shared folder of Windows, with user and password | [Network drives](22-network-drives.md) |
| Snapshot | How the disks were at one instant, on the same drive | [Snapshots](24-snapshots.md) |
| Spoofing protection | What keeps a machine from using an address that is not its own | [Networks of a node](41-networks-of-a-node.md) |
| SSD | A drive without moving parts | [The ideas of storage](20-storage-ideas.md) |
| SSH | A terminal in another computer, encrypted | [The first machine](02-first-machine.md) |
| Suspended | Switched off with its memory kept in a file, to go on where it was | [Suspend, and snapshots with memory](25-suspend-and-memory.md) |
| Swap | A part of the drive used as if it were memory. It is much slower | [Find a fault](80-find-a-fault.md) |
| Switch | The box that joins the cables of a network. A network of Oxhive is one made by a program | [The ideas of networks](40-network-ideas.md) |
| sync, async | Whether that server answers when the data is on its drive, or only in its memory | [Network drives](22-network-drives.md) |
| System container | A container that is a small Linux with its own services | [A container or a machine](19-container-or-machine.md) |

### T

| Word | What it is | Chapter |
|---|---|---|
| Tag | A word that you put on machines, to find them or to give access to them. For access, an administrator has to accept it | [People and roles](50-people-and-roles.md) |
| Take over | To start the copy when the other site is gone. What was done after that copy is lost | [Another site](33-another-site.md) |
| Target | The name by which a server offers a drive of blocks | [Network drives](22-network-drives.md) |
| Task | Something that takes time, with its number and its result | [Automation](72-automation.md) |
| Template | A machine kept to make others from it, that does not start | [Templates and cloud-init](11-templates-and-cloud-init.md) |
| Terminal | Where commands are written, with a user of the Linux of the node | [Install it](01-install.md) |
| Test restore | A machine started from its backup, without network, and deleted | [Backups](30-backups.md) |
| Text console | The serial port of the machine, in the browser | [The screen and the keyboard](14-screen-and-keyboard.md) |
| Thin disk | One that takes only what was written in it | [The ideas of storage](20-storage-ideas.md) |
| Thin pool | A place of LVM where disks are volumes | [Locations](21-locations.md) |
| Token | A long key for a script, with its own role | [Automation](72-automation.md) |
| TPM | A small safe for keys inside a computer | [Machines](10-machines.md) |
| Trim | That the machine says which blocks it does not use any more | [The ideas of storage](20-storage-ideas.md) |
| Trunk | A port of a switch that carries several VLANs, each with its number | [The ideas of networks](40-network-ideas.md) |
| Tunnel | A network that travels inside another | [The ideas of networks](40-network-ideas.md) |

### U

| Word | What it is | Chapter |
|---|---|---|
| UEFI | The firmware of the computers of today | [Machines](10-machines.md) |
| Update | To change the version of Oxhive without stopping the machines | [Updates](71-updates.md) |

### V

| Word | What it is | Chapter |
|---|---|---|
| Variable | A setting that a program reads when it starts | [Containers](18-containers.md) |
| Verified | Said of a backup that was read again after it was written | [Backups](30-backups.md) |
| VirtIO | The fast way to connect disks and cards, made for virtual machines | [Machines](10-machines.md) |
| VLAN | One network among several that share the same cable, with a number | [The ideas of networks](40-network-ideas.md) |
| Volume, of a container | The disk where a container keeps its data. It stays when the container goes | [Containers](18-containers.md) |
| Volume, of storage | A disk in LVM or ZFS, instead of a file | [Locations](21-locations.md) |
| Voter | A node that counts for the majority | [High availability](62-high-availability.md) |
| VPN | An encrypted tunnel from a device to a network | [Remote access](45-remote-access.md) |
| VXLAN | A tunnel that joins the networks of several nodes, declared by hand in each one, without encryption | [Networks of a node](41-networks-of-a-node.md) |

### W

| Word | What it is | Chapter |
|---|---|---|
| Webhook | An address of yours, to which the alerts are sent | [Automation](72-automation.md) |
| What if | The question to Capacity: would all fit if a node failed, or with more machines | [Every day](70-every-day.md) |
| WireGuard | The program of Linux that encrypts what goes between the nodes, and to the devices of remote access | [Networks between nodes](42-networks-between-nodes.md) |
| Without privileges | Said of a program that cannot do what the administrator of the node can | [Hardening](55-hardening.md) |

## Try it

Say it with your own words before you open the answer.

**1.** "I have copies: every night there is a snapshot of each machine." What is wrong with that sentence?

<details><summary>Answer</summary>

A snapshot is on the same drive as the disk. If the drive fails, both are lost. What is missing is a backup in another repository, and a second copy in another place.

</details>

**2.** A machine is on the network `office`. Somebody asks you to publish its port 443. What do you answer?

<details><summary>Answer</summary>

That a port is published for a machine with NAT. This one has an address of its own in `office`, so what it needs is a rule that lets the others reach it on `tcp/443`.

</details>

## To know more

- [The ideas](00-ideas.md) explains the first of these words with drawings.
- [From Proxmox and VMware](90-from-proxmox-and-vmware.md) has the same things with the names of those platforms.
- The next chapter, [Exercises](92-exercises.md).
