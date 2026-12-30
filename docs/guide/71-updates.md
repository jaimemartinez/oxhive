# Updates

[Español](es/71-updates.md)

At the end of this chapter you can change the version of Oxhive while the machines go on running, update the Linux of a node without surprises, and go back if
something does not work. You need an [installed node](01-install.md).

The change of version by hand, and the way back, were tried in Debian 13. The rest of the chapter was not tried here: it comes from the technical pages, which say how it was tested.

## The idea: three things that are updated apart

A node has three layers that change at their own pace, and what stops is not the same.

![If it is only Oxhive no machine stops; if the node has to be restarted, empty it; QEMU waits until each machine is shut down](img/71-what-stops.svg)

- **Oxhive.** The machines are processes apart from it. It can restart, and they do not notice. The page goes away for some seconds, and then everybody who had it open has to log in again. Scripts that use an API token go on.
- **QEMU**, the program that runs each machine. A machine that is on goes on with the version that it started with. It takes the new one the next time that it starts after being shut down.
- **The Linux of the node.** Most of it changes without stopping anything. A new kernel needs the node to be restarted, and then its machines stop or [leave first](63-maintenance.md).

> **Careful.** Machines protected by [high availability](62-high-availability.md) need Oxhive to come back in less than some 15 seconds. In the trials of the technical pages an update took less, and nobody noticed. If you want no risk, empty the node first.

## Before any update

1. Read what changes in the new version.
2. See that the last backup of each machine is good, and that you know where the recovery key is.
3. See that nothing is wrong now: *No problems found*. Otherwise, afterwards you will not know what broke it.
4. With several nodes, begin with the one that matters least, and wait one day.
5. With [replicated disks](../REPLICATED.md), wait between one node and the next until all of them say **Complete** in **Storage**. The node that was away is still getting what it missed, and if the next one goes too, the machines can stop.

## Step by step: update Oxhive with the page

**Nodes**, **Updates** is the way with most care: it checks who made the package, keeps the version before, changes one service at a time and goes back by itself if one is not well.

![The machines run all the time; services with root change first, then modules, the machine manager, and the supervisor](img/71-one-by-one.svg)

For that the node has to trust a key, and **no key comes with Oxhive yet**. Until there is one, the page takes no package, and it is done [by hand](#by-hand-without-the-page):

*This node trusts no key yet, so it cannot know who made a package, and it takes none. The key comes with the package of whoever publishes Oxhive; a key of your own goes in /etc/oxhive/update-keys.*

If you [build Oxhive yourself](../../packaging/README.md), you can sign your packages with a key of your own. It is made with [minisign](https://jedisct1.github.io/minisign/). Its public part goes in every node, in a file `.pub` of `/etc/oxhive/update-keys`. The secret part stays in the computer where you build, and never in a node.

1. **Choose a new version…**, and choose two files at once: the package and its signature, `.minisig`. Nothing is installed yet. The node checks who signed it, that it is newer, that it is for this computer and that there is room.
2. **Update this node…**. The page shows each step. When Oxhive itself restarts, it asks you to log in again, and then goes on showing them. You can also close it.
3. It ends with *Version … is working*, or with *Version … did not work, and … is back*, and the reason.

If something fails, the files of the version before are put back. If the power goes in the middle, at the next start one version is left whole, never half of each.

**Return to …** goes back later. Before, it says which machines have a setting that the older version does not know. Some versions change the format of the data and have no way back. The page says it before you begin, and the button is then **Update without a way back**.

### Several nodes in a row

**Update several nodes…** does the same in each node that you manage from here, and in this one last. With **Empty each node first**, where there is high availability, its machines leave before. It stops at the first problem: those after it are not touched. Between nodes it waits by itself until the replicated disks are **Complete**, and says so beside the node.

A node whose version is `0.1.0+20261225.203127` or lower cannot take the package from another node. Update it once on its own page. From then on, **Update several nodes…** serves for it too.

This has only been tested with imitated nodes, and not with real ones.

## By hand, without the page

You need the package of the new version, a file that ends in `.deb`, and that of the version that you have, which is your way back. Nobody checks the signature for you here, so bring them only from the page of the download.

**1.** Note the version that you have:

```sh
dpkg-query -W oxhive
```

It is a number such as `0.1.0+20261225.154233`: the version of the program, and the day and hour of its last change, in UTC. A newer one is always higher.

**2.** Take the package to the node, from your computer, [by SSH](01-install.md#a-terminal-in-the-node):

```sh
scp oxhive_NEW_amd64.deb root@192.0.2.10:
```

**3.** Install it, in the node. The `./` has to be there.

```sh
apt install ./oxhive_NEW_amd64.deb
```

The programs change, and then all the services restart at once. The page stops answering for some seconds. The machines go on. If `apt` says *oxhive is already the newest version*, it is the same one that you have, and it does nothing.

**4.** Check it:

```sh
dpkg-query -W oxhive
oxhive status
```

All the services have to be `running`. Then log in to the page, which asks for your password again: *No problems found*, and the machines are on.

If the service was stopped before, it is still stopped after. Your files in `/etc/oxhive` are not changed without asking.

### Go back

Install the package of before, with the number that you noted. `apt` says that Oxhive will be *DOWNGRADED*. In a script with `-y`, it refuses to do that without `--allow-downgrades`:

```sh
apt install --allow-downgrades ./oxhive_0.1.0+20261225.154233_amd64.deb
```

In the trial there was a machine on, forward and back, and its process was the same one all the time. It had no system inside.

It works if the old version can read the data of the new one. Every package says which format of data it writes, but by this way nobody checks it. That is why you read first what changes. If the old one does not start, its message names the file that it does not understand: install the new one again, and nothing is lost.

## The Linux of the node

The node installs the fixes of Debian by itself, once a day: those of security, and the revisions of the same version that
Debian makes every few months, which bring those of QEMU. It never changes to another version of Debian, never restarts the node, and does not touch the machines that
are on. [How it should be](74-how-the-node-should-be.md) says whether it goes on doing it. What it did is in `/var/log/unattended-upgrades`.

To do it now, or by hand:

```sh
apt update
apt upgrade
```

Then ask whether it wants to be restarted. This file exists if it does:

```sh
cat /var/run/reboot-required
```

If it exists, do not restart it at once. With several nodes, [empty it](63-maintenance.md), restart it, wait until it is well, and go on with the next. With one node, choose an hour, tell people, and restart it in order with `systemctl reboot`: its machines are shut down, and those that start with the node come back.

**QEMU in several nodes.** A machine that is on moves to a node with the same version of QEMU or with a later one, never to an earlier one. So update the nodes one by one: empty one, update it, bring machines to it, and go on with the next. Before a machine goes to one that was updated, the page says that it cannot come back until this one is updated too. A machine with **All that this node has** as its [kind of processor](10-machines.md#kind-of-processor) needs exactly the same version, so switch it off for this. There is one exception today: a machine that runs on the QEMU 10.0.13 of Debian 13 cannot go to 11.1, because of a known fault of QEMU, and the page says so before. Switch it off once, and start it on the updated node. The revisions of one version of Debian do not change that version: in Debian 13 it is always 10.0. Another version of Debian does. The machines take the new version when they are shut down and started. A restart from inside is not enough, because its process is the same.

## How often

- **Security of the Linux of the node**: within days.
- **Oxhive**: when there is something that you need, and at least every few months. A jump over many versions is harder to look at if something fails.
- **The system inside each machine** is not touched by any of this. It is updated from inside, like any computer. Take a [snapshot](24-snapshots.md) before.

## Every function and every setting

| In the page | What it does | Who | In the API |
|---|---|---|---|
| **Updates** | The version, the one that is ready, and the last update step by step | Administrator | `GET /updates` |
| **Choose a new version…** | Uploads the package and its signature, and checks them | Administrator | `PUT /updates/package` |
| **Discard** | Removes the one that was uploaded | Administrator | `DELETE /updates/package` |
| **Update this node…** | Changes the version | Administrator | `POST /updates/start` |
| **Return to …** | The version before | Administrator | `POST /updates/back` |
| **Update several nodes…** | One after another | Administrator, only at its own page | `POST /updates/nodes` |
| **Stop after this node** | Does not go on with the next | The same | `DELETE /updates/nodes` |

| Way | Checks the signature | Goes back by itself | One service at a time | Needs a key |
|---|---|---|---|---|
| `apt install` | No | No | No, all at once | No |
| The page | Yes | Yes | Yes | Yes |

## What goes wrong

| What it says | What it is | What to do |
|---|---|---|
| *Session expired*, after an update | Oxhive restarted, and that ends all the sessions | Log in again. It is the same password |
| *This node is not updated from here* | The service that changes the version is not running | `systemctl enable --now oxhive-update`, or use `apt` |
| *This node trusts no key yet…* | As above | Use `apt`, or a key of your own |
| *Both files are needed: the one that ends in .deb and the one that ends in .minisig* | Only one was chosen | Choose both at once |
| *Version … did not work, and … is back* | It went back by itself | Nothing is broken. Read the reason, and report it |
| *The update did not go well and needs a person* | It could not go back either | The machines go on. **Open logs**, or install a version by hand with `apt` |
| A machine waits, with the reason that this version does not understand its settings | You went back, and that machine has something newer | Install the newer version again. The machine is as it was |
| The server does not start, and names a file | The old version does not understand the data of the new one | Install the new one again |

*This node is not updated from here* is what `GET /updates` answered here, on a node without that service:

```json
{"message":"the service that updates the node (oxhive-update) is not running","running":"0.1.0","state":"absent"}
```

## Try it

**1.** It is Friday at six. The new version has something that you want. Do you install it?

<details><summary>Answer</summary>

It would probably go well, and the machines would not stop. But if it does not, there is nobody until Monday. On Tuesday morning there is the same update and more people. An urgent correction of security is the exception.

</details>

**2.** You updated QEMU with `apt` two weeks ago and you want `web` to use it. `web` cannot stop by day. What do you do?

<details><summary>Answer</summary>

Shut it down and start it, one night: that is less than a minute. Restarting it from inside does not do it. And moving it live to another node does not serve either, because both ends need the same version.

</details>

**3.** After an update, one machine is off. Was it the update?

<details><summary>Answer</summary>

Perhaps not: an update does not touch the machines, and one may stop by itself at that moment. Look at the hour in **Tasks** and in its log before deciding. [Find a fault](80-find-a-fault.md) has the way.

</details>

## To know more

- [Updates without stopping machines](../UPDATES.md): each step, power cuts, the format of the data, and what is not proved yet.
- [The package](../../packaging/README.md): what it installs and where.
- The next chapter, [Automation](72-automation.md).
