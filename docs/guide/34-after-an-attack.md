# After an attack

[Español](es/34-after-an-attack.md)

At the end of this chapter you will know what to do when somebody has encrypted your files and asks for money, in what order, and which backup to trust. Read it before it happens. You need
[Backups](30-backups.md) and [Restore](31-restore.md).

## If it is happening now

Do these four things, in this order, and then read the rest.

1. **Stop the spread.** Take the machine off the network, or shut it down. If several are attacked, shut them all down. If you want somebody to investigate, do not delete anything and write down the hours.
2. **Turn nothing back on**, and restore nothing over it yet.
3. **Look at the backups**, in **Backups**. If they are in place, protect the good ones: **Protect…**, 30 days. If the attacker may have your user of Oxhive, change its password first, from a clean computer: [People and roles](50-people-and-roles.md).
4. **Tell whoever has to know.** In many countries, if there was data of people, there is a short term to tell the authority. Whoever advises you on it should know today.

You do not have to decide about the money now. With a good backup you do not need them.

## Two moments

![Somebody enters, and days later encrypts. Backups from before entering are clean, those between have good files and the intruder, and the last are encrypted](img/34-when.svg)

What you see is the end. Somebody entered days or weeks before: with a stolen password, through a program that was not up to date, or with a file that came by mail. They looked around, took copies of what they wanted, and one night they encrypted.

So there are three kinds of backup:

| | The files | The system |
|---|---|---|
| From before they entered | Good | Clean |
| From when they were inside | Good | It has the intruder, or the door that they left open |
| From after they encrypted | Lost | It has the intruder |

A tool can find the second moment, because encrypting leaves marks. The first one it cannot find for you: somebody who only looks changes almost nothing.

## Since when

1. In **Backups**, in the menu of any backup of the machine, choose **Signs of an attack**.
2. Press **Look at all its backups**. It takes from seconds to minutes for each one.
3. The list has the newest at the top. Look for **The signs begin here** and, below, **The last one before the signs**.

![The page of the signs, with two backups that look like an attack and the last one before them](img/34-signs.png)

The picture is of a machine with thousands of documents. Our trial was smaller. We encrypted a hundred files of its data disk, added `.locked` to their names, and left a note in each folder, as those programs do. This is what the page said of the next backup:

```text
Looks like an attack
3 files in Disk 1 have the name of a known ransom note, "how_to_decrypt.txt".
60 documents and other files of Disk 1 have ".locked" added to their names.
```

It says 60 and not 100 because an added ending is only counted in the kinds of file that it knows, such as PDF, photos, videos, ZIP and office documents. Text files are not among them.

And of the previous one, from half a minute earlier: **No signs in what was looked at**.

It looks at three things: how much changed since the previous backup, and whether it looks random now, as encrypted data does; whether files are what their names say, because a PDF that does not begin like one is suspicious; and the names, with the same ending added to many, or those of known notes.

**It can be wrong in both directions.** An older backup of the shop says **Something unusual**, because of the [film](21-locations.md#a-drive-that-fills-up) that we copied one day: 983 MiB changed, and 96 % of it looks random. A film looks random too. On the other side, a slow attack, or a disk that its own system encrypts, may show nothing. In
**What was looked at, and what was not**, each backup says what could not be seen.

> **Careful.** **No signs in what was looked at** is not a promise that a backup is clean.

## Look before you trust

1. Next to the last backup before the signs, press **Start without network…**. In seconds you have the machine of that day, with no network card. If the intruder is in it, they cannot come in and it cannot go out.
2. Open its screen: [The screen and the keyboard](14-screen-and-keyboard.md).
3. Look at these. They are for Linux; on Windows there are equivalents.

   ```sh
   # Who has entered, and from where
   last -20

   # Users that can enter, and keys that open the door
   grep -v nologin /etc/passwd
   sudo sh -c 'cat /root/.ssh/authorized_keys /home/*/.ssh/authorized_keys'

   # What starts by itself
   systemctl list-unit-files --state=enabled
   sudo ls -la /etc/cron.d /etc/cron.daily /var/spool/cron/crontabs

   # What has changed in the system in the last 30 days
   sudo find /etc /usr/local /home -mtime -30 -type f | head -100
   ```

4. If you find something that is not yours, try an older backup.

A person who does this for a living will see more than you. If what is at stake is large, call one before you connect anything.

## Come back

You have two ways, and which one depends on how sure you are.

**The system is clean.** You found when they entered, and you have a backup from before.

1. Shut the isolated machine down, and press **Connect to its networks…**.
2. Before starting it, close the door: with its network still limited by the [firewall](43-firewall.md) to your computer only, start it, update it, and change every password and key that was in it.
3. Bring the newer files from a later backup, with **Browse files**. Documents, not programs.

**You do not know.** It is the usual case, and there is a way that does not depend on knowing.

1. Make a new machine, from a [template](11-templates-and-cloud-init.md) or an installation disc, updated and with new passwords.
2. Install the programs again, from where their makers publish them.
3. Bring only the data, with **Browse files** or by [restoring only the disk of the data](31-restore.md#over-the-machine) to another machine. Here it is worth having the data on a disk of its own.

In both cases, look too at what was not a machine: the users of Oxhive, the node, the router, the mail and the computers of the people. If the door stays open, they come back in a week.

Keep the attacked machine off, or a backup of it, until you are sure of not needing it. It has the proof of what happened, and sometimes files that were not in any copy.

## What Oxhive does by itself

**It keeps the good ones.** Each automatic backup is looked at when it ends. If it looks like an attack, there is an alert, and the rule stops deleting the backups of that machine. Without this, an attack that nobody sees for a week would push the good copies out one by one. If the comparison cannot be made, nothing of that machine is deleted that time either.

It stays so until an administrator decides. **Look** takes you to the page of the signs. If it was a film, or an update, press **It is not an attack…**, and the rule goes on. If in doubt, leave it: it only takes space.

**It lets you protect them.** [Backups that nobody can delete](30-backups.md#backups-that-nobody-can-delete), from Oxhive, not even with your password.

**It lets you have them where your node cannot delete.** It is what counts most, because an attacker who controls the node can do everything that the node can: [Copies far away](32-far-copies.md#what-the-key-can-do). There you can also choose that [nobody can delete them for a time](32-far-copies.md#copies-that-nobody-can-delete-for-a-time). If somebody did delete them or write over them, that is where it says how to go back.

### Do not trust only the alert

These are the limits that make a backup look like an attack by itself:

- At least 256 MiB **and** 10 % of the data changed, and of that 40 % was readable before and looks random now, or 80 % looks random and the change is more than four times the largest one before, and more than 20 % of the data. For that it needs earlier backups. If more than half of what changed was random already, neither counts.
- 3 files with the same name of a known ransom note, the same ending on 30 files or more that are a fifth of those looked at, or 20 opened files or more, a quarter of them, that are not what their names say.

A patient attacker stays below. What works against them is having old backups: some of the last weeks and months, and not only of the last days.

## Before it happens

Five things, and none is expensive:

1. A second copy in a place where your node can only add.
2. A rule with months, and not only days: [A plan of backups](35-a-plan-of-backups.md).
3. **Protect new ones**, for at least the days that you may take to notice. Two weeks is a good beginning.
4. A [second factor](53-second-factor-and-passkeys.md) for whoever manages Oxhive, and a password that is not used anywhere else.
5. The recovery key, and this chapter, on paper.

## What goes wrong

**The backup of … looks like an attack. None of its backups is deleted by its rule until somebody decides.** Press **Look**. Do not press **It is not an attack…** only to make the warning go away.

**No signs in what was looked at**, and the files are encrypted. The backup is from before, or the disk is of a kind that is not read. Open it with **Browse files** and look at some documents.

**The files of … were not looked at.** Its file system is not one that Oxhive reads, or it is encrypted by the machine. The names and the contents tell nothing there; only how much changed.

**This machine has no verified backup.** There is nothing to compare. Look in the [second copy](32-far-copies.md).

**The drive is filling up**, weeks after an alert. The rule deletes nothing of that machine because nobody decided. Decide.

## Try it

**1.** Rehearse it with a machine that you can lose. Put 50 photos or PDF files in a folder, and make a backup. Then rename them all with `.locked` at the end, put in the folder a text file called `HOW_TO_DECRYPT.txt`, and make another backup. What does the page of the signs say?

<details><summary>Answer</summary>

**Looks like an attack**, if they are on a second, almost empty disk: 30 files or more have the same ending, and they are a fifth or more of those that it knows. In a disk with thousands of files, 50 can stay in **Something unusual**. That is also why it is good to have the data apart.
One note alone is not enough. And if you had used text files, their ending would not count.

</details>

**2.** An alert says that last night's backup looks like an attack. You open the machine and all is well. Yesterday somebody copied 40 GiB of videos. What do you do?

<details><summary>Answer</summary>

Look at the reasons. If they speak only of data that looks random, and not of files that are not what they say, it was the videos. Open some old documents to make sure, and press **It is not an attack…**.

</details>

**3.** They encrypted on Sunday. The signs begin in the backup of Sunday, and that of Saturday has none. You restore it, start it with its network, and on Tuesday it is encrypted again. What happened?

<details><summary>Answer</summary>

The backup of Saturday had good files and the intruder inside. **The last one before the signs** says when they encrypted, not when they entered. Use its files in a clean machine, and close the door by which they came in.

</details>

## Every function

| Function | Where | What it is for, and its limits | Who may use it |
|---|---|---|---|
| **Signs of an attack** | Menu of a backup | The page of the signs of its machine | Operator of the machine |
| **Look at all its backups** | That page | Compares each verified one with the one before | Operator of the machine |
| **Start without network…** | That page, and the menu of a backup | See it without danger | Operator of everything |
| **Browse files** | The same places | Look, and take files out | Operator of the machine |
| **It is not an attack…** | That page, if the rule is stopped | The rule deletes again, after the next automatic backup | Administrator of the machine |
| **Look** | The warning in **Backups** | Goes to that page | Whoever sees the machine |
| **Connect to its networks…** | Page of an isolated machine | Gives its cards back. It has to be off | Administrator of the machine |

## To know more

- [Clean room](../PROTECTION.md#clean-room): what is looked at, and its limits. It was tried with files that we encrypted ourselves, and not with a real attack.
- [Hardening](55-hardening.md): closing the door before.
- Next: [A plan of backups](35-a-plan-of-backups.md).
