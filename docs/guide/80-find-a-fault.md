# Find a fault

[Español](es/80-find-a-fault.md)

At the end of this chapter you will be able to start from what somebody tells you ("the web is down", "it is slow",
"I cannot get in"), reach the cause without guessing, and know what may be touched on the way and what may not.
You need to know what a node, a machine, a location and a backup are ([the ideas](00-ideas.md)). The parts about several
nodes ask for [several nodes](60-several-nodes.md) and [high availability](62-high-availability.md).

If something is broken right now, go to [Start here](#start-here) and leave the rest for a quiet day.

Oxhive was tried for this chapter on a node of tests. What was not tried there says so at the beginning of its part. It was read in the program and in its [technical pages](../).

## The idea: find the layer first

Between a person and the data of a machine there are several layers. Each one rests on the one below, and a fault
in one of them shows up in all those above. Most of the time lost with a fault goes in repairing a layer that was well.

![Six layers from you down to the node, with an arrow that goes up: a fault below shows in all those above](img/80-layers.svg)

Two facts about Oxhive avoid many mistakes:

- The machines do not need Oxhive to go on running. The page, the alerts and the backups are done by separate
  programs, the *services*. If all of them stop, the machines that were on stay on. So "the page does not open" and
  "the machines are down" are two different faults until you have checked both. There is one exception, and you chose it: a machine
  [protected by high availability](62-high-availability.md) is ended when nobody can say any more that it is the only copy.
- Not known is not the same as broken. When Oxhive cannot see something, it says so: *Not reachable*, *Not
  known*, *There is no news of it*. A machine on a node that does not answer may be working perfectly. Do not start a copy of it
  somewhere else until you have made sure that it is off: two copies that write to the same disk destroy it.

### Five questions, always in the same order

1. What exactly does not work, and for whom? "The web is down" may be the web, the name, the network of one office or
   one browser. Try it yourself, from another place if you can.
2. What does Oxhive already say? The first page puts what is wrong at the top, with its reason and a button that is usually the
   cure. Read the whole sentence. Many faults end here.
3. What still works? Another machine on the same node, on the same location, on the same network. If the neighbour works, the
   layer that they share is probably well.
4. What changed, and when? **Tasks** has the last 200 things done on each node, and **Audit**, in **Users**, who did what before that. The
   graphs of the machine show the minute in which it began.
5. What single thing would tell two causes apart? Do that, look, and only then the next. If you change
   three things and it works, you do not know what was wrong, and it will be back.

Write down the time and what you do. At three in the morning nobody remembers it, and in the next fault it is worth more than any manual.

### What not to do meanwhile

| Temptation | Why not |
|---|---|
| **Force stop** a machine that is paused because its location is full | It is paused so that nothing is lost. What its system had not written yet goes with a force stop. Make room and resume it. Only if its drive returned an error does it have to be stopped like that |
| Delete old backups or snapshots to make room | It may be what you need in an hour. Move something, or add space |
| Restart the node "to see" | It erases the traces, and it turns one machine that fails into all of them stopped |
| Start the machine from its backup on another node while the first one does not answer | It may still be running. See [High availability](62-high-availability.md) |
| `systemctl kill oxhive` | It reaches every process, the machines too. To restart the services use `systemctl restart oxhive`: the machines stay on. Those protected by high availability end only if it takes more than some 15 seconds to come back |
| Delete files in the data folder | Oxhive cleans up what is left over by itself. A file that seems lost may be the only copy of a disk |

## Start here

![Four questions, on the page, the entry, the first page and the machine, that lead to the parts of this chapter](img/80-start.svg)

| What you see | Go to |
|---|---|
| The page does not open, or says *No connection to Oxhive* | [1. The page does not open](#1-the-page-does-not-open) |
| It opens, but does not let you in | [2. I cannot get in](#2-i-cannot-get-in) |
| A machine is off, or does not start | [3. The machine is off](#3-the-machine-is-off-or-does-not-start) |
| A machine is paused and you did not pause it | [4. The machine is paused](#4-the-machine-is-paused-by-itself) |
| It is on, but the screen shows no system | [5. It is on and its system does not start](#5-it-is-on-and-its-system-does-not-start) |
| It is on, and nobody reaches it | [6. Nobody reaches the machine](#6-nobody-reaches-the-machine) |
| It is on, and slow | [7. It is slow](#7-it-is-slow) |
| A location is full, or not available | [8. Storage](#8-storage) |
| A backup failed, or there is none | [9. Backups](#9-backups) |
| A machine does not move to another node | [10. A move that does not go](#10-a-move-that-does-not-go) |
| A node does not answer, or the cluster has no majority | [11. Nodes and cluster](#11-nodes-and-cluster) |
| Something says that a service does not work | [12. A service that fails](#12-a-service-that-fails) |

![The first page, with one problem at the top, its reason and a button](img/80-problem.png)

### Where to look

| Where | What it tells | How long it is kept |
|---|---|---|
| First page | What is wrong now, the worst first | Now |
| Page of the machine | Why it is off or paused, when it was last on, its last backup | The reason, while its last start or stop is among the last 200 actions |
| **Tasks** (Alt+A) | Each thing that was done, whether it failed and with what words | The last 200 of each node |
| **Audit**, in **Users** | Who did what, also long ago | See [the audit log](54-audit.md) |
| **Use** of a machine or a node | Processor, memory, disk and network: the average and the highest | One year |
| **Nodes**, **Services** | Whether each service runs, how many times it restarted and how it ended the last time | Now |
| **Nodes**, **Logs** | What every service, every machine and the system said, together and by time | 10 MiB for each service, and 3 older copies |
| **Alerts** | What began, when, and what nobody is watching | While it lasts |

In **Logs**, choose first the machine or the service, and then **Only problems**. That filter goes by the words of each line and may
leave some out, so take it off before you decide that there is nothing. If part of the logs could not be read, it is said above the
list: an empty list is only good news without that line.

When the page does not open, the same is in the node:

| In a terminal of the node | What it tells |
|---|---|
| `systemctl status oxhive` | Whether the services are started |
| `oxhive status` | The state of each service, how many times it restarted and its last exit |
| `tail -n 50 /var/lib/oxhive/logs/vm.log` | What the service of the machines said last. Each service has its own file there |
| `journalctl -u oxhive -n 50 --no-pager` | What the one that starts the services said |
| `cat /var/lib/oxhive/vms/100/qemu.log` | What QEMU, the program that runs a machine, said of machine 100. It begins again at each start |

These are the places of a node [installed from the image](01-install.md#where-everything-is). With another data folder, the logs are inside it.

## 1. The page does not open

![Three questions, from the node to your browser, that tell whether the service, HTTPS or the way between them fails](img/80-no-page.svg)

Ask on the node itself, which takes the network out of the question:

```sh
python3 -c "import urllib.request as u; print(u.urlopen('http://127.0.0.1:8080/healthz').read().decode())"
```

```text
ok
```

If it answers `ok`, Oxhive works. If it ends with `Connection refused`, it does not. What fails is the way from you to it:

- You use port 8080 from another computer. That port only answers on the node. From outside, it is HTTPS on the port 8443
  ([two doors](01-install.md#two-doors)), and the address begins with `https://`.
- The browser waits and gives up. Something in between drops it: the firewall of the node or of the network. `ss -ltnp` on the node shows which
  ports are being listened to. If 8443 is not there, somebody changed it. If it is there with `*` or the address of the node, the fault is outside Oxhive.
- The browser says that the certificate is not trusted. The certificate that Oxhive makes for itself gives that warning the first time, and again
  when it is replaced, a month before it ends. Compare the fingerprint with the one on the screen of the node. If it is another one, do not go
  on: somebody may be in the middle.

If there is no answer, look at `systemctl status oxhive`:

- *inactive*: somebody stopped it. `systemctl start oxhive`.
- *active*: the one that starts the services works, and the service of the machines does not. `oxhive status` says how it ended, and the last lines of `vm.log` say
  why. Go to [12. A service that fails](#12-a-service-that-fails).

If it was open and now there is a line above, it says *No connection to Oxhive since 10:42. This is how it was then. Machines do not need this connection to run.*
What you see is old and says from when. The page connects again by itself. *The server is taking long to answer* is a different thing: it answers, but
the node is busy or one of its drives is. Go to [7. It is slow](#7-it-is-slow), for the node.

## 2. I cannot get in

Tried: the wrong password, the wait after eight of them, and the change of password. The rest of the table was read in the program.

| What it says | Cause | What to do |
|---|---|---|
| *Wrong user or password* | It is that, or the user is disabled. It does not say which, so that nobody can find out from outside who has a user here | Ask another administrator to look at your user in **Users** |
| *Too many attempts; wait a few minutes* | 8 failures from the same address in 5 minutes. Behind a proxy everybody has the same address, unless it is on [the list](../ACCESS.md#behind-a-proxy) | Wait 5 minutes. If nobody was trying, look in **Audit** at who was |
| *Wrong code, or already used* | The code of the second factor. Each one works once, and depends on the time | Wait for the next one. If none works, compare the clocks of the phone and of the node: `timedatectl` |
| *Passkeys work only over HTTPS and at a name, not at an address like 192.0.2.1* | You opened the page by its address | Open it by its name |
| *Session expired* | The session ended, or your user changed | Get in again |
| *Your account of the directory has no access here. Ask an administrator* | The company directory knows you, but no rule gives you access | An administrator adds the rule in **Users**, **Directory** |

If the company account fails for everybody at once, the fault is almost never yours: the provider, its certificate or the clock of the
node. An administrator with a password can always get in, and **Check**, in **Company account** and in **Directory**, says in words what is wrong.

The page where one signs in has the same under **I cannot log in**.

If nobody can get in: with root in the node, the password of a user can be changed. Oxhive has to be stopped meanwhile. The machines go on running,
except those protected by high availability: put the node in maintenance first or accept that those will start on another one.

```sh
systemctl stop oxhive
runuser -u oxhive -- /usr/lib/oxhive/oxhive-vm --data /var/lib/oxhive passwd --user admin
systemctl start oxhive
```

It asks for the new password twice, and shows nothing while you type. `--drop-second-factor` also turns off the second factor of that user, for whoever lost the phone and
the recovery codes. The API tokens of the user stop working. It is written in the audit log.

## 3. The machine is off, or does not start

Open the machine. The first thing on its page is why it is off:

| Title | What it means | Next |
|---|---|---|
| *Shut down* | Somebody asked for it. It says who and when | Ask that person before you start it |
| *Stopped by force* | The same, without giving the system time to close its files | Start it, and look at whether its system repairs something |
| *It stopped by itself* | Nobody asked for it here. It was shut down from inside, or QEMU failed | Below, *It stopped by itself* |
| **The node ran out of memory**, **It took too much memory** or another one like them | The system ended it, nearly always for its memory | Below, *The system ended it* |
| *It could not start* | The start failed, and the reason is there | The table of messages |
| *It starts by itself soon* | The node started a moment ago, and its turn has not come | Wait |
| *Off in this site* | It is a copy of a machine of another site | [Another site](33-another-site.md). Do not start it without reading that |
| *It is a template* | Templates do not start | [Templates](11-templates-and-cloud-init.md) |
| *Off* | Oxhive keeps the last 200 actions, and the one that stopped it is older | **Audit** goes further back |

### It could not start: what each message means

Tried: the port in use, the disc that does not exist, the location that is not connected, the disk that is missing, and the lack of memory. The rest was read in the program.

| Message | Cause | What to do |
|---|---|---|
| *Host port 2222 is in use* | A port published by this machine is taken in the node, by another machine or another program | `ss -ltnp` says by whom. Change one of the two |
| *Another running machine has the same network address, …* | Two machines with the same card address, usually a copy made with the address of the original | Shut the other one down, or restore the copy with a new address |
| *ISO debian.iso does not exist* | The disc in its drive is not in this node. It is also said when you save its settings | Take the disc out in its settings, or upload it again |
| *X is not connected: it is expected in …* | The drive of the location is not mounted, or another one is in its place | [8. Storage](#8-storage) |
| *X does not answer. If it is a network drive, check the connection and the server that shares it* | The server of the drive or the network to it | [8. Storage](#8-storage) |
| *Disk 0 is missing. It was expected at …* | The file is not in its place, and the location is connected | Do not create an empty one with that name. Look for who moved it; if nobody knows, [restore](31-restore.md) |
| *Disk 0 needs the disk of its template, which is missing* | It is a linked copy, and its base is not there | The log of `vm` says where it was expected. Put it back: without it the disk of the copy is of no use |
| *Disk 0 is still arriving from a backup: wait until it is here* | It is being restored | Wait. **Tasks** shows how far it is |
| *Other machines are linked to this one and use its disks* | If it started, it would change the base of the others | Make a full copy of it and start that one |
| *The settings that were waiting for this start cannot be used: …* | Somebody left a change for the next start that is not possible | Correct it in its settings, or **Forget the change** |
| *The network module (oxhive-net) is not running on this node* | The machine is on a network of the node, and the service of the networks is off | `systemctl start oxhive-net` |
| *This machine was handed over to another node and it is not known whether it runs there* | A move was cut in the worst moment | Do not look for another way to start it. [10. A move that does not go](#10-a-move-that-does-not-go) |
| *QEMU exited on startup: …* | QEMU did not accept something. What follows are its own words | Below |
| *QEMU did not answer after starting* | 20 seconds without an answer. The node is overloaded, or a drive hangs | [7. It is slow](#7-it-is-slow), for the node |

After *QEMU exited on startup*, *The confinement of Oxhive refused it memory that is written to and run at once* means that QEMU or one of its libraries changed, usually with an update, and now asks for something that the [walls of a machine](55-hardening.md) forbid. Undo that update.

Otherwise, the end of the sentence is what counts. *cannot set up guest memory: Cannot allocate memory* means that the node does not have what the machine asks for: shut
something down or give this one less. *Failed to get "write" lock* means that another process has the disk open. If it is a network drive, it may be another
node: do not remove the lock, find out who has it. After a node dies, an NFS server keeps its locks for a while (90 seconds on Linux, by default), and the start works when that has passed.

### It stopped by itself

The first page says it, with **Start** beside it, for a day or until it is started.

1. Look at the screen of the machine after starting it. A system that shut itself down for an update or for a schedule leaves it in its own log.
2. Look at the log of the machine in **Logs**. If QEMU failed, its last words are there. Look before you start it again if you can, because the log
   begins again at each start.
3. Look at the graph of the node at that minute. Memory at the top points to the next case.
4. If it happens again without a reason, look at the drives (**Storage**, **Drives**) and at the memory of the node. Faults that jump from one machine
   to another with no order are usually hardware.

If it is meant to be off, press **It is meant to be stopped** in its alert, and it will not be reported again until it has been on.

### The system ended it

When a node has no memory left, its system ends the program that suits it best, and that is nearly always a machine. The page of the machine says which of these it was, and the reasons ask for different things:

| The page says | What happened | What to do |
|---|---|---|
| **The node ran out of memory** | There was none left, and the kernel of the node chose this machine. It may not be the guilty one | Below |
| **The node was running out of memory** | The same, a little earlier: `systemd-oomd`, a service that some systems have, did not wait until there was none | Below |
| **It took too much memory** | Only this one went over its own ceiling, which is well above its memory. The others were not touched. A healthy machine never does it | Keep its log, start it, and if it happens again, report it as a fault |
| **There was no memory left for it** | Somebody gave Oxhive as a whole a limit in `systemd`, and it was reached | Raise that limit, or shut something down |
| **It was ended from outside** | Something that is not Oxhive ended its process, and nothing says that it was for the memory | Who was in the node at that time? `journalctl --since` with the hour tells what else happened |

If it was the memory of the node:

1. Read on in the same place. It says how much was in use just before, the machines that had most of it, and how much everything else in the node had. If that last figure is the large one, the fault is not in the machines:
   look for that program with `top`.
2. Make room before you start it again: shut down or move a machine, or give one less memory. If you only start it, it will happen again.
3. Mark as [critical](13-priorities-and-limits.md) the machines that must be the last to go.

The alert is *The system stopped machine web for lack of memory*. It does not end when the machine is back, because one that falls every hour and starts again in seconds would go unnoticed. It says how many times it happened.
When you know why, choose **I have seen it** in its menu.

### The system ended Oxhive

`systemd-oomd` ends whole groups of programs, and the one of the services of Oxhive is one more. The image does not bring it, so this only happens if somebody installed it. Then the page stops answering, the system starts the services again, and you have to log in again. The machines go on: they
are not in that group. This says whether it was that:

```sh
journalctl -u systemd-oomd --since -1h | grep Killed
```

A line with `/oxhive.service/manager` is Oxhive, and one with `/oxhive.service/machine-100` is machine 100. Look for who had the memory, as above.

This was not tried yet, and neither were the sentences of *The system ended it* about the memory of the node.

## 4. The machine is paused by itself

The case of the full location was tried, and is [told below](#a-real-case-step-by-step). The others were not.

A machine that cannot write to its disk is paused, on purpose. Its system does not see an error, so it does not go on with half-written files.
Nothing more is lost while it is paused, and there is no hurry to do something rash. Read the reason: a full location and a drive that failed have different cures.

| The page says | Cause | What to do |
|---|---|---|
| *there is no space left in … for disk 0* | The location is full | **Move the disk…**, or make room, and then **Resume**. The page offers **Free space…** when no other location has room for the disk. The write that was pending is repeated. The place that the moved disk had may not be free until the machine is shut down |
| *the drive of disk 0, in …, returned an error* | The drive or its connection failed. The machine is not resumed, because the drive may have forgotten something that its system believes saved | See that the drive works ([8. Storage](#8-storage)), and then **Force stop and start…**. What its system was saving in the last moments may be lost, as in a power cut. A protected machine does it by itself |
| *disk 0, in location …, did not answer for more than 5 minutes, or gave an error* | The service that keeps the disks of a replicated location was away for longer than the machine waits. Nothing was lost | When **Storage** says that the location works again, **Resume**. The machine goes on where it was. If it is refused, it says why: it is not back yet, or it has to be stopped by force and started. A protected machine is stopped and started by itself |
| *disk 0 gave an error, and it is not known which one* | Oxhive was not listening when it was said, as when it is starting again. It was a lack of space, or the drive | If it was only full, make room and then **Resume**. If it was the drive, or you do not know, **Force stop and start…** |
| *one of its drives returned an error* | It is its disc drive, which is only read. Nothing is lost | See that the drive where the disc is works, and then **Resume** |
| *it is still running from its backup, which cannot be read now* | It was started directly from a backup, and that repository does not answer | Connect the repository. It goes on by itself |
| *a person has to settle its migration* | [10. A move that does not go](#10-a-move-that-does-not-go) | |

The service of alerts tells you before this happens: a warning goes out when less than 10% is free, or when at the present rate the drive will be full within a day.

## 5. It is on and its system does not start

Only the first case of this part was tried.

Open the **Screen**. What it shows says how far it got:

| On the screen | Cause | What to do |
|---|---|---|
| *No bootable device.*, or a line like `Shell>` | The firmware looked for something to boot and found nothing: there is no system on the disk, or not where it is looked for | Is there a disc in its drive? Is the disk before the network in the order of boot? A new machine without a disc has nothing to boot |
| It came from another platform, and the firmware finds nothing | It was installed with the other firmware | Change between BIOS and UEFI in its settings, with the machine off ([import](16-import.md)) |
| It starts to boot and says that it cannot find its disk (*unable to mount root*, *INACCESSIBLE_BOOT_DEVICE*) | The system has no driver for that kind of disk | If it came from an image, import it again with **Disk bus** on *SATA, most compatible*, which is what the dialog offers. A disk that already exists can also be changed, with the machine off: **Change to SATA…** in its menu. For Windows, [its chapter](15-windows.md#move-the-system-to-virtio) says how to go to VirtIO. If neither helps, start from the disc of that system and add the VirtIO driver with its repair tools |
| *Secure Boot* refuses it | What starts is not signed by somebody that the firmware trusts | Turn Secure Boot off for that system, or use a signed one |
| It asks for the recovery key of BitLocker | The TPM of the machine is not the one that closed the disk: it is a copy, or it was restored with another | It needs the recovery key. It cannot be avoided, and that is its purpose |
| A black screen, and the processor works | It may be repairing its disk, or it lost its video driver | Wait some minutes and look at the graph of the disk. **Text console**, if it was started with one, may show more |

If nothing helps, start another machine from its last backup without touching this one ([restore](31-restore.md)). If that one starts, the difference is
what changed since then.

## 6. Nobody reaches the machine

![Four questions from inside the machine outwards: its address, its gateway, its service and the rules of Networks](img/80-no-network.svg)

With the [guest agent](10-machines.md#the-guest-agent), the page of a machine says in **Addresses** when a card has none: who had to give it one, and where to look. If it has one and does not answer, go on here. This part was not tried here.

Work from inside outwards, with the **Screen**, which does not need the network of the machine:

1. Does it have an address? `ip address` on Linux, `ipconfig` on Windows. If there is none, or it begins with `169.254.`, nobody gave it one:
   look at whether the card is connected to the network that you think, and whether that network gives addresses (**Networks**). If somebody replaced its card or the machine was copied, a system may be
   waiting for a card that no longer exists.
2. Does it reach its gateway? `ping` to the address that `ip route` shows after `default via`. If it does not, the fault is in that network: another VLAN, the wrong network, a duplicated address.
3. Does the service listen? `ss -ltn` on Linux. A service on `127.0.0.1` only answers to itself: that is changed in the service, not in Oxhive.
4. Does the system of the machine let it in? Its own firewall is apart from the one of Oxhive.
5. Does the network of Oxhive let it through? Do not read rules: ask. **Networks** has the question, in **Why does this not arrive?**, with who, to whom and on what (`tcp/443`). It answers with each step, up to the one that stops it.

What is normal depends on how the machine is connected:

| Connected by | What is normal |
|---|---|
| NAT | It goes out, and nobody comes in except by its published ports. Those answer only on the node itself (`127.0.0.1`), not from other computers |
| Bridge | It is one more computer of your network. Oxhive does not filter it: look at your router and at the machine |
| A network of Oxhive | Nobody may begin a conversation with a machine until a rule says so. The machine can go out |

| The answer in **Networks** | What to do |
|---|---|
| *No rule allows it and inbound traffic is denied by default* | Add the rule: from which group, to which one and on what |
| *They share no network, and Oxhive does not take anything from one to another* | Connect both to a common one, or put a router between them |
| *The network X is not connected to anything outside, so nobody gets in from there* | It is a private network. It needs a VLAN of a physical card, or another card for the machine |
| *The protection of the card stops it (this machine may not serve DHCP)* | You asked about `udp/68`, with which addresses are given. If that is the work of the machine, choose **Allowed** in **Serving DHCP**, in its card. In a network where Oxhive gives the addresses it refuses: there would be two that give them |
| *Not known*: *Rule 'X' covers only some of the IPs the machine may use; give it fixed IPs* | Fix its address in the card |
| *Not stopped by Oxhive* | Oxhive lets it through. The fault is in the machine, or beyond the node |

**Networks** answers for the addresses that the machine should have. If it uses another one, the answer may be *Not stopped by Oxhive* and nothing passes. If the machine is a router or has machines inside, choose **Off, it is a router** in **Spoofing protection**, in its card.

At the top of **Networks**, *The node is not as it was decided* means that somebody or something changed the network of the node by another way. **Repair** puts it back.
If a change of networks went wrong and nobody confirmed it, it undoes itself within a minute. Wait for that before you go to the room of the servers.

Sometimes it fails only now and then, or only with big things. Pages that begin and do not end, SSH that connects and hangs when a list is long: suspect the MTU, the largest packet
that fits. It happens in networks between nodes and in tunnels. Try `ping -M do -s 1472 ADDRESS` and go down until it passes ([MTU](40-network-ideas.md)).

## 7. It is slow

The page of a machine says by itself what holds it back, if it lasts more than 15 seconds: all of its processor in use, a limit that somebody set, the other machines of the node, or little memory. Below is the button for it. It does not look at disks nor at the network: for those, go on here. This part was not tried here.

"Slow" is almost always one of four things that ran out: processor, memory, disk or network. The graphs of the machine say which in a minute. Open its page and choose the day,
so that you see how it was before too.

![Four questions, on processor, memory, disk and network, that lead to who uses up each one](img/80-slow.svg)

- Processor at the top. Look inside for which program it is (`top`, Task Manager). If the work is real, give it more cores. In **Priority, guarantees and limits**, two lines tell you whether
  the fault is inside or outside:
  - *At its limit*: it is stopped by a limit that somebody set. Raise it or take it off.
  - *Waiting for the processor*: it wanted to work and the node was busy with others. More cores will not help it, and may make it worse. Move something to another node,
    or give the important one more priority.
- Memory. The graph shows what the machine takes from the node, not what its programs use, and Linux takes all it is given for its caches. So look inside: `free -h`, column *available*, and whether it uses swap. If it
  swaps, the graph of the disk will be high as well: the disk is not the cause but the consequence.
- Disk. Look at **Latency**, not at the speed. A little traffic with a high latency means that the drive cannot do more. Compare it with another machine of the same location: if both suffer, it is the
  drive. **Storage**, **Drives**, says whether it is wearing out, and **Tasks** whether a backup or a copy is running now.
- Slow for a reason that Oxhive knows. While it is moved, a machine that writes faster than the network copies is slowed down, and its page says how much. A disk that changes location puts a
  limit to its writes. A machine that was started from its backup is slower until its disks arrive.
- Everything on the node is slow. Look at the page of the node, at the same four things. A processor that cannot do hardware virtualization, or a node that does not have it turned on in its firmware, also makes everything slow from
  the first day: `ls -l /dev/kvm` has to show a file. Without it, QEMU imitates the processor by software. Oxhive starts the machine all the same.

Before you call something slow, have a number from when it was well. That is what the graph of the year is for.

## 8. Storage

**Storage** says it above, with the location and the reason. Tried: the full location, and the one whose drive is not mounted.

| What it says | Cause | What to do |
|---|---|---|
| *Location fast is not connected: it is expected in /mnt/fast, and its mark is not there. Mount its drive and try again* | The folder is there and the mark of the location is not: the drive is not mounted, or it is another one | `findmnt /mnt/fast` says nothing if it is not mounted. Mount it and wait a few seconds. Do not copy the mark from another place: it is what prevents writing in the empty folder of a missing drive |
| *X does not answer. If it is a network drive, check the connection and the server that shares it* | The server or the network | Try from the node: `ping`, and then the server itself. The location comes back by itself |
| *… is running out of space* | Less than 10% free, or full within a day at the present rate | **Free space…**: release what the machines deleted, move a disk, delete snapshots that nobody needs |
| *… is running out of files* | It has space, but its file system was made for fewer files than there are. Usually many small ones, of something else in the same drive | `df -i` says how many are left. Find the folder that has them, delete or move what is not needed, or make the file system again with more |
| **Volumes without a machine** | There are volumes that no machine of this server uses | Look at what they are before deleting. They may be from a copy of the data folder |

Disks may add up to more than there is, because they take up space as they are written. **If disks fill up** says how much would not fit. If that figure is not zero, the
warning of space is part of the installation: make sure that it reaches somebody.

A drive *About to fail* is the case in which order matters: first a backup, then move the disks away, and then replace it. *Not known* is neither good nor bad, and
says why. A drive can also die without any warning ([health of the drives](23-health-of-the-drives.md)).

## 9. Backups

If a backup fails, the machine goes on: *The backup failed; the machine was not affected*. What matters is how old the last good one is. Tried: the repository that is not there, and the damaged backup.

| What it says | Cause | What to do |
|---|---|---|
| *The backups are not in …: is that drive connected?* | The drive of the repository | Connect it. Do not create a new repository in the empty folder |
| *Its drive has not answered since …*, *The drive of … does not answer* | The drive is there, but whoever asks it something gets nothing back: a computer that is off, a cable, or a disk that is dying | Look at the other computer and the network. The copies go on by themselves when it answers ([what goes wrong](32-far-copies.md#what-goes-wrong)) |
| *The guest wrote as usual and lost nothing, but what it overwrote could not be kept for the backup* | The machine wrote more than there was room to set aside, or the data folder is short of space | Free space in the data folder, or do it at a quieter hour |
| *The backup is damaged in N places …* | What was read back is not what was written | Look at the drive first. What could be repaired was repaired already, and the message says where it was looked for. Make another backup, and only then delete the damaged one |
| *Machine X has no recent backup* | Automatic backups have not made a good one for one and a half intervals | **Tasks**, filter by the machine and *Failed* |
| *A disk of this machine is being moved: wait for it or cancel it* | Two things at once with the same disks | Wait. The next round tries again |
| *Consistent as after a power cut: the guest agent does not answer* | The machine did not put its files at rest for the copy | The backup is good for most systems. For a database, [make the agent work](30-backups.md) |
| *The last backup of machine X looks like an attack* | Many files changed into something that looks encrypted | Stop and read [after an attack](34-after-an-attack.md). No backup of that machine is deleted meanwhile |

A backup that nobody has restored is a hope. **Test restores**, in **Backups**, starts the last one without network and says how far it got.

## 10. A move that does not go

This part was not tried here.

Before anything is moved, each node says every reason why it cannot be done, and nothing is touched. The usual ones:

| Reason | What to do |
|---|---|
| *It has snapshots, which would be lost: …* | Delete them, or keep the disks where both nodes see them |
| *The processors are different: … here and … at the source* | The machine has all that its node has, so while it runs it needs exactly the same. Move it switched off, or choose [another kind of processor](10-machines.md#kind-of-processor) and switch it off and on once |
| *It has an older version of Oxhive …* | Update that node first |
| *Not enough memory* or *Not enough space* | Another node, or make room |
| *Bridge br0 does not exist*, *ISO … is missing* | The other node does not have what the machine uses. Create it there, or take the disc out |
| *The machine is protected here by high availability* | It is moved by [maintenance](63-maintenance.md), and not by hand |

If it began and failed, the machine is where it was: *The machine changes its memory faster than the network copies it* asks for a quieter hour, for a longer pause or for moving it switched off.

*A person has to settle its migration.* This is the only case in which Oxhive does not know where the machine is, and it says so instead of guessing: the nodes stopped hearing
each other just as the machine changed hands.

1. If you can bring the other node back, do that and nothing else. Both nodes talk, and it settles itself.
2. If not, go to that node, or to its remote power, and make sure that it is off and that nobody will start it with that machine inside.
3. Only then press **Decide**, on the page of the machine.

> **Careful.** Bringing the machine back here while it runs there gives you two machines with the same data that go different ways, and no program can join them again.

## 11. Nodes and cluster

This part was not tried here.

When a node does not answer, its machines are shown as *Not reachable*, as they were and since when.

1. Is it only the page? Try to reach one of its machines. If they work, the node works, and what fails is the connection between the nodes or its Oxhive: tree 1, there.
2. Is it the network? `ping` from another node, and from a third one if you have it. If only one does not see it, the fault is between those two.
3. Is it off or hung? Its remote console or its screen tells you. If it is hung, note what is on the screen before you restart it.

*The cluster has no majority. Too many of its nodes do not answer, so it cannot decide anything. Machines keep running.* Those that are not protected do not notice, and can be started and stopped.
The protected ones stop, because from the inside nobody can tell a cut from a failure, and start again when there is a majority. The cure is to
bring back enough nodes: two of three, three of five. There is nothing to repair in the ones that work.

*The disk of X is too slow for the cluster*, or *The cluster does not save changes.* Each decision has to be written on the disks of the nodes that vote. The warning comes when a write takes 0.25 seconds or more, for a minute. Up to 0.4 seconds the cluster keeps working. Find what
keeps that disk busy, or put the data of the cluster on another one.

When a machine did not start on another node, **Availability** has the reason beside each machine, also before anything fails:

| Reason | What to do |
|---|---|
| *Disk 0 is in the data folder of this node, which no other node sees* | Move it to a location that others also have |
| *It has a TPM, and its keys are only on this node* | It can be moved by hand, but it does not start by itself elsewhere |
| *This node does not have the storage location of disk 0* | Connect it there too |
| *Disk 0 cannot be opened to write: …* | Oxhive has to run as the same user number on every node |
| *This node and X have the same host name for the NFS server* | Give each one its own name, and restart them |
| *Too few nodes would be left to decide it* | With what is on now, one more failure leaves no majority. Bring back the node that is missing |
| It is not in the list of protected machines | A cluster does not protect by itself. Each machine is [protected one by one](62-high-availability.md) |

## 12. A service that fails

**Nodes**, **Services**, or `oxhive status` in the node. One that ends is started again by itself, waiting a little longer each time. After five failures in ten minutes it is *Failed*, and it is
tried again every five minutes.

This is what is seen when `vm` ends suddenly. On a node of tests its process was killed, and `oxhive status` was asked at once and again six seconds later:

```text
MODULE               STATE          PID   RESTARTS  LAST EXIT
vm                   backoff          -          0  exited by itself (signal: 9 (SIGKILL))

MODULE               STATE          PID   RESTARTS  LAST EXIT
vm                   starting    361838          1  exited by itself (signal: 9 (SIGKILL))
```

The machine that was on did not notice, because it was not protected by high availability: inside it, `uptime` went on counting. What is worth looking at in this table is **Restarts**. A service that is *Running* and has restarted forty
times has a fault, although it looks well when you look.

| Service | What stops working without it | What goes on |
|---|---|---|
| `vm` | The page, the API, backups, starting and stopping | The machines that are on, except the protected ones |
| `watch` | Alerts and messages. Nobody is told of anything | Everything else |
| `advice` | Forecasts and costs | Everything else |
| `cluster`, `ha` | Starting machines elsewhere. The protected machines of that node end within 20 seconds | The machines that are not protected |
| `oxhive-net` | Changes of networks, new addresses, and starting machines on those networks | The traffic of the machines that are on, with the rules that there were. After a day they may lose their address |
| `oxhive-node` | The health of the drives and the messages of the system | Everything else |
| `oxhive-shares` | Connecting network drives | What was connected |

`cluster` and `ha` are services of a cluster. The last three are services of the system: `systemctl status` of each one.

If it is `vm` that does not start, the last lines of its log say one of these things:

| It says | Cause | What to do |
|---|---|---|
| *another Oxhive is already using this data folder* | There are two, usually one started by hand | Close that one |
| *Address already in use* | Another program has its port | `ss -ltnp` says which |
| The name of a file, such as `users.json` or `locations.json`, that cannot be read | It is damaged, or from a later version. It does not start because it would not know who may come in, or which disks are its own | Do not delete it. Bring it back from a copy of the node, or install the version that wrote it |
| *No space left on device* | The drive of the data folder | Make room outside `vms`: old packages, logs of the system |

One machine with a damaged file does not stop the others: it stays in the list as *cannot be read*, with the file and what can be done.

## Every alert, and where it leads

These are all the alerts that the service `watch` gives. Something has to last a while before it is told, so that what comes and goes does not wake anybody. The page can show a problem before its alert is sent.

| The alert says | It has lasted | Go to |
|---|---|---|
| *Machine X stopped by itself* | 30 seconds | [Part 3](#3-the-machine-is-off-or-does-not-start) |
| *Machine X was ended by the system or from outside* | 30 seconds | [Part 3](#3-the-machine-is-off-or-does-not-start), *The system ended it* |
| *Machine X is halted by a disk error* | 30 seconds | [Part 4](#4-the-machine-is-paused-by-itself) |
| *Machine X is halted* | 30 seconds | Its system failed. Look at its **Screen**, note what it says, and restart it |
| *The drive of … is running out of space*, *… is not available* | 5 minutes | [Part 8](#8-storage) |
| *… is running out of files* | 5 minutes | [Part 8](#8-storage). It has space, but nothing new can be made there |
| *Drive X is about to fail* | At once | [Part 8](#8-storage). First a backup |
| *Drive X is wearing out* | 1 minute | [Part 8](#8-storage). Have another drive ready |
| *Machine X has no recent backup*, *Machine X has a damaged backup* | 1 minute | [Part 9](#9-backups) |
| *Some backups are unreadable*, *The backups cannot be read* | 10 minutes | [Part 9](#9-backups) |
| *The last backup of machine X looks like an attack* | At once | [After an attack](34-after-an-attack.md) |
| *Module X keeps failing* | 1 minute | [Part 12](#12-a-service-that-fails) |
| *Node X does not answer* | 2 minutes | [Part 11](#11-nodes-and-cluster) |
| *The cluster does not save changes*, *The disk of X is too slow for the cluster* | 1 minute | [Part 11](#11-nodes-and-cluster) |
| *The certificate of the page ends in … days*, *… has expired* | 1 minute | Browsers refuse the page when it ends. The alert says who has to renew it: you, or the node by itself. See [which certificate](01-install.md#which-certificate) |
| *Nothing keeps the clock of this node in time* | 30 minutes | [How the node should be](74-how-the-node-should-be.md), which says why. With the wrong time the codes of the second step, the certificates and the rules by hours fail |
| *The audit log cannot be written* | 1 minute | Usually its drive is full: [part 8](#8-storage). Until it can be written, nothing can be deleted and no permission changed |
| An alert that says *There is no news of it* | 2 minutes | Whoever measures it does not answer. It is not known whether it goes on: [part 12](#12-a-service-that-fails) |

If `watch` itself does not work, there are no alerts at all, and silence looks the same as peace. That is why **Alerts** also says what nobody is watching.

## A real case, step by step

The machine `db` keeps its data on a second disk, in a location called `fast`, on a drive of its own that was too small. Somebody loads 600 MB of
orders at eleven at night and calls: "the database hangs". This was done on a node of tests, and what follows is what it answered. Only the folder of the drive had another name. Commands that begin with `curl` go through the [API](72-automation.md); on the page
each one is a button, and its name is beside.

First, what exactly does not work. The page opens and you can get in, so the services are well. The machine is not off: it is paused, and nobody pressed anything. Its page gives the reason:

![The page of db, paused because the location fast is full, with the reason and the buttons Resume and Move the disk](img/80-paused.png)

```text
Paused: there is no space left in location fast for disk 1. Nothing was lost. Free some space there, or move the disk to another location, and then resume the machine
```

You are in part 4. Before touching anything, check that it is true, which costs one look. **Storage** says it, and so does the node:

```sh
df -h /mnt/fast
```

```text
Filesystem      Size  Used Avail Use% Mounted on
/dev/loop3      359M  351M     0 100% /mnt/fast
```

Now, what happens if you only press **Resume**, because it is late?

```sh
curl -X POST -H "Authorization: Bearer $TOKEN" $OXHIVE/api/vms/100/power/resume
```

The action ends well, and three seconds later the machine is paused again with the same sentence. It repeated the write, and there is still no room. No harm was done, but the cause is still there.

There is nothing in `fast` to delete, so the cure is to take the disk to a place with room: **Move the disk…**. It can be done with the machine paused. Here it goes to the data folder, which had 26 GiB free:

```sh
curl -X POST -H "Authorization: Bearer $TOKEN" -H 'Content-Type: application/json' \
  $OXHIVE/api/vms/100/disks/1/move -d '{"location": null}'
curl -H "Authorization: Bearer $TOKEN" $OXHIVE/api/tasks/7
```

It took 68 seconds on that node, which was busy with other things. The sentence of the pause stays on the page, because the machine has not tried again yet. Press **Resume**, and now it goes on:
the sentence disappears and the load of orders ends, as if nothing had happened.

"It works" is not the end. Three things are still to be checked:

1. That nothing was lost. Whoever loaded the orders had noted the checksum of what was sent. Inside the machine, `sha256sum /srv/db/orders.dat` gave the same one, and `df -h /srv/db` showed the 601 MB written. In your case it will be the
   database that says it: that it answers, and that the last order is there.
2. That `fast` has room again. In this case it did not: `df` still said 100%, although the disk was no longer there. The machine kept the space until it was shut down, and then it came back at once.
   If another machine uses the same location, shut this one down when nobody needs it, at a quieter hour.
3. That it does not happen again. The log of `vm` had said it from the day that the location was added: *Only … are free. When it fills up, the machines that write there are paused until there is space*. Nobody
   read it. So the last step is to make the alerts reach somebody ([every day](70-every-day.md)), and to look at **If disks fill up** in the other locations.

## When you ask for help

**Nodes**, **Logs**, **Report…** makes one text with the state of the node, its services, its drives and the last messages. Passwords are taken out, and names and addresses are
replaced by others that are always the same, so that it can still be followed. It is done by rules, so it may leave something: read it before you send it. Oxhive sends it to nobody.

Write with it: what should happen, what happens instead, since when, what changed before, and what you have already tried. With that, somebody can help you in one answer instead of ten.

## Try it

**1.** At nine, three people say that "the server is down". The page of Oxhive does not open for you either. The web of the company, which is a machine of that node, works. What is down, and what do you do first?

<details><summary>Answer</summary>

The page, and not the machines. The web is a machine and it answers, so the node, its network and that machine are well. Restarting the node would turn a fault that
nobody outside notices into a cut for everybody. Go to the node by SSH and [ask it there](#1-the-page-does-not-open): it separates "Oxhive does not work" from "I do not reach it".

</details>

**2.** The machine `db` is paused. Its page says that there is no space left in `fast`. A colleague suggests a force stop, and then deleting its snapshots. What do you answer?

<details><summary>Answer</summary>

That nothing is lost while it is paused, and a force stop would lose what the database had not written yet. First make room in `fast`: release the unused space of other machines, or move the disk to another location, which can be done with the
machine paused. Then resume it, and the write that was pending is repeated. Snapshots are deleted when you know that nobody needs them, and not because of the hurry.

</details>

**3.** `web` does not reach `db` on port 5432. Both are on, on the same network of Oxhive, and each one reaches the Internet. Where do you look, and in which order?

<details><summary>Answer</summary>

In **Networks**, ask whether `web` may reach `db` on `tcp/5432`. If it says that no rule allows it, that is the cause: in these networks the machines can go out, and nobody can come in without a rule. Add it from the group of
`web` to that of `db`. If it says *Yes*, Oxhive lets it through, and it is inside `db`: whether PostgreSQL listens on its address or only on `127.0.0.1` (`ss -ltn`), and its own firewall.

</details>

## To know more

- [Known limits](../LIMITS.md): something that looks like a fault may be written there.
- [Logs in one place](../LOGS.md), [health of the drives](../DRIVES.md) and [alerts](../../crates/oxhive-watch/README.md).
- [Storage locations](../STORAGE.md#when-it-fills-up-or-fails), when they fill up or fail.
- [Moving a machine](../MIGRATION.md#when-a-person-decides), when a person decides.
- [High availability](../HA.md#what-happens-when-something-fails), failure by failure.
- The next chapter, [disasters](81-disasters.md), is about what does not come back.
