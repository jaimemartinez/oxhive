# Backups

[Español](es/30-backups.md)

At the end of this chapter your machines will be copied every day without you, to another drive, encrypted if you want, and
you will know that the copies are good. You need a node with a machine on it: [The first machine](02-first-machine.md).
The difference between a snapshot and a backup is in [The ideas](00-ideas.md).

Read [Restore](31-restore.md) straight after this one. Until you have restored a machine once, you do not know that you can.

## What a backup is here

A backup is a copy of all the disks of a machine at one instant, with its settings. From it alone you can have the machine
again, on this node or on another.

### Each one is complete

![Two backups list their pieces. The repository keeps each piece once, and deleting a backup deletes only what no other uses](img/30-pieces.svg)

The place where backups are kept is called a **repository**. It is a folder. Oxhive cuts the disks into pieces of up to 1 MiB, and each
different piece is stored once, however many backups have it. Empty space is not stored at all.

Three things follow:

- The first backup of a machine is large. The next ones take only the space of what changed.
- You can delete any backup, also the first, and the others are still complete. There is no chain that breaks.
- Ten machines made from the same system share the pieces of that system.

There is a price. If the drive damages one piece, every backup that uses it is damaged. That is why copies are read back, and why a
[second copy](32-far-copies.md) on another drive matters.

### It is copied while it runs

![The machine goes on running. The backup is a copy of one instant, and it is read back before it counts as good](img/30-one-instant.svg)

You do not have to shut anything down. At the instant of the backup, Oxhive begins to set aside the old contents of whatever the machine
overwrites. The copy reads the disks as they were at that instant, even if it takes an hour.

What was only in the memory of the machine is not in its disks, so it is not in the backup. There are two cases:

| | What the backup has | What the page says |
|---|---|---|
| The machine has the guest agent, and it answers | The system wrote what it had pending and waited for a moment. Its files are in order | Nothing, that is the good case |
| It has no agent, or it does not answer | What would be on the disk if the power had gone | **Consistent as after a power cut** |

The **guest agent** is a small program inside the machine, called `qemu-guest-agent`. Modern systems start well after a power cut, and
the second case works too. Install the agent anyway in what matters: [Machines](10-machines.md) says how. The machine
of this chapter had none, so its backups are of the second case.

A database may need more than that. Its own dump, made every night inside the machine before the backup, is worth having too: it can be read
on any computer, with any version.

### It is good only when it has been read back

After writing a backup, Oxhive reads the new pieces again and compares them. Only then is it **Verified**, and only verified backups count when old
ones are deleted. The pieces that it shares with an earlier backup were read when that one was made.

One that you make by hand is read at once. The automatic ones are all made first, and then read one at a time, so no machine waits for the reading of
another. Meanwhile they say **Not checked yet**, and the one that is being read says **Being checked**.

## The first one, by hand

![The page of the backups. The first rows say how they are made. Below, five backups of two machines, one of them made by hand and protected](img/30-page.png)

The examples of this chapter are of a small shop: machine 100, `shop`, with a disk of 4 GiB for its system and another of 2 GiB with its
orders, its invoices and its photographs. A new order arrives every five seconds, so later we can see exactly what a copy has. The pictures
are of the shop some years later, with larger disks.

1. Open the machine and, in **Backups**, press **Back up now**. The same action is in its menu in every list.
2. A line shows how much has been read. You can go on working, inside the machine too. **Cancel** stops it, and no backup is left.
3. When it ends, the backup is in the list with its date and **Verified**.

Now press it a second time. These are the figures of the shop, from the page **Backups**:

| | Data | Space added | Time |
|---|---|---|---|
| First, running | 1.8 GiB | 772 MiB | 45 s |
| Second, a few seconds later, running | 1.8 GiB | 2 MiB | 1.5 s |
| Third, with the machine off | 1.8 GiB | 2.6 MiB | 30 s |

**Data** is what the disks have, without the empty part. **Space added** is what this backup needed and was not in the repository. The
second was quick because QEMU notes what changes while a machine runs, and only that was read. Those notes are in memory: after a
machine has been off, everything is read once, although hardly anything is stored.

The times are from one busy server with a slow build of Oxhive. Yours will be others.

> **Careful.** At this moment the backup is probably on the same drive as the machine. The page says so. If that drive breaks, you lose both. Go on
> to [another drive](#on-another-drive) before trusting it.

## Every day, without you

Open **Backups** and, in **Automatic**, press **Change…**.

1. **Back up** says how often: every 6 hours, every 12, every day, every week. The dialog proposes every day.
2. **Begin** says at which hours: at any hour, from an hour on, or only between two hours. [Further down](#at-which-hours) it is explained.
3. The five numbers say how many stay. [Another section](#which-ones-stay) helps to choose them.
4. The page says how much work you could lose with those hours, and what the rule would do to the backups that there are now, before you save it.
5. **Save**.

![The dialog of the automatic backups, every day between 22:00 and 06:00. Up to 32 hours of work could be lost. Below, 30 backups of 40 would go, and it says why the others stay](img/30-rule-dialog.png)

It is for every machine and container of the node, also those that you create tomorrow. Machines are copied one after another, so that the drives are
not asked for everything at once. If one fails, it is tried again an hour later. One made by hand counts too.

A machine that is off is copied as well. If nothing changed, it takes hardly any space.

### At which hours

| **Begin** | What happens |
|---|---|
| **At any hour** | A machine is copied when its last good backup is as old as you said. The first round begins within a minute |
| **From an hour on** | That hour is the first turn of each day, and the others are counted from it. Every 6 hours from 22:00 is 22:00, 04:00, 10:00 and 16:00 |
| **Only between two hours** | The same, but none begins outside. One that has begun goes on until it ends, also after the last hour |

The hours are those of the clock of the node, and the dialog says its time zone and when the next time is. When the clock changes for summer or winter, 22:00
is still 22:00.

> **Good to know.** The time zone of the node is the one that you chose when you [installed it](01-install.md). `timedatectl` says it, and `timedatectl set-timezone Europe/Madrid`
> changes it. The names are those of `timedatectl list-timezones`. Oxhive does not have to restart. It is also changed from the page, in [How it should be](74-how-the-node-should-be.md).

A stretch has a price. With a backup every hour from 22:00 to 06:00, the last one begins at 05:00 and the next one at 22:00. Somebody who works all day
could lose 17 hours of work. The dialog says that figure before you save: **You could lose up to 17 hours of work.** With one a day between the same hours it says 32, because
one backup can begin at 22:00 and the one of the next night at 06:00. If it is too much, leave **At any hour**. While a
machine runs, a backup reads only what changed.

**If the node was off** during the whole stretch, it makes one backup of each machine as soon as it is back, however many it missed. If it comes back at nine in the
morning with everybody at work, you may prefer **Wait for the next time**.

If the stretch is too short for all the machines, those without a turn go first in the next one, the oldest backup before the others. The page and an alert say it, with about how long
one backup of each takes. Make the stretch longer.

> **Good to know.** With hours, a machine without any backup waits for its first turn. Make the first one yourself, with **Back up now**.

### Which ones stay

![A calendar of three months where a rule leaves the last seven days, one a week, and one a month](img/30-rule.svg)

If all of them stayed, the drive would fill up. If only the last seven stayed, a file that was deleted by mistake two weeks ago would be lost. So a rule
keeps many of the recent ones and few of the old ones.

| Field | What it keeps |
|---|---|
| **Keep the newest** | That many of the last ones, whenever they were made |
| **One a day for** | The last one of each of the last days that have one |
| **One a week for** | The last one of each of the last weeks. They begin on Monday |
| **One a month for** | The last one of each of the last months |
| **One a year for** | The last one of each of the last years |

A backup stays if any line wants it. The lines do not add up: the backup of today is the last of its day, of its week and of its month at once. In the
drawing, 7 days, 4 weeks and 3 months are not 14 backups but 11.

A good beginning is 7 days, 4 weeks and 6 months. [A plan of backups](35-a-plan-of-backups.md) shows how to decide it with your own figures.
Without touching anything, the 7 newest stay.

What the rule never does:

- It never deletes a backup that you made by hand. Those are yours to delete.
- It never deletes the newest good one, whatever the numbers say.
- It counts only verified ones. If the last three failed their check, the older good ones stay until there are new good ones.
- It counts days that have a backup, not days that pass. A machine that was off for a month loses nothing.
- It deletes nothing of a machine whose last backup [looks like an attack](34-after-an-attack.md), until a person has looked.

Days begin at 00:00 UTC, which may not be your midnight. A new rule is applied to a machine after its next automatic backup, and not when you save it.

### One machine that is different

The menu of any of its backups has **How long they stay…**. Choose **One of its own** and write its numbers. How often is the same for the whole
node; only what stays is different.

That rule is of this node. If the machine moves to another one, the general rule of the other one counts until you set another there.

## On another drive

By default backups go to the data folder of Oxhive, beside the machines. It is good for trying, and useless on the day that the drive breaks.

1. Connect another drive and have the system mount it always in the same place, for example in `/mnt/backups`. A network drive that the system
   has mounted works too.
2. In **Backups**, press **Use another drive…**. Write the new folder, and the page gives the exact commands for it.
3. They are these four steps:

   ```sh
   # The folder, which has to belong to the service
   install -d -o oxhive -g oxhive -m 700 /mnt/backups

   # In the editor that opens, the four lines of the next block,
   # between the two comments: what is below the second one is thrown away
   systemctl edit oxhive

   # In the "args" of the module "vm" add: "--backup-dir", "/mnt/backups"
   nano /etc/oxhive/oxhive.toml

   # See below what happens to the machines
   systemctl restart oxhive
   ```

   ```ini
   [Unit]
   After=mnt-backups.mount
   [Service]
   ReadWritePaths=-/mnt/backups
   ```

   The first two lines let the drive be mounted before Oxhive starts. The hyphen is what lets Oxhive start, and the machines with it, the day
   that the drive is missing. For the same reason its line in `/etc/fstab` needs `nofail`, as in [locations](21-locations.md).

   The machines go on running when Oxhive restarts. The exception is those protected by [high availability](62-high-availability.md), which may start on
   another node. The commands are those that the page gives. They were not run for this chapter: the options were tried on a server started by hand.

   If the drive is one of the network and stops answering, the page says **Its drive has not answered since**, the backups fail until it answers, and the
   machines do not notice. [Far copies](32-far-copies.md#what-goes-wrong) says what to look at.

4. The page now says **Stored in** and the new folder. In **Previous backups** there are two buttons. **Bring them here…** copies the old ones and reads them back.
   Delete the old folder yourself when you have seen that they are all there. **Leave them…** begins here from nothing.

   Until you press one of the two, **no automatic backup is made**, and the page and an alert say so. Otherwise every machine would be copied whole again, and no rule would count the old
   ones. If the old drive is gone for good, press **Leave them…**. Meanwhile you can make backups by hand.

If one day the drive is not connected, Oxhive and the machines start all the same. Nothing is written in the empty folder where the drive should
be. The backups fail, and the page and the alerts say why. When you connect the drive and mount it, with `mount -a`, they go on without
restarting anything.

> **Careful.** Earlier versions of these steps had `RequiresMountsFor=/mnt/backups` and no hyphen. With those lines, a node that starts without
> the drive of the backups starts no machine, and nothing is marked as failed. If yours has them, **Backups** says so, and **See what to
> change…** gives the lines to write in their place.

## Encrypted

Whoever takes the drive of the backups has every disk of every machine, with its mail, its invoices and its passwords. If the drive is
small enough to fit in a pocket, or is in a place that is not yours, encrypt it.

![The passphrase and the recovery key open the same lock. Either is enough, and without both nobody can read the backups](img/30-two-keys.svg)

There are two keys, and either of them opens everything:

- The **passphrase**. You write it, long, in a file of the node, because backups are made at night with nobody to type it. It has at least 12 characters.
- The **recovery key**. Oxhive makes it and shows it once. It is for the day when the node, and that file, no longer exist.

A repository is encrypted from its birth. To encrypt the backups that you have, you make another one and bring them.

1. In **Backups**, in **Encryption**, press **Set up…**. Write the new folder and the file of the passphrase, and follow the commands. They are those of the
   previous section and one more, that asks for the passphrase and leaves it in a file that only the service can read:

   ```sh
   install -o oxhive -g oxhive -m 400 /dev/stdin /etc/oxhive/backups.key
   ```

   The options to add are `"--backup-dir", "/mnt/backups-2", "--backup-key-file", "/etc/oxhive/backups.key"`.
2. After restarting, **Encryption** says **Ready to start: the encrypted repository has not been created yet**. Press **Create…** and then **Show the
   recovery key**.
3. Write the key on paper, or print it. Then type it back **from the paper**. Until it matches, nothing is created. You have half an hour.
   ![The recovery key, and the field where it is typed back from the paper](img/30-recovery-key.png)

4. **Create**. Now the page says **On**.
5. In **Previous backups**, **Bring them here…**. Bringing the 780 MiB of the shop took almost 3 minutes.

The old folder is still there and it is not encrypted. When the new one has everything, delete it.

> **Careful.** If you lose both the passphrase and the recovery key, the backups are lost. Nobody can open them, and there is no one to ask.

Keep the paper away from the node: at home, in a safe, with somebody you trust. Beside the node, the same fire takes both. In a file inside a
machine that is in the backups, it cannot be read on the day it is needed.

Then try it. This is with the program that comes with Oxhive and a file with what is on the paper, on any computer that can see the folder:

```sh
oxhive-backup --repo /mnt/backups-2 --key-file paper.key list
```

```text
1798209436-1e49f8e455dc2e1d537070e2  100  shop  verified  [disk-0 4294967296 bytes, disk-1 2147483648 bytes, efi-vars 4194304 bytes]
```

What encryption does not hide is how many backups there are, when each was made and more or less how large. Who can write in the
folder can still delete them. For that there is the next section, and [another place](32-far-copies.md).

### Changing the keys

`oxhive-backup --repo DIR --key-file KEY passphrase NEW_FILE` changes the passphrase, and `recovery-key` makes another recovery key. After the first, give
the server the new file. Neither writes the backups again, and that has a consequence: whoever knew the old key and kept
a copy of the small file `format.json` can still open them. If a key has been stolen, create another repository.

## Backups that nobody can delete

A mistake, an angry colleague or a thief with your password can delete backups. **Protect…**, in the menu of a backup, forbids it for some days.
**Protect new ones**, in the rule, does it with each one as it is made, also with those made by hand.

Nobody can delete a protected backup from Oxhive before its date, not even an administrator. The date can be put off and never brought forward, so
think of the space: whatever you protect for a year stays for a year. Ten years, 3653 days, is the most.

It has a limit that you must know. It is Oxhive who refuses. Somebody who enters the system of the node, or takes the drive, can delete the
files. Only a copy in another computer, with a key that cannot delete, protects from that: [Copies far away](32-far-copies.md).

## Is it good?

There are three answers, and each says more than the one before:

| | What it proves | How |
|---|---|---|
| **Verified** | Every byte that was written can be read and is the same | By itself with each backup. **Verify again** reads one whole, to know if the drive has damaged it since then, and repairs it if it can |
| **Test restore** | A system starts from it | **Test restore** in the menu. Automatic in **Test restores**, **Change…** |
| A rehearsal | Your people can work with it | You, following [Restore](31-restore.md), now and then |

A test restore makes a temporary machine without network, with 2 processors and 4 GiB at most, starts it, watches it and deletes it. The original is not
touched. **Result of the test…** has what was seen, with a picture of its last screen. It says **Started** when an operating system took control and went on using its
disks. It does not say that your web answers.

Turn the automatic one on, every week or every 30 days. It takes the last verified backup of each machine, one at a time, and does not
run without enough free space and memory.

## Whose is it?

Machine 100 is deleted and, months later, another machine gets the number 100. Its backups are not mixed: each machine has an identity that is never used again,
and its backups carry it.

Backups of machines that are not there any more stay. No rule deletes them, because the rule was of a machine that no longer exists.
**Not under any rule** says how many there are. When you are sure, delete them by hand.

Those of a very old version of Oxhive have no identity. The page asks for them once: a button with the name of the machine opens the list, with the names
that they had, for you to say whether all are of it.

## What goes wrong

**The backups are on the same drive as the machines: if it broke, both would be lost.** It is only a warning, and it is right. See [On another drive](#on-another-drive).

**The backup failed; the machine was not affected. The guest wrote as usual and lost nothing, but what it overwrote could not be kept for the backup: copying it to the data
folder took more than 10 seconds.** The drive of the data folder is too busy, or too slow. To protect your machine, Oxhive gives up the backup instead of making the
machine wait. It is tried again in an hour. If it happens every day, look at what else uses that drive at that time, or move the data to a faster one. In
the trials for this chapter it happened on a drive that wrote 1.4 MB per second, and never on one that wrote 119.

**There is no space left in the data folder.** While a running machine is copied, the old contents of what it overwrites need room there. [Locations](21-locations.md)
says how to make some.

**The backup is damaged in one place, in disk-0 at byte 2242904064.** One piece in the repository is not what was written. When a check finds it, Oxhive looks
for the same piece in the [second copy](32-far-copies.md), and then in the disks of the machine, also while it runs. Each piece has a name that comes from what it
holds, so one that changed since then is never taken for the good one. If it finds them all, the task ends well and says where they came from. If not, the backup says
**Damaged**, and the task says what was looked at. Then do three things, in this order:

1. Look at [the health of the drive](23-health-of-the-drives.md), also when it was repaired. A bit does not change by itself in a good one.
2. If the second copy was not connected, connect it and press **Repair** in the menu of the backup, or in the notice at the top of the page.
3. If the message says that a list of its pieces is lost, press **Back up now**. If the machine has not changed since, the new backup writes that list again. **Verify
   again** says if it was enough.

**2 pieces that were put back were damaged again when read from the drive.** What Oxhive writes there does not come back the same. Do not wait for another check:
[change the drive](23-health-of-the-drives.md), and keep the backups in another one. The second copy is what you have until then.

Other backups can share that piece. They say **Damaged** from the moment it is found, and **Not verified** when it is back, until each one is read.

**This backup cannot be deleted: it is protected for 2 days more, and nobody can shorten that.** It is what somebody asked for. Wait, or make room in another way.

**The encrypted repository in … has not been created yet, so there is nothing in it.** You gave the server a key and an empty folder. Press **Create…**. If
there was a repository there, do not create anything: its drive is not mounted.

**The backups are not in …: is that drive connected?** The folder is there and is empty. Mount the drive. Nothing was written in its place.

**… is encrypted: its passphrase or its recovery key is needed**, **other users can use the key file …: run chmod 600 on it** and **the passphrase needs at least 12
characters** are said by the command or in the log when the server starts. They say what to do.

**The record of backup … cannot be read. Nothing is cleaned up until it is deleted.** Without its record it is not known which pieces that backup needs, so no space is freed. If there
is a second copy, the backup may be whole there: look before you delete it here.

**No automatic backup is being made.** The folder of the backups changed, and nobody has said yet what to do with those of before. In **Previous backups**, bring them or leave them. If it says **It could not be
seen whether there are backups in …**, the old drive is not connected: connect it, or leave them if it is gone for good.

**… machines had no turn in the last stretch: it is too short.** Its detail says about how long one backup of each takes. In **Automatic**, **Change…**, make the stretch longer, or choose only an hour to begin.

**The automatic backups begin at any hour**, among the alerts, when you had chosen hours. The node does not know its time zone, or its package `tzdata` is missing. Backups are made all the same.
`timedatectl` says the zone, and `timedatectl set-timezone Europe/Madrid` sets it.

**… backups have waited more than a day to be checked**, among the alerts. They are made faster than they can be read back, so nobody knows yet whether they are good. Put them on a faster drive, or make
them less often.

**Machine … has no recent backup**, among the alerts. With a backup every day at any hour, it comes when the last good one is a day and a half old. With a stretch it waits longer: half as much again as the figure that the dialog says. The reason is in
**Activity**, in the last task that failed. Alerts reach your mail only if you [set it up](70-every-day.md).

## Try it

**1.** A rule keeps the 3 newest, one a day for 5 days and nothing else. Backups are made every 6 hours. How many stay?

<details><summary>Answer</summary>

Seven or less. The 3 newest are of today, or of today and yesterday. For each of the last 5 days, the last one stays, and that of today is
already among the 3. If the last three are all of today, 3 + 4 = 7. If only one is of today, the other two are of yesterday and the last of
yesterday is one of them: 3 + 3 = 6. The dialog shows it for your own backups, without counting.

</details>

**2.** Make a backup of a machine, write a file of 100 MB inside it, and make another. How much space did the second add? Now delete the first. Is the second
still good?

<details><summary>Answer</summary>

It added what the file takes and little more. If it is text or zeros, much less than 100 MB, because pieces are compressed and empty ones are not stored. Choose **Verify again** on the second
after deleting the first: every piece it needs is still there.

</details>

**3.** Your recovery key is in a drawer. Prove that it opens the backups, without touching the server.

<details><summary>Answer</summary>

Write it in a file, `chmod 600` that file, and run `oxhive-backup --repo DIR --key-file FILE list`. If it lists the backups, it is right. Delete the file afterwards. If you
cannot read your own writing, make another key now with `recovery-key`, while the passphrase still works.

</details>

## Every function

| Function | Where | What it is for, and its limits | Who may use it |
|---|---|---|---|
| **Back up now** | Page and menu of a machine or container | A copy that no rule deletes | Operator of the machine |
| **Cancel** | The same place, while it is made | No backup is left | Operator of the machine |
| **Automatic**, **Change…** | **Backups** | How often, from 1 hour to a year by the API; at which hours; what stays, up to 1000 of each kind; protection | Administrator of everything |
| **How long they stay…** | Menu of a backup | A rule for one machine | Administrator of the machine |
| **Protect…** | Menu of a backup | From 1 to 3653 days | Administrator of the machine |
| **Delete…** | Menu of a backup | For good. The others are not affected, nor is its second copy | Administrator of the machine |
| **Verify again** | Menu of a backup | Reads all of it back | Operator of the machine |
| **Test restore**, **Cancel test**, **Result of the test…** | Menu of a backup | Whether a system starts. Not for containers | Operator of everything |
| **Test restores**, **Change…** | **Backups** | Never, every day, every week or every 30 days | Administrator of everything |
| **Encryption**, **Set up…**, **Create…** | **Backups**, in the page of the node itself | An encrypted repository. From another node it is not offered | Administrator of everything |
| **Previous backups**, **Bring them here…**, **Leave them…** | **Backups**, after changing the folder | Copies the old ones, or begins from nothing. Neither deletes them. Until then no automatic backup is made | Administrator of everything |
| **Not under any rule** | **Backups** | Those of machines that are not here, and whose the old ones are | Administrator of everything |
| **Restore…**, **Start from the backup…**, **Start without network…**, **Restore over the machine…**, **Browse files** | Menu of a backup | [Restore](31-restore.md) | |
| **Second copy**, **From other servers** | **Backups** | [Copies far away](32-far-copies.md) | |
| **The other site**, and the page **Other sites** | **Backups** | [Another site](33-another-site.md) | |
| **Signs of an attack** | Menu of a backup | [After an attack](34-after-an-attack.md) | |
| **Automatic snapshots** | **Backups** | [Snapshots](24-snapshots.md) | |

The hours in the dialog of the automatic backups:

| Field | |
|---|---|
| **Begin** | **At any hour**, **From an hour on** or **Only between two hours** |
| **From**, **Until** | Hours of the clock of the node. If the second is before the first, it is of the next day |
| **If the node was off** | **Make one as soon as it is back**, or **Wait for the next time** |

What each column of the list means:

| Column | |
|---|---|
| **State** | **Verified**, **Not checked yet**, **Being checked**, **Not verified** or **Damaged**, and below, whether it is protected |
| **Second copy** | **Copied**, **Pending** or **Failed**, with the reason in the menu |
| **Test restore** | **Started**, **Did not start** or **Not done**. The last one says nothing against the backup: there was no room, or the node was so slow that the system was still starting after 15 minutes |
| **Kind** | **Manual**, **Automatic**, or **Copy point** of the copy to another site |
| **Disks**, **Data**, **Space added** | The size of the disks, what they have inside, and what the backup took in the repository |

The program `oxhive-backup` does the same without a server: `list`, `config`, `verify`, `extract`, `protect`, `delete`, `clean`, `sync`, `init`, `passphrase` and `recovery-key`. `--help` explains
each one. [Restore](31-restore.md) uses it for the worst day.

## To know more

- [Protection of data](../PROTECTION.md): why each thing is so, and its limits.
- [The repository](../../crates/oxhive-backup/README.md): its format, its encryption, and what somebody with the folder and without the key can do.
- [The API](../API.md#backups), to do all this from a program.
- Next: [Restore](31-restore.md).
