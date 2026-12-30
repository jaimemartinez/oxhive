# A catalogue of machines

[Español](es/56-a-catalogue-of-machines.md)

At the end of this chapter somebody who knows nothing about cores or networks asks for a machine, gets it already prepared, and it does not stay for ever. You will know how to write what is offered, who says yes, and what happens on the last day. You need
a [template](11-templates-and-cloud-init.md), and to know what [a project](51-projects.md) is.

We did this chapter with the page of Oxhive and real machines with Ubuntu, with two people: ana, who is administrator, and luis. One thing was not waited for: the last day of a machine. We moved its date in its file, and the rest was done by Oxhive at its minute.

## The idea

In [Projects](51-projects.md), Luis makes his machines himself. For that he has to know what a disc, a disk and a network are. The people of sales do not know it, and do not have to. They need "a web server until the fair".

A **card** is that sentence. Ana writes once what is behind it: the template, the sizes, the network and the place of the disks. Whoever asks only chooses a name, one of the sizes and a last day, and says what it is for.

![Ana decides the template, the sizes, the network and the longest time. Luis chooses a name, a size and a last day, and gets a machine](img/56-card.svg)

The last day is the other half of the idea. A machine that nobody turns off goes on using memory for years. Here each one is born with an end:

![A machine can be used until its last day at 20:00, with an alert 7 days and 1 day before. Then it is off and not deleted, until it has more time](img/56-life.svg)

It is shut down, and **it is never deleted**. With another day it can be started again, as it was.

## A real case: machines for sales

### 1. What has to be there before

- **A template.** We prepared a machine with Ubuntu, web-base, shut it down, and turned it into a template. Without one, the page says: "There is no template yet. Prepare a machine, shut it down and turn it into one from its menu".
- **A project.** In **Users**, **Roles and groups**, **New project…**: the tag `sales`, 3 in **Machines and containers**, 4 GiB of memory and 20 GiB of disk. A card is always for a project, so its limits always count.
- **Somebody who may ask.** We gave Luis the role **Operator**, over **Machines and containers with a tag**, `sales`. Nothing more is needed: that role lets ask in that project, and also use the machine afterwards.

### 2. Write the card

1. Open **Overview**, and its tab **Catalogue**. Press **New card…**.
2. In **Name** and **What it is**, write what the person reads. Not "web-base v3", but "Web server" and "Ubuntu, ready to put a web on it".
3. Choose the **Template**, and write the sizes. **Another size** adds one, up to six. We made two: Small, and Medium.
4. In **For at most**, write the longest time in days. Look at **Time zone**: the end is at 20:00 of that zone.
5. Under **Projects that see it**, tick `sales`. Choose its network, where its disks go, and whether each request waits for somebody.
6. Press **Add it**.

![The card Web server, with its template, two sizes, 30 days at most, and the project sales, whose requests wait for somebody to approve them](img/56-new-card.png)

We made a second card, "Demo of a day", for at most 3 days, and in **Each request** we chose **Is made at once if it fits in the limits**. So there is something that nobody has to wait for.

### 3. Luis asks

This is all that Luis sees in **Catalogue**:

![The catalogue as luis sees it: two cards, Demo of a day and Web server, each one with its sizes and the button Ask for one](img/56-catalogue.png)

He presses **Ask for one…** in Web server:

![The request: a name, a size, the last day, what it is for and a public SSH key, with what it would cost in a month and what happens on the last day](img/56-ask.png)

- **Until** goes from tomorrow to the longest time of the card.
- **What it is for** is read by whoever decides. "A demo for the sales team" is answered faster than "test".
- **Public SSH key** is there only if the template [configures itself at the first start](11-templates-and-cloud-init.md). It is how Luis will enter.
- **The cost** is there if the node has [prices](70-every-day.md#capacity). Without them it says "Its cost is not known", and never zero.

After **Ask for it**, his request is in the list as **Waiting**, with who can approve it: "For admin or ana".

### 4. Ana decides

Ana has a line in **Overview**: "1 request waiting for you". In **Catalogue**, in the menu of that request, she presses **Approve…**:

![Approve demo-1: who asks and why, the size and the cost, the machines that they already have, and the last day, which can be an earlier one](img/56-approve.png)

She can give fewer days than he asked for. **Refuse…** asks for a reason, and Luis reads it beside his request.

**How to know that it went well.** The request says **Ready** and "Approved by ana". Luis has the machine in his list, with the tag `sales`. It is off: he starts it when he needs it.

## The last day

The page of the machine says it from the beginning, under **Scheduled**: "It is kept until Monday 25 January 2027 at 20:00. Then it is shut down, and not deleted". There is an alert seven days before and another one the day before. With less than a week, the first one comes as soon as the machine is made. They go to [whoever receives the alerts](70-every-day.md#first-that-somebody-is-told), and not to Luis: he sees it in his page.

This is what we saw when the hour came for today-1, which was running:

| When | What happened |
|---|---|
| 20:00 | Its system was asked to shut down. Five seconds later it was off |
| After that | Its page: "Its time ended on Friday 25 December 2026 at 20:00, so it does not start until it has more. It is not deleted" |
| Luis presses **Start** | "The time of this machine has ended. Ask to keep it longer, and then it can be started" |

![The requests of luis with their states, and below the machines with a last day. The time of today-1 has ended, and each one has Keep it longer](img/56-ended.png)

Luis pressed **Keep it longer…**, chose another day and wrote "The demo was put off". That card needs nobody, so it counted at once, and he could start the machine. With a card that waits for somebody, this waits too. It can be asked for before the end, which is better.

> **Good to know.** If its system does not shut down in ten minutes, the machine is left on, and an alert says it. Its power is not cut: it could be writing something.

## Who may do what

| | Who |
|---|---|
| Write, change and remove cards | An administrator of everything |
| Ask, and ask to keep one longer | Whoever has "Ask for machines of the catalogue in a project, and to keep them longer" over the tag. **Operator** has it. To keep one longer they must also be allowed to start and stop it |
| Approve and refuse | Whoever has "Approve or refuse what others ask for in a project" over the tag. **Administrator** has it |

- **Nobody approves their own.** Whatever they may do.
- Whoever could create that machine by themselves in the project does not wait for anybody.
- It is done in the page of that node by one of its users. A token cannot ask nor approve.

So the head of sales can decide about the machines of sales without being administrator of anything else. [Make a role](50-people-and-roles.md) with only that permission and "See machines, containers and their backups", over the tag `sales`.

## Every setting

Of a card:

| | What it is | Good to know |
|---|---|---|
| **Name**, **What it is** | What people read | Up to 60 and 200 characters |
| **Template** | What is copied | The machine is a linked copy: it is made in a moment, and [the template has to stay](11-templates-and-cloud-init.md) |
| **Sizes** | From 1 to 6: a name, cores and memory | The disks are those of the template |
| **For at most** | Days, counted from the day on which it is asked for | Up to 3660 |
| **Time zone** | Where 20:00 is looked at | By name, such as `Europe/Madrid` |
| **Network** | For each project | **Without a network** also exists. The machine has one network card, with every [protection](43-firewall.md) |
| **Disks in** | For each project, [where they go](21-locations.md) | |
| **Each request** | Waits for somebody, or is made at once | |

Of a request, what its state means:

| It says | Because |
|---|---|
| **Waiting** | Somebody has to decide. It takes no room in the project yet. Whoever asked can still press **Take it back** |
| **Being made**, **Ready** | Somebody said yes, or nobody had to |
| **It has more time** | The same, for one that was already there |
| **Refused** | With the reason |
| **Lapsed** | Nobody decided in 7 days, or the card changed, or whoever asked may not ask there any more. Ask again |
| **Not made** | With the reason. It is not tried again by itself |

## When something is not right

| It says | What it means, and what to do |
|---|---|
| "This does not fit in the project sales: it would have 4 machines and containers, and its limit is 3" | There is no room. If Luis reads it, his request was not noted: he asks again when there is. If Ana reads it when she approves, the request goes on waiting. Delete a machine, or give the project more, and approve it again |
| "The card of the catalogue was changed or taken away after it was asked for. It has to be asked for again" | Nobody gets something different from what they saw. Tell Luis to ask again |
| "The card “Web server” gives nothing now: its template was changed" | Ana changed the settings of the template, or its disks. Its name, its note and its tags do not count. She has to look at the card and save it again: **Change…**, **Save** |
| "That template has a fixed network address, and every machine made from it would have the same" | The card is not saved. Prepare the template so that it [asks for its address](11-templates-and-cloud-init.md) |
| "Nobody can approve it: tell an administrator" | The only one who could decide is the one who asked, or nobody has that permission |
| "You already have 20 requests waiting" | Wait for an answer, or take one back |
| The card of a machine was removed | The machine stays, with its last day. It can be kept up to 90 days more, and somebody has to approve it |
| Luis does not see the card | The card is not for a project of his, or he does not have the permission over that tag |
| The machine did not end on its day | An administrator of everything looks at it in **Rules**: somebody may have paused its end. Or it is [protected](62-high-availability.md): then its end is said, and not done |

> **Careful.** What changes *inside* the disks of a template is not noticed. If you update the system of web-base, the next machines have it, and the card goes on without telling you.

## What it does not do

- It does not delete what has ended. Once a month an alert says that the machine is still there, and what its disks cost if there was a price. You delete it.
- It does not write to each person. Luis finds the answer in the page.
- The last day does not go with a machine to [another node](61-moving-machines.md). It is said before moving it, and there it goes on without an end.
- A card gives one machine. There are none that give a container, or several machines.

## Try it

**1.** You want sales to have one demo machine each day without asking you, and never more than three at once. What do you make?

<details><summary>Answer</summary>

A card with **Is made at once if it fits in the limits**, for at most 1 day, and a project with 3 machines as its limit. The limit is your decision, made once. The fourth request says that it does not fit.

But the machines that ended are off, and not deleted, so they still count. Somebody who may delete them has to do it, or on the fourth day there is no room. **Operator** cannot delete.

</details>

**2.** Luis leaves the company on Friday, and you delete his user. What happens to demo-1, which had until January?

<details><summary>Answer</summary>

It goes on, and it ends on its day. The end is of the project, and not of Luis. His requests that were waiting lapse: nobody is there to use them. Give the machine to somebody else with a role over it, or delete it.

</details>

**3.** A request says **Ready**, and Luis tells you that the machine does not work. What do you look at first?

<details><summary>Answer</summary>

Whether it is on. It is made, and not started. Then, how he enters: if he did not write his public SSH key, he only has the screen of the machine.

</details>

## To know more

- [Asking for machines](../SELF-SERVICE.md): what is noted, and when.
- [Rules](73-rules.md): the end of a machine is one, and there an administrator of everything sees all of them.
- [Advice and costs](../ADVICE.md): the prices, and how the cost is counted.
- The next part is about [several nodes](60-several-nodes.md). With only one, go to [Every day](70-every-day.md).
