# Who may do what

The code is in `crates/oxhive-vm/src/access.rs` (the decision), `src/auth/grants.rs` (what is kept) and
`src/users_api.rs` (`RULES`, what each route needs). The pages are *Users* and *Roles and groups*.

## How it is given

A **role** is given **over** something, to a **person** or to a **group** of people. Everything given to
somebody adds up. Nothing takes away: there are no rules that forbid, so there is no order to know.

| Over | What it means |
|---|---|
| Everything | The node itself and every machine |
| Some machines | Chosen one by one |
| A tag | The machines and containers with that tag that were [accepted](#tags) |
| A network | Connecting machines to it |
| A storage location | Putting disks there |

There are four built-in roles: *viewer*, *operator* and *administrator*, each with all of the one before, and
*user*, which only lets use networks and storage locations. A role of one's own is a list of permissions.
It can be made from a copy of another one.

The access of each user (a role over everything or over some machines) stays as it was, in
`users.json`, and it is still enough for most people. What is on this page is added to it and kept in
`access.json`. An installation without that file works as before. A version that does not know it
gives only the access of the user, so going back gives less, never more.

## One place that decides

`Rights` is everything somebody has at one moment, worked out again for each request. `authorize`, the
handlers that check a network or a location, the explanation and the preview all ask the same function.
So a role that changes, a group that loses somebody or a tag that is taken away count for the next
request, also in the sessions and tokens that were open. A task that had already started goes on. A download, an upload or a
console stops within a few seconds: it asks again every 2 seconds while something moves.

- **What nobody declared is refused.** A route without a line in `RULES` is open to nobody. One that no
  permission of the catalogue names takes a built-in role: a role of one's own does not get it by surprise
  in the next version.
- **Deciding what others may do is not a permission.** It takes the administrator role over everything, from
  the browser. No role of one's own, token or other node reaches it, so nobody can give themselves more.
- **An administrator with a password always remains**, by the access of the user itself. What is given by
  a group does not count for that, because it is in another file.
- **What somebody does not see answers like what does not exist.** So do networks and storage locations:
  whoever may only use some is told only of those.
- **A name or a number that is used again inherits nothing**: what was given to a deleted user or over a deleted
  machine is taken away before the name or the number is free, and every machine that is new on a node begins without
  anybody. What is given over a machine is of each node: one that goes to another has to be given again there, and also
  if it comes back. A network or a storage location is given by
  its name, so another one made later with the same name is covered too.

**An action that does another one inside asks for the permission of both.** The built-in roles that may do the first may also
do the second, so this is only noticed with roles of one's own. Without *Start, stop and pause*:

| What is asked for | What happens |
|---|---|
| Returning to a snapshot with its memory, which leaves the machine running | It is refused. Returning only to its disks is not |
| Restoring over a machine and starting it, or starting a new one from a backup | It is refused before anything is written. Restoring without starting is not |
| Copying a machine that runs | The copies are made and left off, and the task says so |
| Connecting a restored container that runs, which starts it again | It is refused. One that is off is only connected |
| Moving a protected machine with a restart, or saying that it no longer runs elsewhere so that another node starts it | It is refused |
| A maintenance that shuts machines down | It is refused. One that only moves them is not |

It is asked when it is ordered and again when its turn comes. A rule that starts, stops or takes a snapshot looks each time at what its
owner may do at that moment. The start with the node, and the test of a backup in a machine that nobody sees, go with the settings of the machine and with
restoring: they ask for nothing else.

An administrator of some machines by the access of the user itself may connect them to any network and use any
storage location, as always. That adds up too: it also counts for the machines given here to the same person. With a
role given here over some machines, networks and locations have to be given apart.
NAT and bridges go wherever the node goes, its local network included, so they need the use of every network. It is
the same when the settings say nothing of the network, which means NAT. Creating, copying or
restoring machines on the whole node includes using all of it.

A location [kept in several nodes](REPLICATED.md) is the same one with any number of copies. Whoever may use it is told how safe its disks
are, but not in which nodes; whoever sees the node sees the rest. Creating it, changing its nodes, leaving it and deleting
a disk that no machine has takes an administrator of everything: it changes other nodes too, so no permission gives it.

## Backups

Four permissions, because they are not the same trust:

- **Back up, verify and look for signs of an attack** does not show what is inside.
- **Read and download the files inside the backups** does, without changing anything.
- **Restore a backup over its machine, and undo it.** The disks count in its project, and a disk that the machine no longer had
  needs its storage location.
- **Delete backups, protect them and decide how long they stay.** Protecting one is here because nobody can undo it before its
  date, and it takes space until then.

Making another machine from a backup, or starting one from it, needs the whole node, and starting it needs the power too. One that was started without network gets its
cards back only from somebody who may use those networks.

**Copy a machine to the other site all the time** is a permission of its own, over each machine. Everything
about [other sites](PROTECTION.md#machines-copied-to-another-site), the other place itself and who may leave copies here takes an administrator of everything, at the browser.

## Remote access

*Connect to machines from their own phone or laptop, over the VPN* is a permission of its own, over each machine, that viewers
have too. It only counts with [remote access](NETWORKS-ACCESS.md#remote-access) turned on and in the networks that were opened, and
then it reaches every port of the machine. Turning it on, seeing the devices of others and cutting them takes an administrator of
everything, at the browser.

## Containers

[Containers](CONTAINERS.md) have the same permissions as machines and are chosen in the same list, with numbers of their own.
They have [tags](#tags) and count in [projects](#projects) like machines, but creating or copying one takes the whole node.

- **The terminal is a permission apart from the console.** A machine asks who it is; the terminal of a container gives its
  administrator at once, without a password. The console of a container only shows what it writes.
- **Being able to change a container does not give the rest of the node.** A new network has to be one that they may use, and NAT, with
  its published ports, takes every network. Giving it another volume or a fixed address takes changing every container of the node. One that was restored without its networks goes on them only with somebody who could have
  given them to it.
- Downloading and deleting their images goes with the images of machines, and their volumes with the storage locations.

## The node: updates, drives and logs

- **[Updating](UPDATES.md) takes an administrator of everything**, also only to see the page. It is not in the catalogue, so no role of
  one's own can include it: a package is run as root, and whoever puts one can do anything on the node. Updating several
  nodes is only done at the browser or with a token of the node that begins it.
- **[The devices of the node](DEVICES.md)** are given with a permission of their own, over everything: with a drive
  goes what is in it, and the node loses it. Taking one away from a machine is changing that machine.
- **[How the node should be](SETUP.md) takes the same**, and also the second factor of whoever has one to change something.
- **[The drives](DRIVES.md) and their health** are seen with the node, by whoever sees its alerts.
- **Who is told of the alerts** is decided by an administrator of the whole node, at its own page and with a
  second factor at that moment ([how](../crates/oxhive-watch/README.md#deliveries)). No role of one's own gives it.
- **[Images from their address](IMAGES.md)** go with managing images. The places inside the network that they may come from do
  not: only an administrator of everything, at the browser of that node, writes that list.
- **Reading the [logs](LOGS.md)** is a permission of its own, for the page and for the report, and is only given over
  everything. A line names machines, people and addresses, whoever it is about, so nobody with some machines reads them,
  not even those about their own. What a container writes is with its console.
- Whoever only sees some machines is not told where the folders of the node are: an error, a task or a message of a rule says
  "a folder of the node" in their place. It covers the data folder, the backups and the storage locations.

## What each machine gets of the node

**[Its importance, its guarantees and its limits](RESOURCES.md)** are a permission of their own, only given over everything: what one machine gets
the others do not. Whoever may change the settings of a machine can save them, and those stay as they were.

## A machine that could be running somewhere else

*Start anyway*, for a machine that another site could have, is a permission of its own and does not come with the power of the
machine: if the other one is running too, both write and one of them loses its data.

## Tags

Whoever may change the settings of a machine can write any tag on it, and a tag can also come with a
copy, a restored backup or a machine from another node. If the tag alone gave access, all of them would
be deciding who gets in. So a tag gives access to a machine only once it is **accepted** for that machine:

- by putting the tag as an administrator of everything, at the browser;
- by giving something over a tag for the first time: it counts for the machines that have it then, and they are
  shown before saving;
- by creating the machine inside a [project](#projects), for its tag only;
- or in *Roles and groups*, which lists the machines whose tag nobody has accepted.

Taking the tag off, by anybody who may change the machine, takes the access away at once. Putting it back does
not return it.

Containers have tags too, and so do their volumes. The tag of a volume gives nothing to anybody: it says that the volume
counts in a project. What is accepted for containers and volumes is written beside, in `access-later.json`. An earlier version
does not read it, and if it changes the groups or roles meanwhile, on coming back the containers and volumes have to be accepted
again. If the tags of the containers cannot be read, the log of the server says so and nothing is given.

If the node loses a container or a volume that counted, by a drive that is missing for example, what the project has is not
known: nothing of it grows until it comes back, or until somebody says in *Roles and groups* that it is to be forgotten.

### When the machine goes to another node

Who has a machine is written in each node, by its number, and does not go with it. Only accepted tags do, and only between
nodes of the same cluster.

**Who loses it is said before.**

- The dialog of a move, the plan of a maintenance or of leaving the cluster, and the update of several nodes say who would lose the machine, or part of what they may
  do with it. Whoever has all the machines of the node is not counted. Somebody is known on the other node only by their company account:
  the same user name there may be another person.
- Access tokens are only good on their node, and the rules of company accounts and of the directory name machines of their node, so they are
  always counted.
- An administrator of everything sees the names, and anybody else how many they are. If the other node cannot say it, that is what is said.
- From another site nothing can be asked, so each copy that goes there says who had the machine when it was made, with a digest instead of
  each user name. Before a plan moves it or takes it over, the page says who would not have it here, and by name only those who are known here by
  their company account. A copy made by an earlier version does not say it, and then that is what is said.
- Nothing of this prevents the move.

**With high availability it goes all the same**, because a machine that is off serves nobody. The alert `access_lost` on the node that starts
it says who has not got it there, and it ends when they have it, when the machine leaves or after a day.

- Each node tells the others of its cluster the user names of those who have its protected machines, about every half a minute if they change.
  Each one keeps them in `names-of-others.json`, for the day that the other one is gone. A node that is only paired is told nothing.
- The shared copy of the configuration of a protected machine has no names, because others may read that folder. It has digests of the names and of
  the company accounts. Somebody who already has a name can find out from them whether it is there.
- Those whose names the node does not know are only counted: the other node died before telling it, or this one was off.

**Accepted tags go with it:**

- **Between nodes of the same cluster, what was accepted stays accepted**: when it is moved, when high availability starts it because its
  node is gone, and on the way back. *Roles and groups* says of each machine where it was accepted and by whom, and the audit of the node
  that receives it has a record. In a move it travels with the own rules for backups and snapshots. Of a protected machine it is in the
  cluster, as below, and never in the shared copy of its configuration.
- **Only what counts at the source goes.** A tag that waits there waits here too.
- **The newest decision wins, by its revision and not by a clock.** Each one gets a number higher than all the ones before it of that
  machine. A tag taken off on a node that came back later is not brought back by an older copy, and in doubt it is not accepted.
- **The receiving node decides whom it believes**: the other one has to be in the cluster as this node knows it, by
  the name that an administrator of this node gave to its certificate when linking them, and not by what it says of itself. So do not
  give a node that is only linked the name of one of the cluster. What travels is only tags, never a role, a person nor a limit.
  One that is only paired says nothing that counts. The dialog of the move says so before, and an administrator of
  that node accepts the tag there, at its browser. Nobody does it from another node.
- **A full project keeps nothing out.** The machine counts, and the project is shown past its limit.
- An older version does not send it nor listens to it, so there the tag has to be accepted, and the dialog says that too.

#### What the cluster knows of a protected machine

If its node dies, nobody can ask it. So the cluster keeps who has access to each protected machine in a record, `copy-NUMBER`, and
not beside its disks: whoever can write in the shared folder can change the configuration there, but gives access to nobody with it.
Only a node of the cluster writes a record, and any of them reads it with the others dead. A node of the cluster that somebody has taken
over can write any of them.

- **The start waits for nothing.** The machine starts first, and its access comes when the record is read, usually at once.
  Until then the alert `machine_access` says that it waits. What an administrator accepts, or which groups they put it in, meanwhile, is kept.
- **A configuration that is not the one that the cluster knows** starts all the same, with a serious alert, `copy_changed`: either somebody
  changed it in the shared folder, or its node wrote it while it was cut off, or it died just before telling it, or it could not write there
  the last changes. In that last case the node that has the machine says it before, with the same alert, once a minute has passed. Refusing to start would
  let anybody who writes there switch machines off. The disks themselves are not covered: who writes there can change them.
- **In doubt nobody gets access**, and Tasks and the alert `machine_access` say why. It is so if the cluster has nothing about the
  machine, if some node has an older version and the one that had it last did not tell the cluster, if the cluster was made again or
  [went on alone](MEMBERS.md) after the record was written, and if there was no room. The tag is then accepted by hand.
- **Taking off access on a node that is cut off holds there at once, and not on the others.** The dialog says it before. If
  the machine starts on another node meanwhile, it has there what the cluster knew last. When the first node is back, what it took off is
  taken off there too, by revision, and the audit of both says it. If that node was removed from the cluster meanwhile, the cluster no longer listens to it: *Roles
  and groups* goes on showing it there, and it has to be taken off by hand on the other.
- **While some node has an older version**, access follows a failure only if the cluster was told by the node that had the machine. An older node
  does not tell it, and neither does one that dies within seconds of starting the machine: then the tag is accepted by hand. What the file in the shared folder
  says of itself is never enough. Once every node has a version that keeps the record, a file that says that an older one wrote it gives no access
  and raises `copy_changed`.
- **Room.** All of it takes at most 1 MiB, half of what the cluster has for records: the other half is always for high availability. From
  80% on there is an alert, `cluster_room`. Past 87% a changed configuration is still noticed, but access is no longer kept. One machine has
  at most 4 KiB.
- **The groups of the networks of the node** where the machine is are in it too, each with its revision, and what is above holds for them. It goes into the
  ones with the same name; those that the other node does not have are said, and go on with the machine. If the record does not
  count, it is in none, and the alert `groups` says which ones it was in.
- When its protection is taken off, its record goes. One that was left by a node that died goes 90 seconds after somebody sees
  that nobody protects that machine. A record is only of the machine whose identity it has, not of its number.

`accepted-tags.json` has who decided each one, where and its revision. What gives access is only `access.json`. `left-behind.json` has who
had the machines that high availability brought in the last day, as the shared copy said it.

## Projects

A **project** is a tag with limits: how many machines, cores, memory and disk the machines and containers accepted for that tag
have together. Whoever has a role that creates machines over that tag can create them there without having the
node. A tag without limits does not let anybody create, so nothing is open by an oversight.

- **What counts is what a machine is given**, on or off, not what it uses at the moment. While it waits for its next start
  it counts as the larger of what it has and what it will have. A disk counts as the largest size that one of its
  snapshots can bring back, or what was set aside when a backup was restored over the machine. Snapshots, backups and
  the space really written are not counted.
- **It is counted once.** Each change that grows a machine waits for the others of the same project, is checked, and lets the
  next one in only when it can already be counted. Twelve machines asked for at once in a project of three make three.
- **Only growing is refused.** Limits below what there is stop nothing, and what is past them can be made smaller.
- **They are of the machine, not of who asks**: also whoever has it by the access of their user stays inside. Only whoever may
  do the same to every machine is not limited, and nobody else takes the tag off.
- **Networks and storage locations are given apart**, as always. A project does not include uploading images, importing,
  copying nor restoring: those take the whole node.
- **A new machine gets only what a change could give it.** Both, and also copies, backups and containers, go through the same check
  (`manager/door.rs`), and it is made again when the turn of the task comes. A copy, or one from a backup,
  comes protected and without fixed addresses for whoever may not configure the whole node.
- The number of the machine is not chosen by whoever creates it there, because a number that is taken would tell
  of a machine they do not see. The numbers of a project are told only to those who have something over its tag.
- **Containers count** as one machine each, with their part of a core, their memory and their disk. Each of their volumes counts as
  disk with its own tag, on or off, whoever has it. While a change waits for the next start, the largest of both counts.
- **The snapshots of a container are not counted**, and each one is a whole copy. So each project says how many each container may
  keep: 8, unless an administrator writes another number. The page shows apart what they take. Those of machines are not counted either.
- **Whoever cannot create may ask**, for a machine that an administrator prepared and for a time ([the catalogue](SELF-SERVICE.md)).
- Limits are of this node. The same tag on another node has limits of its own, or none.

`largest-disks.json`, beside the configuration of a machine that went back to a snapshot, has the largest size of each disk. It is
apart so that an earlier version, which ignores it, still reads the machine.
An earlier version does refuse to move that machine to another node while the file is there: it goes when the last snapshot is deleted with the machine stopped.

## Why can this person do this?

*Users*, *What can they do, and why?* says for each permission whether they have it over that machine,
network, location or node, by which role and group, and if not, which roles would give it. It is not a second
calculation: a test compares it with what each route really answers.

Before saving a role, a group or what is given to a person, the page shows who gains and who loses what, and
over which machines. If somebody changes something in between, saving is refused and has to be looked at again.

## From other nodes

Another node only understands the built-in roles, over everything ([how](NODES.md)). Whoever has them by a group
takes them there too. With a role of one's own, other nodes are not shown.

## What others get wrong

- In Proxmox VE permissions inherit along a tree of paths, with flags to propagate and roles that cancel others.
  Knowing why somebody can do something means following it by hand. Here everything adds up, and it is explained.
- In vSphere a permission on an object replaces the one above it, so adding one can take others away.
- Tags or attributes that give access, but that whoever manages the machine can write.

## Going back to an earlier version

A version that finds in `access.json` a permission that it does not know does not read the file, and then no group and no
role gives anything. So that file only has the permissions of its first format. All the later ones are in
`access-later.json`, beside it, which an earlier version does not look at: there each role gives the rest, and the page says
before going back what each one would lose.

They come back with the newer version, but only if `access.json` is still, byte by byte, the one that they were written for. An earlier
version writes it whole, and then a role that stayed cannot be told from one that was deleted and made again with the same
name. In that case, or if `access-later.json` cannot be read, those permissions are given to nobody, the page says which roles had them
if it is known, and a person saves each role with what it has to give. The rest of the file counts as always.

`access.json` ends with a line of spaces and tabs chosen at random, so that nobody writes the same file again by chance.

A new permission needs nothing for this: what is not in `FIRST`, in `access.rs`, goes to the file beside.

## If `access.json` is damaged

The server starts and says so. The access of each user still counts, and so does the administrator; groups
and roles give nothing until the file is repaired, and it is never written over.

## Signing in

### Wrong passwords

There are three counts, and each one is for a different thing:

| What is counted | Until | Then |
|---|---|---|
| Wrong ones from one network: an address of IPv4, or 64 bits of IPv6 | 8 in 5 minutes | Wait until the 5 minutes are over |
| Wrong ones for one person, from wherever | 10 | Each one has to wait: 30 seconds, and twice as long each time, up to an hour. After a day without any, it begins again |
| Wrong ones from a browser where that person logged in before | 8 in 5 minutes | It is like any other browser |

The second one is for whoever has many addresses. By itself it would let anybody keep the owner out by failing on purpose, so
**a browser where somebody has logged in is counted apart**, and does not wait for what strangers do. It keeps a cookie that
says so, for a year, signed by this node for that person. It is no session: without the password it is worth nothing. With another
password, none counts any more. This is what OWASP calls
[device cookies](https://community.owasp.org/Slow_Down_Online_Guessing_Attacks_with_Device_Cookies), and the waits are the ones that
[NIST SP 800-63B](https://pages.nist.gov/800-63-4/sp800-63b.html#throttle) gives as an example.

While it lasts, passkeys, the sessions that are open and the API tokens go on. No account is ever locked, and a name
that does not exist waits like the others. The way in that is always there is `oxhive-vm passwd` on the node: the counts are only in
memory, and end when Oxhive restarts. With the [directory](DIRECTORY.md) it is the same, and it is not asked while one has to wait.
Codes of the second factor have their own count, 8 in 5 minutes for each person.

### The rules

In "Users", "Sign-in rules...", for administrators of everything and with their second factor if they have one:

| | A new node | One from before there were rules | |
|---|---|---|---|
| Second factor | Each one decides | The same | Or required for administrators, or for everybody |
| Ends without use | 1 hour | Never | 5 minutes to 24 hours |
| Lasts at most | 12 hours | 12 hours | 1 to 24 hours |

An hour without use and a day at most are what NIST SP 800-63B asks for with two factors. The 12 hours are the ones that there were.

**A second factor that is required** is set up at the next sign-in, and until then nothing else answers. An administrator here is whoever may do
something that an operator may not, even on one machine.

- It can only be turned on by somebody who has one here, so somebody can turn it off again. Whoever has none is not left out: they set it up.
- **API tokens go on.** A program has no second factor, and making a token already takes the browser and so the factor.
- **The company account** is asked for its second factor by the company: this node cannot know whether it was. Somebody who also has a
  password here has to have one here.
- **The accounts of the directory** set up an app here, which is asked for after the password of the directory. They have no passkeys here.
- Nobody turns theirs off while it is required. For whoever lost it, an administrator removes it, and they set up another one.
- Without a way in, on the node: `oxhive-vm passwd --drop-second-factor --drop-sign-in-rules`.

**What counts as using a session** is that a person does something. The page asks for news by itself every few seconds, and says in each request
for how long nobody has touched it (`X-Oxhive-Idle`); a request without that header counts. Besides:

- **A download or an upload** counts while it moves, and is not cut when the session gets too old: it is work under way that
  can do nothing else. It is still cut if the person logs out, or may no longer do it.
- **An open console** counts for 4 hours since the last time that somebody touched the page. Whoever watches an installation has the hands off the
  keyboard; but a console that was left open is also a page that was left open, so it is not for ever. The longest life ends it too.

The rules are in `signing.json`. If it cannot be read, a second factor is asked of everybody until somebody writes it again. An earlier version
does not know it, and goes back to 12 hours and each one deciding; the second factors that people set up stay.

### Behind a proxy

Without anything else, everybody who comes through a proxy has its address: in the audit log, and in the count of wrong passwords. With
`--trusted-proxy 192.0.2.5` (or a network, and it can be repeated; `OXHIVE_TRUSTED_PROXY` with commas), what that proxy says in
`X-Forwarded-For` or `Forwarded` counts. From anywhere else those headers are ignored.

It is read from the end, because each step is written by the next one: the first address that is not on the list is the client, and what the client
wrote before does not count. If both headers come and do not agree, the address is that of the proxy, because a proxy writes one of them and may let
the other through. Put on the list only proxies that write it, and nobody else can use that address.

### Connections

The port without TLS and the one with it have the same limits: 1,024 connections, and 75 seconds for the headers of each request. For each address
there are 128, but not for the trusted proxies nor on the port without TLS, where many people share an address.
