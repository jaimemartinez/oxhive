# Projects

[Español](es/51-projects.md)

At the end of this chapter a person or a team makes and deletes their own machines, without asking you each time and without filling the node. You will know what counts, what does not, and what they still have to ask you for. You need
[roles, groups and tags](50-people-and-roles.md).

## The idea

Luis makes tests. Each week he needs a new machine for two days. There are two bad ways. If he asks you for each one, both of you lose time. If you make him administrator of everything, he can delete the shop.

A **project** is the way in between. It is a [tag](50-people-and-roles.md#a-tag-is-not-enough) with limits: how many machines, cores, memory and disk may have, together, the machines and containers with that tag. Whoever has a role that creates machines over that tag can create them there. They do not get the node, and they do not
see the other machines. Containers count too, but [an administrator makes them](#what-they-cannot-do).

![The project lab has two machines of two. A third one and taking the tag off are refused, and giving one of them less memory is accepted](img/51-project.svg)

A tag without limits does not let anybody create. So nobody can fill the node because you forgot something.

## A real case: the tests of Luis

He will have at most two machines, with 2 GiB of memory and 3 GiB of disk between both. The numbers are small on purpose, to reach them soon.

### 1. The project

1. In **Users**, open **Roles and groups**. Under **Projects**, press **New project…**.
2. In **Tag** write `lab`. In **Machines and containers** write 2, in **Memory** 2 and in **Disk** 3. Leave **Processor** empty: empty is without limit. Leave **Snapshots** as it is: it is only for containers.
3. Press **Continue**, read what changes, and save.

### 2. The role

None of the built-in roles is right here. **Administrator** would do, but it gives more than Luis needs. Press **New role…**, call it `makers`, and mark:

- "See machines, containers and their backups"
- "Start, stop and pause"
- "Use the console, and read what containers write"
- "Change settings and disks"
- "Delete machines and containers"
- "Create machines and containers, and import machines"

The last one is the one that counts for a project. Given over a tag, it lets create only machines, and only in the project of that tag.

### 3. Give it to Luis

1. In **Users**, in the menu of luis, press **Roles…** and then **Add a role**. Choose `makers`, over **Machines and containers with a tag**, and the tag `lab`.
2. Press **Add a role** again. Choose **User of networks and storage**, over **A storage location**, and the location where his disks go: here, **Data folder**.
3. If his machines need a network, add one more: **User of networks and storage** over that network.
4. Press **Continue**, read it, and save.

The second step is easy to forget. Without it, the project is there and Luis cannot create anything:

```text
You may not put disks in the data folder
```

For a team, give the same to [a group](50-people-and-roles.md#3-a-group-and-a-tag). All its people share the same two machines, and each one sees those of the others.

### 4. What Luis sees

Luis presses **New machine…**. The form has one thing more, **Project**, and under it what is left. It puts the tag by itself. In **My account** he has the same numbers, under **Projects**.

He makes test-1 and test-2, each one with 512 MiB of memory and 1 GiB of disk. With the third one the answer is:

```text
This does not fit in the project lab: it would have 3 machines and containers, and its limit is 2
```

He deletes test-2, and there is room again. He did not have to ask anybody.

## What counts

What counts is **what a machine or a container is given**, and not what it uses at this moment.

| | Does it count? |
|---|---|
| A machine that is off | Yes, all of it. Otherwise it could be impossible to turn it on again |
| A change that waits for the next start | Yes: the larger of what it has and what it will have |
| A disk | Its size, even if it is almost empty. If a snapshot can bring back a larger one, that one |
| A container | Yes, on or off, as one machine more. Its part of the processor counts, which may be half a core, and its memory and its disk |
| A [volume](18-containers.md) of containers | Its size counts as disk, by the tag of the volume and not by that of the container |
| Snapshots and backups | No. Look at their space in [the page of storage](03-the-page.md). Each snapshot of a container is a whole copy of its disk, so the project says how many each container may keep |
| Machines and containers with the same tag in another node | No. The limits are of one node. See [below](#when-a-machine-goes-to-another-node) |
| A machine, a container or a volume whose tag nobody has accepted | No. And it gives nothing to anybody either |

We asked for twelve machines at the same moment, with room for one. One was made, and eleven were refused. Each request waits for the one before to be counted.

> **Good to know.** A limit does not set the memory aside. Three projects of 32 GiB in a node of 64 GiB can all be created, and will not all fit when everything is on. Add up your limits before giving them.

## Below what there is

You can set a limit that is already passed. We left the project of Luis in one machine and 512 MiB while it had two, with 1 GiB. Nothing stopped, and a machine that was off could be started. In the table it says "past the limit".

What is refused is **growing**. Making a machine smaller, and deleting it, always goes. So this is how you close a project little by little: lower its limits, and let it empty.

## When a machine goes to another node

The limits, the users and the tags that you accepted are of each node. When a machine of a project [moves](61-moving-machines.md), it leaves the count of the first node at that moment. In the second one, this happens:

- **It is never refused because of a project.** Neither when you move it, nor when [high availability](62-high-availability.md) starts it there. A limit does not leave a machine off.
- **It does not count there until you accept its tag**, although the tag arrives with it. Until then, whoever has a role over the tag does not see it either. In **Roles and groups** of that node, with **Give access…**, both things change.
- If it comes back, it is the same: you accept it again.

We tried it with two nodes. In node-b, `lab` had a limit of one machine, and it had one. We moved test-a there, running, and it arrived. The project said one machine still, and Luis did not see test-a. When we accepted the tag there were two machines of one: Luis could stop it and start it, and not create another.

> **Careful.** If the machines of a project can end in another node, make the project there too, with the same roles, and leave room in it. After high availability has moved one, look at **Roles and groups** there.

## What they cannot do

| What | Why | What to do |
|---|---|---|
| Take the tag off | The machine would leave the count: "The tag lab is the project of this machine: only whoever may change every machine takes it off". Of a container it says "of this container" | An administrator of everything does it, when the machine becomes one of the company |
| Choose the number of the machine | A number that is refused would tell that there is a machine that they do not see | Oxhive chooses it |
| Upload installation discs | They are of the node | Upload them yourself. They can choose any that is already there |
| Copy a machine, use a template, import one, or restore a backup as a new machine | It takes the whole node | An administrator does it, and puts the tag |
| Use NAT or a bridge | They go [wherever the node goes](50-people-and-roles.md#networks-and-storage-are-given-apart) | Give them a network of Oxhive |
| Create containers | It takes the whole node, although they count in the project | An administrator makes it and puts the tag. Then they can use it |
| Change their own limits | It takes an administrator of everything | They ask you |

> **Careful.** The limits are of the machines, and not of the person. Only whoever may change every machine is not limited. Ana, who is administrator of db-1 only, would be inside the limits too if db-1 had the tag `lab`.

## Every setting

In **Users**, **Roles and groups**, under **Projects**:

| | What it is | Good to know |
|---|---|---|
| **Tag** | The word that makes the project | Up to 32 characters. It can be a tag that already has machines: those that are accepted count from the first moment |
| **Machines and containers** | How many, together | Empty, in any of them, is without limit. At least one has to be set |
| **Processor** | Cores of all of them | In the table it is **Cores** |
| **Memory** | GiB of all of them | |
| **Disk** | GiB of all their disks, and of the volumes with that tag | |
| **Snapshots** | How many each container may keep | From 0 to 1000. It is 8 if you do not change it. It is not of the machines. The table says what they take, in **Snapshots of containers** |
| **Limits…** | Changes them | The tag does not change: make another project |
| **Remove the limits…** | It stops being a project | The machines and containers stay, and those who have them keep them, without any limit. Nobody creates more there |

When we removed the limits, the two machines of Luis were still his. The next one that he asked for got "You only have access to some machines".

### From a program

| Request | What it does |
|---|---|
| `GET /projects` | The projects of whoever asks, with `limits`, `used`, and in `create` whether they may create there. `snapshots` is how many each container may keep, and `snapshot_bytes` what all of them take |
| `PUT /projects/{tag}` | Sets `limits`, with its four numbers, and `snapshots`, which stays as it was if you do not send it. Only from the browser, by an administrator of everything |
| `DELETE /projects/{tag}` | Takes them away. The same |

This is what Luis gets. `null` is without limit:

```json
[{"create": true, "limits": {"cores": null, "disk_gib": 3, "machines": 2, "memory_mib": 2048},
  "snapshot_bytes": 0, "snapshots": 8, "tag": "lab",
  "used": {"cores": 2, "disk_gib": 2, "machines": 2, "memory_mib": 1024}}]
```

To create from a program, `POST /vms` as always, with the tag of the project in `tags` and without `id`. Whoever has a role over a project can do it, and has to send at least one of their tags.

## What goes wrong

| Message | What it means | What to do |
|---|---|---|
| This does not fit in the project lab: it would have 2560 MiB of memory, and its limit is 2048 | What there would be, all together | Make it smaller, delete another one, or ask for more |
| This does not fit in the limits of the project of this machine, or of this container | The same, for somebody who has nothing over the tag. The numbers would tell what machines they do not see have | An administrator of everything looks at the project |
| You may not put disks in the data folder | A location is missing | **User of networks and storage** over it |
| You may not use NAT | The card goes wherever the node goes | Give them a network of Oxhive, and choose it in the card |
| Say the project of the machine by its tag. You can create machines in: lab | A program sent a machine without the tag | Put it in `tags` |
| The number of the machine is chosen here: do not send one | A program sent `id` | Take it out |
| You only have access to some machines | It is something of the whole node, or the project no longer has limits | Look at whether it is still in **Projects** |
| It has 8 snapshots, and its project lets each container have 8: delete one first | The container has as many as the project allows | Delete an old one, or ask for a larger number in **Snapshots** |
| Set at least one limit | All of them were empty | A project without limits would be giving the node |
| That tag is already a project | You pressed **New project…** with the tag of one that exists | Use **Limits…** in its menu |
| That project no longer exists | Its limits were taken away while the request waited | Ask an administrator |
| What the project of this machine has cannot be counted now: the log of the server says why | A disk of some machine cannot be read, or a container or a volume is missing, for example with its drive. Without knowing, nothing grows | Read [the logs](80-find-a-fault.md). If what is missing will not come back, an administrator presses **Forget them…** in **Roles and groups** |

## Try it

**1.** A project has a limit of 8 GiB of memory and three machines of 2 GiB, all off. Somebody wants another one of 4 GiB. Does it fit?

<details><summary>Answer</summary>

No. Off or on, the three have 6 GiB, and with the new one it would be 10. One of 2 GiB does fit.

</details>

**2.** Luis wants two machines with 4 GiB instead of 2, only until Friday. What do you change, and what happens on Friday?

<details><summary>Answer</summary>

Raise **Memory** in **Limits…**. On Friday, lower it again. His machines go on with what they have. He cannot make them grow, or create others, until he goes below the limit.

</details>

**3.** A test of Luis went well, and that machine is now of the shop. How do you take it out of the project?

<details><summary>Answer</summary>

As administrator of everything, change its tag `lab` for `shop` in its settings. It no longer counts for Luis, and he loses the access that the tag gave him. If he has to go on with it, give him a role over that machine.

</details>

## To know more

- [How projects count, and why like this](../ACCESS.md#projects).
- [People and roles](50-people-and-roles.md), for the groups and the tags.
- [Networks of a node](41-networks-of-a-node.md), to give a team a network of its own.
- [Audit](54-audit.md): who created what, and when.
