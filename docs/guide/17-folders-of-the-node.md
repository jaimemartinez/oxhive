# Folders of the node

[Español](es/17-folders-of-the-node.md)

At the end of this chapter you will be able to let a machine see a folder of its node, only to read or also to write, and you will know what you lose for it. Before it,
read [Machines](10-machines.md).

The program that serves the folders was tried with a small Linux, and [its document](../FOLDERS.md) says how. The steps of this chapter were done with Ubuntu 24.04 in the
node and in the machine, asking through the API what the page asks. Windows has not been tried.

## When it is worth it

A machine has its own disks and sees nothing of the node. That is how it should be. Sometimes the files are already in the node and are many: photographs, films, the
results of another program. To copy them into the machine would need twice the room.

![The node has two folders. The machine only reads photos, and reads and writes incoming](img/17-folders.svg)

With a **folder of the node**, the machine sees those same files. They are not a copy, and no network is needed.

Before you choose it, look at what it takes away:

| | A folder of the node | A disk of its own |
|---|---|---|
| The same files in the node and in the machine | Yes | No |
| Goes with the machine to another node | No | Yes |
| Is in the backups and snapshots of the machine | **No** | Yes |
| Moving it while it runs, high availability | Not possible | Yes |
| More memory without restarting | Not possible | Yes |

> **Careful.** What is in the folders is in no backup of the machine. If it matters, somebody has to make copies of it.

If you are not sure, use a disk.

## Two people decide

It needs two steps, and they can be of two different people:

1. **Whoever administers the node** writes in a file which folders can be shared. It is not in the page, on purpose: a page where any path can be typed is a way to read the
   whole node.
2. **Whoever has the permission** chooses in the page which machine sees each one.

## A real case: a gallery

Ana has 200 GiB of photographs in `/srv/photos` of the node. The machine `gallery` shows them on the web. It also has to leave in `/srv/incoming` the ones that customers send.

### On the node

1. Install the program that serves folders to machines:

```sh
sudo apt install virtiofsd
```

2. Copy the example, and open it:

```sh
sudo cp /usr/share/doc/oxhive/folders.example.toml /etc/oxhive/folders.toml
sudo nano /etc/oxhive/folders.toml
```

3. Write one block for each folder at the end:

```toml
[[folders]]
name = "photos"
path = "/srv/photos"

[[folders]]
name = "incoming"
path = "/srv/incoming"
write = true
```

4. Whatever a machine does in a folder, it does it as the user `oxhive-folders` of the node. Let that user read the first folder and write in the second:

```sh
sudo chown oxhive-folders /srv/incoming
sudo -u oxhive-folders ls /srv/photos
sudo -u oxhive-folders head -c1 /srv/photos/beach.jpg | wc -c
sudo -u oxhive-folders find /srv/photos ! -readable
```

To see the name of a file is not the same as to read it. So the second line shows the names, the third one opens a photograph of yours and says `1`, and the last one lists what
cannot be read, which should be nothing. If any of them says *Permission denied*, or something is listed, correct the permissions as for any other user.

5. Look at the file, and turn the service on:

```sh
sudo /usr/lib/oxhive/oxhive-folders check
sudo systemctl enable --now oxhive-folders
```

### In the page

1. Open the page of `gallery`. In the panel **Folders of the node**, press **Change**.
2. Tick `photos` and `incoming`. In `incoming`, tick also **It can also write**.
3. Read **What is lost with them** and press **Save**.
4. If the machine runs, restart it from the page. Folders are connected when it starts.

### Inside the machine

Each folder is mounted by its name:

```sh
sudo mkdir -p /srv/photos /srv/incoming
sudo mount -t virtiofs photos /srv/photos
sudo mount -t virtiofs incoming /srv/incoming
```

To have them after each start, write two lines in `/etc/fstab`:

```text
photos    /srv/photos    virtiofs  ro,nofail  0  0
incoming  /srv/incoming  virtiofs  nofail     0  0
```

With `nofail`, the machine starts even if one of them is not there.

What the node adds is seen inside after about a second.

### If the node is an Ubuntu 24.04

Its `virtiofsd` is version 1.10, and with it only the `root` of the machine can create files in a folder. The web server of `gallery` is not `root`, and it should not be, so it cannot leave
in `incoming` what customers send. Do one of these two:

- **Receive in a disk of the machine**, and let a task of `root` inside it copy to `/srv/incoming` what has arrived whole. It is the one to choose if the node needs the files.
- **Do without `incoming`**, and keep them in a disk of the machine. It is the one to choose if only `gallery` uses them, and then they are in its backups too.

With `photos` nothing changes, because the machine only reads it.

## Who can read what

- **Everybody who has the machine sees what is in its folders.** Do not share a folder that has more than the machine needs.
- **Only to be read** is decided by the node and not by the machine. Not even its administrator can write there.
- **A link in the folder that leads outside it** gives nothing of the node. The machine looks for that path in its own files.
- **Another drive mounted inside the folder** is seen empty. Share it with a name of its own.
- What the machine writes belongs to `oxhive-folders` in the node, never to `root`.

> **Careful.** Files that come from a machine come from whoever is inside it. Do not run on the node a program that arrived in a folder.

Folders of the system and of Oxhive, such as `/etc`, `/root` or `/var/lib/oxhive`, are refused even if somebody writes them in the file.

## Copies, backups and other nodes

A copy of `gallery`, or a backup of it restored as another machine, asks for the same names. In another node, `photos` could be another folder with other things. So that
machine does not start until somebody with the permission opens **Folders of the node** and saves which ones it may see. To leave it without any, save with nothing ticked.

A machine with folders can be moved to another node when it is off. There, its folders have to be accepted again.

## What goes wrong

**The administrator of this node has not allowed any folder.** The file has no folder yet. Write it, and run `sudo systemctl restart oxhive-folders`. The machines that run do not notice it.

**This node does not share a folder called …** Its name is no longer in the file, or the machine came from another node. Take it away in the page, or write it in the file.

**The folder … is only to be read in this node.** Add `write = true` in its block, if you want the machine to write.

**It cannot start with the folder ….** The folder is not there, or a part of its path is a link. If it is on a drive, look at whether it is mounted. The machine does not
start on purpose: without its folder it could write in its own disk what was meant for the node, and nobody would notice.

**What serves the folder … has ended, and the machine does not have it any more. The rest goes on.** Shut the machine down and start it from the page. A restart from inside is not enough.

**The folder … does not answer, and what the machine asks of it waits.** Look at the drive of the folder: a network drive whose server is off, or a drive that fails. When it answers, the folder goes on by itself.

**Permission denied, inside the machine.** The user `oxhive-folders` cannot do it in the node: try it there, as above. If it is when creating a file, and the node is an Ubuntu 24.04, see
[what to do there](#if-the-node-is-an-ubuntu-2404).

**unknown filesystem type 'virtiofs'.** The Linux inside is older than 5.4, or was made without it.

**It cannot be protected by high availability, or moved while it runs.** It has folders. Take them away first.

## Try it

**1.** Share `/srv/photos` only to be read. Inside, as `root`, try to delete a file. Then try `mount -o remount,rw`. Does it work?

<details><summary>Answer</summary>

No, neither. The node gives it only to be read, and what the machine says of its own mount changes nothing.

</details>

**2.** There is a link in `/srv/photos` that leads to `/etc/hostname`. What does the machine see when it opens it?

<details><summary>Answer</summary>

Its own name. The link is followed inside the machine, in its own files.

</details>

**3.** You need the photographs in a machine that is protected by high availability. What do you do?

<details><summary>Answer</summary>

A folder of the node cannot be used. Put them in a server of files that the machine reaches through the network, or in a disk of the machine.

</details>

## Every setting

In `/etc/oxhive/folders.toml`:

| Setting | What it is | Without it |
|---|---|---|
| `user` | The user that runs Oxhive | It has to be there: `oxhive` |
| `as` | The user whose permissions count in the folders. Not `root` | `oxhive-folders` |
| `[[folders]]` `name` | What it is called in the page and inside. Up to 32 lowercase letters, digits or hyphens | |
| `[[folders]]` `path` | The whole path, without links | |
| `[[folders]]` `write` | Whether a machine may be allowed to write | No |

In the page:

| Function | Where | Who may use it |
|---|---|---|
| **Change** | **Folders of the node**, in the page of the machine | Administrator of all, or whoever has *Share folders of the node with machines* |
| **It can also write** | The same dialog, if the file allows it | The same |

For programs, `GET /vms/{id}/folders` says which ones there are and which ones the machine wants, and `PUT /vms/{id}/folders` changes them.

It works with Linux on x86-64, and not with machines for [ARM](../ARM.md). Windows would need WinFsp and the VirtIO-FS service of the VirtIO drivers.

## To know more

- [Folders of the node inside a machine](../FOLDERS.md): how it is confined, and what was tried.
- [Locations](21-locations.md) are another thing: where the disks of the machines are kept.
