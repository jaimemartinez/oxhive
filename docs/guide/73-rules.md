# Rules

[Español](es/73-rules.md)

At the end of this chapter machines will be on when they are used and off when they are not, and somebody will be told of what matters to them, without anybody being at the keyboard. You will know what a rule never does, so that you can sleep. You need
some machines, and for the messages, [a destination of the alerts](70-every-day.md#first-that-somebody-is-told).

We did this chapter with the page of Oxhive, real machines with Ubuntu, and a small program that received the messages. A [trial](../../packaging/trial/reactions.py) does more of the second part: a backup that fails, a machine that stops by itself, and the power of the node cut in the middle.

## The idea

A **rule** is a sentence: *these machines are on from Monday to Friday, from 8 to 20*. Or: *when a machine of sales is shut down, tell team*. There are two kinds, and the difference is what sets them off:

![A rule acts at an hour or when something happens. Each time it is looked at whether whoever made it may still do it. The second kind can also take snapshots and send messages](img/73-two.svg)

Look at the middle of the drawing. A rule works **with the permission of whoever made it, and only while they have it**. Each time, machine by machine. If Ana leaves the company and her user is disabled, her rules do nothing, and the page says so. If she only loses a role, they leave alone the machines that she may not use any more. That surprises people who come from scripts, which go on for years with the password of somebody who left.

## At an hour: machines of the office

The machines of sales are used from 8 to 20. At night they only take memory.

1. In **Overview**, open the tab **Rules**, and press **At an hour…**.
2. In **Name**, write what you will recognise: `Office hours`.
3. In **What**, leave **On between two hours**. Tick the days, and write **On at** and **Off at**.
4. In **Machines**, choose **Those with a tag or of a project**, and `sales`. A machine that gets the tag tomorrow is then in the rule without anybody touching it.
5. Read the grey box, and press **Make the rule**.

![The rule Office hours: from Monday to Friday, on at 08:00 and off at 20:00, for the tag sales, with its next dates and the two machines that it touches](img/73-hours.png)

The grey box is the reason to do it here and not in a script. It has the **next ten dates**, in words, and the machines that it touches now. If you ticked the wrong day, you see it there and not on Monday.

### When a person does something in between

A rule acts at its hours, and does not watch in between:

![On Tuesday the rule shuts the machine down at 20, Luis starts it at 21, and it stays on until the rule acts again on Wednesday at 20](img/73-day.svg)

So nobody fights with a rule. Whoever needs the machine one night starts it, and that is all.

If you know it before, leave it out: in the menu of the rule, **Leave out** has the next date written on it. **Do it after all** takes that back.

### Two rules that say opposite things

Luis made another rule, "Always on at night", which starts demo-1 at 20:00. At that minute the first one shuts it down. The box told him before he made it:

```text
The rule Office hours says something else on Monday 28 December 2026 at 20:00. Then neither of them does anything.
```

Neither wins, on purpose. The machine stays as it is, and both rules say it in **Last time**.

### A system that does not shut down

The rule asks the system, as the button **Shut down** does. Some do not listen: they wait for somebody to save a document. In **If a system does not shut down** you choose:

- **Leave it running after 10 minutes and tell me.** This is the one that is there.
- **Cut its power**, after the minutes that you say, from 1 to 120.

We tried both with two machines that had no system, so nothing in them could listen. After ten minutes the first one was still on, with "The guest did not shut down within 10 minutes, so it was left running". The other one was off: "so its power was cut, as its rule says".

> **Careful.** Cutting the power is like pulling the plug: what the system had not written yet is lost. Choose it for machines whose data is somewhere else, and never for a database.

## When something happens: tell somebody

Now the second kind. Ana wants to know when a machine of sales is off.

1. In **Rules**, press **When something happens…**.
2. In **When**, choose **One of its machines is shut down**.
3. In **Of which machines**, choose **Those with a tag or of a project**, and `sales`.
4. In **Do this**, choose **Send a message**, and in **Who is told**, the destination: here, `team`.
5. Read the box. It says the rule in words, the machines that it waits for, and how many times it would have acted with the last 200 tasks. If it says 60, you do not want that rule.
6. Press **Make the rule**.

![The rule: when a machine with the tag sales is shut down, tell team. It waits for two machines now, and would not have acted with the last 200 tasks](img/73-event.png)

**How to know that it went well.** In its menu, **Try it…** sends a message that says that it is a test, and does nothing to any machine. Then we waited. When today-1 was shut down by its last day, 30 seconds later the program received:

```text
Tell us of what is off: today-1 (101) is shut down
Saturday 26 December 2026 at 02:00: today-1 (101) is shut down.
```

And in **Rules** the same rule said "team was told" in **Last time**. Its menu has **The last times**, with the last ten.

> **Good to know.** We also shut down demo-1 by hand, and no message came. Its system took more than a minute, so the task ended with "The guest did not shut down within 60 s", and it was off a little later. For the rule, that is **One of its machines does not shut down**, which is another event. If you want to know of both, make both rules.

### What it can do

| **Do this** | What to know |
|---|---|
| **Send a message** | To a destination of the alerts. An address cannot be written in a rule: anybody could then make the node connect to what is inside your network |
| **Start**, **Shut down** or **Restart a machine** | The one that it happened to, or another one: when web-1 stops without being asked to, start web-2. The power is never cut |
| **Take a snapshot of a machine** | Up to five of each rule. Then the rule pauses itself, because it deletes none. We made one that takes it each time that demo-1 starts, and it was there one second later |

If Luis makes a rule of his own, he finds nobody to tell: "An administrator has to add somebody in Alerts, and let everybody use it". Below the rules, in **Who may be told by a rule**, tick the destinations that the others may use.

The message does not say why something failed unless you tick **Say also why**. The reason can name folders and servers, and the message may leave the company.

### Why it does not go mad

A rule that starts what another one stops could go on for ever. It does not:

- What a rule of this kind does never sets off another rule.
- Each rule acts at most 3 times in an hour with the same machine, and 20 in all. Then it says **Paused itself**, there is an alert, and it goes on only when a person presses **Go on with it**.
- After 10 minutes no machine is touched. It is not wanted any more. A message still goes, with the hour of what happened.
- If a person used the power of that machine after what happened, that stays.
- Somebody who fails to sign in, or a change in users or networks, can only send a message. Anybody can fail to sign in, so that must never touch a machine.

## The page

![The tab Rules, with six rules: what each one does, on which machines, when it acts next, what it did the last time and with whose permission](img/73-rules.png)

**With the permission of** says whose rule it is. Those that say **Nobody** are the ends of the machines of [the catalogue](56-a-catalogue-of-machines.md): they belong to their project, and only an administrator of everything sees them here. Of the rest, each person sees their own, and those over machines that they may use. On the page of a machine, **Scheduled** has its next hours.

## Every setting

| At an hour | What it is |
|---|---|
| **On between two hours** | Starts at one, shuts down at the other, with at least 15 minutes on and 15 off. If **Off at** is earlier than **On at**, it is of the next day. If the node comes back from a power cut in between, what should be on is started |
| **Every so often** | One thing, some days of the week, at an hour: such as **Restart** on Sunday at 04:00. A machine that is off is not started by a restart, and one that does not listen stays on |
| **Once** | One day, one hour |
| **Machines** | **The ones I choose**, or **Those with a tag or of a project** |
| **Time zone** | By name, such as `Europe/Madrid`. If your browser is in another one, the page shows both hours |
| **If a system does not shut down** | Leave it, or cut its power |

| When something happens | What it is |
|---|---|
| **When** | What it waits for: see the table below |
| **Of which machines** | **Any that I may see**, **The ones I choose**, or **Those with a tag or of a project** |
| **Do this** | A message, or something done to a machine |
| **Who is told** | One of the destinations of the alerts |
| **Which machine** | **The one that it happened to**, or another one |
| **Say also why** | Puts the reason in the message, when something fails or an alert begins |

| What it can wait for | Good to know |
|---|---|
| A machine starts, is shut down, is restarted, created, deleted, copied, moved, restored, imported or exported. A backup or a snapshot of it is made. Each one, when it goes well or when it fails | The box counts how many of the last 200 tasks would have set it off, except for machines that are created, restored or imported |
| A machine stops without being asked to, has no good recent backup, or has a backup that looks like an attack. A drive runs out of space, fails or wears out. A module keeps failing, the node is almost without memory, there is no data to watch it, the audit log cannot be written. Each one, when it begins or when it ends | They come from the alerts, which wait before believing it. Without their service they cannot be chosen. What is of the whole node is only for whoever sees all of it |
| The system stops a machine for its memory | Only when it begins |
| Somebody fails to sign in. Users, roles, projects or tokens change. The networks change | Only for an administrator of everything, and only to send a message |

| In the menu of a rule | What it does |
|---|---|
| **Change…** | Whoever changes it becomes its owner: from then on it works with their permission |
| **Leave out**, **Do it after all** | Only the next time |
| **The last times** | For those that wait for something: the last ten |
| **Try it…** | For those that send a message |
| **Pause**, **Go on with it** | What passed meanwhile is not done |
| **Dismiss the notice** | When something was not done, and you have seen it |
| **Delete…** | The machines stay as they are |

To make a rule you have to be in the page of that node, and be allowed to start and stop some machine. Those that you choose one by one have to be yours to start and stop, or to take snapshots of. For a message, it is enough that you see them. With a tag, the rule only reaches those that you may use. A token cannot make rules: the rule would go on after somebody took the token away. A node has up to 200 rules, without counting the ends of machines.

## When something is not right

| What you see | What it is, and what to do |
|---|---|
| "It touches no machine now" | No machine has that tag, or you may not use the power of those that have it |
| "Another rule says something else on …" | It is a rule that you may not see. Ask an administrator, or choose another minute |
| The last time says "nothing to do; 1 left as it was" | The machine was already as it should, or something that counts more touched it: a person, a newer rule, or its last day |
| "its time has ended" | It is a machine of the catalogue: ask to [keep it longer](56-a-catalogue-of-machines.md#the-last-day) |
| "whoever made the rule may not start or stop it any more" | They lost the role. Somebody who may opens **Change…** and saves it. Now it is theirs |
| "The user ana, with whose permission it works, may not start or stop any machine now" | The same, in a rule at an hour for a tag. There is an alert too. Do the same |
| A rule for a tag says "0 machines now", and there are machines with that tag | Its owner may still use other machines, but not those. There is an alert once its hour has passed, if the rule reached some of them before. Do the same |
| It was missed | The node was off at that hour. A start or a stop that is more than ten minutes late is only told. Of a rule with two hours, what counts now is done |
| **Paused itself** | It acted too many times. Look at **The last times** before you let it go on |
| It never sees a machine | It is [protected](62-high-availability.md): the cluster decides whether it is on. Or it is a container: rules do not touch them |

**The clocks change.** What the clock jumps over in spring is done at the jump. What happens twice in autumn is done the first time. The list of dates says it.

**The machine moves.** Its hours [go with it](61-moving-machines.md), if whoever made the rule has an account of the company that the other node knows. If not, that is said before moving it. The rules that wait for something stay in their node.

## Try it

**1.** You have a rule that shuts down the machines of sales at 20:00. On Thursday they work until midnight. What do you do?

<details><summary>Answer</summary>

In the menu of the rule, on Thursday, **Leave out** with the date of that night. On Friday it works as always. If only one of them is needed, it is enough to start it again after 20:00.

</details>

**2.** Make a rule that tells you when a backup fails, of any machine. Which event is it, and how do you try it without breaking a backup?

<details><summary>Answer</summary>

**A backup of one of its machines fails**, with **Any that I may see**. Tick **Say also why** if the messages stay in the company. **Try it…** sends a test. The box with the last 200 tasks also says whether it would have acted.

</details>

**3.** A colleague made all the rules, and changes to another department. Tomorrow they lose their role. What happens tonight, and tomorrow night?

<details><summary>Answer</summary>

Tonight, everything as always. Tomorrow night, nothing. Of the rules over machines chosen one by one there is an alert, once their hour has passed. Of those at an hour for a tag there is one at once if your colleague may not start or stop any machine now. If they still may with others, there is one when its hour has passed, if the rule had reached some machine before. Those that wait for something to happen say nothing about the machines that they no longer see. If the user is disabled or deleted, there is an alert for every rule. So do not wait for the alerts. Before that day, open each one with **Change…** and save it: from then on it is yours. **With the permission of** says which ones are left.

</details>

## To know more

- [Scheduled actions](../SCHEDULE.md) and [Reactions](../REACTIONS.md): every limit, and what happens if the node fails in the middle.
- [Automation](72-automation.md), for what a rule cannot do: several steps, or conditions.
- Next: [How the node should be](74-how-the-node-should-be.md).
