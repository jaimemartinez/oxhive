# One list of people for a cluster

**A design. None of it is written yet.** Today each node has its own people, and [what happens when a machine goes to another
node](../ACCESS.md#when-the-machine-goes-to-another-node) is said before it moves.

## What is wanted

Whoever signs in at one node of the cluster signs in at all of them, with the same password and second factor. What they may do with a machine is
theirs wherever the machine is. It is turned on by an administrator, and a node alone goes on as it is.

## How it would be kept

- **In the records that the cluster already has**, with the command that writes one only if nobody has changed it since it was read. No new
  command, which a node of an earlier version could not apply. One record for each person, group and role; one that says who the administrators are, so that two
  nodes at once cannot take away the last one; one for each project; and one for each machine, **by its identity and not by its number**, with who has
  it and the tags that are accepted.
- **There is room for some 1,000 people**, by estimate. A record is 64 KiB at most and all of them together 2 MiB, which high availability uses too.
- **Each node writes what it last read in the files of today**, with the numbers that its own machines have there. Signing in reads those files and
  never waits for the cluster.
- **A machine that arrives begins with nobody**, as always, and then gets what its record says.

## Without a majority

- **Everybody in the last copy signs in**, and may do what they could then. So a node that is cut off goes on accepting somebody who has been disabled
  on the others meanwhile. The page says how old its copy is.
- **It cannot be changed**: people, passwords, groups, roles, tags, projects, nor can a machine be created inside a project.
- **It can be closed**: an administrator can keep a person out of that node. It only takes away, and the others hear of it when there is a majority. At the
  console of the node, `oxhive-vm passwd` works as today, for that node.
- **Company accounts come in.** A change in their groups counts only there until there is a majority.
- **A recovery code could be used once on each side of the cut.** It is what somebody has left on a bad day.
- **With two nodes, while one is off nobody can be changed**, unless something has the [third vote](../MEMBERS.md#a-third-vote-for-two-nodes). Three votes are needed for that, as for everything else in a cluster.

## Joining, with people of its own

- **Nothing is joined by name.** The same company account is the same person. If only the name is the same, somebody says whether it is the same person or
  another one, who gets a new name. Those who are only in the node that joins are brought in if the administrator chooses it.
- For the same person, the password and the second factor of the cluster count.
- An administrator of each side takes part, and the files of before are kept aside.

## Leaving

- The node keeps the administrator who does it and whoever has a machine that stays there, without the password and second factor that came from the
  cluster. The rest is erased.
- **A node that is lost or stolen had the secrets of everybody**, and not only of its own people as today. The page would ask everybody for a new second factor and
  new access tokens, and the key below would be changed. This is the price of one list.

## Secrets

- Passwords and access tokens are only digests, and passkeys are public. The secrets of the six-digit codes, of the company provider and of the directory can be
  read back.
- Every module that may ask the cluster reads all its records, and what is replaced stays in its log for a while. So those secrets would be
  encrypted, with a key that the nodes give each other over their paired connection and that is never in a record. That protects from the other modules and from a
  copy of the file, not from a node that somebody controls.
- A passkey is only good at the name where it was made ([why](../PASSKEYS.md#where-they-work)), so nodes with different names do not share them.

## Going back to an earlier version

- The files of today keep their format, so an earlier version reads the last copy and works with it by itself. What is changed there does not reach the
  others. When the node is back at the newer one the cluster wins, and the page says what is dropped.
- It can only be turned on when every node knows it. If one goes back afterwards, the others say that it no longer hears who is disabled.

## In pieces

| | What | Needs |
|---|---|---|
| A | Access by the identity of the machine, inside one node | |
| B | People and signing in, joining, the key, and being without a majority | A |
| C | Groups, roles, access and tags by machine. From here on nobody loses a machine that moves | B |
| D | Leaving, changing the key, and a lost node. B and C are not published without it | B |
| E | The limits of a project for the whole cluster, taken before the machine is created | C |
| F | The company provider and the directory, once for all the nodes. The address of each one still has to be registered with the provider | B |

## To be decided before B

1. For how long a node that is cut off accepts people: without a limit and with the age of its copy in view, or only administrators after some hours.
2. Whether the codes of the second factor are shared, or stay of each node so that a stolen one does not have those of everybody.
