# oxhive-cluster

Cluster membership, consensus-backed shared state (Raft, using `openraft`) and HA leases.

```sh
# First node
oxhive-cluster init --name a --address 10.0.0.1:8700 --domain rack1
oxhive-cluster serve
oxhive-cluster invite                      # single-use invite, valid for 10 min

# Each new node ("-" reads the invite from stdin and keeps it out of shell history)
oxhive-cluster join - --name b --address 10.0.0.2:8700 --domain rack2
oxhive-cluster serve
```

```sh
oxhive-cluster remove b                    # for ever; it says first what would happen
oxhive-cluster go-on-alone                 # most of them are lost: with the service stopped, on the one that is left
```

How a node leaves, and what a cluster does when most of its nodes are lost, is in
[Taking a node out of the cluster](../../docs/MEMBERS.md).

A node contributes all the memory that it has, read again while it runs. With `--memory-mib` it contributes that much, and
`oxhive-cluster memory automatic` or `oxhive-cluster memory 32768` changes it later. The figure of its registration stays as it was,
for versions of before, and the last one goes beside it in the record `memory-<id>`.

The invite is a secret. Using it, or restarting the node that issued it, voids it. An admitted node
does not vote until it has started and caught up.

## Guarantees

- **Without quorum** the host is never rebooted and nothing is stopped: reads still work
  (`"quorum": false`, the data may be stale) and writes fail within 5 s, or right away once the loss
  is known.
- **2 voters tolerate no failures**; `join`, the log and `warnings` in the API say so. Use 3.
- **Maintenance**: a single value per node. It blocks new leases; existing ones can be renewed.
- **Disk**: votes and log entries are acknowledged after redb's fsync. If `raft.redb` is missing, the
  node refuses to start: a voter without memory can split the cluster.
- **A drive that gives errors**: after one, Linux goes on showing what the drive does not have. So every
  time the node starts, `raft.redb` is read from the drive itself (Linux). If the drive lacks something, it
  was never confirmed, and the node goes on from the last thing that was. If the system does not let go of
  what it shows, or the drive gave an error and cannot be read directly, the node does not start and asks
  for the host to be restarted. If the database is damaged, it does not start either. It does not cover a
  drive that says that it has kept something and loses it later. In all these cases the machines
  without high availability go on; the protected ones stop, and start on another node if there is a majority.
- **Network**: Noise `IKpsk2` (a key per node plus a cluster key), no certificates. Unknown peers are
  rejected. Keys live in `node.json` and `api.token` (0600 on Unix; on Windows, the directory's
  permissions apply).

## Local API

Loopback only, `127.0.0.1:8701` by default, with `Authorization: Bearer <api.token>`.

| Request | Body | Effect |
|---|---|---|
| `GET /healthz` | | `200` without a token; means the process is alive, not that there is quorum |
| `GET /v1/cluster` | | Local status. `failures_tolerated` counts the nodes that answer this one now, `failures_tolerated_with_all` every one that votes, and `missing` names the difference |
| `PUT /v1/nodes/{id}/maintenance` | `{"active":true}` | Changes maintenance |
| `GET /v1/nodes/{id}/removal` | | What removing it would do to the majority, and in `refused` why it cannot be done. The leader judges it |
| `DELETE /v1/nodes/{id}` | `{"by":"ana"}` | Removes it for ever |
| `POST /v1/rise` | `{"above":1766000000000}` | Takes the log above a number that another cluster used, if it is at most 20 000 above |
| `POST /v1/leases/{vm}` | `{"duration_ms":30000}` | Acquires the lease for this node |
| `PUT /v1/leases/{vm}` | `{"epoch":12}` | Renews it |
| `DELETE /v1/leases/{vm}?epoch=12` | | Releases it |
| `GET /v1/state` | | Everything other modules decide from: status, last entry applied, leases and records |
| `PUT /v1/records/{key}` | `{"value":"text","expect":12}` | Writes a small shared record, only if it is still at that version or, to create it, if no record has been deleted since that entry (`applied`; with `0` this is not checked). With `null`, deletes it. Returns `{"version"}` |
| `POST /v1/invites` | `{"minutes":10}` | Creates an invite |

Errors: `503 no_quorum`, `504 uncertain` (may or may not be applied), `409 conflict`, `404`, `400`, `401`.

### Using a lease

1. Note the time on your monotonic clock **before** acquiring or renewing. On success, the lease is
   valid for `duration_ms` from that moment. Renew every third of the duration.
2. If the deadline passes without a renewal, stop the VM. VMs without an HA lease are left alone.
3. Release the lease only once the VM is stopped.
4. Pass the `epoch` to the storage, which must reject any lower than the last one seen. Without that,
   a frozen process could write after losing the lease.

Another node gets the lease only when the leader has gone the full duration plus 10 % (at least
500 ms) without seeing a renewal, measured on its own clock. After a restart, the leader counts from
zero.

## Limitations

- Nodes cannot change address or rotate keys. A removed one takes one of the 64 places until another comes with its name or address.
- Invites and joining need quorum.
- At most 64 nodes and 4096 leases. The whole state is rewritten on every change.
- Records: up to 8192, 64 KiB each and 2 MiB in total, without control characters.
- All nodes need the same version: one that does not know a type of entry in the log cannot apply it.
