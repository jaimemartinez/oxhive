# From Proxmox and VMware

[Español](es/90-from-proxmox-and-vmware.md)

This page is for whoever already knows Proxmox VE or VMware vSphere. It says what each thing is called here, what works in another way, and what you will not find. With it you can read any other
chapter without beginning from zero.

What is said of the other two was read in their own pages on 25 December 2026: the manual of Proxmox VE 9.3.1 and that of vSphere 8.0. Each table links them. What they have and is not named here was not looked at.

## The idea: who is in charge

You will find the same machines, disks and networks. What changes most is where the decisions are kept.

![Proxmox nodes share one configuration, vSphere has vCenter over its hosts, and in Oxhive each node keeps its own and the nodes are paired](img/90-who.svg)

- **In Proxmox VE** the nodes of a cluster share one configuration, in a file system that is on all of them ([pmxcfs](https://pve.proxmox.com/pve-docs/chapter-pvecm.html)).
- **In vSphere** a server apart, vCenter, joins the hosts and manages them. Functions such as vMotion and vSphere HA come from it
  ([its infrastructure](https://techdocs.broadcom.com/us/en/vmware-cis/vsphere/vsphere/8-0/vsphere-virtual-machine-administration/introduction-to-vmware-vsphere-virtual-machines/virtual-machines-and-the-virtual-infrastructure.html)).
- **In Oxhive** each node has its own machines, its own users and its own page. Two nodes that are [paired](60-several-nodes.md) can move machines to each other, and one can manage the other if that one allows it.
  A [cluster](62-high-availability.md) is a second step, and only decides where the protected machines run.

So one node alone loses nothing: it does not ask anybody for permission to start its machines. In exchange, a user that you make in `north` does not exist in `south`.

## Bring yours, without a hard weekend

![Five steps: learn on a spare node, bring one machine, back it up and restore it, bring the rest in groups, and turn the old ones off](img/90-move-in.svg)

This is a way for a small cluster that somebody works with. Nothing is deleted in the old place until the end.

1. **Learn on a computer that can be erased.** Do [First steps](README.md#first-steps) with it. Read [Known limits](../LIMITS.md), and the list of [what is not here](#what-is-not-here), before you promise anything to anybody.
2. **Choose one machine that nobody will miss**, shut it down there, and bring it with [Import](16-import.md). The two are never on at the same time with the same address.
3. **Make its backup and [restore](31-restore.md) it**, before you bring the second one. Backups of the other platform are not read here. Keep the program that reads them for as long as you must keep them.
4. **Write the rules of its network.** Nobody can call a machine that is on a network of Oxhive [until a rule says so](43-firewall.md).
5. **Bring the rest in groups that work together**, the least important first. Leave a week between groups.
6. **Turn the old ones off**, and leave them off for a month before you delete them.

**How to know that it went well.** After step 3 you have a machine that was born in the other platform, runs here, and has come back once from a backup made here. If you cannot do that with one, do not go on with ten.

## What each thing is called

### Machines

| Proxmox VE | vSphere | Here | What is different |
|---|---|---|---|
| Virtual machine, VM ID | Virtual machine | [Machine](10-machines.md), and its number | The number is of each node. Two nodes may have a 100 each |
| Full clone | Clone | [Copy](11-templates-and-cloud-init.md) | Of a machine that is off, or [as it is now](11-templates-and-cloud-init.md#a-copy-of-a-machine-that-runs) if it runs |
| Linked clone | [Linked virtual machine](https://techdocs.broadcom.com/us/en/vmware-cis/vsphere/vsphere-sdks-tools/8-0/web-services-sdk-programming-guide/virtual-machine-management/linked-virtual-machines/creating-a-linked-virtual-machine/creating-a-linked-virtual-machine-from-a-snapshot.html) | [Linked machine](11-templates-and-cloud-init.md) | Always from a template |
| Template | Template | [Template](11-templates-and-cloud-init.md) | |
| Cloud-Init | | [Initial configuration](11-templates-and-cloud-init.md) | |
| QEMU guest agent | VMware Tools | [Guest agent](10-machines.md#the-guest-agent) | The same program as in Proxmox VE. Take VMware Tools out |
| Start at boot, start and shutdown order | | [Start with the node](10-machines.md#start-with-the-node) | |
| Container (LXC) | | [Container](18-containers.md) | Never privileged. From systems, or from images such as those of Docker Hub |
| Directory mapping (virtiofs) | | [Folder of the node](17-folders-of-the-node.md) | |

From [Virtual machines](https://pve.proxmox.com/pve-docs/chapter-qm.html) and [Containers](https://pve.proxmox.com/pve-docs/chapter-pct.html) of Proxmox VE, and
[Life of a virtual machine](https://techdocs.broadcom.com/us/en/vmware-cis/vsphere/vsphere/8-0/vsphere-virtual-machine-administration/introduction-to-vmware-vsphere-virtual-machines/virtual-machine-lifecycle.html) of vSphere.

### Storage and backups

| Proxmox VE | vSphere | Here | What is different |
|---|---|---|---|
| Storage, with its storage ID | Datastore | [Location](21-locations.md) | A folder, a [network drive](22-network-drives.md), a thin pool of LVM or a ZFS dataset |
| Content type `iso`, `import` | | [Images](02-first-machine.md), [Import](16-import.md) | They are not in a location |
| | Storage vMotion | [Move a disk](21-locations.md#move-a-disk) | While it runs, unless it has snapshots |
| Snapshot | Snapshot | [Snapshot](24-snapshots.md) | Of the disks, or also [with the memory](25-suspend-and-memory.md). To go back only with the disks, the machine has to be off. A rule can make them |
| Backup, with `vzdump` | | [Backup](30-backups.md) | Every one is complete, and pieces that are equal are kept once |
| `keep-daily`, `keep-weekly`… | | [Which ones stay](30-backups.md#which-ones-stay) | It shows what it would delete before you save |
| Protected backup | | [Protected](30-backups.md#backups-that-nobody-can-delete) | Until a date, and nobody can bring that date forward from Oxhive. Whoever is `root` in the node can still [delete the files](30-backups.md#backups-that-nobody-can-delete) |
| Proxmox Backup Server | | [Copies far away](32-far-copies.md) | Another Oxhive server, S3 or a folder |
| Live restore | | [Start from the backup…](31-restore.md#in-seconds-from-the-backup) | |
| Storage replication | | [Another site](33-another-site.md) | Any kind of location, encrypted, and with a plan that is rehearsed |

From [Storage](https://pve.proxmox.com/pve-docs/chapter-pvesm.html), [Backup](https://pve.proxmox.com/pve-docs/chapter-vzdump.html) and [Replication](https://pve.proxmox.com/pve-docs/chapter-pvesr.html) of Proxmox VE, and
[Storage vMotion](https://techdocs.broadcom.com/us/en/vmware-cis/vsphere/vsphere/8-0/vcenter-and-host-management/migrating-virtual-machines/migration-with-vmotion/migration-with-storage-vmotion.html) of vSphere.

### Networks

| Proxmox VE | vSphere | Here | What is different |
|---|---|---|---|
| VNet | Port group | [Network](41-networks-of-a-node.md) | You say what it reaches: only this node, or a physical card, with or without VLAN |
| VXLAN zone | | [Network between nodes](42-networks-between-nodes.md) | Encrypted |
| Applying the pending changes | | [A change that you regret](41-networks-of-a-node.md#a-change-that-you-regret-undoes-itself) | If you do not confirm it, it is undone by itself |
| Firewall, `enable: 1` | | [Firewall](43-firewall.md) | There is nothing to turn on. In Proxmox VE it is off until you enable it |
| Security group, IP set | | [Group](43-firewall.md#groups) | A group is made of machines, and not of rules or addresses |
| `ipfilter` | | **Spoofing protection** | On from the beginning, in each card |

From [Networks by software](https://pve.proxmox.com/pve-docs/chapter-pvesdn.html) and [Firewall](https://pve.proxmox.com/pve-docs/chapter-pve-firewall.html) of Proxmox VE, and
[Port groups](https://techdocs.broadcom.com/us/en/vmware-cis/vsphere/vsphere-sdks-tools/8-0/web-services-sdk-programming-guide/vsphere-networks/virtual-switches-1/port-groups.html) of vSphere.

### People

| Proxmox VE | vSphere | Here | What is different |
|---|---|---|---|
| User of the realm `pam` | | Your own user | The users of the Linux of the node do not enter the page |
| Realm: LDAP, Active Directory, OpenID Connect | Identity provider | [Company accounts](52-company-accounts.md) | |
| Role | Role | [Role](50-people-and-roles.md) | Over machines, tags, networks or locations. Everything adds up, and nothing takes away |
| Resource pool | | [Tag](50-people-and-roles.md#3-a-group-and-a-tag) or [project](51-projects.md) | A project also has limits |
| API token | | [Token](72-automation.md) | With a role of its own, and never more access than you |

From [Users](https://pve.proxmox.com/pve-docs/chapter-pveum.html) of Proxmox VE and [Permissions](https://techdocs.broadcom.com/us/en/vmware-cis/vsphere/vsphere/8-0/vsphere-security/vsphere-permissions-and-user-management-tasks/understanding-authorization-in-vsphere.html) of vSphere.

### Several nodes

| Proxmox VE | vSphere | Here | What is different |
|---|---|---|---|
| Node | Host | [Node](60-several-nodes.md) | |
| Cluster, to manage several from one page | vCenter Server | [Paired nodes](60-several-nodes.md) | They need no majority. Two are enough |
| Online migration | vMotion | [Move a machine](61-moving-machines.md) | The nodes only have to be paired |
| High availability | vSphere HA | [High availability](62-high-availability.md) | [See below](#what-happens-when-a-node-is-cut-off) |
| Maintenance mode | Maintenance mode | [Maintenance](63-maintenance.md) | It shows the plan first, and what would be in danger |
| | Shares | [Importance](13-priorities-and-limits.md) | Three words, or a number if you prefer it |

From [Clusters](https://pve.proxmox.com/pve-docs/chapter-pvecm.html) and [High availability](https://pve.proxmox.com/pve-docs/chapter-ha-manager.html) of Proxmox VE, and
[Resources](https://techdocs.broadcom.com/us/en/vmware-cis/vsphere/vsphere/8-0/vsphere-resource-management/managing-resource-pools.html) of vSphere.

## What happens when a node is cut off

All three start the machines of a lost node in another one. They differ in what the node does that is alive, but cut off from the others:

| | The node that is cut off |
|---|---|
| **Proxmox VE** | [Restarts itself](https://pve.proxmox.com/pve-docs/chapter-ha-manager.html), with a watchdog, after 60 seconds without a majority. Its manual counts about 2 minutes to notice a failure and start elsewhere |
| **vSphere** | Notices that it is alone, and does with its machines [what you chose for that case](https://techdocs.broadcom.com/us/en/vmware-cis/vsphere/vsphere/8-0/vsphere-availability/creating-and-using-vsphere-ha-clusters/how-vsphere-ha-works/determining-responses-to-host-issues.html) |
| **Oxhive** | [Ends the protected machines](62-high-availability.md#what-the-node-that-is-cut-off-does) within 20 seconds, and nothing else. The node and its other machines go on |

If you protect everything out of habit, a fault of the network will stop everything. Protect what needs it.

## The commands that you have in your fingers

There is no `qm` here. The node has a command called `oxhive`, but it is not for the machines: `oxhive status` says whether each service of Oxhive runs, and that is all that you ask it. What a command would do is asked through [the API](72-automation.md), with the two functions `ox` and `ox_do` of that chapter in the file `ox.sh`. These are the usual ones, with machine 100:

```sh
. ./ox.sh
ox GET /vms | jq -r '.[] | [.id, .settings.name, .status] | @tsv'  # qm list
ox GET /vms/100 | jq .settings                                     # qm config 100
ox_do POST /vms/100/power/start                                    # qm start 100
ox_do POST /vms/100/disks/0/resize '{"size_gib": 2}'               # qm disk resize 100 scsi0 2G
ox_do POST /vms/100/snapshots '{"name": "before-upgrade"}'         # qm snapshot 100 before-upgrade
ox_do POST /vms/100/backups                                        # vzdump 100
ox_do POST /vms/100/power/stop
ox_do POST /vms/100/snapshots/before-upgrade/rollback              # qm rollback 100 before-upgrade
ox_do POST /vms/100/clone '{"name": "web-02", "linked": false}'    # qm clone 100 101 --full
```

The line `power/stop` cuts the power. It is there because a snapshot is restored with the machine off. To shut it down in order, ask for `power/shutdown`: its system has to answer.

Each line was run as it is here, on a machine made for it.

| You looked at | Here |
|---|---|
| `/etc/pve` | `/etc/oxhive` for the services, and `/var/lib/oxhive` for the machines. Do not change the second one by hand |
| `pvecm status` | **Nodes**, **Cluster** |
| The file of a machine | Its page, or the second line of the block above. No file is edited |

## What is not here

Some of these are here with another name, and others are missing. Ask yourself whether you need one before you bring anything:

| You had | Here |
|---|---|
| PCI device, such as a graphics card, or USB device given to a machine | **Give…**, in **Devices** of the machine: [Devices of the node](26-devices.md). Nobody has tried a real graphics card here. Meanwhile the machine does not move, and high availability does not protect it |
| Snapshot with the memory, or hibernation | **With its memory, to return to it running**, when you take a snapshot, and **Suspend…**: [Suspend, and snapshots with memory](25-suspend-and-memory.md) |
| Balancing by itself, with vSphere DRS | You move the machines. **Nodes** shows the load of each one <!-- pending: change this row and the next one when the balance between nodes is joined --> |
| Affinity: these two together, or never together | Choose the node of each one yourself. High availability does not take it into account |
| Reservations of processor or memory | **Always at least** and **Memory that is always its own**: [Guarantees](13-priorities-and-limits.md#a-guarantee) |
| Ballooning | What a machine has free goes back to the node by itself, and a node that is short [asks for more](../RESOURCES.md#memory-given-back). By hand, you [take memory back](12-change-while-running.md#memory-in-more-detail) |
| Storage spread over the nodes, such as Ceph or vSAN | A [network drive](22-network-drives.md) that is safe by itself |
| vSphere Fault Tolerance: a second machine in step with the first | High availability, which starts it again |
| QDevice, a heartbeat datastore or a witness: a vote without a node | The [third vote](62-high-availability.md#with-two-nodes-a-third-vote), in the shared drive or in a witness |
| The import wizard that reads an ESXi, also with the start while it arrives (*live import*) | **From another platform…**: [Straight from the other platform](16-import.md#straight-from-the-other-platform). Several at once too |

## What goes wrong in the first days

**Nobody reaches the machine, and it worked in the other place.** Its network lets nothing in. In **Networks**, **Why does this not arrive?** says [where it stops, and whether a rule is missing](43-firewall.md#why-does-it-not-work).

**A Windows of VMware does not find its disk.** [Bring it from the server](16-import.md#straight-from-the-other-platform), so that its disk keeps the controller that it had.

**It starts, and it has no network.** Its card is another one, with another name and another address. [Import](16-import.md#the-first-start) says where to correct it.

**A user does not exist in the other node.** Users are of each node. Manage one node [from the other](60-several-nodes.md), or use the [accounts of the company](52-company-accounts.md) in both.

**With two nodes, high availability stopped the machines.** When one of two is lost, the other is not a majority without a [third vote](62-high-availability.md#with-two-nodes-a-third-vote). See [Why three nodes](62-high-availability.md#why-three-nodes).

## Try it

**1.** In Proxmox VE you had two nodes and a QDevice, with everything in high availability. You have the same two servers for Oxhive. What do you do?

<details><summary>Answer</summary>

Install a [witness](62-high-availability.md#with-two-nodes-a-third-vote) where the QDevice was. If both servers have a drive of NFS 4, that drive can have the vote and the other computer is not needed. Without a shared drive, no machine could start on the other server: then two paired nodes, with [copies ready in the other one](33-another-site.md), are a good shape, and somebody has to press the button.

</details>

**2.** A machine came from vSphere, it is on the network `office`, and it does not answer to `ping`. From the machine you can open any page. Is something broken?

<details><summary>Answer</summary>

No. What a machine calls is let out, and what calls it needs a rule. Write one for `icmp` if you want the `ping`, and one for each service that others must reach.

</details>

**3.** Your habit was to take a snapshot with the memory, change something, and go back to the machine as it was running. What changes here?

<details><summary>Answer</summary>

Nothing, if you take it **With its memory, to return to it running**: it goes back without shutting the machine down, and its programs go on from that instant. A usual snapshot has only the disks. You shut the machine down to go back, and it starts as after a power cut. With the [guest agent](10-machines.md#the-guest-agent), its system writes what is pending before the snapshot, so it starts cleaner.

</details>

## To know more

- [Lessons](../LESSONS.md): faults that people had in both platforms, with their links, and what was decided here for each one.
- [The plan](../PLAN.md): what is done, and with what it was tried.
- The next chapter, [Words](91-words.md).
