# Move machines

[Español](es/61-moving-machines.md)

At the end of this chapter you can take a machine from one node to another without shutting it down, know beforehand how long it will stop, and
know what to do if the move is left half done. You need two [paired nodes](60-several-nodes.md).

It was tried here with small machines between nodes of one computer that was very busy. The steps were asked through the API, and not by pressing the page. The figures come from the technical pages, and say how they were measured.

## The idea: the machine is only ever in one place

A running machine is its disks and its memory. To move it, the memory is copied while the machine goes on working. What changes meanwhile is copied again, and again, until very little is
left. Then it stops for an instant, the rest goes, and it continues in the other node. Its programs do not restart, and its address is the same.

![web runs in north while its memory is copied, stops for an instant, and goes on in south](img/61-in-time.svg)

The rule is that it never runs in two places. Until the last instant it belongs to the first node, and any failure leaves it there as it was. After it, it belongs to the second one.

### Its disks: stay or travel

![If both nodes see the disk only the memory travels; if only one sees it, the disk is copied too](img/61-stay-or-copy.svg)

If the disks are in a [location](21-locations.md) that both nodes have, such as a [network drive](22-network-drives.md), they stay. If they are in the data folder of the node or on a drive of its own, they are copied through the
network. A disk with 200 GiB of data takes about half an hour at 112 MiB per second, by calculation, and the machine goes on meanwhile.

## Step by step: move web from north to south

`web` is running in `north`. Its disk is in the location `shared`, which `south` also has.

1. Open `web` and choose **Migrate…**.
2. In **Move to**, choose `south`. Both nodes check it and nothing is changed yet.

   ![The window to move web to south: its disks stay because both nodes see shared, and the longest pause is 300 ms](img/61-move.png)

3. Read what it says: whether it can be moved, whether its disks stay or are copied, and why.
4. Choose **Migrate**. The page of the machine shows what is being copied. You can go on using it.

**How to know that it went well.** **Tasks** has the result, with the time that it was stopped. This is one of the moves of the trial:

```json
{"action":"migrate","state":"ok","message":"Now on south. The machine was stopped for 974 ms","took":6}
```

That computer had much more work than it could do. The live moves of the trial stopped the machine between 1.0 and 2.4 seconds, although the longest pause was 300 ms. The next part says why that can happen.

If you manage `south` from here, the page follows the machine to its new node.

### If the disks have to be copied

The window says so, and gives the reason. This one is of a machine with its disk in the data folder:

*Disk 0 is in the data folder of this node, which no other node sees: move it to a storage location that other nodes also have, such as a network folder*

You can go on: it is only slower. When the machine is in the other node, its disks in this one are deleted. If you are going to move it often, first [move the disk](21-locations.md) to a location that both have.

## How long it stops

![Median and worst pause: from 77 and 106 ms with a fast network to 186 and 245 with 112 MiB per second](img/61-pause.svg)

From [MIGRATION.md](../MIGRATION.md#how-long-it-is), with 6 or 8 moves of each kind between nodes in one computer, disks that stay, and the shared folder in memory. With real servers and drives it has not been measured.

A person who types or a page that loads does not notice that. What depends on the network and on the machine is **Longest pause**: it is stopped only if it is expected to take less than that, 300 ms if you do not change it. It is what is expected, and not a guarantee: if the node is overloaded, or a disk hangs just at that
moment, it takes longer. After 15 seconds it goes on where it was.

A busy machine may change its memory faster than the network copies it. Then you choose:

- **Slow it down for a while to finish**: its processor goes slower until the copy catches up. The page says how much.
- **Never slow it down: it stays here**: it is not touched, and if there is no good moment the move is given up.

In both cases, after 3 minutes without getting closer to the end, the machine stays.

You do not have to wait for that. When the pause that you chose does not come, the page of the machine says for how long it would be stopped now, and **Move now…** lets you accept a longer one, up to 10 seconds. What was copied is not copied again. The time is counted on the side of more: with a speed limit it is often much shorter, because the last part is sent without it.

## What has to be the same in both nodes

| What | Why |
|---|---|
| A processor of the same maker that can give what the machine has | A running program does not accept that instructions disappear. Machines with [the best that all the nodes have](10-machines.md#kind-of-processor) can go to all of them. Those with **All that this node has** need exactly the same processor |
| The version of QEMU, or a later one | The memory of one has to be understood by the other, and an earlier one does not understand a later one. Not from 10.0.13 to 11.1 either, for now: [Updates](71-updates.md) says what to do. With **All that this node has**, exactly the same |
| The version of Oxhive | The two nodes have to understand each other |
| The names of its networks | It is connected to the network of the same name |
| Its installation disc, if it has one inserted | It is compared by name and size. Or take the disc out |

And these do not travel:

- **Snapshots** do not go if the disks have to be copied. Delete them first. If the disks stay, they go with them.
- **Backups** stay in the node that made them.
- **Connections through NAT** are cut, because the address that they came out with was that of the first node.
- A template, or any machine that others are linked to, cannot move while they depend on it.
- On a node with Windows, only machines that are off can move.

A machine with a TPM moves with it, off or running.

If your nodes are themselves virtual machines, as in a laboratory, move there only machines that are off, or that you can afford to restart. In our trials a few crashed just after moving while they ran, with QEMU alone too. Directly on the computer it did not happen. The window of the move says it, and so does **Nodes**.

## If it is left half done

Almost always there is nothing to do. If the server restarts, or the network is cut, both nodes ask each other what happened and end it. The page says *It goes on trying by itself. If the other node is not coming back, an administrator can decide.*

Only if one node is lost in the very moment of handing over may nobody know who has the machine. Then it starts nowhere, and a person decides with two buttons. In the node that it leaves, they are in the page of the machine, under **Migration not settled**. In the node that receives it, which does not have it in its list yet, they are in **Nodes**, beside *Machine 100, web, from north*: **Start it here…** and **Give it back…**. Before pressing one:

1. Look at the other node, on its own screen if you do not reach it. Is the machine there? Is it running?
2. If it is there, press **Delete this copy…**. With a shared disk the button is **Forget it here…** or **Give it back…**, because the disk is not touched. If it is not there, or that node is off for ever, press **Keep it here…** or **Start it here…**.

> **Careful.** If you keep it here while it runs there, there are two machines with the same data, and with a shared disk they destroy it. If you do not know, do not decide yet: leaving it off loses nothing.

## Every function and every setting

| In the page | What it does | Values | In the API |
|---|---|---|---|
| **Move to** | The node that receives it | Paired, with an address | `node`, its fingerprint |
| **Its disks** | **Leave them where they are** or **Copy them to the other node** | They stay if both see them | `disks` |
| **Storage for its disks** | Location of the other node for the copy | Empty: its data folder | `location` |
| **Longest pause** | It is stopped only if less is expected | 300 ms | `pause_ms` |
| **If its memory changes faster than it is copied** | Slow it down, or never | Slow it down | `never_slow` |
| **Speed limit** | So that the copy leaves room for others in the network | None. In MiB per second | `limit_mib` |
| Not in the page | How long it may go without getting closer | 180 seconds | `patience_secs` |

| Action | Route | Who |
|---|---|---|
| Check, without changing anything | `POST /vms/{id}/migrate/check` | Administrator |
| **Migrate…** | `POST /vms/{id}/migrate` | Administrator |
| **Cancel migration** | `POST /vms/{id}/migrate/cancel` | Administrator |
| **Move now…**, with a longer pause | `POST /vms/{id}/migrate/pause` | Administrator |
| Decide one that is not settled | `POST /moves/{id}/decide` | Administrator |

The check answers with every reason at once. This one is the machine with a snapshot:

```json
{"live":false,"note":null,"pause_ms":300,"reasons":["It has snapshots, which would be lost: before. Delete them first"], …}
```

## What goes wrong

| What it says | What to do |
|---|---|
| *It has snapshots, which would be lost: …. Delete them first* | Delete them, or put the disks where both nodes see them |
| *Disk 0 is in the data folder of this node, which no other node sees…* | It is not an error: the disk will be copied |
| *Cannot connect to south at 192.0.2.12:8445: nothing listens at that address and port* | The other node is off or closed: see [Several nodes](60-several-nodes.md#what-goes-wrong) |
| *There is no paired node with an address to move it to.* | Pair one, with its address |
| *Its processor lacks something that the machine has had since it started: …* | It was switched on with more than the other node has. Choose **The best that all the nodes have** in *Edit*, and switch it off and on when it suits you |
| *Its processor is of AMD and the machine runs on one of Intel: …* | It cannot be done with any platform. Move it switched off |
| *… so it cannot come back while it runs until this node has QEMU … too* | It is not an error. The other node was updated already: update this one too |
| *Waiting for location shared: it does not finish what was asked of it. Its server may still be recovering* | Nothing. After a cut, the server of a shared location may take some minutes to do everything again. The machine goes on running, and the move goes on by itself. After 3 minutes it is given up. **Cancel** ends the wait |
| It is given up after some minutes | The machine changes faster than the network copies. Try at a quiet hour, take the speed limit away, or accept a longer pause with **Move now…** |
| *The machine writes to its disks without rest, and their copy does not come to its end while it runs. It would have to be stopped for 430 ms, and 300 ms are allowed…* | The other node is far, and there is always something on its way. Move it again and accept with **Move now…** the pause that it says, or do it when it writes less |

The first three were seen in the trial. A cut in the middle of a move was not tried here; how the program was tested for it is in the [technical page](../MIGRATION.md).

## Try it

**1.** Move a machine that does not matter, with a `ping` to it from another computer. How many answers are lost?

<details><summary>Answer</summary>

`ping` asks once per second, so with a pause under a second you lose one or none. To see the pause itself, ask more often: `ping -i 0.05` asks twenty times per second, and each lost answer is about 50 ms.

</details>

**2.** `files` has 3 TiB in the data folder of `north`. You have to empty `north` tomorrow, with a network of 112 MiB per second. What do you do today?

<details><summary>Answer</summary>

Count: 3 TiB at that speed are about eight hours. Start the move today, with a speed limit if the network has other users by day. Or move its disk now to a location that both nodes see: it also takes hours, but once, and from then on each move takes seconds.

</details>

**3.** The move ended well, and in the first node the machine no longer appears. Next week you want to restore a backup from last month. Where is it?

<details><summary>Answer</summary>

In the first node. Backups stay in the repository where they were made. The new node starts its own, from the first full copy.

</details>

## To know more

- [Moving a machine between nodes](../MIGRATION.md): every step, every state, and why it never runs twice.
- [Machines copied to another site](33-another-site.md), when the other node is far away.
- The next chapter, [High availability](62-high-availability.md), is about a node that is lost without warning.
