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
