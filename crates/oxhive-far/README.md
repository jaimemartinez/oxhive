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

The certificate is its own, and the other server accepts only that one. With `--plain-http` there is
none: only behind something that adds HTTPS.
