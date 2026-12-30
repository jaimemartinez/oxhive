# Another site

[Español](es/33-another-site.md)

At the end of this chapter a machine of the shop will be able to go on in the office, with a few minutes of work lost at most, and you will have rehearsed it. You need two servers with Oxhive, and the
[second copy](32-far-copies.md#in-another-oxhive-server) of one of them in the other. Keep at hand its recovery key.

## A backup is not enough when there is no time

With a backup of last night, the shop loses a day of orders. And after a fire somebody has to restore while the shop waits. Copying a machine to another site all the time answers both: every few minutes a **point** travels, which is
all its disks at one instant, and the other server already has what it needs to start it.

![The shop sends points of the machine, and each one takes some time to arrive. If the shop is lost, the office goes on from the last one that arrived whole, and what came after it is lost](img/33-points.svg)

Look at the end of the line. It is **not a mirror**. What was done since the last whole point is lost. If your business cannot lose one order, the program that takes the orders has to send them to two places itself.

It does not take the place of the backups either. Only the last 12 points of each machine stay: if somebody deletes a file, or a program encrypts them all, in an hour the points have the damage too. That is what [backups](30-backups.md) are for.

## The three ways of using it

![Rehearse and Move here lose nothing. Take over is for when the shop is gone: the machine starts from its copy, and the last minutes are lost](img/33-three-ways.svg)

- **Rehearse…**, to know that it works. Every month.
- **Move here…**, for what is known beforehand: works in the building, a power cut that was announced, a new server.
- **Take over…**, for the day when the shop is gone.

There is one danger, and it is not losing data. It is having **the same machine running in both places**: the same addresses, and some orders in one and some in the other, that nobody can put together again. Much of what
follows, and of what the page refuses, is there to prevent it.

## 1. In the shop: copy the machine all the time

1. On the page of the machine, in its backups, where it says **Not copied to the other site all the time**, press **Copy it…**.
2. **At most behind**: how many minutes of work you can lose. From 2 minutes to a week, and it proposes 15. A smaller number makes more traffic.
3. **The other site can ask for it**: mark it if the office may **move** the machine. Without it, the office can only take it over.
4. **Save**.

The page of the machine now says how far behind the copy is. In **Backups**, **The other site** says it for all of them: **1 machine, all less than a minute behind**. If one is further behind than its limit, the page and an alert say so.

The first point has the whole machine, so it takes as long as a [first copy far away](32-far-copies.md#a-slow-line). The next ones only have what changed. In our trial the machine writes an order every five seconds, and each point was 2 MiB and took 1 second, with both servers in the same computer.
With a line, look at what the machine writes in the time that you chose, and at what your line sends in the same time. If the first is more, the copy will never be in time.

## 2. In the office: open the copies

Do this on the first day. On the day of the fire, the paper with the key may be in the shop.

1. In **Backups**, in **From other servers**, press **Machines**. It opens **Machines of other sites**.
2. Beside `shop-site`, press **Open…**. Write the recovery key of the second copy, and **Open**.

Below are its machines, each with how old its last copy is. If a machine was deleted there and another one took its number, only the new one is in the list. The others are under **Show older**. From now on the office can read everything that is in them: give the key only to an office that you trust.

And from now on the shop **asks the office before starting** one of those machines. It is part of not having two.

## 3. In the office: make a plan

A plan is written on a quiet day, for a day that will not be.

1. Press **New plan…** and give it a **Name**, such as `the-shop`.
2. In **Machines**, choose the step of each one. Those of **Step 1** start together, and **Step 2** begins when they are up. First what the others need: names, users, databases. Then the programs that use them.
3. In **Networks**, say which network of the office is each one of the shop. Empty is without network. A machine with a network that the plan does not have does not start.
4. If you want, say how each one is called here, in **Name here** and **Number here**. Empty, it keeps those that it has, or gets others if a machine of the office has them.
5. **After each step wait**: 20 seconds, unless you say something else. With **Wait also until the guests answer**, each step waits for its systems, up to 5 minutes. They need the [guest agent](10-machines.md).
6. **Save**.

Think of the addresses now too. If the machine has a fixed address of the shop, in the network of the office nobody will find it. Either both sites have the same network, or the machine takes its address from each one, or somebody has to change a name in the DNS. Write down which.

## 4. In the office: rehearse it

Until then the plan says **Never rehearsed: nobody knows whether it works**.

1. Press **Rehearse…** and **Rehearse**.
2. Its machines start in the office from their last copies, **without any network**, and are deleted at the end.

Ours took 21 seconds, 20 of them the wait of the step. Meanwhile the shop went on taking orders. The plan then says **Rehearsed on … : everything was up in …**, and **What was done** has the detail of each machine.

![The page of the other site, with a plan that was rehearsed, its three buttons, and how old the last copy of each machine is](img/33-plan.png)

A rehearsal says that the machines start, and how long it takes. It does not say that people can reach them, because they have no network. For that, move them one day for real.

## 5. Move it, without losing anything

We did it with the machine that takes orders.

1. In the office, on the plan, press **Move here…** and **Move them here**.
2. The page says **Shutting down there**. The shop shuts the machine down, sends its last changes, and hands it over.
3. Only then does the office start it: **Running**.

If a guest does not shut down in 3 minutes, or something else fails, all of them go on in the shop.

These are the orders of the machine, read in the office. The plan ended after 35 seconds. The orders stopped for longer, 2 minutes and 22 seconds, because the machine has to shut down in one place and start its system in the other, on a computer that was very busy that day:

```text
order 287 at 16:49:33
order 288 at 16:49:38
order 289 at 16:52:00
order 290 at 16:52:05
```

None is missing. In the shop the machine is still in the list, off. If somebody presses **Start** there:

```text
The machine was handed over to the other site, and it may be running there. To have it here again, give it back from there
```

## 6. Take over, when the shop is gone

We killed the server of the shop and its machine at once, as a fire would. The last order that the shop took was this one:

```text
order 344 at 17:00:35
```

1. In the office, on the plan, press **Take over…**. It says how old the oldest copy is. That is what will be missing.
   You decide with that age, and it comes from the clocks of the two servers. Both have to be right: `timedatectl` says `System clock synchronized: yes`.
   ![The dialog to take over, with how old the copies are, and the box that says that the other server is off, without a mark](img/33-take-over.png)

2. The first time, press **Take them over** without marking the box. If the shop is still there, it cuts the network of its machines and says so, and the office starts them. If nobody answers in a minute, nothing starts:

   ```text
   The other site has not confirmed that it let 1 of the machines go. If you know that its server is off, say so and take them again
   ```

3. Now find out. Call the shop, or somebody who is near it. That the office does not reach it does not mean that it is off: perhaps only the line is cut, and the shop goes on taking orders.
4. If you know that it is off, **Take over…** again, with a mark in **I know that the server of shop-site is off, or that those machines are not running there**.

> **Careful.** This box is the one point where a mistake gives two machines. Do not mark it because you suppose so.

The second time the plan took 21 seconds. This is what the machine had when it was up again:

```text
order 341 at 17:00:20
order 342 at 17:03:08
```

Three orders are missing, those of the last 15 seconds in the shop. Now there is another order 342, which is not the one that a customer has on their ticket. So when you take over, write down the hour of the copy and look for what came after it: tickets, mail, the bank.

When the server of the shop came back, it did not start its machine. It asks the office before it starts a machine that can be in both, and it said:

```text
The other site took this machine over, and it may be running there. To have it here again, give it back from there
```

So nobody has to run to the shop to turn it off.

## 7. Go back

First decide which of the two machines is the good one, because only one goes on.

**Without what was done in the office.** For a move that you regret at once, or a takeover by mistake. What the office did is lost.

1. In the office, shut its machine down and delete it.
2. In **Other sites**, on that machine, **Give it back…**. While the machine is still in the office, this is refused.
3. The shop can start it again, as it was there. If it was running when it was taken, it starts by itself.

**With what was done in the office.** This is the usual one after a fire, and it is the same work in the opposite direction:

1. In the shop, let the office leave copies there, as in step 1 with the two sites exchanged. In the office, copy the machine to it all the time.
2. In the shop, open those copies, make a plan and rehearse it. The first copy is a whole one. Ours, of 1.8 GB, took 97 seconds between two servers of the same computer. Over a real line, count hours.
3. When people have finished for the day, press **Move here…** in the shop.

Our plan took 33 seconds, and no order was missing. The last one in the office and the first one in the shop:

```text
order 370 at 17:05:31
order 371 at 17:07:59
```

The two and a half minutes between them are its system shutting down and starting, on a computer that was busy with other work.

The old machine is still in the shop, switched off, with the number 100. So the one that came home got another number and another name, `shop-restored101`. You can choose both before, in **Name here** and **Number here** of the plan. They have to be free: if you want its old name, rename the old machine first, for example `shop-old`. A machine that already has a name like `shop-restored101` gets `shop` proposed if nobody has it here.

Look at the one that came home well, and only then delete the old one. Look also at whether the [automatic backups](30-backups.md) take the new one.

The copy in the other direction stops by itself: the office handed the machine over, so it sends nothing more of it. Put everything back as it was before the fire:

1. In the office, delete its machine, once the one of the shop is good.
2. In the shop, in **Other sites**, delete the plan that brought it home.
3. In the shop, turn on the copy of the machine that came home, as in step 1.
4. In the office, delete the old plan, which is for the machine from before, and make a new one. Rehearse it: until then the shop has no way out again.

## What goes wrong

**The copy of machine … in the other site is late**, among the alerts. The line is slower than what the machine writes, or it is cut. **Change…** shows the last attempt and how much it sent. Give it more minutes, or a faster line.

**The other site does not answer. If it is gone, take the machines over instead.** You pressed **Move here…** and the shop is not there.

**On its server nobody allowed the other site to ask for this machine.** Mark **The other site can ask for it** in the shop.

**Its guest did not shut down in 3 minutes.** The machine goes on in the shop. A window may be waiting for somebody, or the system does not hear the button. The [guest agent](10-machines.md) helps.

**The plan calls it … here, and machine … has that name.** Nothing was touched. **Change…** the plan, or rename the machine that has the name. The same is said of a number. Taking over does not stop for this: the machine gets a free name, and **What was done** says which.

**It was deleted there**, **Its server does not have it** or **It is not copied from there any more**. The shop cannot hand that machine over, and the plan says which one within a minute. Take it out of the plan, or take it over from its last copy if you want it back. If it is there but is not copied, copy it again as in step 1.

**The plan does not say which network is … here.** The machine has a new network card since the plan was made. **Change…** the plan. A rehearsal every month finds these things.

**The other site has not confirmed that it let … of the machines go.** The shop did not answer in a minute, and nothing was started. Go and look at whether it is off, or call somebody who can. Only then mark the box.

**This machine can also be started in the other site, which cannot be asked now.** You are in the shop and it cannot reach the office. If you know that the machine is not running there, **Start without asking…**.

**The plan … was cut when this server stopped.** The office itself was restarted in the middle. It goes on by itself, unless more than an hour went by or it stopped four times. Then the page names what is off in both sites, with **Go on with it…** and **Give it back…**.

**High availability protects this machine, and its other nodes do not know about the other site: take that protection away first.** A machine cannot have both yet.

**The copies of … are encrypted: give their recovery key first.** Somebody closed them. **Open…** again.

## Try it

**1.** The copy of the machine is set to 15 minutes. At 11:00 the shop is lost. At 11:20 you take the machine over. How much is lost?

<details><summary>Answer</summary>

What was done since the last point that arrived whole: 15 minutes at most if it was in time, so since 10:45. The 20 minutes until you pressed the button lose nothing more, because the shop was no longer taking orders. They are time without service.

</details>

**2.** The office does not reach the shop. Can you mark that its server is off and take over?

<details><summary>Answer</summary>

Not yet. That the line is cut looks the same from the office. If the shop is working, its customers are there making orders, and there would be two machines. Call. If nobody can say, ask somebody to go and switch the server off, and then take over.

</details>

**3.** Rehearse a plan. Then look in the shop and in the office for what it left.

<details><summary>Answer</summary>

Nothing. In the shop the machine did not notice. In the office, the machines of the rehearsal are deleted at the end, and what stays is a line in **What was done**, with how long each one took.

</details>

## Every function

| Function | Where | What it is for, and its limits | Who may use it |
|---|---|---|---|
| **Copy it…**, **Change…** | Page of the machine, in its backups | Send its points all the time. Not with high availability. If the machine moves to another node, set it there again | Administrator of the machine |
| **Stop copying it…** | In **Change…** | What is there stays, and gets older | The same |
| **The other site** | **Backups** | How far behind they are | Whoever sees the machines |
| **Start without asking…** | Page of the machine, stopped | When the other site cannot be asked. Only if you know that it is not running there | Administrator of the machine |
| **Start here anyway…** | Page of the machine, when it is in the other site | The same, and the same danger | The same |
| **Open…** | **Backups**, **From other servers**, **Machines** | Give the key, so that its machines can start here | Administrator of everything, in the browser |
| **Close…** | The same | Forget the key. The copies stay | The same |
| **New plan…**, and **Change…**, **Delete…** in its menu | The same | Which machines, in what order, with which networks, and how they are called here | The same |
| **Rehearse…** | On the plan | Start them without network, measure, delete them. They need memory here meanwhile | The same |
| **Move here…** | On the plan | Without losing anything. The shop has to answer | The same |
| **Take over…** | On the plan | From the last copies | The same |
| **Cancel** | While a plan runs | The machines that were asked for go on there | The same |
| **Go on with it…** | When a plan was cut | Finish it | The same |
| **Give it back…** | On a machine that was taken and is not here | The other site can start it again | The same |
| **What was done** | Below | The last ten runs, machine by machine | The same |

The fields:

| Field | |
|---|---|
| **At most behind** | Minutes, from 2 to 10 080, which is a week. 15 by default |
| **The other site can ask for it** | Lets it be moved. Off by default |
| **Recovery key or passphrase** | That of the second copy of the other server |
| **Name** | Of the plan. Letters, digits, dots, hyphens and underscores, up to 40 |
| **Machines** | **Not in this plan**, or from **Step 1** to **Step 8** |
| **Name here** | Letters, digits, dots, hyphens and underscores, up to 63. Empty keeps the one that it has, if it is free |
| **Number here** | From 100 to 999999. Empty keeps the one that it has, if it is free |
| **Networks** | For each one of there, one of here, or without network |
| **After each step wait** | Seconds, up to an hour. 20 by default |
| **Wait also until the guests answer** | Up to 5 minutes. Off by default |
| **I know that the server of … is off, or that those machines are not running there** | Only when taking over |

## To know more

- [Going on in another site](../PROTECTION.md#going-on-in-another-site): what each server writes before doing anything, so that a cut in the middle does not leave two.
- [High availability](62-high-availability.md): the same idea between nodes of one place, without waiting for anybody.
- Next: [After an attack](34-after-an-attack.md).
