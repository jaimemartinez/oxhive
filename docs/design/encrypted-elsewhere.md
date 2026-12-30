# A machine with encrypted disks on another node

A design, decided and not made yet. Today [such a machine](../ENCRYPTION.md) can only run on the node that encrypted it: no other node has the keys. If that node
dies, somebody types the recovery key in another one, and imports its disks.

## What is there already

Each disk has its own key, wrapped inside the disk by the **key of its location**. That one is in the drive only wrapped by the recovery key, and in the node wrapped by the
key of the node. So for another node to open the disks it needs one thing: the key of the location. The question is how it gets it, and it has to be **before** the failure:
afterwards the node that had it does not answer.

## The ways

| | How | Whoever reads the shared drive | A node that is taken over | What fails |
|---|---|---|---|---|
| **A. Given from node to node** | A person allows a node for a location. A node that has the key gives it to that one, over their own encrypted connection. It keeps it wrapped by its own key | Reads nothing | Opens what is in the locations that it was allowed, and nothing else | Nothing new: no server to ask |
| B. Sealed for each node, in the drive | The same key, sealed with the public key of each allowed node, beside the disks | Reads nothing, but sees which nodes are allowed | As A | Whoever **writes** in the drive can leave there a key of theirs, and new disks would be encrypted with it. It has to be signed too |
| C. In the consensus | The key, sealed for each node, in the records of the cluster | Reads nothing | As A | Every node keeps every sealed key, also those not allowed, and copies of old records keep them after a node is removed |
| D. A key server outside | Each node asks for the key when it starts a machine | Reads nothing | What that node may ask for, until the server says no | The server is needed after a power cut. It is one more thing to keep, and to protect from the same failure |

VMware has two of them, from its public documents. Its *Native Key Provider* gives one key to all the hosts of the cluster, which keep it in their TPM or in their encrypted
configuration, and work without its server: it is A, without choosing the hosts one by one. Its *Standard Key Provider* is D: vCenter asks a key server and hands the
key to the host. After a restart the host has to be given it again, unless it keeps it in its TPM.

## What is done: A, for each location

1. *Encryption* shows, for each shared location, the nodes that see it, which ones can open it, and always how each one opens after a restart: by itself or with a passphrase.
   Allowing one asks for the password of the administrator and stays in the audit log. It says: "Whoever takes over that node can read every encrypted disk of this location."
   Both kinds of node may be mixed. If they are, it says too: "This drive is then as safe as the weakest of its nodes: one that opens by itself."
2. **It is always a person who asks**, in the node that has the key. A node cannot ask for itself: it can only say that it does not have it. The key goes over the connection of paired
   nodes, to the node that was chosen, if its certificate is the one it was paired with **and** it is a member of the cluster at that moment, by what the consensus says now and
   not by what is remembered. It is not in any log, message of the consensus or file of the drive.
3. The target opens the wrapped key of one disk with it before it says that it has it, and keeps it wrapped by its own key.
4. High availability protects the machine if another allowed node **is open** now. One that waits for its passphrase after a power cut answers that it cannot start it, and why. With two
   nodes like that nothing starts until somebody types it, and that is said before protecting.
5. Live moves use the same: the target already has the key. The memory travels with the keys of the disks in it, over the encrypted connection.
6. The state of a [TPM](tpm.md) is wrapped by the same key.

## Taking a node out

A node that had a key may have copied it. So there are two buttons that say what they do:

- **Stop allowing it**: a new key for the location, and the key of each disk wrapped again with it. It protects new disks, and the old ones from who only kept the key of the
  location. It does not protect from who kept the keys of the disks.
- **Encrypt again**: each disk is copied with another key. It takes as long as copying them. It is what has to be done if the node was stolen or taken over.

### Changing the key of a location, cut anywhere

The wrapped key is inside the disk, and today it is replaced in its place: a cut there could leave neither. And a QEMU that has the disk open remembers the header, and may write
the old one over the new one. So one node does it, with a lease of the cluster that only one can have, in this order:

1. The new key goes to the list of the location, wrapped by the recovery key, beside the old one. Flushed.
2. Each allowed node that answers gets it, and says that it opens with it. New disks use it from here on.
3. For each disk whose machine is **off**, and which stays off meanwhile: the old and the new wrapped key are written in a list beside it and flushed; then the one in the disk is
   replaced, flushed and read back; then its line goes. If the one in the disk is damaged, it is taken from the list. So it opens at every moment with one of the two.
4. The disks of a machine that runs wait until it stops, or until it is moved live to another allowed node: between the moment in which one QEMU lets go of the disk and the one in
   which the other takes it and reads its header again, nobody remembers the old one, and it is replaced there. It lengthens the pause by a write and a flush for each disk. That QEMU
   reads the header then is to be proved before relying on it; if it does not, only stopping the machine is left, and it is said.
5. When no disk needs the old key, and that was looked at in the drive and not in a list, the nodes drop it. Not before.

Until the last one, the page never says that the node is out. It says: "Not finished: that node can still open these disks", with the machines that are missing and two buttons for
each one, to move it live or to stop it. The audit log has when it was asked for and when it ended.

A cut leaves both keys known and some disks with each: whoever takes the lease goes on. **A node that was off** still has the old key, and says when it comes back that it lacks the
new one. If it is still allowed and is a member, a node that has it gives it: a person allowed it already. If not, its page says "This node has to be allowed again".
The node that is taken out is told to forget the old one, and whether it answered is shown. It may never answer: that is why the key changes.

### What was made before

| | After the change it opens |
|---|---|
| A snapshot inside a disk | As the disk. Its own key has not changed |
| A backup | As always, with the key of its repository. Restored, its disks get new keys |
| A copy of the machine made by Oxhive | It has keys of its own. Its wrapped key changes with the rest, if it is in the same location |
| A file or a drive that somebody copied apart | With the old key of the location. The recovery key opens it, because the list keeps the old key wrapped by it, also after the nodes drop it |

**The recovery key on paper stays the same**, and opens what there was and what there will be. The page says so: "Your recovery key has not changed. Keep it."
So this does not keep out who has a copy of the paper and reads the drive. When it ends, the page says that too, and offers the next step by itself:
"Whoever has copied your recovery key can still open these disks. Make a new one if somebody may have seen it." That is [another recovery key](../ENCRYPTION.md), and it is never made without asking,
because the old paper stops being of use. Copies of the drive made before open for ever with the paper of then.

Each node has a recovery key of its own today, and the one that writes the list of a location wraps it with its own. With two nodes the paper of the first one would stop
opening it. So the list has the key of the location once for each recovery key, and the page says which papers open it.

## What else is missing, whatever is chosen

- Encrypted disks are refused today in locations [kept on several nodes](../REPLICATED.md), and an encrypted machine cannot be moved to another node at all. Both have to be done first.
- The recovery key does not change: it is still the way out if all the nodes are lost.

## How it is proved

| What | How |
|---|---|
| A cut in the change | Cut before and after each flush, with a disk of each kind: every disk opens, and the paper too |
| A node taken away in the middle | The one that was changing the key, and one that was off meanwhile |
| The wrong node | One that is not a member any more, one with another certificate and one that asks for itself: refused, and in the audit log |
| A stranger with the drive | Every key, looked for as bytes, hexadecimal and base64 in the drive, the logs, the consensus, the answers of the API and a memory dump of each process that should not have it |
| A machine that runs while the key changes | With snapshots made meanwhile, which make QEMU write the header, and moved live several times: the header has the new key and the disk opens after a stop |
| The page never says too much | At each step, whether the node that is taken out opens each disk is compared with what the page says |
