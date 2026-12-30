# Copies far away

[Español](es/32-far-copies.md)

At the end of this chapter each backup will also be in another place, encrypted before it leaves, and you will have brought a machine back from there with the node lost. You need
[Backups](30-backups.md) working, and to have [restored](31-restore.md) once.

## Why a second copy

One copy is not enough, because what takes the machine often takes it too.

![A second copy on the same node survives a broken drive. On another computer, also a theft. Far away, also a fire. With an intruder, it depends on the key](img/32-what-survives.svg)

An old rule sums it up: three copies, on two kinds of thing, one of them in another place. With Oxhive it is the machine, its backup on another drive, and the second copy in another place.

The last row needs an explanation. Whoever enters your node with every permission can use everything that the node can use, also its key of the second copy. If that key can delete, the copies can be deleted from your own node. So the best place is one where your node can **only add**.

## Which place

| | Good for | What to think of |
|---|---|---|
| Another Oxhive server | Two offices, or yours and that of a friend or a relative | Its key can only add, unless you say otherwise. It cannot read what it keeps. And your machines can [go on there](33-another-site.md) |
| S3-compatible storage | When you have no other place | Usually you pay for the space, and sometimes for bringing it back. Look at whether it has keys that cannot delete, or a lock on its objects |
| A drive or a folder of the node | A drive that you take home every Friday, or one of the network | The system has to mount it. Whoever enters the node can delete it while it is connected, and no lock changes that |

**S3** is a way of keeping files by the network that many programs and companies speak. There is one second place, not several.

## In another Oxhive server

![Your node has the backups and the passphrase. The other server has the same, encrypted, cannot read it, and your node can only add there](img/32-two-servers.svg)

We call `shop` the node with your machines, and `office` the other one. First, on the office:

1. In **Backups**, in **From other servers**, press **Add…**.
2. **Name of that server**: `shop-site`. From 3 to 63 lowercase letters, digits and hyphens.
3. **Name or address by which it finds this node**: how the shop reaches the office, such as `office.example.com`. The port is 8190, unless you change it. If there is a router between them, open that port in it, and in the firewall of the office.
4. **It can take at most**: so that a mistake or a thief does not fill the drive of the office.
5. **It can delete old copies**: leave it without a mark.
6. **Make the code**. Copy it whole. It is shown only once, and whoever has it can add backups there.

Now on the shop:

1. In **Backups**, in **Second copy**, press **Set up…** and then **Far away…**.
2. In **Where**, **Another Oxhive server**. Paste the code.
3. **Try it and use it**. It writes, reads and tries to delete a small thing there, and says what it saw.
4. Now it makes the encrypted repository, and shows its **recovery key**. It is not the one of your first repository. Write it on paper too, with the name of the place, and type it back.
5. **Copy now**, so as not to wait.

![The page Backups of the shop, with its second copy in the office and what its key can do there](img/32-place.png)

From then on, each new backup is copied as soon as it is verified. For the shop, the next backup was in the office one second after it ended here, because only what is new travels. Both servers were in the same computer: with a line, count what is new divided by its speed.

To know that it went well, look for **Copied** in the column **Second copy**. In the menu of a copy that failed, **Why it is not copied…** says the reason.

### What the key can do

The page says one of these two things, and it does not take it from what you marked: it tried it.

- **This key can only add. Whoever took over this server could not delete or change the copies that are already there.**
- **This key can delete what is there.** Whoever took over this server could delete the copies too, unless the storage locks its objects.

We tried to delete a copy from the shop with a key of the first kind:

```text
cannot delete backup …: the storage refuses it with this key (403 AccessDenied)
```

It has a price. The office never forgets anything by itself: the copies pile up until somebody deletes them there. In **From other servers**, **Keys…** says how many each server has.

## In S3-compatible storage

1. In your provider, make a bucket for this and nothing else, and a key that can read, list and add, and not delete, if it has that kind of key.
2. In **Set up…**, **Far away…**, choose **S3-compatible storage**.
3. **Address** is that of the service, such as `https://s3.example.com`, without the bucket. **Bucket**, **Region**, **Key** and **Secret** come from the provider. **Folder in the bucket** lets several nodes share one.
4. If you run the storage yourself with a certificate of its own, paste it in **Certificate of its own**.
5. The rest is as with another server.

It was not tried for this chapter. [What a storage has to know how to do](../PROTECTION.md#what-a-storage-has-to-know-how-to-do) says which ones were tried and with what result: three that you can install yourself, and no provider on the internet yet. One of them, Garage, has no keys that only add.

## Copies that nobody can delete for a time

A key that only adds protects from whoever takes over your node. This goes further: until a date, nobody can delete a copy, not with a key that has every right and not you. It is off until you turn it on.

1. Choose the days. 30 is usual: attackers are often inside for two weeks before anybody notices.
2. **In S3-compatible storage**, make the bucket with **Object Lock**, which most providers only offer at that moment. Then, in **Set up…** or **Change…**, choose the days in **Nobody can delete them for**. The page says how much space it will take and until which day nothing can be taken back, and you have to accept it.
3. **In another Oxhive server**, it is chosen there. On the office, in **From other servers**, choose the days in **Add…**, or for a server that already sends its copies in **Keys…**, **How long they are locked…**.
4. Write down the recovery key and keep it away from both nodes. If nobody can delete the copies and nobody can open them, you have nothing.

Oxhive tries it with a small thing before it accepts the place. If the storage does not really keep it, the page says **Nobody could be kept from deleting there** and why, and does not use it. After that, each copy in **Open** says **Nobody can delete it until** and the date.

On a drive or a folder this cannot be promised, because whoever has all the permissions in your node can delete there. A drive that is unplugged and in another house is good protection.

What to think of before:

- What is locked takes space until its date, and part of it up to 30 days more. If the place fills up, new copies fail.
- More days can be chosen later. With fewer, what is there stays as it was.
- Whoever has all the permissions in the system of the office, or its drive in their hands, can delete. Use another password there.

### After somebody deleted the copies

Whoever has your key can still hide the copies and write rubbish over them, but what was there is below. In **Second copy**, **Open**, the page says that copies were deleted and when. Below, it says to what moments it can go back, the newest first, and how many lost backups each one brings. **Go back to before that…** does it.

If the node is lost too, do as in [When the node is lost](#when-the-node-is-lost). In **There are already copies of this server there**, write the recovery key and press **Try it and use it**. The page says that what opens the copies was deleted or changed, and shows a button for each moment to which it can go back. Press one, which writes it in **Go back to what there was before**, and **Try it and use it** again.

## On a drive or a folder

Choose **On another drive…** and follow the commands, which are like those of [Backups](30-backups.md#on-another-drive): a folder, a file with a passphrase, and two options, `--backup-copy-dir` and `--backup-copy-key-file`. After restarting, **Create…** makes the repository, with its recovery key.

If the drive is not connected, the first backups go on as always, and the page says **Not connected**. When it comes back, what is missing is copied. So a drive that you take home on Fridays works. Have two, and one will always be away.

Nothing is ever deleted there automatically, because the folder may be shared by several servers. **Open** shows what there is, and you delete the old ones by hand.

## How long copies stay

By default, far away, everything stays for ever: also what your rule deletes here. With a key that can delete, in **Copies of what is deleted here** you can choose **Stay as this rule says**, with the same five numbers of [the rule of the backups](30-backups.md#which-ones-stay). It proposes 7 newest, 8 weeks and 12 months.

It deletes only automatic copies of the machines of this node, and nothing while a machine looks attacked. A backup that is [protected](30-backups.md#backups-that-nobody-can-delete) here is protected there until the same date.

## A slow line

**Send at most** limits the speed, in MiB per second, so that copies do not take the whole connection. The least is 0.125.

It is only for what goes out. When you bring a machine back, it comes as fast as the line allows. If that would leave the others without internet, open **Slow down what comes back too** and write another figure in **Read at most**. Remember it on the day that you are in a hurry.

How long will the first one take? Divide what there is to copy by the speed of your line **upwards**, which is usually the smaller of the two. For 200 GiB with 20 Mbit/s, which are about 2.4 MiB each second:

```text
200 GiB × 1024 = 204 800 MiB
204 800 / 2.4 = 85 333 s = almost 24 hours
```

It does not have to be in one go. If the line is cut, or a node restarts, it goes on from where it was. If the first copy is too large, take the other server to your place for the first day, on the local network, and move it afterwards. Its address will be another, so it needs another code:

1. In the office, **Keys…**, **Stop accepting…** for the old key. Then **Add…** with the same name.
2. In the shop, **Change…**. In **Where**, choose **Another Oxhive server** again, and paste the new code.
3. Open **There are already copies of this server there**, and write the recovery key.

## Bring a machine back from there

If the node is alive and only its first repository is lost, open the second one: **Second copy**, **Open**. In the menu of each copy there are **Restore…**, **Verify** and **Delete…**. We took the first repository away. The page said that the second one was connected, and the machine came back from it in 25 seconds.

If a piece of the first repository is damaged, a machine that starts from it takes that piece from the second one by itself. **Verify again** in the first repository also brings it back from there for good, and **Verify** in the second one takes it from the first.

### When the node is lost

This is what it is all for: the shop burned down, and you have a new computer and the paper with the recovery key. We did it with a new, empty server.

1. On the new node, [install Oxhive](01-install.md).
2. On the office, in **From other servers**, **Keys…**, press **Stop accepting…** for the old key, because whoever has the old node could use it. The copies stay.
3. Still there, **Add…** with **the same name**, `shop-site`. The new code opens the same folder.
4. On the new node, **Set up…**, **Far away…**, and paste the code. Open **There are already copies of this server there**, and write the recovery key. Without it the page answers **There is already a repository there: give its passphrase or its recovery key to use it, or choose another folder**.
5. **Open** shows all the backups. **Restore…** the machine, and start it.

Ours was back with its number, its orders and its invoices. It took 33 seconds for 3 GiB of data, but both servers were in the same computer, so that figure says nothing of a real line. Divide what the machine has by the speed of yours, now **downwards**: 3 GiB with 100 Mbit/s are more than 4 minutes, and 240 GiB almost 6 hours.

What does not come back like this is what is not in the backup of a machine: the users of Oxhive, its networks, its locations and its rules. [A plan of backups](35-a-plan-of-backups.md) has a sheet to write them down.

You can also [go on in the office](33-another-site.md), which already has the copies. It is quicker, because nothing has to travel.

## What goes wrong

The first messages come behind others, such as *Second copy:*. Here is only the part that says what happens.

**…the storage cannot be reached: io: Connection refused.** The other server is off, or its port is closed. The backups here go on. When it comes back, what is missing is copied within the hour, or at once with **Copy now**.

**…the storage refuses it with this key (403 AccessDenied).** When you delete, it is what a key that only adds must do: delete old copies on the other side. When you copy, somebody pressed **Stop accepting…** there, or took the key away: it needs a new code.

**Not connected**, with a drive. It is not mounted, or it is another drive. Do not press **Create another…** if it is only out of its place: that starts an empty one.

**The drive of … does not answer. What was copied is kept, and the rest is copied when it answers.** Or, while it lasts, **Its drive does not answer**, with the time since when. It is a drive of the network, and the
computer that has it is off, or there is a cable out. A disk that is dying does it too. See that the other computer is on and that the node reaches it, with `ping`. You do not have to do anything here: Oxhive waits 3 minutes, gives that attempt up, and goes on
from where it was when the drive answers. Meanwhile the backups are made as always.

**That is not a whole code: copy it again.** Part of the code was left out. It begins with `oxhive-copies:` and has several lines.

**… servers cannot send copies: the program that receives them (oxhive-far) is not running**, on the other server. It is the module `far` of `/etc/oxhive/oxhive.toml`. The [logs](80-find-a-fault.md) say why it does not start.

**The second copy is on the same drive as the first, or its drive is not mounted: a broken drive would take both.** Mount the drive, or choose another folder.

**…there is not enough free space in the destination: delete old copies there or use a bigger drive.** It is of a drive or a folder.

**…there is no space left in the storage.** The other server is full, or this one reached its **It can take at most**. Delete old copies there. To give it more, press **Stop accepting…** there, and make another code with the same name and a larger figure. Paste it in **Change…**.

## Try it

**1.** Disconnect the second place, make a backup, and connect it again. What does the page say each time?

<details><summary>Answer</summary>

While it is not there, the backup is made and verified, its **Second copy** is **Pending**, and above it says why. After connecting it, **Copy now** sends what was missing. In our trial that took less than a second, because there was very little.

</details>

**2.** You have 60 GiB of backups, and each day they grow by 1.5 GiB. Your line sends 10 Mbit/s. How long does the first copy take, and how long each day?

<details><summary>Answer</summary>

10 Mbit/s are about 1.2 MiB each second. The first: 60 × 1024 / 1.2 = 51 200 s, some 14 hours. Each day: 1.5 × 1024 / 1.2 = 1280 s, some 21 minutes. It fits. If each day took more than a day, the copy would never catch up.

</details>

**3.** Where do you keep the recovery key of the second copy, and why not in the shop?

<details><summary>Answer</summary>

It is for the day when the shop does not exist. Keep it in another place, and not only in the office either: whoever had both the copies and the key could read everything. At your home, or with somebody that you trust.

</details>

## Every function

| Function | Where | What it is for, and its limits | Who may use it |
|---|---|---|---|
| **Second copy**, **Set up…** | **Backups**, in the page of the node itself | Choose the place. One only | Administrator of everything, in the browser |
| **Change…** | The same row, far away | Another place, key, speed or rule. Empty fields leave what it has | The same |
| **Stop…** | The same row, far away | No more are copied. Nothing is deleted there | The same |
| **Create…**, **Create another…** | The same row | The encrypted repository, with its recovery key | The same |
| **Copy now**, **Cancel** | The same row | Send what is missing | Operator of everything |
| **Open** | The same row | The list of what is there | Whoever sees the whole node |
| **Restore…** | Menu of a copy | A new machine or container | Operator of everything |
| **Verify** | Menu of a copy | Reads all of it. The whole copy travels back | Operator of everything |
| **Delete…** | Menu of a copy | For good, if the key can. If the first repository still has it, it is copied again | Administrator of everything |
| **Why it is not copied…** | Menu of a backup | The reason | Whoever sees the machine |
| **From other servers**, **Add…** | **Backups** | A code for another server | Administrator of everything, in the browser |
| **Keys…**, **Stop accepting…** | The same row | Who sends copies here, and stop one. Its copies stay | The same |
| **How long they are locked…** | **Keys…** | For how many days nobody can delete what arrives. More count for what is there too | The same |
| **Go back to before that…** | **Open**, if something was deleted there | Puts back what somebody deleted or changed, where the place locks | The same |
| **Machines** | The same row | [Another site](33-another-site.md) | The same |

The fields of the place:

| Field | |
|---|---|
| **Where** | **Another Oxhive server** or **S3-compatible storage** |
| **Code** | The one that the other server gave |
| **Address**, **Bucket**, **Folder in the bucket**, **Region**, **Key**, **Secret** | Those of the storage |
| **Certificate of its own** | In PEM, if no known authority signed it |
| **Send at most** | MiB per second, for what goes out. Empty is no limit |
| **Slow down what comes back too**, **Read at most** | MiB per second, for what is read from there: restoring and verifying. Empty is no limit |
| **Nobody can delete them for** | Only in S3-compatible storage with Object Lock. Up to 365 days. It cannot be taken back for what is copied |
| **Copies of what is deleted here** | **Stay there for ever**, or **Stay as this rule says** |
| **Their passphrase or recovery key** | If there are already copies of this server there |
| **Go back to what there was before** | Only if somebody deleted or changed them, where the place locks. The page offers the dates, in the hour of your computer |

And those of a server that sends copies here:

| Field | |
|---|---|
| **Name of that server** | Its folder. From 3 to 63 lowercase letters, digits and hyphens |
| **Name or address by which it finds this node**, **Port** | What goes in the code. 8190 by default |
| **It can take at most** | GiB. Empty is no limit |
| **It can delete old copies** | Without it, its key only adds |
| **Nobody can delete them for** | Days during which this node lets nobody delete what arrives |

## To know more

- [Copies far away](../PROTECTION.md#copies-far-away): how a cut is survived, what each storage does, and what was measured.
- [The program that receives them](../../crates/oxhive-far/README.md): how to use it by hand.
- Next: [Another site](33-another-site.md).
