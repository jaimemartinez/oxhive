# oxhive-backup

Deduplicated backup repository in a plain folder. `oxhive-vm` uses it as a library; the
executable works on its own, so backups can be recovered without the rest of Oxhive.

**Not encrypted yet**: anyone who can read the folder can read the disks.

```sh
oxhive-backup --repo DIR list
oxhive-backup --repo DIR verify ID
oxhive-backup --help
```

## Format

| Path | Contents |
|---|---|
| `format.json` | Version of the format |
| `chunks/ab/ab…` | Up to 1 MiB of data, named by the BLAKE3 of its plain contents, with LZ4 when it helps |
| `backups/ID.json` | A checksum and the record: owner, configuration, disks and the chunks of their indexes |
| `verified/ID.json` | When it was last read back, and how much was damaged |
| `damaged/` | Chunks set aside by a verification |

Chunks full of zeros are not stored. The list of chunks of each disk is stored as chunks too.

## Rules

- **Every backup is complete.** All the data in use is read each time; only what is missing is
  stored. There is no changed-block tracking to go wrong, and no chain: any backup can be
  deleted without affecting the others. The price is reading more.
- **A backup exists only when it is whole.** Its record is written after everything it needs
  has been fsynced. After a power cut there are leftovers, never a half backup.
- **Leftovers are not trusted.** Only chunks used by finished backups are reused.
- **Verifying means reading.** Every chunk is read, decompressed and checked. A damaged one is
  set aside, so the next backup with the same data stores it again and repairs the old ones.
- **When in doubt, nothing is deleted.** If the record of any backup cannot be read, cleaning
  stops, because it is unknown which chunks it needs. Cleaning never runs alongside a backup.

On Windows a folder cannot be fsynced, so a power cut may lose the most recent backup.
