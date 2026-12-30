# Logs in one place

*Nodes*, *Logs* shows together, by time, what every part of Oxhive said on a node. The code is in
`crates/oxhive-vm/src/logs.rs` and `ui/logs.js`.

## What goes wrong elsewhere

- **Each part has its log somewhere else**, with its own commands, and whoever has a problem has to know
  which one failed before looking.
- **The log that is asked for to help carries private data**: names, addresses, serial numbers and now and
  then a password. Whoever sends it finds out later, or never.
- **An empty search looks like good news** although one of the logs could not be read.
- **A log fills the drive** that the machines need.

## What is there

| From | Where it is kept | Limit |
|---|---|---|
| The modules | `DATA/logs/NAME.log`, written by themselves | 10 MiB and 3 older copies for each one (`[log]` of the supervisor) |
| The services with root and the supervisor | The journal of systemd, read through [`oxhive-node`](DRIVES.md#how-it-is-read) | That of the journal |
| QEMU, for each machine | `DATA/vms/ID/qemu.log` | Begins again on each start. A guest can make its QEMU complain without end, so past 4 MiB only its last 256 KiB are kept |
| What was done | The tasks, which are on their own page too | The last 200 tasks |

Nothing is copied to another place, so there is nothing more to limit or to delete.

- **Time.** The modules write straight to their file, so that they do not depend on the supervisor, and
  they do not write the time. The supervisor writes down beside it, in `NAME.times`, how long the file was at each
  moment. A line is at most ten seconds older than what the page says, and usually one. Without a
  supervisor, or for what QEMU says, it is the last time that the file was written.
- **By machine or container.** What QEMU said of the machine, its tasks, and the messages that name it by its number or its name.
- **Only problems** takes what says that it is a warning or an error, by its words: the modules do not mark
  them in any other way. It may leave some out.
- What could not be read is said above the list.
- Passwords, tokens and keys are replaced by `(hidden)`, also on the page. The first password of `admin` is
  still in the file, for whoever has root.

Only administrators of the whole node see it, and whoever has [that permission](ACCESS.md#the-node-updates-drives-and-logs)
over everything, because it names machines, people and addresses. It is not a proof of anything: that is the [audit log](AUDIT.md).

## The report

*Report…* makes one text with the state of the node, its services, its drives and the last messages of
each part (up to 1500 lines each and 3 MiB in all), to send to whoever helps. It is shown before it is saved, and Oxhive sends
it to nobody. Making it goes to the audit log.

In it, these are replaced by made-up names that are the same in the whole text, so that it can still be followed:
nodes, users, machines, storage locations, IP addresses, MAC addresses, mail addresses, identifiers (UUID),
serial numbers and the folders of people. The number of each machine stays, and so do the addresses of the computer itself
(`127.0.0.1`).

It is done by rules over free text, so it cannot be perfect: a name that Oxhive does not know, such as that of another
computer or of a folder, stays. That is why it asks to be read first.

## Not proved

Secrets are found by how they are written: a name that announces them, such as `password`, or a long text without meaning. **One
without a telling name that looks like a word will be shown**, on the page and in the report.
