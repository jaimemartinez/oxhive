# Audit log

Who did what, when, from where and with what result. It is in "Audit", for administrators of
the whole node and for roles that include it; each person sees their own recent logins in "My account".

## What is recorded

- Every request that changes something, by the catalogue in
  [`actions.rs`](../crates/oxhive-vm/src/audit/actions.rs). A route without a line there is refused,
  and a test fails.
- Logins, failed ones too; passwords, second factors, users, tokens and paired nodes.
- With a [company account](../README.md#company-accounts): who came in and who did not, with the
  provider and the number it gives that person; the users that a rule creates, their access when
  their groups change it, and the accounts linked and unlinked. The same with the
  [directory](DIRECTORY.md), also when it changes somebody who already had a session.
- What somebody known asked for and was not allowed to do.
- What [high availability](HA.md) starts, stops and moves, a machine that reached its deadline and one that
  another node took over, as done by *High availability*.
- What else Oxhive does on its own (automatic start, backups, test restores, taking away the access to a
  machine whose number becomes free) and `oxhive-vm passwd`.
- What is asked of another node from the page of this one: see below.
- Consoles: one record when somebody starts looking or typing and one when they stop for two minutes.
  Never what was typed or shown.
- Exports of this log, machines [exported](EXPORT.md) and downloaded, and recovery keys shown. Other reads are not recorded.

## Between nodes

Each node has its own log, and what is done from [another one](NODES.md) leaves a record in both:

- In the node that does it, like any other action, by `ana@office`. `office` is the name that was given
  here to that node when pairing: it cannot choose it. That it was ana is only what office says. The
  address is that of office. What has to be recorded before being done is refused if it cannot be
  recorded **here**.
- In the one it was asked from, `ana asked node madrid to delete machine 102`, with the address of ana.
  It is an action of its own (`node.ask`), so it never counts as something done to the machine 102 of
  this node, and it keeps the same fields of the request as the other one, never more.

| The record where it was asked | |
|---|---|
| Sent | The other node accepted it. How a task ended is in its log |
| Refused | By this node or by the other one |
| Failed | The other node could not do it, or it was not reached: nothing was sent |
| Unknown | The answer was lost or not understood: it may have been done |

If only the log of the node where it was asked cannot be written, it goes on, with the warning. The page
shows the log of another node to administrators of both, if that node was let manage it as an administrator.
Changing which nodes may act here, and with which role, has to be recorded before it counts.

With a token, its name is recorded, never its value. Of each request only the fields in the
catalogue are kept: no passwords, codes, keys or initial configuration. The reason of a failure may
quote what was sent, so it is not kept either: the page takes it from the list of tasks while it is
still there. If somebody tries to log in with a name that does not exist, the name is not kept,
because it is often a password typed in the wrong place.

## If it cannot be written

What destroys something or changes who may do what is **refused**: deleting, going back to a
snapshot, migrating, users, tokens, second factors, the company provider, networks, storage
locations, paired nodes, the schedule of the backups. The rest goes on, the interface shows a
warning, the reply carries the header `x-oxhive-not-recorded`, the alerts module raises an alert, and
once it can be written again it says how many records are missing.

A sign-in with a company account that would create a user or give more access is refused too. One
that takes access away goes on, because the opposite would be worse; so does taking away the access to
a machine that is gone.

Each action leaves a record before and another after. Without the second one, because the server or
the node died, the result is shown as unknown.

| | Waits for the disk |
|---|---|
| Before something that would be refused | Yes: if the power fails, it is there |
| Everything else, and all the results | No: written at once and on disk within about a second |

If the drive gives an error, the system may drop what it had not written yet, and go on showing it. So the server keeps what the
drive has not confirmed, and writes it again when it can, never over something else. It writes that
file whole in a new one, which takes its place when it was read back from the drive, and only then goes on. That needs room for one more
file: 8 MiB if nothing was changed. If the server also dies before that, those
records are lost: they are of the last second, or of actions that were refused.

### If its drive stopped answering

With room again, or after errors that pass, the log goes on by itself. After a drive that stopped answering it may not: once the file
system cannot write its own notes the system closes it, and it stays closed even if the drive is well again, until somebody mounts it again.

1. See which drive it is and what it says: `findmnt -T /var/lib/oxhive/audit` and `journalctl -k`. If it keeps failing, copy what you can
   from it before anything else, and replace it.
2. If it is the drive of the system, shut down the machines you can and restart the node.
3. If it is another one, shut down the machines with something on it and stop Oxhive (`systemctl stop oxhive`): `umount` refuses while
   something is open there. Then unmount it, check it with `e2fsck -f` (for ext4) on the device that `findmnt` said, and mount it again.
   Never check it while it is mounted. Start Oxhive.
4. Look at the chain with `oxhive-vm audit verify`.

If Oxhive was not stopped, it goes on by itself once the folder is back, and writes what the drive had not confirmed. If it was, those
records are lost: see above which they can be.

## Files

In `audit` in the data folder, one record per line, never rewritten. Up to 64 MiB in 8 parts: when
there is no more room the oldest part is deleted, and that is recorded too. The commands never delete any. Change it with
`--audit-mib` (`OXHIVE_AUDIT_MIB`), and limit the age with `--audit-days` (`OXHIVE_AUDIT_DAYS`): a
part goes when all of it is older, so records can last up to an eighth more.

Failed logins, refusals and what anybody may do with their own account are written up to 100 at once
and then one a minute for each origin. Beyond that they are only counted, so that nobody fills the
log to push out the rest. Somebody with permission to change machines can still fill it.

## What the chain proves

Each line starts with a hash of itself and of the previous one.

```sh
oxhive-vm audit verify
```

It notices records that were edited, removed or moved, and an end that was cut off, and tells
apart the last line that a crash left unfinished. The page does the same check.

**It does not prove that the log is true.** Whoever is root on the node, or the user of the
service, can write all of it again with correct hashes, and nothing in it would show. That is only
noticed with a copy of the last hash that they cannot reach:

- "Prove it later" in the page gives a line to keep. Later: `oxhive-vm audit verify --head LINE`.
- `GET /api/audit` gives it in `head`, for a program on another machine with a token.
- [Sent to another computer](#sent-to-another-computer), each record is there as soon as it is written.
- With Prometheus on another machine there is nothing to do: `oxhive_audit_records` and
  `oxhive_audit_check` are the number of the last record and the first 48 bits of its hash. To
  compare them: `oxhive-vm audit verify --head RECORDS:$(printf '%012x' CHECK)`. It is enough to notice
  a rewritten log, not to resist somebody willing to spend a lot of computing on making it match.

Nor does it prove that a person was at the keyboard, only that their session or token was used. Behind
a proxy, the address is that of the proxy, unless it is one of the [trusted ones](ACCESS.md#behind-a-proxy). What was written after the last copy of the hash is as
trustworthy as the node.

## Sent to another computer

In "Audit", "Log server...": its name, its port (6514) and, if its certificate comes from an authority of the company, that
authority. From then on each record goes there as it is written, by syslog over TLS (RFC 5424 and 5425), which
rsyslog, syslog-ng and the usual log products take. Whoever takes the node later cannot erase it there.

- **Its certificate is checked**, with its name. There is no way to turn that off, and plain syslog is not offered: whoever
  is on the network would read who does what, and could write records of their own. The server does not check who sends, so let
  only the nodes reach its port.
- **Nothing here waits for it.** The files of the log are the queue. What did not arrive is sent later, also after a restart, for as
  long as the files are kept. The page says since when it does not arrive, why, and how many records wait; after 15 minutes there
  is an [alert](../crates/oxhive-watch/README.md). If a part of the files had to be deleted before it was sent, the page says how many records never arrived.
- **Some may arrive twice**, and none is skipped. Syslog has no answer, so a record counts as arrived when the
  connection is still good 45 seconds after it was sent; after a cut it goes on from the last one that counts.
- **What is sent is the line of the file as it is**, with its hash, and nothing else: no more private than the log of here.
- A new server gets everything that is kept.
- Changing or stopping it takes an administrator of everything, from the browser, with their second factor if they have one. It is
  recorded, and that record is sent first. Somebody with root on the node can stop it without that: then the last thing that the other
  computer has is from before.

With rsyslog and `rsyslog-gnutls`, in `/etc/rsyslog.d/oxhive.conf` of the other computer:

```
global(maxMessageSize="64k" defaultNetstreamDriver="gtls"
  defaultNetstreamDriverCAFile="/etc/rsyslog.d/tls/ca.pem"
  defaultNetstreamDriverCertFile="/etc/rsyslog.d/tls/server.pem"
  defaultNetstreamDriverKeyFile="/etc/rsyslog.d/tls/server.key")
module(load="imtcp" streamDriver.name="gtls" streamDriver.mode="1" streamDriver.authMode="anon")
template(name="oxhive" type="string" string="%msg%\n")
input(type="imtcp" port="6514")
if $app-name == "oxhive" then action(type="omfile" file="/var/log/oxhive-audit.log" template="oxhive")
```

With several nodes, a file for each one: `%hostname%` in its name. What arrived is checked with the same chain, on any computer with the program:

```sh
oxhive-vm audit verify --received /var/log/oxhive-audit.log
```

It takes the repeated ones, and notices what is missing, changed or of another log. The log server cannot be asked for a certificate of the
node: that is not made.

It is tried in `crates/oxhive-vm/tests/real/syslog.py` with rsyslog 8.2312: a certificate of another authority, the server killed and back,
a restart of Oxhive while it is away, and the whole file verified afterwards. Other log servers have not been tried.

## What was tried

On drives made for it, with ext4 (`packaging/trial/audit-drive.py`): one that fills up, one with bad sectors for a while, one that stops
answering, and one read as a power cut would leave it while eight people change things at once. What was confirmed is looked for in a copy
of the drive, not where it is mounted.

| | Confirmed changes | Missing |
|---|---|---|
| Bad sectors, three times | 1,295 | None |
| Bad sectors, six times, eight people at once | 15,657 | None |
| Five power cuts, eight people at once | 849 to 4,944 | None |
| Drive that fills up, and one that stops answering | 28, and 21 | None |

In all of them the chain is whole; meanwhile what has to be recorded is refused with its reason, and a machine can
still be stopped. The same trial with a server that does not wait for the drive, or that does not write again after an error, does miss
records. Other file systems, and a real drive that breaks, have not been tried.
