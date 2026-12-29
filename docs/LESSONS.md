# Lessons from other platforms

Documented problems in Proxmox VE and VMware vSphere, and the design rule Oxhive derives
from each. This is not a complete list: it prioritises those that lose data, bring down the
cluster, open security holes or complicate operations. Forum threads are user experiences,
not official diagnoses.

| # | What happened | Rule in Oxhive | Status |
|---|---|---|---|
| 1 | With HA enabled, losing quorum because of an outage or network latency can reboot every node at once ([thread 1](https://forum.proxmox.com/threads/corosync-ha-cluster-wide-reboot.166596/), [thread 2](https://forum.proxmox.com/threads/getting-rid-of-watchdog-emergency-node-reboot.136789/)) | Losing quorum never reboots the host. Only what holds an expired HA lease is stopped; other VMs carry on | Cluster |
| 2 | Without quorum the configuration becomes read-only, which is common with two nodes ([pmxcfs](https://pve.proxmox.com/pve-docs/pmxcfs.8.html)) | Each node manages its local VMs without depending on the cluster. Quorum is only required for shared decisions | Core: yes |
| 3 | Storage traffic interferes with the cluster network (threads above) | Separate channels, and a bandwidth limit for repairs | Cluster, storage |
| 4 | A slow backup target slows down or freezes the VM ([thread](https://forum.proxmox.com/threads/i-o-stall-while-backup-to-pbs-is-running-and-fdatasync-failure-after-backup-fails.182100/)) | A backup never blocks the guest: if it cannot keep up, the backup fails | Core: yes |
| 5 | It was possible to log in without a password by tampering with the second-factor step ([CVE-2023-54391](https://www.sentinelone.com/vulnerability-database/cve-2023-54391/)) | A single authentication path, deny by default and tests for the negative cases | Core: yes |
| 6 | Network options that allowed running commands as root, and incomplete permissions in the API ([advisories](https://forum.proxmox.com/threads/proxmox-virtual-environment-security-advisories.149331/post-740756)) | No shell and no free-form QEMU options: closed types and allowlisted names | Core: yes |
| 7 | Ransomware through an exposed discovery service ([Rapid7](https://www.rapid7.com/blog/post/2023/02/06/ransomware-campaign-compromising-vmware-esxi-servers/)) | Listen only on 127.0.0.1 by default; no auxiliary network services | Core: yes |
| 8 | An expired internal certificate prevents logging in to vCenter ([Broadcom](https://knowledge.broadcom.com/external/article/344201/vcenter-server-login-fails-or-hangs-due.html)) | Nothing internal expires silently: the channel between nodes uses keys, not certificates | Cluster |
| 9 | Changed block tracking missed sectors and incremental backups came out wrong ([IBM](https://www.ibm.com/support/pages/node/869964), [after growing a disk](https://knowledge.broadcom.com/external/article?legacyId=95965)) | A backup is not valid until its checksums are verified; when in doubt, take a full backup | Core: yes |
| 10 | Too many nodes in maintenance leave objects inaccessible ([Broadcom](https://knowledge.broadcom.com/external/article/442639/vsan-objects-inaccessible-due-to-cluster.html)) | Maintenance is simulated first and refused if it breaks redundancy, explaining why | Placement |
| 11 | A node has left maintenance for one layer but not for another ([Broadcom](https://knowledge.broadcom.com/external/article/440571/vsan-resolving-inaccessible-vms-caused-b.html)) | A single maintenance state from which every layer derives | Cluster |
| 12 | Power loss plus a disk failure: inaccessible data and stalled resynchronisation ([Broadcom](https://knowledge.broadcom.com/external/article/437376/vsan-objects-inaccessible-following-abru.html)) | Acknowledge a write only once it is on disk on a majority; test outages at every step | Storage |
| 13 | A network drive that hangs leaves whoever uses it waiting inside the kernel, where nothing can end it, until the node is restarted ([thread](https://forum.proxmox.com/threads/proxmox-6-cifs-stuck.57162/)). Our own trial hung the second copy, and nobody was told | The files of a repository on a drive of its own are only touched by another process, which is given up when it does not answer | [Protection](PROTECTION.md#when-the-drive-hangs) |

## What came out when everything was tried on Debian 13

Until December 2026 most trials ran on the Ubuntu 24.04 of the computers of GitHub, and a node is Debian 13. They were moved
([how](../packaging/debian/README.md)), and these came out:

| What happened | Rule |
|---|---|
| In Debian 13 `/tmp` is in memory. A whole image there takes the memory of the machines, and it does not accept what makes a file be written whole | Nothing of Oxhive nor of its trials puts disks in `/tmp`: `/var/tmp` |
| A table of nftables that lives on without its program (`persist`) cannot be written again by a version that does not say so. Killed and followed by an earlier version, the filter was not loaded | [What to do](NETWORKS.md) is written. A trial ends that service as the package does, and not with a kill |
| Since 9.1, QEMU looks at how a file was opened before it takes it from us: a disk with a cache handed over as one without it is refused | What is handed over is opened as its machine says, and it is tried with the QEMU of the node |
| A program built with the library of Debian 13 does not start on Ubuntu 24.04, nor what is built there proves what the package carries | The package, the image and what they carry are built in Debian 13 of the day of the image |
| Tests with a limit of time chosen on a quick computer failed one level of virtual machine deeper, and hid whether anything was wrong | A trial waits while there is progress. A limit is only for what is promised in time |
| A machine that was nearly empty was stopped for seconds, on slow computers, while its disks could not be handed over: QEMU sends empty memory at any limit. It passed for a slow computer, with an exception in the test | [It is held back](MIGRATION.md) while it has to wait. An exception in a test is a fault that somebody has not understood yet |
| On a node of the ISO, a power cut during an update left it between two versions and asked for a person: the service that repairs it looked at the volume of the data before the system had mounted it. `local-fs.target` does not wait for what is marked `nofail`. Thirteen rounds had passed before, by luck | It waits for the volume by its name, and with the volume away it leaves everything as it was and tries again. A test takes the volume away at each step, and the trial looks at the order |
| Keeping two machines from sharing a core worked in every trial, on the kernel of Ubuntu. That of Debian 13 is built without it, and the guide told people to turn it on together with what refuses to start a machine that lacks something | The [document and the guide](CONFINEMENT.md) say what to do on a node, and the machine says what is missing and not "Invalid argument" |
| A test took the filter of the networks away from the service, and the kernel of Debian 13 does not let anybody. Once let go, the service took back a moment later what it had said that it would not touch | It leaves it alone until something is deleted from it again |
| The first way of holding it back was to take nothing from QEMU, and with that of Debian 13 a machine froze: since 9.2 its main thread waits, every 5 s, for the lock that the one that sends keeps while it cannot | QEMU is told to send empty memory whole, and it is never left without anything taken. It is asked all the time in a test while the machine waits |
| A move with nothing chosen copied away disks that were kept in several nodes, because the target had not finished forgetting the move before | What fails at that moment is not a reason to copy: it is asked again, and if it is only for now nothing moves |
