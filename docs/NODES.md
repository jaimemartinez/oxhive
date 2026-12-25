# Managing several nodes from one

The web interface of a node can show and manage the nodes it is paired with. The browser only talks
to that node. The code is in `crates/oxhive-vm/src/remote.rs` and `ui/nodes.js`; the channel is the
one of [migrations](MIGRATION.md), in `src/nodes.rs`.

## Allowing it

Pairing lets machines move between two nodes and nothing else. Managing is granted apart, **on the
node that is going to be managed**: *Paired nodes*, *Manages this node*, with a role. Only an
administrator can do it, and it is one-way: that A manages B says nothing of B managing A.

It can be withdrawn there at any time. It applies to the next request, and the ones that were being
answered are cut. What was already started, such as a backup, goes on: it is a task of the node, and
can be cancelled there. Lowering the role does the same. Unpairing withdraws it too.

The managed node has to let the others in, and the other one needs its address.

## Letting other nodes in

A node reaches others from the first moment, and nobody reaches it until an administrator says so at the browser: *Nodes*,
*Let other nodes reach this one*. It opens one TCP port, 8445 if no other is chosen, in all the addresses of
the node. The code is in `src/listen.rs`.

- **It is closed at first**, also on a node made by the [installer](ISO.md): what listens on the network is chosen by a person.
- **Nothing stops.** The port is opened and closed inside the server that is running. The machines and the page do not notice.
- **What was chosen is in `node-listen.json`**, in the data folder, so it is the same after a restart or an update. A version that
  does not know that file does not listen. If the port cannot be opened at the start, the page says why and it is tried
  again every 10 seconds.
- **Only paired nodes get past the handshake.** The others are cut off by their certificate.
- **It cannot be turned off, nor changed to another port, while a node is paired or this one is in a cluster**: they know that port, and through it
  machines are moved, brought back from a node in maintenance and managed. The page says which ones. The machines
  [copied to another site](PROTECTION.md#machines-copied-to-another-site) do not use it: they go through the place of the backups.
- **Firewalls.** Oxhive never changes the one of the node. The page says if ufw, firewalld, nftables or saved rules of iptables are set to run, but
  only root can read the rules, so it cannot tell whether they let that port in. It says so until a paired node comes in. It knows nothing
  of what is between the nodes.
- **With `--node-listen ADDRESS:PORT`** (or `OXHIVE_NODE_LISTEN`) whoever starts the server decides, for example to listen at only one
  address. The page shows it and does not change it.

It is written in the [audit log](AUDIT.md) by whom and at which port.

## One API and one table of permissions

There is no second API. `/api/at/FINGERPRINT/…` on the first node (the *origin*) is `/api/…` on the
other. The managed node treats the request like one of its own browsers and checks it against the same
table, `RULES` in `users_api.rs`, with

- the role: the lesser of the one the user has at the origin and the one granted to the origin;
- the name: `user@node`, with the name that the managed node gave to the origin. Tasks show it. An `@`
  is not allowed in the names of local users, so the two cannot be confused.

A new route needs its line in the table, as always, and with that it works from other nodes. What never
does is what the table marks as `Users` (users, tokens, signing in
with the company account, pairing, grants, keys of the backups), `Session` (the account of whoever is logged in) or `Here`: that one is for managing others, so that being allowed
into a node does not lead to the ones it manages.

The origin refuses first what does not travel, only to answer sooner. The check that counts is the one
at the managed node.

Users limited to some machines do not see other nodes: their list is of numbers, and the same number is
another machine elsewhere. The same goes for [roles of one's own](ACCESS.md), tags, networks and locations: only
the built-in roles over everything travel, also when a group gives them.

The origin looks up the role of the user for each request, so whoever is disabled or loses their role
there loses it everywhere at once. For those who come through the company account the role is that of
their groups the last time they signed in, as on a single node; with the [directory](DIRECTORY.md),
the last time it was asked, every 5 minutes.

Both nodes [record it](AUDIT.md#between-nodes). Reading the audit log of a node, which shows the names and
addresses of its people, takes an administrator of the origin and an administrator grant.

### Why not something else

- *Logging in to each node from the browser* needs every node to be reachable from it, and passwords or
  cookies that travel between them.
- *One list of users for all* needs agreement between the nodes to log in. Two paired nodes are not a
  cluster, and each has to go on working alone.
- *An API only for this* would be a second place to decide who can do what.

## The channel

The mutual TLS 1.3 of the migrations, with both certificates pinned. The protocol is agreed in the
handshake (ALPN `oxhive-manage/1`), and then it is HTTP/1.1. A node that does not know that protocol
is shown as *Another version*, and its machines can still be migrated. Adding routes or fields does not
change the version; changing what the headers mean does.

Cookies, authorization and the rest of the headers of the browser are not passed on. Of the answer
only the status, the type and the body are, and only if it is JSON, a PNG image or the text for Prometheus: nothing that a node
answers runs in the page of another. The exported audit log and the files of backups and [exports](EXPORT.md) are the exception, always as a file to keep.

| Limit | |
|---|---|
| State of a node (what the overview shows) | 5 s, 4 MiB, one request at a time for each kind |
| Until an answer begins | 90 s; 10 minutes after sending a file |
| Silence in the middle of a body | 60 s |
| An answer | 64 MiB, or 1 GiB for the exported audit log |
| Requests of the browsers waiting for one node | 24 |
| Connections that one node may have open here | 48 |

ISO images and disks to import go through without being stored at the origin.

## What the interface shows

The origin asks each node for its state while somebody is looking, and answers the browser with the last
it knows without waiting for anyone. A node that hangs only delays itself.

When a node does not answer, its machines are shown as *Not reachable* with what they were and when, and
nothing can be done with them. They are never shown as stopped: they may well be running. A node that
was managed is remembered after a restart, so it does not disappear while it is off.

Machines are identified by node and number, because each node has its own numbers: `#/node/NAME/vm/100`.
The addresses without a node are those of this one. Storage locations and networks are of each node too:
a new machine, a copy or a restore offers those of the node where it will be. After a migration the page goes on at the node where
the machine now is, if it is managed from here.

## Not from another node

These are only in the web interface of each node:

- users, passwords, API tokens and signing in with the company account;
- pairing nodes and deciding who manages them;
- creating encrypted repositories of backups, because the recovery key is shown there once;
- settling a migration whose outcome is unknown, if the node is not managed from here.

Except for [networks between nodes](NETWORKS.md), there is no common declaration of networks, placement of machines or users for several nodes: this shows
and manages each one, and does not turn them into a cluster. Migrating needs the two nodes paired with
each other, not only with the one where the interface is.

## If a node is compromised

Whoever controls a node has its key, so to the others they are that node.

**A node that manages others.** It can do in them everything the granted role allows, at any time, and
say that any user asked for it: `ana@office` means that *office says* it was ana. As an administrator that
includes deleting machines and their backups, reading the screen and typing in the console, taking a
machine away by migrating it to another node paired with the managed one, changing networks, and
making any folder that the service can write a storage location. As an
operator, starting and stopping machines and using their console. As a viewer, reading the settings and the
state. It cannot create users or tokens, pair other nodes, give itself more or read the keys of the
backups, so once the grant is withdrawn nothing of it remains except what it did. Give the lowest role
that is enough, and keep a copy of the backups where that node cannot delete it.

**A node that is managed.** It can lie about its own machines, answer slowly, badly or without end, and
show a false screen. Sizes, times and the shape of the answers are checked, texts are shown as text, and it
cannot make the browser ask anything of a third node. It sees what is sent to it: the images that are
uploaded, and what is typed in its consoles, passwords included. It does not see passwords or sessions of
Oxhive, because they do not travel.

**A node that is paired without a grant.** Here it can only do what is described in
[Moving a machine between nodes](MIGRATION.md).

What a node did is in the audit log of the node where it did it, under its own name, and it cannot delete
that from there. An administrator of it can fill that log with actions that are allowed until the oldest
records go. The log of the compromised node itself proves nothing, and in a file exported from it
there may be anything: do not open it as a spreadsheet.

A denial of service by a paired node is limited, not prevented: it can use up the connections of the
port for nodes, but not those of the web interface.
