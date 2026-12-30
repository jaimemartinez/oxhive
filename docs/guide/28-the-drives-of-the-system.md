# A drive of the system has failed

[Español](es/28-the-drives-of-the-system.md)

At the end of this chapter you will know what a node on two drives does when one of them fails, change that drive without stopping the machines, and add the second one to a node that has only
one. You need a node [installed with the image](01-install.md), and it helps to know [the health of the drives](23-health-of-the-drives.md).

## Two drives with the same

The drives of the system are those where the node was installed. They have the node itself and, unless you added other [locations](21-locations.md), the disks of the machines. If you
chose two when you installed, they are a **mirror**: everything is written in both, and either of them is enough to go on and to start.

Each one also has its own part to start from, with its own line in the menu of the firmware, such as "Oxhive on A7F2". The last four characters are those of its serial number. The node keeps
both parts the same after each update, and looks at them every hour.

A mirror is for a drive that breaks. What is deleted by mistake is deleted on both, so you need [backups](30-backups.md) all the same.

## How you find out

There is an [alert](70-every-day.md) that says **The system is on only one drive**. It is critical and can reach you by mail. The machines go on running, and nothing is lost. But if the drive that is left
fails too, everything on it is lost. Do not leave it for next week.

In **Storage**, open the tab **Drives**. The part **Drives of the system** is at the top, for administrators.

![Drives of the system: only one drive is left. The one that is not there has its model, its serial number, its size, its place and since when](img/28-gone.png)

## Change it

You need another drive of the same size or larger. One of another maker that says the same size on its label serves, although it is a little smaller: the node leaves some free place for that. Its sectors have to be of
the same size as those of the other one, 512 or 4096 bytes. If they are not, the page says it.

**1. Find the one that failed.** Write down its serial number and its place. Never go by a name such as `sda`: it changes. Press **Blink** beside the **good** one, and its light goes on and off for half a minute. That is the
one that you must not touch.

**2. Take it out and put the new one in.** In a server that takes drives in and out while it is on, do it now, with the machines running. In any other computer, switch the node off first, in the menu of the node. It starts with
one drive by itself, and asks nothing. The first time it waits up to a minute for the other one.

**3. Press Replace…** beside the one that failed. If the new drive is not on the list, wait a few seconds and open it again.

![The new drive, with what it has on it, and the field for the last four characters of its serial number](img/28-replace.png)

If the new drive has something on it, the page says what, and asks for the last four characters of its serial number. Look at the label of the drive, not only at the screen: **everything on it is erased**. If you have a
second factor, it asks for it too.

**4. Wait.** The node looks at whether the drive keeps what it is given, divides it, copies everything to it, and makes it able to start.

![The new drive is being filled, with how much is done, how fast and how long is left](img/28-filling.png)

It goes slowly when the machines need the drives. They go on, but what they write waits more. **Go as fast as it can** ends sooner and almost stops what the machines write: use it when nobody needs them. You can
close the page. If the current goes, it goes on where it was.

**5. Look at the end.** It is safe when it says **Either drive can fail**, and not before. The alert ends by itself.

![Both drives are good, either of them can fail, and the new one has everything](img/28-safe.png)

> **Careful.** While the new drive is being filled, only the other one has everything. Do not take it out, although the new one already appears on the list.

## Change one that still works

If a drive is [wearing out](23-health-of-the-drives.md), or you want larger ones, do not take it out first. Connect the new one as a third drive, and press **Replace…** beside the old one. The old one is used until
the new one has everything, so in no moment there is only one. Then it is let go, and you can take it out.

With both drives changed for larger ones, the system goes on with the size of the first ones. The rest stays free.

## A node with one drive

It says **On one drive**, and it is no fault. You can put the second one on any day, with the machines running:

1. Connect a drive as large as the first one, or larger.
2. Press **Add a second drive…**, choose it, and accept that it is erased.
3. Wait for **Either drive can fail**.

## When one comes back

A drive that was let go because of a loose cable, and comes back, is brought up to date by itself. Only what changed is copied, and the newer half always wins. If it happens again, change the cable, and then the drive.

**The two drives of the system were used one without the other.** The node was started with only one, and then with only the other. Each one has things that the other does not, and nobody can join them. The node goes on with the one
that was used last, and does not touch the other. If you need something of the other one, take it out, start another computer with it alone, and copy it. When you no longer need it, press **Replace…** beside it, and it is
erased and filled again.

## What it does by itself

- Every month it compares both drives from end to end, little by little. That way a place that can no longer be read is found while the other drive still has it. **Compare both now** does it at once.
- If they are not the same it says so. Look first at the health of both. If one has errors, replace it. If both are good, **Make them the same…**. The node cannot know which of the two was right.
- It looks at whether each drive can start the node, and writes again what is not as it should be.

## What goes wrong

**It is too small**, or **its sectors are of 4096 bytes, and those of the other one of 512**. That drive does not serve here. Look for one like the other.

**It is in use.** It has a location of this node, or something else mounted. Take it out of there first.

**It is connected by USB, which lets go of a drive now and then.** For the mirror it has to be connected inside.

**That drive is not as it was shown: what is on it has changed.** Somebody wrote in it meanwhile. Open the window again, and look at what it has now.

**The node may not start from** one of them, or **The firmware of the server has no entry for it.** The node tries to correct it each time that it looks. If it goes on, the drive may be failing, or the firmware does not keep
its entries. Then choose the drive by hand in the menu of the firmware, if one day the other is missing.

**Something of the system can no longer be read.** While the new drive was filled, the old one had places that could not be read. All the rest is copied. Those places give an error when a machine reads them, instead
of a wrong datum. Look at your machines, and [restore](31-restore.md) the one that complains.

**A drive of the system does not take all that is written to it.** What it could not keep is only in the other drive. Nothing is lost yet: change it for another one, as above.

**It is not known how the drives of the system are.** The service that looks after them does not answer. `journalctl -u oxhive-mirror -n 50 --no-pager` says why.

## Try it

You can do it with a node in a virtual machine with two disks, and lose nothing.

**1.** Switch the node off, take out one of its two disks, and start it. What do you see in **Drives**, and what do the machines have?

<details><summary>Answer</summary>

It starts by itself, after waiting up to a minute. It says **Only one drive is left**, and which one is not there. The machines have everything.

</details>

**2.** Put the same disk back and start again. Do you have to do something?

<details><summary>Answer</summary>

No. It is brought up to date by itself, with what changed meanwhile.

</details>

**3.** A drive failed, and you have a spare one that was in another computer. The page asks for four characters. Why does it not let you simply accept?

<details><summary>Answer</summary>

Because it has something on it, and it is erased. The four characters are on the label of the drive. If you copy them from there, you know that you are looking at the right one.

</details>

## Every function

| Function | Where | What it is for, and its limits | Who may use it |
|---|---|---|---|
| **Drives of the system** | **Drives**, tab of **Storage** | How each one is, what is being done and how long is left | Administrator of everything |
| **Replace…** | Each drive | Puts a new one in its place. It erases the new one | The same, with the second factor. Not with a token |
| **Add a second drive…** | A node with one drive | Makes the mirror, with the machines running | The same |
| **Stop using…** | Each drive, with both good | Lets one go, to take it out. The node stays on one only | The same |
| **Compare both now** | Below the drives | Reads both from end to end. **Leave it for later** stops it, and it goes on another day | Administrator of everything |
| **Make them the same…** | When they were not | Writes again the places that differ | The same, with the second factor. Not with a token |
| **Go as fast as it can**, **Go slowly, for the machines** | While it copies or compares | How much of the drives it takes | Administrator of everything |
| **Blink** | Each drive | Its light goes on and off for half a minute | The same |

All of them but **Blink** are in the [audit log](54-audit.md).

## To know more

- [The mirror of the system](../ISO.md#the-mirror-of-the-system): how it is made, how it starts, and what was tried.
- Next: [Backups](30-backups.md).
