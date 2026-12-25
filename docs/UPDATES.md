# Updates without stopping machines

*Nodes*, *Updates* changes the version of Oxhive on a node while its machines go on running. If the new
one does not work, the one before is put back by itself. `oxhive-update` does it: a small service with
root, in `crates/oxhive-update`.

## What goes wrong elsewhere

- **Everything is restarted at once**, so an error in one part leaves the node without any of them, and nobody
  knows which one it was.
- **There is no way back.** The version before is no longer anywhere, or it cannot read what the new one
  already wrote, and that is found out after returning.
- **A power cut in the middle** leaves files of two versions.
- **It says that it ended well because the installer did**, not because what it installed works.

## How it goes

1. **The package is uploaded** with its signature: the same `.deb` as always and the `.minisig` that
   [minisign](https://jedisct1.github.io/minisign/) makes for it. The service keeps its own copy, checks who
   signed it, that it is for this computer, that it is newer, that it can read the data, that there is space and that the
   system has what it needs. Nothing is installed.
2. **The installed version is kept** as a package. If it did not come through here, it is made again from what dpkg
   has written down.
3. **The files are changed** by dpkg, with the lock that apt takes. The processes go on with the old ones.
4. **Module by module**, each one is closed as with Ctrl-C and the supervisor starts it again, now with the
   new file. It has to say that it is healthy and stay so for five seconds before the next one is touched. The services with root
   go first, the one that has the machines goes after the other modules, and the supervisor goes last.
5. **All of them are watched for 20 seconds.** If none restarts, it is done.

With the first thing that fails, the files of the version before are put back and the modules that had changed
change back in the same way. If that does not work either, it stops there, says both reasons, and
asks for a person: the machines go on running.

A module that already did not work before is not asked to work after. A machine that ended meanwhile is named,
without saying that it was the update: it could have shut down by itself.

## Node by node

*Update several nodes* does the same on the nodes that are managed from this one, one after another, and on this one
last. It is written in `DATA/rollout.json` before each step, so it goes on after this node restarts.

1. All of them are looked at before touching the first: that they answer, that they trust a key and that no other update is under way.
2. The node gets the package and checks it by itself, as if it had been uploaded there.
3. With high availability, it is put in [maintenance](HA.md#maintenance) and its machines move away. If something
   cannot be moved, or there would be a risk, it stops: that is for a person to decide. Without high availability, or if it was not
   asked for, its machines go on running there.
4. It is updated as described above, and its maintenance ends.

**It stops at the first problem**: the nodes after it are not touched, those before keep the new version, and the one that failed stays in maintenance,
with its reason. A version works with the one before it in the same cluster only if whoever publishes it
tried it: that is not checked. It is done in the name of whoever asked for it, and stops if they may no longer do it.

## After a cut

Each step is on the disk before it is made. If the power goes, the service runs before all the others at
the next start, and leaves the files of **one** version whole:

- the one before, if it can read the data of the new one;
- the new one, if it cannot.

Then the rest starts, every module is checked, and only then is it said how it ended.

## The format of the data

Each package says a number, `Oxhive-Data`, in its control file. It goes up when the version before could not
read what the new one writes.

| New one | What happens |
|---|---|
| The same number | It can go back, by itself or from the page |
| A higher one | It has to be accepted that there is no way back. If something fails, it stops and asks for a person |
| A lower one | It is refused: it would not understand the data |

This is a promise of whoever makes the package. Nothing checks it when it is installed.

## Who can do it

Whoever administers the whole node, from the page or the API, and what they do goes to the audit log. But the VM manager
runs without privileges, and whoever took it over could ask for the same. So `oxhive-update` does not trust it:
it only installs what one of its keys signed, never an older version, and only
goes back to the one that was running just before.

The keys are public keys of minisign, in files `.pub` in `/etc/oxhive/update-keys` (of the node) or
`/usr/lib/oxhive/update-keys` (of the package). **There is none yet**: whoever publishes Oxhive has to make
one, keep its secret part away from the servers that build, and put the public one in the package. Until then the page takes no package,
and Oxhive is updated with `apt` or `dpkg`, which restart all of it at once.

## Limits

- If a change of the data has no way back, each node is updated from its own page.
- Only the package for Debian and Ubuntu. Not on Windows.
- It does not look for new versions: Oxhive asks nobody outside anything.
- QEMU and the system are updated with `apt`. The machines keep the QEMU with which they started.

## Not proved yet

- **Several nodes**: only in tests that imitate them, never with real nodes and a real maintenance.
- **Signatures of the real minisign**: only those of our own signer, which writes the same format.
- **Drives that lie**: a power cut is imitated by killing the test machine, which loses what it had not flushed. A real
  drive that says it has saved something and has not could do worse.
- **Real machines at work**: the trial of an installed node changes the version with a real QEMU running, but with nothing
  inside. In the trial of the package a process with its name stands for one.
