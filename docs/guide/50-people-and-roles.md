# People and roles

[Español](es/50-people-and-roles.md)

At the end of this chapter each person who works with your machines has their own user, can do what their work needs, and nothing else. You will also be able to say why somebody can do something. You need
[an Oxhive with a machine](02-first-machine.md), and to enter it as administrator.

## The idea

One user for everybody is easy on the first day. On the day that a machine is gone, nobody knows who deleted it. On the day that somebody leaves, you change the password of all. So the first rule is short: **one user for each person**.

What each one may do is made of three parts. **Who**: a person, or a group of people. **A role**: a list of what may be done. **Over what**: which machines, which network, which location.

![Marta is given the role viewer over web-1, and through the group shop the role doors over the machines with the tag shop](img/50-given.svg)

Everything that a person is given adds up, and nothing takes away. There is no rule that forbids, so there is no order to learn. To know what Marta may do, join her rows.

> **Good to know.** What is not given is refused. And a machine that somebody may not see answers like one that does not exist, so nobody learns how many there are.

## The three roles that you need first

| Role | What it may do |
|---|---|
| **Viewer** | Look: the machines, their graphs and their backups. And reach them by [remote access](45-remote-access.md), where it is turned on |
| **Operator** | Also use the console, start and stop, make snapshots and backups, and read the files inside the backups |
| **Administrator** | Also change and delete |

Each one can be given over everything, or only over some machines. The difference is large. **An administrator of some machines** is the owner of those, and does not see the rest. **An administrator of everything** also decides what
others may do. Have two of those, not ten. With one alone, a holiday is a problem.

## A real case: the people of the shop

The shop has two machines, web-1 and db-1. Ana administers the database. Marta looks after the page: she has to see its screen and restart it, but not change it. Luis makes tests, and [his project](51-projects.md) is another chapter.

### 1. A user with one machine

1. In **Users**, press **New user…**. In **Name** write `marta`, in small letters.
2. In **Password** write one of at least 10 characters. She will change it afterwards in **My account**.
3. In **Role** choose **Viewer**. In **Applies to** choose **Only these machines**, and mark web-1. Press **Create**.

Enter as Marta in another browser, or in a private window. It is the best way to check what you have given. She sees web-1, and db-1 does not appear. The button **Start** is off, and it says why when the pointer is over it: "Your role does not include this".

Do the same with `ana`: **Administrator**, over db-1 only.

### 2. A role of your own

Marta has to use the screen and restart the machine. **Operator** lets her do it, and also lets her read the files inside the backups. The page of a shop has the orders of its customers in them. So we make a role with exactly what she needs.

1. In **Users**, open **Roles and groups**, and press **New role…**. In **Name** write `doors`.
2. Mark "See machines, containers and their backups", "Use the console, and read what containers write" and "Start, stop and pause".
3. Press **Continue**. The page shows what changes. Here it says "Nobody gains or loses anything now.", because nobody has the role yet. Press **Save**.

To begin from one that is almost right, use **Copy as a new one…** in the menu of a role. The three built-in ones cannot be changed.

### 3. A group, and a tag

You could give `doors` to Marta over web-1. But next month there will be another person and three more machines, and you would have to remember all of it. A **group** joins people with the same work. A **tag** is a word that you put on machines. Give the role to the group, over the tag, and later you only
add people to one and machines to the other.

1. In the settings of web-1, in **Tags**, write `shop`.
2. In **Roles and groups**, press **New group…**, and call it `shop`. In **Members** mark marta.
3. Press **Add a role**. In **Role** choose `doors`. In **Over** choose **Machines and containers with a tag**, and in **Tag** `shop`.
4. Press **Continue**.

Before saving, the page says who gains what, and over which machines. Read it each time. It is the moment to see that a change reaches further than you thought.

Press **Save**. Marta does not have to enter again: what she is given counts from her next request. What had already begun, goes on.

### 4. Ask why

A month later nobody remembers all this. Press **Who can do what?**. In **Who** choose marta, and in **About** web-1. For each thing, the page says Yes or No. With a Yes, it says who gave it: "Because of: doors over machines with the tag shop, by the group shop". With a No, it says which roles would give it.

It is not a second calculation. The answer comes from the same function that decides each request.

## A tag is not enough

Ana may change db-1, so she can write any tag on it. If a tag gave access by itself, Ana would be deciding who enters. A tag can also arrive in a copy, or in a machine from another node. That is why a tag gives access to a machine only when an administrator of everything has accepted it **for that machine**.

![The tag of an administrator counts at once, and the one of somebody else gives nothing until it is accepted](img/50-tag.svg)

We did it. Ana put `shop` on db-1, and Marta did not see db-1. In **Roles and groups** there was this:

```text
The tag shop gives access, but nobody has accepted it yet for db-1 (101).
```

With **Give access…** Marta had it. Then Ana took the tag away, and Marta lost the machine at her next request. When Ana put it back, Marta did not get it back: it waits for you again.

You do not have to accept a tag that you put yourself in the page, being an administrator of everything. And when you give something over a tag for the first time, it counts for the machines that have it at that moment. That is why the page lists them before saving.

## Networks and storage are given apart

Whoever changes a machine could put it on any network, and its disks in any location. So with a role given here, those are given apart: **User of networks and storage**, over **A network** or over **A storage location**.

We gave Luis **Administrator** over db-1 in **Roles…**, and tried to put its card on the network `inside`. The answer was:

```text
You may not use the network inside
```

With **User of networks and storage** over that network, he could.

Two things are easy to forget:

- **NAT and bridges** go wherever the node goes, the network of your office included. To use them takes every network.
- An administrator of some machines by the **Access…** of the user itself does not need this. They may connect their machines to any network and use any location. To have the limit, give the role in **Roles…** or by a group.

## Access or Roles?

There are two places, and what is in them is added:

| | **Access…** | **Roles…**, and the groups |
|---|---|---|
| What is given | One of the three built-in roles | Any role, also several |
| Over | Everything, or some machines | Everything, some machines, a tag, a network or a location |
| When it changes | The person has to enter again | It counts from the next request, without entering again |
| Good for | A house, or a company of three | From the moment that two people have the same work |

If the person had the page open when you gave them a role, the buttons that were off stay off until they load it again, with F5. The server already lets them.

For somebody whose access comes only from groups, choose in **Access…** the role Viewer over **Only these machines**, and mark none. That alone gives nothing.

Access to some machines ends with each machine. If 101 is deleted and tomorrow another one takes the number 101, nobody who had the first sees the second: not by **Access…**, nor by a role, a group or a token. It is the same if you restore 101 from a backup after deleting it: give the access again.

## When somebody leaves

**Disable…** the user, and do not delete it. The sessions end at once, the API tokens are revoked, and the devices of remote access are cut. The name is still there to read in [the audit log](54-audit.md) who it was. With an account of the company, disabling is also the only thing that surely keeps them out:
a deleted one is made again if a rule still gives them access.

Then look at three things that Oxhive does not know: the passwords inside the machines, their SSH keys, and the password of the backups if they had it.

If you delete a user and one day make another with the same name, the new one gets nothing of the old one.

## Every setting

### The menu of a user

| Entry | What it does | Good to know |
|---|---|---|
| **Access…** | The role and the machines of the user itself | Off if the groups of the company decide it |
| **Roles…** | The roles given to that person, each one over something | Up to 100 |
| **What can they do, and why?** | The answer for each thing | Changes nothing |
| **New password…** | Puts another one | Their sessions end, their tokens are revoked, and their devices lose the remote access |
| **Unlink company account…** | They enter only with their password | Only if there is one linked. See [Company accounts](52-company-accounts.md) |
| **Turn off second factor…**, **Remove second factor and passkeys…** | For whoever lost the phone | Do it only if you are sure of who is asking |
| **Disable…**, **Enable** | They cannot enter, and later they can | Tokens and devices do not come back |
| **Delete…** | Takes the user away | The machines stay |

For your own user, the password and the second factor are in **My account**, and you cannot disable or delete yourself.

The table of users also says from where each access comes (**Access from**), whether there is a **Second factor**, and how many **API tokens** each one has.

### What a role can include

Over machines and containers. The last column says from which built-in role you have it:

| Permission | From |
|---|---|
| See machines, containers and their backups | Viewer |
| Connect to machines from their own phone or laptop, over the VPN | Viewer |
| Use the console, and read what containers write | Operator |
| Open a terminal inside containers, without a password | Operator |
| Start, stop and pause | Operator |
| Make, restore and delete snapshots | Operator |
| Back up, verify and look for signs of an attack | Operator |
| Read and download the files inside the backups | Operator |
| Change settings and disks | Administrator |
| Delete machines and containers | Administrator |
| Delete backups, protect them and decide how long they stay | Administrator |
| Restore a backup over its machine, and undo it | Administrator |
| Copy a machine to the other site all the time, or stop | Administrator |
| Start a machine that another site could be running | Administrator |

Some actions also start or stop a machine: returning to a snapshot with its memory, **Start from the backup…**, **Start it now** in a restore, or a maintenance that shuts machines down. They need "Start, stop and pause" too. Without it they are refused, and the message says what can be done instead. Copies of a machine that runs are made, and left off.

Over a network, "Connect machines to a network". Over a storage location, "Put disks in a storage location". **User of networks and storage** has these two and nothing else.

Over the whole node. They only count if the role is given over **Everything**:

| Permission | From |
|---|---|
| See the node, its alerts, its costs and every machine | Viewer |
| Accept and silence alerts, and put away advice | Operator |
| Make and verify second copies | Operator |
| Restore backups as new machines, and test them | Operator |
| Create machines and containers, and import machines. It also counts over the tag of [a project](51-projects.md) | Administrator |
| Copy machines and containers | Administrator |
| Move machines to other nodes | Administrator |
| Decide what each machine gets of the node: its importance, its guarantees and its limits | Administrator |
| Share folders of the node with machines | Administrator |
| Decide when backups and snapshots are made and how long they are kept | Administrator |
| Upload, download and delete images | Administrator |
| Add and remove storage locations, and volumes of containers | Administrator |
| Change networks and the firewall | Administrator |
| High availability and maintenance | Administrator |
| Read the logs of the node, its services and every machine | Administrator |
| Read the audit log | Administrator |

Four things are in no list, because no role of your own can include them. They take an administrator of everything:

- **Deciding what others may do.** If it could be given, whoever had it could give themselves the rest.
- **[Updating](71-updates.md)** Oxhive. Whoever puts a package can do anything on the node.
- The list of places inside your network from which [images](11-templates-and-cloud-init.md) may be downloaded.
- Turning [remote access](45-remote-access.md) on, and seeing the devices of others.

### Three permissions that weigh more than they seem

- **Open a terminal inside containers.** A machine asks who you are. The terminal of a container makes you its administrator at once.
- **Read and download the files inside the backups.** It is the same as reading the disk of the machine. Backing up does not need it.
- **Read the logs.** A line can name any machine and any person.

### A token for a program

A script does not use the password of anybody. It uses a **token**, which each person makes in **My account**, **New token…**: a name, a role, the machines, and when it expires. It never has more than its owner, and shrinks if the owner loses something. It is shown once. A token cannot decide what others may do.
[Automation](72-automation.md) uses them.

### From a program

All this is done only from the browser, by an administrator of everything: no token reaches it. These are the routes that the page uses, for whoever reads the code: `GET` and `POST /users`, `PUT` and `DELETE /users/{name}`, `GET /access`, `PUT` and `DELETE /access/roles/{name}` and
`/access/groups/{name}`, `PUT /access/people/{name}`, `POST /access/tags`, `/access/preview` and `/access/explain`. `GET /me` can be asked with any token: it says who it is and what it may do.

## What goes wrong

| Message | What it means | What to do |
|---|---|---|
| Your role does not allow this: it needs “Start, stop and pause” | The name of the permission that is missing | Give a role that has it, if it belongs to their work |
| Machine 101 does not exist | It does not, or this person may not see it. The answer is the same on purpose | Ask **Who can do what?** |
| You only have access to some machines | It is something of the whole node | It takes a role over **Everything** |
| You may not use the network inside | The network has not been given | **User of networks and storage** over it |
| You may not put disks in the data folder | The same, with a location | The same, over that location |
| This cannot be done with a token | It is only done in the browser | Enter with the user |
| At least one enabled administrator of everything, with a password here, must remain | You were going to leave everybody out | Make another administrator before |
| This role is still given to group shop | A role that somebody has is not deleted | Take it from them first |
| The role doors gives nothing over a network | The role has nothing that counts there | Choose another role, or another **Over** |
| Something changed since you looked at what this does: look again | Another administrator saved something meanwhile | Press **Continue** again, and read it again |
| The file with the groups and roles (access.json) cannot be read, so they give nothing now. | The file is damaged. What each user has in **Access…** still counts | Bring it back from a copy, and restart |

## Try it

**1.** A company that repairs computers has to restart one machine for you, for one week. What do you give them?

<details><summary>Answer</summary>

A user for that person, not for the company, with a role of your own that has "See machines, containers and their backups" and "Start, stop and pause", over that machine. If they have to see what the screen says, also the console. After the week, disable it.

</details>

**2.** Marta says that she cannot see a new machine, web-2. It has the tag `shop`. What do you look at?

<details><summary>Answer</summary>

**Roles and groups**. If somebody else put the tag, there is a line that says that nobody has accepted it for web-2. If there is no such line, ask **Who can do what?** about marta and web-2.

</details>

**3.** You want Ana to give access to others for the database only. Can she?

<details><summary>Answer</summary>

No. Deciding what others may do is only for administrators of everything. She can ask you, and a group over a tag makes it one mark for you. What she can do alone is to take the tag away from her machine, and with it the access.

</details>

## To know more

- [How it is decided, and why like this](../ACCESS.md).
- [Projects](51-projects.md), so that a team makes its own machines.
- [Second factor and passkeys](53-second-factor-and-passkeys.md), and how to require it: a good role does not help if somebody steals the password.
- [Audit](54-audit.md), to read afterwards who did what.
