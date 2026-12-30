# Containers

[Español](es/18-containers.md)

<!-- IMAGE: registry.example.com/wordjs:2.12.0 stands for the public name of the image. Replace it in the whole file. Not to be published before. -->

At the end of this chapter you will have a web and its database running in two containers, with their data kept apart, and
you will have lost the database and brought it back. You need a node with Oxhive ([Install it](01-install.md)), and to know what a container
is ([The ideas](00-ideas.md)) and what an address and a port are ([The ideas of networks](40-network-ideas.md)). You do not need to have used
containers before.

If you doubt whether you want a container at all, read [A container or a machine](19-container-or-machine.md) first.

## The idea

A container is made from an **image**. An image is a set of files with a note: which program to run, which ports it listens on, and in which
folders it keeps its data. You do not install anything inside. You download the image and say how much it may use.

![The files of an image are copied to the disk of a container, and its programs write their data in a volume that stays](img/18-image-container-volume.svg)

Three things have different lives, and most losses of data come from mixing them up:

| | What it has | When it ends |
|---|---|---|
| **Image** | The program, as its author published it | When you delete it. The containers made from it go on, because each has its own copy |
| **Disk of the container** | That copy, and whatever is written over it | When you delete the container |
| **Volume** | The data | Only when you delete the volume itself |

A new version of a program is a new container made from a new image. The old one is deleted, with its disk. The volume passes to the new
one. So what matters goes in a volume, always.

### Two kinds

- An **application** runs one program: a database, a web server. When the program ends, the container ends. Its images come from a
  **registry**, a server of images. Docker Hub is the best known.
- A **system** is a small Linux, such as Debian or Alpine, with its own services. You enter it and install things, as in a machine. It
  goes on until you shut it down.

### Who reaches it

![Five ways to connect a container, with who can start talking to it and where it goes out in each one](img/18-ways-in.svg)

A container that you have just made is behind **NAT**: it goes out with the address of the node, and nobody comes in. Two containers behind NAT do not
see each other either. To let somebody in there are two ways:

- **Publish a port.** What arrives at a port of the node goes to a port of the container. It is for whoever comes from outside.
- **A network of Oxhive.** The containers and the machines in it have an address there, and the firewall says who may reach whom.
  It is for what has to talk inside.

A container can have both, and the web of this chapter does.

### What a container does not do

> **Careful.** A container stays on its node. It cannot be moved to another one, running or stopped, and high availability does not start it
> elsewhere if the node is lost. If the node breaks, the way back is a backup restored on another node, by hand. What must go on by itself
> goes in a machine: [High availability](62-high-availability.md).

## Prepare the node

Containers come turned off, because they are less apart from the node than machines are. An administrator of the whole node turns them on from the page:

1. In **Overview**, press **New container…**.
2. The first time, it says what it turns on. Press **Turn on**. If you have a second factor, it asks for its code.

In a few seconds the window of the new container opens. Close it for now, because this chapter begins with a network. If that is off too, [**Networks** has its button](41-networks-of-a-node.md#the-first-time).

From then on containers start with the node. To turn them off, open **Images**, **Container images**, press the three dots above, and **Turn off containers…**. While there is one container, also one that is stopped, it is
not done, and it says which. The images and the volumes stay.

If something is missing on the node, `/usr/lib/oxhive/oxhive-box check` says what, in a terminal of the node.

## A web with its database

A small shop wants its web. It is made with WordJS, a program for making webs, and it keeps what is written in PostgreSQL, a database.

![Visitors reach the web by a port of the node. The web reaches the database by a network where a rule allows it](img/18-case.svg)

Only the web is reached from outside. The database has no way in except from the web, and only on the port of the database.

These are the names and addresses. Yours will be others: `192.0.2.10` is the node.

| | Database | Web |
|---|---|---|
| Name | `db` | `web` |
| Image | `postgres:16` | `registry.example.com/wordjs:2.12.0` |
| Address in the network `shop` | `198.51.100.20` | `198.51.100.10` |
| Port | 5432, only for the web | 3000, for everybody |
| Volumes | `db-data` | `web-data` and `web-uploads` |

You need two secrets that nobody can guess. Make them on any Linux, and keep them in your password manager:

```sh
openssl rand -hex 16
openssl rand -hex 32
```

The first is the password of the database. The second is the key with which the web signs its sessions, and WordJS wants it of 64
letters or more.

### 1. The network

1. Open **Networks** and press **New network…**.
2. **Name**: `shop`. **Reaches**: **Only this node**. **Addresses**: `198.51.100.0/24`. Leave the rest.
3. **Continue** shows what will be done on the node. Nothing has been touched yet. **Apply** does it.

The network is in the list, and its state is **Working**.

### 2. The database

1. In **Overview**, press **New container…**.
2. In **From**, choose **An application of a registry**. In **Name**, write `postgres:16`, and press **Continue**.
   Without the name of a registry, it is looked for in Docker Hub. The download shows how it goes. If you close the dialog, it stops, and the next
   time it goes on from where it was.
3. The second step already has what the image asks for. Change this:

   | Field | Write |
   |---|---|
   | **Name** | `db` |
   | **Connection** | **Network shop** |
   | **Address** | `198.51.100.20` |
   | **Keep /var/lib/postgresql/data in a volume** | Leave it marked. The volume will be called `db-data` |

4. In **Variables**, press **Add a variable** three times. This is how an image receives its settings, and the page of each image says which
   ones it knows.

   | Variable | Value | **Secret** |
   |---|---|---|
   | `POSTGRES_USER` | `wordjs` | |
   | `POSTGRES_DB` | `wordjs` | |
   | `POSTGRES_PASSWORD` | The first secret | Marked |

5. In **Automatic start**, leave **Start** in **Together with the node** and **Order** in `0`, and write `10` in **Then wait**. When the node starts, the
   database goes first, and the web has it ready ten seconds later.
6. Leave marked **Start again if it ends by itself** and **Start it now**. Press **Create**.

![The second step has what the image asks for: a volume for the folder of the data is already marked](img/18-new.png)

The page of the container opens. Choosing **Network shop** took away NAT, so this container does not go out to the internet either. It does not need to.

How to know that it went well: the state is **Running**, and the last line of **Output** says that it waits for the web:

```text
LOG:  database system is ready to accept connections
```

A secret is not shown again to anybody: on this page it only says **Secret**.

### 3. The web

Press **New container…** again, with the image `registry.example.com/wordjs:2.12.0`. In the second step:

| Field | Write |
|---|---|
| **Name** | `web` |
| **Processor** and **Memory** | `2` cores and `1024` MiB |
| **Published ports** | It proposes `3000` to `3000`. Change **This node** to **Everybody** |
| **Add card**, and in it **Connection** and **Address** | **Network shop** and `198.51.100.10` |
| **Keep /app/backend/data in a volume** and **Keep /app/backend/uploads in a volume** | Leave them marked |
| **Order** | `1`, after the database |

And these variables:

| Variable | Value | **Secret** |
|---|---|---|
| `WORDJS_PRESEED_CONFIG` | `1` | |
| `WORDJS_SITE_URL` | `http://192.0.2.10:3000` | |
| `WORDJS_DB_DRIVER` | `postgres` | |
| `WORDJS_DB_HOST` | `198.51.100.20` | |
| `WORDJS_DB_PORT` | `5432` | |
| `WORDJS_DB_NAME` | `wordjs` | |
| `WORDJS_DB_USER` | `wordjs` | |
| `WORDJS_DB_PASSWORD` | The first secret | Marked |
| `WORDJS_JWT_SECRET` | The second secret | Marked |

Check them before pressing **Create**. WordJS reads them the first time that it starts and keeps them in its volume. Changing one of these
variables later does not change the web.

![The page of the web says how much it uses, its two cards and its volumes, and does not show its secrets](img/18-web.png)

> **Careful.** **Everybody** means whoever reaches the node on that port, without encryption. It is right for trying this in your own network. Before
> people use it from outside, put a web server with a certificate in front of it.

### 4. The rule

The web does not reach its database yet. That is right: in a network of Oxhive nobody reaches anybody until a rule says so.

Open **Output** in `web`. It tries for ten seconds, says why it could not, ends, and starts again by itself because you marked
**Start again if it ends by itself**. Among other lines you see these, and they come back again and again:

```text
🔌 Postgres: Connecting to 198.51.100.20:5432/wordjs...
❌ Monolith failed to start: Error: Connection terminated due to connection timeout
```

Nothing is broken, and there is nothing to repair in `web`. What is missing is the rule:

1. In **Networks**, press **New group…**. **Name**: `web`, and mark the container `web`. **Continue**, and **Apply**.
2. Another group, `db`, with the container `db`.
3. Press **New rule…**. **Who**: `web`. **May reach**: `db`. **On**: `tcp/5432`. **Continue**, and **Apply**.

To know that it went well without waiting for the web, use **Why does this not arrive?** on the same page. From `web` to `db` on `tcp/5432`, and press **Check**. Then
ask for `tcp/22`, which no rule allows, and compare. The first one says **Not stopped by Oxhive**, and its step **Arriving** names your rule. The second one says **It does not arrive**,
and stops at that same step: `No rule allows it and inbound traffic is denied by default.`

You do not have to start `web` again: the next time that it tries, it reaches its database, prepares its tables and goes on. In our trial it was
ready a few seconds after the rule. If it had failed many times before, the wait between two attempts is longer, up to five minutes. **Restart**
in `web` saves you that wait.

Now open `http://192.0.2.10:3000` in your browser.

### 5. Enter the web

WordJS made a first user, `admin`, and wrote its password in its volume. Read it from inside:

1. On the page of `web`, open **Terminal**. You are inside the container.
2. Write this, and copy what it answers:

   ```sh
   cat /app/backend/data/initial-admin-password
   ```

   The answer is one line, such as `made-up-for-this-page`. Yours is another one, long and without a meaning.
3. Open `http://192.0.2.10:3000/admin`, enter with `admin` and that password, and change it.
4. The old one is no longer good for anything. Take its file away, in the same terminal:

   ```sh
   rm /app/backend/data/initial-admin-password
   ```

Publish something, with the title "Before the backup". We will look for it later.

### 6. A backup

On the page of `db`, in **Backups**, press **Back up now**. Do the same with `web`.

The backup has the settings, the disk and the volumes of the container, all of one instant, while it goes on running. When it ends it is read
back, and the list says **Verified**.

It keeps what is written, not the empty space. In our trial, `web` had 12 GiB among its disk and its two volumes. Its first backup took 555 MB, and was
verified two seconds after its instant.

Publish something else, "After the backup". It is not in any backup.

> **Good to know.** The two backups are of two instants, a little apart. What the web wrote in the database between them is only in one. With one
> visitor it does not matter. With many, shut down `web`, back up both, and start it.

Doing it by hand is good for learning. For every day, turn on the automatic ones: they are for all the machines and containers of the node.
[Backups](30-backups.md) tells how, and why they should be on another drive.

### 7. The loss

Now you lose the database, with its volume.

1. On the page of `db`, press **Shut down**. In its menu, choose **Delete…** and write its name. The dialog says that its volume stays.
2. In **Images**, open **Container images**. Below, in **Volumes**, `db-data` belongs to nobody now. Press **Delete…** and write its name.

What was written was in that volume. The web has nowhere to read it from. It still runs, but `http://192.0.2.10:3000/readyz`, where WordJS says how it is,
answers:

```text
{"status":"not_ready","checks":{"installed":true,"booted":true,"db":"timeout"},"error":"Readiness check timed out."}
```

### 8. The way back

![Settings, disk and volume return from the backup. What came later is lost, and the secret and the group are put back by hand](img/18-restored.svg)

1. In **Backups**, find that of `db` and, in its menu, choose **Restore…**. The dialog says that a new container is made and that none of those that there
   are is changed. Press **Restore**.
2. Open the new `db`. It is stopped, and the page says **Write again the value of POSTGRES_PASSWORD: a backup does not keep secrets**.
3. In **Settings…**, write the first secret again in that variable, and **Save**. The rest is as it was, also that it starts together with the node. If
   the original were still there, the new one would be another beside it, with another name, and **Start** would be **By hand**.
4. Open **Networks**. It says that `db` was restored and is not in the groups where it was. Press **Put it back…**, and **Apply**. Nobody is let in
   by a rule without somebody deciding it, and a restored container is no exception.
5. Press **Start** in the new `db`.

![The restored database is stopped, and its page says which secret is missing](img/18-restored.png)

Its name, its address and its volume are the ones that it had, because they were free. The rule did not change: it speaks of groups.

`web` reaches its database again by itself, and `/readyz` says `"status":"ready"`.

How to know that it went well: "Before the backup" is on the web, and "After the backup" is not. That is what a backup is: the way back to one
instant. How often you make them decides how much you lose. [A plan of backups](35-a-plan-of-backups.md) helps to choose.

<details>
<summary>The same case with orders</summary>

Everything above can be done by a program. [Automation](72-automation.md) explains the tokens and the tasks. This is the part of the
containers, with the address of the node in `OXHIVE` and a token in `TOKEN`:

```sh
# Asks the node for something. What takes time answers with the number of a task.
ox() { curl -sS -X "$1" "$OXHIVE/api$2" -H "Authorization: Bearer $TOKEN" -H 'Content-Type: application/json' ${3:+-d "$3"}; }

ox POST /containers/images '{"reference": "postgres:16"}'
ox POST /containers/volumes '{"name": "db-data", "size_gib": 8}'
```

When the task of the image is done, the container is made with its `digest`, which `GET /containers/images` gives:

```json
{
  "image": "sha256:…",
  "settings": {
    "name": "db", "cpu": 100, "memory_mib": 512, "disk_gib": 4,
    "mounts": [{ "volume": "db-data", "path": "/var/lib/postgresql/data" }],
    "networks": [{ "mode": "named", "network": "shop", "address": "198.51.100.20" }],
    "env": [
      { "name": "POSTGRES_USER", "value": "wordjs" },
      { "name": "POSTGRES_DB", "value": "wordjs" },
      { "name": "POSTGRES_PASSWORD", "value": "…", "secret": true }
    ],
    "autostart": { "order": 0, "delay_secs": 10 },
    "restart": true
  }
}
```

That goes to `POST /containers`. Then, with its number: `POST /containers/ID/power/start`, `POST /containers/ID/backups`, and to restore,
`POST /backups/BACKUP/restore` with `{}`.

</details>

## Everything a container has

### How much it may use

- **Processor**, in cores, with one decimal: 0.5 is half a core. It is a limit, not a reservation.
- **Memory**. If its programs ask for more, the system ends one of them, and usually the container with it. There is no swap. What `free` shows inside is the
  memory of the node, not this limit. What it writes also waits in this memory until the drive has it. When about a fifth of it is
  waiting, the program that writes waits for the drive too. It is not ended for that: with little memory, writing a lot takes longer.
- **Disk**. It only grows. It takes from the drive what is written in it, not its whole size.

- **Processes**, counting their threads: 2048 at most, unless you change it in **Settings…**. It stops a program that makes copies of itself without end.
  The page of the container says how many there are now.

- **Open connections of each card, at most**: an eighth of what the node can follow, 32768 in most nodes, unless you change it. When it reaches it, the
  ones that are open go on and new ones do not begin. The page says how many were refused, and there is an alert.
- **Protocols**: **TCP, UDP and ping**, which is what almost every program uses. Choose **Any, and programs of 32 bits** if one needs SCTP, or
  is of 32 bits and does not start. The fewer it can use, the less of the node is within its reach. A container from before there was this choice has **Any**.

  Only who may change every container of the node sees these two.

**An image for programs of 32 bits.** On a node with an Intel or AMD processor, the dialog that downloads an image has **Platform**. Leave the first one, that of the node. Choose **linux/386** only
if a program exists for 32 bits and nothing else. It runs as fast as the others. Its container gets **Any, and programs of 32 bits** by itself, and the dialog says what that opens. The same image for two platforms is two images, and both can be there.

**An image for ARM.** **Platform** also has **linux/arm64**, **linux/arm/v7** and **linux/arm/v6**. On a node with an Intel or AMD processor its programs are translated one by one: what its
processor does is about 10 times slower, and its drive and its network are not. It serves to try an image, not to work with it every day. If there is one for your node, leave the first platform.
When something is missing in the node, the dialog says what. [What it opens, which is nothing, and how fast it is](../CONTAINERS.md#images-for-arm).

Processor, memory and the limits of processes and connections change at once, while it runs. The page says **Some changes wait until it starts again** for the rest.

### Its command and its variables

**Command** replaces what the image runs. Leave it empty unless the page of the image says otherwise. Words with spaces go in quotes. It is not a
line of a terminal: `|`, `>` and `$NAME` mean nothing there.

**Variables** are the settings that the program reads when it starts. With **Secret**, the value is written once and is not shown again: not on the page, not to
other administrators, not in the logs, and not in the backups. Whoever enters the terminal of the container can read it, because its program can.

### Volumes

A volume is a disk apart, with a size of its own. When you create a container, the page offers one for each folder that the image declares as data.
Others are made in **Images**, **Container images**, **New volume…**, and are put in a container in its settings, with **Use a volume**.

- A volume belongs to one container at a time. Two that need the same files share them through one of them, or with a machine that
  serves them.
- **Read only** lets the container read it and not write in it.
- A new volume is empty, and takes the owner and the permissions of the folder where it is put. What the image had in that folder is hidden behind it, not copied.
- It can grow, also while its container runs: in **Container images**, choose **Grow…** in the menu of the volume and write its **New size**. What is in it
  stays, and nothing is copied. It never shrinks.
- To reuse one, take it away from its container first, or delete the container.

**Used** says what is inside, measured every ten seconds while its container runs. With the container stopped it says **Not known**. **Stored** is what it takes on
the drive of the node, which may be more: what is deleted inside is not always given back at once.

![The volumes are below the images, each with its container and its size](img/18-images.png)

If the node goes off while a volume grows, it opens as before, with everything that was in it. It has the old size or, if most of the work was done, the new
one. It is not grown while its container is being backed up. Making and growing volumes is for administrators of the whole node. In its menu, **Tags…** puts a volume in a
project, and its size counts there.

There is no way to give a container a folder of the node. It is on purpose: a container that writes in the folders of the node can take the node.

### Networks

A container has up to four cards: at most one with NAT, and one in each network.

- **NAT, reaches out from the address of the node** goes out only by IPv4. In **Published ports**, each line has the port of the node, that of
  the container, **TCP** or **UDP**, and who reaches it: **This node** or **Everybody**. At most 64.
- **Network …** gives it an address in that network. If the network gives addresses, leave **Address** empty. If not, write one that is free. Its rules are in [The firewall](43-firewall.md).
- Without cards, it is not connected.

Inside, it cannot change its own address or its card.

### When it starts and when it ends

- **Automatic start**, as in a machine. With **Start** in **Together with the node**, it starts when the node does. The one with the lowest **Order** goes first, and the next
  one begins when it has started and the seconds of **Then wait** have passed. The order is only among containers: they do not wait for the machines.
  With **By hand**, it waits for you.
- **Start again if it ends by itself** is for applications. The first wait is of a second, and they grow to five minutes if it falls again and again.
  When it lasts ten minutes, the count begins again.
- **Shut down** asks it to end and waits 30 seconds. **Force stop…** ends it at once, and what was not saved is lost.
- **Leave it stopped** appears when it keeps falling: it is not started again until you do it.
- **Restart** shuts it down and starts it.

If the drive of the node is almost full, with less than 1 GiB, the containers that run are held: **Waiting for space**. They go on by themselves when there is room. That is better than
a database that writes half of something.

### See inside

- **Output** is what its program writes. The last 8 to 16 MiB are kept. In an application, it is the first place to look.
- **Terminal** opens a shell inside, as its administrator, without a password. If your connection is cut, it goes on where it was when you come back within
  90 seconds. Some images have no shell, and then it cannot open. Without a mouse, `Ctrl` and `Alt` together leave it.
- **Use** draws its processor, memory, drives and network, as with a machine.

### Snapshots, copies and backups

| | What it has | What it does not have | For what |
|---|---|---|---|
| **Snapshots**, **Take…** | The disk of the container | Its volumes | Before you change something in a system. It returns with the container stopped |
| **Copy…** | The disk, as it is now | Volumes, published ports and fixed address, which only one can have | A second one to try something |
| **Backup** | Settings, disk and volumes | The values of its secrets, its place in the groups of the firewall | The way back from a loss |

A snapshot does not touch the volumes on purpose: going back to yesterday's program must not take away today's orders. It is not a
backup either: it is on the same drive.

A backup always restores a new container. If the old one is still there, the new one gets another name, and its volumes too, and neither is lost. Its published ports come only if
they are free, and it does not start with the node. So you can look into a backup without taking away what works. Give it another address, or no network,
before starting it beside the original.

Not for containers: snapshots by schedule, a rule of backups for one of them, the automatic tests of backups, and the search for signs of an attack in
them.

### Who may do what

A person has the same permissions over a container as over a machine, and is given them in the same list: [People and roles](50-people-and-roles.md). Two
things differ:

- The terminal is a permission apart. That of a machine asks who you are, and that of a container does not.
- To use NAT and published ports one needs a role that may use every network.

A container takes **Tags**, as a machine, when you create it or in **Settings…**. A tag gives access to it once an administrator accepts it, and if the tag is a
[project](51-projects.md), the container counts in its limits. Its volumes have tags of their own, and each one counts as disk where it is accepted, on or off.
Making a container inside a project is still for whoever may create in the whole node.

The snapshots of a container do not count in the disk of the project, and each one is a whole copy of its disk. So a project also says how many each container
keeps: 8, unless somebody writes another number.

### Who tells you

If the alerts are sent to somebody ([Every day](70-every-day.md)), they are told when a container ends with an error and nothing starts it again, when
one does not stay up, when its disk or one of its volumes is almost full, and, with automatic backups on, when one has no recent backup.
One that ended well, because its work was done, is no alert.

## What goes wrong

| What it says | What it means | What to do |
|---|---|---|
| **Turn on**: "it did not start, so it was put back as it was. It said: …" | The service could not start, and the reason is at the end. The node is as before | Correct that, and press it again |
| **Containers cannot run on this node yet** | Something is missing on the node, and it says what | Do what it says. `/usr/lib/oxhive/oxhive-box check` says the same |
| `… has no image called …` | The name or the version is misspelled, or it was withdrawn | Look at the page of the image in its registry |
| `… does not let us download …. If it is private, give a user and a password` | Many registries say this too when the image does not exist | Check the name. If it is private, open **It needs a user** |
| `… says that this node has downloaded too much` | The registry limits those without a user | Wait, or use a user of that registry |
| `… has no version for the processor of this node` | The image is for another kind of processor | Look for one for yours. If it is for `linux/386`, choose it in **Platform** |
| `Cannot find the server …` | The name of the registry is wrong, or the node does not go out | Check the name servers and the way out of the node |
| `… does not use encryption` | The registry has no HTTPS | Give it a certificate. The way round it is for whoever manages the node |
| `Port 3000 of the node is published by the container web` | A port of the node is for one | Choose another in the first box. That of the container stays |
| `The volume db-data is of the container db` | A volume belongs to one at a time | Take it away from that one first |
| `The secret … has no value: a backup does not keep it` | The container is restored | Write it again in **Settings…** |
| `The container could not start: …` | The program could not be run. It says why: often a command that is not in the image | Empty **Command**, and try again |
| **It ran out of memory: it may use …** | It asked for more than its limit | Give it more. If it asks for more and more, the program has a fault |
| **It ended by itself with code …** | Its program ended with an error | Read the end of **Output** |
| `There is not enough room on the node` | The drive would be left with less than 1 GiB | Delete images and volumes that nobody uses, or old backups |
| `The certificate of … is signed by somebody that this node does not know` | Usual with a registry of your own | Put the certificate of whoever signed it on the node, as the message says |
| `198.51.100.20 on the network shop is the address of db …, which is running` | You wrote the address of another one | Choose another address, or stop that one first |
| `The container cannot use the network shop: Duplicate IP: …` | It had that address written, and another one that runs has it now, usually the original of a restored one | Change the address in **Settings…**, or take away the network |
| `A disk can only grow` | It was given less than it has | Make a new container, with the same volumes |
| `A volume can only grow, and db-data already has 8 GiB` | The new size is not larger | Write a larger one. For a smaller one, make another volume and copy the files |
| `The volume is being backed up: wait until it ends` | It cannot grow in the middle of a backup. With the container stopped it says `The container is …` | Try again when the backup ends |

Four faults without a message:

- **It runs and does not answer from outside.** Look at the port: with **This node**, only the node itself reaches it. Then look whether the program listens on the port that
  you wrote.
- **It does not reach another container.** With NAT they do not see each other. In a network, use **Why does this not arrive?**, which says at which step it stops, and which rule lets it pass or that none does.
- **It was restored, and nobody reaches it.** It is out of its groups. **Networks** offers to put it back. With a backup that is older than that offer, or if the original
  is still there, do it by hand in the menu of the group, with **Edit…**.
- **NAT goes nowhere.** Docker or `ufw` on the same node drops what is forwarded, also that of these containers. Leave the node for Oxhive only.

## Try it

**1.** You delete the container `web` by mistake, and not its volumes. Which of these is lost: the pictures, what was written, the
password of `admin` that you changed?

<details>
<summary>Answer</summary>

None. The pictures are in `web-uploads`, and what was written, with its users, is in the database. Make another container from the same image. In the second step, take away
the marks of **Keep … in a volume**, because those volumes already exist, and create it without starting it. Then, in **Settings…**, use `web-data` and `web-uploads` in the same folders, write the
secrets, put it in its group, and start it.

</details>

**2.** You want to see what the database had yesterday, without stopping today's. How?

<details>
<summary>Answer</summary>

Restore yesterday's backup. The original is there, so the new one is called `db-restored` and a number. Write its secret and take away its network
in **Settings…**, because its address is that of the original. Start it, and look with its **Terminal**. Then delete it, and its volume in **Container images**.

</details>

**3.** A container has **Start again if it ends by itself**, and its program ends as soon as it starts. What do you see, and what do you press?

<details>
<summary>Answer</summary>

It starts and falls, each time after a longer wait, and the page says that it will be started again. Read its **Output**. If you do not want more attempts meanwhile,
press **Leave it stopped** in its menu.

</details>

## All the settings

| Setting | Values | When it changes | Where |
|---|---|---|---|
| **Name** | Up to 63 letters, digits, dots and hyphens. One of each on a node | At the next start, inside | [How](#2-the-database) |
| **Tags** | Up to 16 | At once | [Who may do what](#who-may-do-what) |
| **Processor** | 0.1 to 256 cores | At once | [How much it may use](#how-much-it-may-use) |
| **Memory** | 16 MiB to 1 TiB | At once | [How much it may use](#how-much-it-may-use) |
| **Disk** | 1 to 16384 GiB, only more | At the next start | [How much it may use](#how-much-it-may-use) |
| **Processes** | 16 to 32768, with their threads. 2048 if not said | At once | [How much it may use](#how-much-it-may-use) |
| **Open connections of each card, at most** | 100 to 4000000. An eighth of what the node can follow if not said | At once | [How much it may use](#how-much-it-may-use) |
| **Protocols** | **TCP, UDP and ping** or **Any, and programs of 32 bits** | At the next start | [How much it may use](#how-much-it-may-use) |
| **Command**, applications | Empty: what the image says | At the next start | [Its command](#its-command-and-its-variables) |
| **Variables**, **Secret** | Up to 256, 96 KiB in all | At the next start | [Its command](#its-command-and-its-variables) |
| **Volumes**, **Read only** | Up to 16, outside `/proc`, `/sys` and `/dev` | At the next start | [Volumes](#volumes) |
| Size of a volume | 1 to 16384 GiB, only more. **Grow…**, in **Container images** | At once | [Volumes](#volumes) |
| **Connection**, **Address** | Up to 4 cards: one with NAT, one in each network | At the next start | [Networks](#networks) |
| **Published ports** | Up to 64, for **This node** or **Everybody** | At the next start | [Networks](#networks) |
| **Start** | **By hand** or **Together with the node** | At the next start of the node | [When it starts](#when-it-starts-and-when-it-ends) |
| **Order**, **Then wait** | 0 to 9999, the lowest first. 0 to 3600 seconds | At the next start of the node | [When it starts](#when-it-starts-and-when-it-ends) |
| **Start again if it ends by itself**, applications | Yes or no | At once | [When it starts](#when-it-starts-and-when-it-ends) |

## To know more

- [Containers](../CONTAINERS.md): how they are made, what keeps them apart from the node, and their known limits.
- [The API](../API.md), for every order about containers.
- Next chapter: [A container or a machine](19-container-or-machine.md).
