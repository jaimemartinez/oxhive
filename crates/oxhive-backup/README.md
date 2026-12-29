# oxhive-backup

Deduplicated backup repository in a plain folder, encrypted or not. `oxhive-vm` uses it as a
library; the executable works on its own, so backups can be recovered without the rest of Oxhive.

```sh
oxhive-backup --repo DIR --key-file KEY init
oxhive-backup --repo DIR --key-file KEY list
oxhive-backup --repo DIR --key-file KEY verify ID
oxhive-backup --repo DIR --key-file KEY repair ID --from OTHER --from-key-file OTHER_KEY
oxhive-backup --repo DIR --key-file KEY sync --to OTHER --to-key-file OTHER_KEY
oxhive-backup --repo PLACE.json history
oxhive-backup --repo PLACE.json --key-file KEY --at 2026-12-24T10:15 go-back
oxhive-backup --help
```

Without encryption (`init --unencrypted`, or the repository `Repo::open` creates), anyone who can
read the folder can read the disks. Encryption is chosen when the repository is created; to
encrypt an existing one, create another and `sync` to it.

## Format

| Path | Contents |
|---|---|
| `format.json` | Version of the format, 1 without encryption and 2 with it; there, also the wrapped key |
| `format.copy.json` | Copy of the previous one, only with encryption |
| `chunks/ab/ab…` | Up to 1 MiB of data, named by the BLAKE3 of its plain contents, with LZ4 when it helps |
| `backups/ID.json` | A checksum and the record: owner, configuration, disks and the chunks of their indexes |
| `verified/ID.json` | When it was last read back, and how much was damaged, by itself or in what it shares with another |
| `guards/ID.json` | Until when it cannot be deleted, and who is using it |
| `holds/MACHINE.json` | That no rule deletes backups of a machine until a person decides, and why |
| `damaged/` | Chunks set aside by a verification |
| `terms/` | Only where nobody can delete for a time: which chunks are locked, by the first 16 bytes of their name, and until when. Encrypted, except in another Oxhive server, which reads them |

Chunks full of zeros are not stored. The list of chunks of each disk is stored as chunks too.

## Rules

- **A machine that is held loses no backup by a rule.** The mark is beside the backups, so that every
  server that uses the repository respects it. The rules are of those servers: this library only keeps
  the mark, and versions of the server from before it do not know it.
- **Every backup is complete.** Only what is missing is stored, and there is no chain: any backup
  can be deleted without affecting the others. The library can be told which parts changed since
  another backup, and then takes the rest from it without reading it; it can also read everything
  and fail if something else had changed. When `oxhive-vm` trusts those notes is in
  [PROTECTION.md](../../docs/PROTECTION.md#only-what-changed).
- **A backup exists only when it is whole.** Its record is written after everything it needs
  has been fsynced. After a power cut there are leftovers, never a half backup.
- **Leftovers are not trusted.** Only chunks used by finished backups are reused. The rest is written
  again even if it reads back well: after an error of the drive the system can show what never got to
  it. Far away, a copy also uses those of its previous attempt.
- **Verifying means reading.** Every chunk is read, decompressed and checked. A damaged one is
  set aside, so the next backup with the same data stores it again and repairs the old ones.
- **What is verified comes from the drive.** On Linux each piece is taken out of the memory of the
  system before it is read, also in `oxhive-far`. What another computer remembers is beyond that.
- **Repairing takes only what is missing**, from another repository with any key, or from whoever
  has the disks. A piece is stored only if its contents give the name that was lost, so it does not
  matter whether the place that it comes from can be trusted. What another repository calls it is
  known from the backups that both have, which list the same pieces in the same order.
- **A protected backup is not deleted before its date**, by anyone who goes through this library
  or its command. The date can only be put off. It does not stop somebody who can delete files in
  the folder. What that covers is in [PROTECTION.md](../../docs/PROTECTION.md).
- **When in doubt, nothing is deleted.** If the record of any backup cannot be read, cleaning
  stops, because it is unknown which chunks it needs. Cleaning never runs alongside a backup.

- **A record never takes the place of another.** Names have a random part, and a record is written
  only if there is none with its name. Versions before this one called an unencrypted backup by
  the number of its machine and the second: two servers with a machine of the same number could
  end in the same second, and one backup was lost. Update every server that shares a repository;
  one that is not updated can still lose its own that way, but not those of an updated one.

On Windows a folder cannot be fsynced, so a power cut may lose the most recent backup.

## A drive that hangs

`Apart` keeps a folder in another process, which runs `keep_folder`, and `Repo::open_through` uses a repository by means of it. It does the same
steps as here and in the same order, so what is said above holds. Each thing that is asked has a thread of its own there. When one goes for 3 minutes without
a step, that process is given up and killed, and everything that was waiting for it gets an error that `is_silent` knows.
The keys stay on this side. See [docs/PROTECTION.md](../../docs/PROTECTION.md#when-the-drive-hangs).

## Encryption

**If you lose both the passphrase and the recovery key, the backups are lost.** There is no
other way in. So a repository is not created until its recovery key has been typed back or
written to a file (`--recovery-file`). Print it and keep it away from the machine, and try it
once: a file with the recovery key works as `--key-file`.

- A random 256-bit key encrypts the repository. `format.json` keeps it wrapped twice: with the
  passphrase (Argon2id, 64 MiB and 3 passes) and with the recovery key (128 random bits).
- Changing either (`passphrase`, `recovery-key`) wraps the same key again and rewrites no data.
  So it does not shut out somebody who knew the old one and kept an old `format.json`: if a
  key has leaked, create another repository.
- Chunks, records and results of verifications use XChaCha20-Poly1305 with a random nonce, and
  their name is authenticated: a file that is altered, cut, renamed, swapped or brought from
  another repository is damaged. Chunks are named with keyed BLAKE3. Each use has its own key.
- The wrapped key is as necessary as the passphrase, hence its second copy. If `format.json` is
  damaged, the error says so when the copy works; nothing is replaced on its own.

The server makes backups without anyone present, so it reads the passphrase from a file with a
single line: outside the repository and, on Linux, with permissions 600 or it is rejected. On
Windows the permissions are not checked: restrict them yourself. To change the passphrase, run
`passphrase NEW_FILE` and then give the server the new file.

What somebody with the folder, but not the keys, can still do:

| | |
|---|---|
| Learn | Number of backups and when each was made; number of chunks and their size once compressed, and so roughly how much data there is, how much changes and which backups are followed by many new chunks |
| Guess | The compressed sizes of a known image may be enough to recognize it. Somebody who can also write inside a VM can tell whether a chunk was already stored |
| Do | Delete or damage anything; go back to an older state of the folder or bring back a deleted backup, which looks valid; try passphrases without limit, so choose a long one |
| Not do | Read contents, names, owners or configuration; alter or forge a backup without it being detected |

Deleting and going back are only solved by another copy out of their reach. Somebody who
controls the server while it works has the key, and none of this protects from that.

An unencrypted repository put in place of the encrypted one is rejected whenever a key is given.

## Copies in another repository

`sync` copies the backups that another folder lacks: a second drive, or an NFS or SMB mount.

- The destination must exist: create it with `init`. If it is missing, or is the empty folder of
  a drive that is not mounted, the copy fails and nothing is created there.
- Each repository has its own keys. Only the chunks that the destination lacks are read, checked
  and written. Copying from an encrypted repository to an unencrypted one needs `--decrypt`.
- The record goes last, as in a backup. After an interruption, run it again: it goes on.
- **It never deletes in the destination**, whatever happens in the source. Old copies there are
  deleted by hand. One that was deleted there comes back while it is still in the source and
  selected.
- `--owner` and `--newest` choose; the newest go first. A backup damaged in the source is not
  copied, the others are, and the command fails at the end.
- Missing chunks and damaged records of the copies are repaired. Damaged chunks are noticed by
  verifying the destination, not by copying: verify there too.

Cleaning a shared folder from one machine while another writes relies on the locks of the
network file system. If in doubt, clean only when nobody is copying. An SMB server forgets them when it
starts again, so there, on Linux, whoever uses the folder also leaves a file in `locks/`, as [below](#in-s3-compatible-storage). If
a node dies meanwhile, the others may have to wait up to half an hour to clean.

## In S3-compatible storage

Where the command takes a folder, it also takes a JSON file that says how to reach a bucket:

```json
{
  "url": "https://s3.example.com",
  "bucket": "copies",
  "folder": "node-1",
  "region": "us-east-1",
  "key": "KEY",
  "secret": "SECRET",
  "limit": 4096
}
```

`limit` is in KiB per second and can be left out. It is of what is sent there. What is read from there has
no limit unless `limit_back` gives it one. `ca` takes the certificate of the server, in PEM, if
no known authority signed it. The file has a secret in it: keep it readable only by its user.

- The files are the same as in a folder, so either can be copied into the other with any tool.
- It has to be encrypted. An unencrypted one is refused.
- What the storage has to know how to do is in
  [PROTECTION.md](../../docs/PROTECTION.md#what-a-storage-has-to-know-how-to-do).
- There are no locks, so whoever uses it leaves an object in `locks/` and renews it every 5 minutes.
  One that has not been renewed for 30, by the clock of the storage, counts for nothing; whoever
  cannot renew its own stops writing after 20.
- [`oxhive-far`](../oxhive-far/README.md) gives the same from a server of your own, with keys that
  cannot delete.
