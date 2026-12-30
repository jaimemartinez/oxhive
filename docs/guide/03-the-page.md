# The page

[Español](es/03-the-page.md)

At the end of this chapter you will find anything in the page of Oxhive without looking for it, also with only the keyboard, and you will
know what its marks mean. You need to have it [installed](01-install.md). The pictures have a few machines, as yours will when you have
[made the first ones](02-first-machine.md).

## How it is laid out

![Above, search, tasks and you. At the left, the menu and the machines. In the middle, what is wrong, what is left and every machine](img/03-parts.svg)

The menu is always the same. It does not change with what you are looking at, so each thing is where it was yesterday. It has three
groups, separated by a little space:

- What machines use: **Storage**, **Networks** and **Images**.
- What protects them: **Backups**, **Availability** and **Alerts**.
- The place itself: **Nodes** and **Users**.

Above them is **Overview**, the first page. Below them are your machines. Pages that are looked at together share one entry, and are
tabs at the top: under **Nodes** you also find the capacity, the placement, the cluster, the services, the updates, the logs and the certificate.

You only see what your user may see. If this chapter names something that you do not have, it is not a fault: somebody with more
permission has it.

## The first page answers one question

Is everything all right?

![The first page: no problems found, two pieces of advice, each with its button, then what is left of the node and the machines](img/03-overview.png)

The title is the answer. It can say **1 problem**, or **2 things to look at**, or **No problems found**. It never says that everything is
fine, because nobody can know that: it says what it looked for and did not find. If it cannot ask the node, it says **Not known now**,
and what you see is how it was.

Under the title, each thing has one line with what happens, and a button. The button is the cure, or its first step. Those that are only
advice have **Not now**, which puts them away in this browser.

Then comes what is left: processor, memory and storage. Each figure is a link to the page that explains it. After that, every machine.

### The marks

The shape says it as well as the colour, and there is always a word or a number beside it.

| Mark | Means |
|---|---|
| Green disc | **Running** |
| Empty circle | **Stopped**. It is not a fault. Beside an advice it means the same: nothing is broken |
| Two bars | Paused |
| Red diamond | A problem: something does not work or is going to be lost |
| Amber triangle | Something to look at when you can |
| Dashed circle | Not known: the node does not answer |
| A ring that turns | On its way |

A number beside an entry of the menu is how many things need you there.

## The list of machines

Click the name of a column to sort by it, and again to turn it around. **Filter** looks in the name, the number, the tags, the state and the
address. The buttons above leave only some of them: **On** for those that are running or paused, **Off** for the stopped ones, **With problems** and others. Each machine is in one, and only one, of them.

Every action of a machine is in the button with three dots of its row, and also by clicking the row with the right button. A machine that is off has a
button to start it, without opening anything.

To act on several at once, tick them. A bar appears with **Start**, **Shut down**, **Force stop…** and **Tags…**. If only some of
them can do it, the button says how many.

What cannot be done now is not hidden. It is grey, and the reason is written above it.

### The list at the left

It has the same machines, to go from one to another. **Find a machine** filters it, and the button beside it chooses how they are
grouped: by node, by tag, by state, or not at all. On the first page it is folded, because the machines are already in the
middle. Click its title to unfold it, and Oxhive remembers what you chose.

## Search: one key for everything

Press `Ctrl` and `K`, on a Mac `Cmd` and `K`. Write a few letters.

![With "back web" written, the search leaves one action: back up the machine web now](img/03-search.png)

It finds machines, pages and actions. "web" gives the machine and what can be done with it now, so `Ctrl+K`, "back web", `Enter` makes a
backup without touching the mouse. It also knows other names: "smart" finds the health of the drives, and "datastore" finds **Storage**.

What you used last goes first among equals. What would lose something is apart, at the end, under **With loss**, and is never what
`Enter` does unless you went down to it.

## The tasks: what is happening, and who did it

What takes time does not stop you. You ask for it, it goes on by itself, and you can close the page. The button **Tasks**, above, tells it from any page. In the menu, **Tasks** says how many are going on, and nothing when there is none.

![The page of tasks. Above, a download and a machine that comes from another platform, with how far they are and what is left, and one that waits for its turn. Below, what ended](img/03-tasks.png)

- While something is going on, the button says what, and how far it is.
- If something fails, the button says it until you look.
- Inside, each line has what was done, who asked for it and when. If it failed, it has the reason, and **Try again** where that makes sense.
- Work that can be stopped has **Cancel**.

The page has them in two parts. **Going on now** says of each one what it is and about which machine, where it comes from or goes to, how much is done, how fast and
what is left. The time that is left is only told once the pace is known and steady: a figure that jumps helps nobody. What waits for its turn says what it waits for, and goes below. **Ended** is the rest.

Click one and it opens by itself, with an address that you can send to somebody: its reason if it failed and what to do, the machine that it is about or that it made,
who asked for it, when it began and how long it took. Whoever may not see a machine does not learn its name there.

**Show all**, in the button, opens that page, with the alerts of the same time among what was done. **Last night** leaves from 18:00 to 9:00, and **Last 24 hours** a whole day. Oxhive remembers the last 200 actions there. To know who did what months ago, there is the
[audit log](54-audit.md).

## The page of a machine

Click a machine. In the middle are its screen and how much it uses. At the right is everything it has, each part with its button: the hardware, the
disks, the snapshots, the backups.

The button above is what is usually done in its state: **Shut down** if it is on, **Start** if it is off. The others are in the three dots
beside it. When it is off, the place of the screen says why: who shut it down and when, or that it stopped by itself.

[The first machine](02-first-machine.md) uses this page step by step, and [Machines](10-machines.md) explains it whole.

## With several nodes

The page of one node can show others, if they allow it. Then the machines are grouped by node, and the pages that are about one node say which,
at the top, with the choice in the same place. Changing to another page keeps the node. [Several nodes](60-several-nodes.md) explains how to join them.

## On a phone

It is the same page. The menu is behind the button at the top left, and tables leave the columns that matter most. The screen of a
machine works with a finger, and has a keyboard of its own for the keys that a phone does not have.

## Your account

Click your name, above at the right, and then **My account**. There you change your password, turn on the second factor, add passkeys, create tokens for scripts, and see
your recent logins. If one of those is not yours, change the password: it ends all your other sessions.

## All the keys

| Keys | What they do |
|---|---|
| `Ctrl+K`, or `Cmd+K` | Search machines, pages and actions |
| `Alt+N` | New machine |
| `Alt+A` | All the tasks |
| Arrows, `Enter` | Move in the search and in the menus, and choose |
| `Home`, `End` | First and last of a menu |
| `Esc` | Close what is open: a dialog, a menu, the search, the tasks |
| `Tab` | Next field or button. The first one of the page is **Skip to the page**, which jumps over the menu |

Inside the screen of a machine the keys are for the machine, so these do nothing there. [The screen and the keyboard](14-screen-and-keyboard.md) says
how to get out of it.

## All the pages

| Entry | Tabs | For |
|---|---|---|
| **Overview** | Overview, Catalogue, Rules | Know if something is wrong, and every machine. [Ask for a machine](56-a-catalogue-of-machines.md) from a list, and [what is done by itself](73-rules.md), at an hour or when something happens |
| **Storage** | Storage, Drives | [Where disks are](21-locations.md) and the [health of the drives](23-health-of-the-drives.md) |
| **Networks** | Networks, Map | [Who reaches whom](40-network-ideas.md), and [what goes by each cable](46-map-of-the-networks.md) |
| **Images** | Installation discs, Container images, Disk images | Discs to install from, images of containers, and [disks of other platforms](16-import.md) |
| **Backups** | Backups, Other sites | [Copies](30-backups.md), restoring, and [another site](33-another-site.md) |
| **Availability** | | [What happens to a machine if its node is lost](62-high-availability.md) |
| **Alerts** | | What is wrong, and [who is told](70-every-day.md) |
| **Tasks** | | What Oxhive is doing and did |
| **Nodes** | Nodes, Capacity, Placement, Cluster, Services, Devices, How it should be, UPS, Updates, Logs, Certificate | [Each node](60-several-nodes.md), its [devices](26-devices.md), what is left, [which machines go together or apart](../BALANCE.md), [how its system should be](74-how-the-node-should-be.md), its [battery](70-every-day.md#when-the-current-goes-a-ups), its version and its messages |
| **Users** | Users, Roles and groups, Company account, Directory, Remote access, Audit | [People](50-people-and-roles.md), and what each one did |
| **My account** | | Your password, second factor, passkeys and tokens |

## When something is not right

| It says | What it means, and what to do |
|---|---|
| **Not known now**, and "This is how it was at …" | The browser does not reach the node. What you see is old. The page tries by itself; **Try now** does not wait |
| "The server is taking long to answer. What is shown may be a little old." | It answers, late. Look at its processor and its drives |
| "There is no node where you can create a machine now" | Your user may not create machines, or the nodes where it may do not answer |
| "No match" at the left, or "No machine matches" | A filter is still written. Empty it |
| **Off** beside **Alerts** | The service that watches is not running. Its page says how to turn it on |
| "There are no machines that you can use yet. An administrator can give you access to them." | You have a user and no permissions. Ask for them |
| The page asks you to log in again | The session ended, or the service was restarted. The machines are not touched by that |

## Try it

**1.** Without the mouse, open the health of the drives.

<details><summary>Answer</summary>

`Ctrl+K`, write "smart" or "drives", `Enter`.

</details>

**2.** You see a button in grey and do not know why. Where is the reason?

<details><summary>Answer</summary>

In a menu, written just above it. For a button outside a menu, leave the pointer on it, or go to it with `Tab`.

</details>

**3.** A machine was off this morning and nobody knows why. Where do you look first?

<details><summary>Answer</summary>

In its own page, in the place of the screen. It says who asked for it and when, or that it stopped by itself. If it was long ago, in the [audit log](54-audit.md).

</details>

## To know more

- [Machines](10-machines.md), the next part.
- [The web interface](../INTERFACE.md): why the page is as it is. For whoever wants to change it.
