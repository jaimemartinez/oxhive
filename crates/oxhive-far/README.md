# oxhive-far

Keeps the backups of other servers in a folder of this one. It speaks the part of S3 that a
repository of [`oxhive-backup`](../oxhive-backup/README.md) needs, and is a process of its own: if
`oxhive-vm` stops, copies go on arriving.

From the page it is set up in **Backups**, **Keep the copies of another server**. By hand:

```sh
oxhive-far --help
oxhive-far --dir DIR add-key office --name backup.example.com
oxhive-far --dir DIR serve --name backup.example.com
```

`add-key` also writes a code with the address, the key and the certificate, to paste in the other
server.

## What each key can do

| Key | Can | Cannot |
|---|---|---|
| `add` (the usual one) | Read its bucket and add to it. Say that a piece of data is damaged and send it again: the one that there was stays apart, in case that was a lie | Delete or replace a backup or its data |
| `all` | Also delete and replace | Leave its bucket |

- What arrives is encrypted. Without the recovery key of the other server, this one can only see what
  the [table of the repository](../oxhive-backup/README.md#encryption) says.
- An `add` key that is stolen can fill the disk. Give it a maximum with `--most-gib`.
- Old copies made with an `add` key are deleted on this side.
- In `site/`, where two sites say which one has each machine, the names that begin with `ours-` can
  only be written by the server that has the folder.
- Whoever controls this server can delete everything. Keep it apart from the one that it protects,
  with other passwords.

## For how long nobody can delete

```sh
oxhive-far --dir DIR lock office 30
```

No key deletes a backup of `office` for 30 days after it arrives, nor its data for 45. With a key of either kind, what is written over what is locked leaves what
there was in `kept/`. More days count for what is there too. Fewer, or 0, only for what arrives later. What is promised and what is not is in
[Protection of data](../../docs/PROTECTION.md#copies-that-nobody-can-delete-for-a-time).

| File | |
|---|---|
| `locked.json` | The days of each bucket, from when, and which keys can delete what is not locked. In `keys.json` those are written as `add`, so an earlier version deletes nothing |
| `clock.json` | The time that counts, which nobody changes with the clock of the system |
| `BUCKET/node/terms/` | Which pieces a later backup uses again, so they are kept from when it said so |
| `BUCKET/node/loose/` | What is replaced all the time and is not locked: the points of the machines copied to another site |

If `locked.json` cannot be read, nothing is taken nor given until it can. The administrator of this system can still delete the files with their own hands.

The certificate is its own, and the other server accepts only that one. With `--plain-http` there is
none: only behind something that adds HTTPS.
