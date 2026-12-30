# oxhive-watch

Metrics for Prometheus and alerts of the node, as a separate process. It only reads: from
`oxhive-vm`, from the supervisor and, if there is one, from the cluster, every 15 seconds and
over loopback. If it dies, the machines and the rest go on; the interface says that nobody is
watching.

```
oxhive-watch serve                    # the supervisor starts it by default
oxhive-watch check                    # reads watch.toml and says whether it is valid
```

It keeps everything in `DATA/watch`: `state.json` (alerts, silences and messages not delivered
yet), `destinations.json` (what was added from the page), the tokens and, if you write it,
`watch.toml`. [watch.example.toml](watch.example.toml) documents every option. Without
destinations, alerts only show in the interface.

## Alerts

| Rule | When | Must last |
|---|---|---|
| `vm_stopped` | A machine that was running is stopped and nobody asked Oxhive for it, or QEMU halted it | 30 s |
| `vm_memory` | The system ended a machine because the node had no memory left, or because its process took too much. It stays although the machine is back: until somebody says that they have seen it, or a day after the last time if it is not off. If it happens again meanwhile it is the same alert, which says how many times | At once |
| `groups` | A machine came from another node, by a move or by high availability, and here it is not in some of the groups of the firewall where it was. It ends when it is put in them, or when somebody says in *Networks* that it does not go there | 1 min |
| `container_stopped` | A container ended with an error and nothing starts it again, was started again 3 times in a row without lasting ten minutes, did not start with the node, or waits because the drive of the node is almost full. One that ended well, with code 0, is no alert | 1 min |
| `vm_space` | A file system inside a machine is 90% full with less than 20 GiB free, or will be full within 24 hours at the rate of the last 6 hours and of the last one. It is what its guest agent says: without one there is no alert. One for each machine, with all of them. It ends below 85%, or with 30 GiB free | 5 min |
| `container_space` | The disk of a container that runs, or one of its volumes, is 90% full. It ends below 85% | 5 min |
| `groups` | A machine came from another node, by a move or by high availability, or was restored, and here it is not in some of the groups of the firewall where it was. A copy whose original is still there, or that is not connected to its networks, is no alert. It ends when it is put in them, or when somebody says in *Networks* that it does not go there | 1 min |
| `disk_space` | In the drive of the machines, of the containers, of the backups or of a storage location: it is not available, less than 10% free, or full within 24 hours at the rate of the last 6 hours and of the last one. Also when less than 10% of the files that it takes are left, although it has space: ext4 decides how many when it is formatted. That one is `disk_space:NAME:files` | 5 min |
| `copies_at_risk` | A storage location kept in [several nodes](../../docs/REPLICATED.md) has disks without all their copies. It lasts until they are complete | 1 min |
| `copies_stopped` | Disks of such a location cannot be used, for lack of nodes or because a person has to decide | 30 s |
| `backup` | Of a machine or a container: a damaged backup or, with automatic backups on, none good for one and a half intervals (between 2 and 24 hours of margin) | 1 min |
| `attack` | The last backup of a machine or a container looks like the work of ransomware; its older ones are kept until somebody decides | At once |
| `backup_store` | The backups, their second copy or some record cannot be read. It is critical if the place of the backups changed and no automatic one begins until somebody decides about the previous ones | 1 min |
| `module` | The supervisor gave up on a module, it failed 3 times in a row or it does not answer | 1 min |
| `node` | Another node of the cluster does not accept connections on its cluster port, and is not in maintenance | 2 min |
| `cluster` | Most of the nodes of the cluster answer, but what this node asks is not saved in time. While it lasts no machine starts on another node | 1 min |
| `audit` | The audit log of `oxhive-vm` cannot be written, or has not reached its log server for 15 minutes | 1 min |
| `drive_failing` | A drive says that it is failing, or that it has no spare space left, or only lets itself be read. See [DRIVES.md](../../docs/DRIVES.md) | At once |
| `drive_worn` | A drive with sectors that it cannot read, errors that it could not correct, or 90% of its life used. It ends after an hour without it | 1 min |
| `node_memory` | Less than a twentieth of the memory of the node is free, or less than 2 GiB in a node of more than 40 GiB, or less than 192 MiB in one of less than 4 GiB. It says which machine grew the most in the last half hour. It ends when twice as much is free | 30 s |
| `scheduled` | A rule of [scheduled actions](../../docs/SCHEDULE.md) did not do something at its hour. It ends when its next time goes well, or when somebody dismisses it in *Rules* | At once |
| `qemu` | Machines that run a QEMU that can lose what they write when their disks are copied. One alert for the node, with their names. It ends when all of them have been started again with one that is corrected; see [`docs/MIGRATION.md`](../../docs/MIGRATION.md#a-fault-of-qemu-80-to-102-that-loses-writes) | 1 min |
| `mirror` | Of the drives of the system, that are a mirror: one failed or is not there, what it has could not all be copied, or they were used one without the other (critical); one is being filled, the node may not start from one, they are not the same, or the service that keeps them does not answer. See [ISO.md](../../docs/ISO.md) | 30 s |
| `ups` | The node is on battery (critical), its UPS has not been read for a minute, or the UPS says that its battery has to be changed | At once |
| `page_certificate` | The certificate that browsers are shown ends in less than 14 days, or has less than a quarter of its life left if it is a short one. It is critical when it has expired | 1 min |
| `clock` | Nothing keeps the clock of the node in time: no service does it, or none of its servers has answered. Not if somebody said on the page of how the node should be that it stays so | 30 min |
| `locks` | Machines protected by high availability with disks in a location without locks that other nodes see. One alert for each location, with their names. Only their deadline keeps two copies apart; see [`docs/HA.md`](../../docs/HA.md) | 1 min |
| `access_lost` | High availability started a machine here, and somebody who had it on the other node has not got it here. It names them. It ends when they have it, when the machine leaves or after a day | At once |
| `cluster_disk` | The disk of this node takes 0.25 s or more for each write of the cluster. Somewhere between 0.4 and 1 s, protected machines begin to be stopped when the leader of the cluster fails; see [`docs/HA.md`](../../docs/HA.md) | 1 min |
| `cluster_margin` | A node that votes does not answer, and if one more fails there is no majority. If the only ones that are off are in maintenance it waits for 30 minutes, and says since when they are | 1 min |
| `copy_changed` | High availability started a machine with a configuration that is not the one that its node told the cluster: somebody changed it in the shared location, or its node wrote it while cut off or without its last changes. Also, on the node that has a protected machine, that its last changes could not be given to the others for a minute. It ends when somebody says that it is right, or its protection is taken off | At once |
| `machine_access` | High availability started a machine, and the cluster could not say who had access to it by its tags. It ends when they are accepted | 1 min |
| `connections` | A card of a machine or container was refused a new connection in the last ten minutes, because it has as many open as it may. See [NETWORKS.md](../../docs/NETWORKS.md) | At once |
| `cluster_room` | 80% of what the cluster keeps for who has access to each machine is taken | 1 min |
| `no_data` | `oxhive-vm`, the supervisor, the cluster or the containers do not answer | 2 min |

- One message when it starts and one when it ends. What starts or ends within 30 seconds
  travels together. The end also has to last, so that something that comes and goes is one alert.
- Without data nothing starts and nothing ends: the alert stays, marked as "no news", and the
  lack of data is an alert of its own. Metrics that are not known are missing, never zero.
- A silence always has an end, 30 days at most. If it is still wrong by then, the message is sent.
- A machine switched off from inside counts as stopped without being asked to, and so does a
  container that ended with an error. If it is meant to be so, say it in the interface and the alert ends.

## Deliveries

Each destination has its own queue, in order, on disk. Retries wait from 10 seconds up to an
hour, for 3 days; a receiver that refuses the message is given up after 8 attempts. A message
may arrive twice if the process dies just after sending it: discard those with a repeated id.

**Webhook.** A `POST` with JSON, signed as in
[Standard Webhooks](https://www.standardwebhooks.com): `webhook-id`, `webhook-timestamp` and
`webhook-signature: v1,` plus the HMAC-SHA256 in base64 of `id.timestamp.body`. Check the
signature and refuse old timestamps.

```json
{"id":"…","at":1800000000,"node":"hive1","test":false,"alerts":[{"key":"vm_stopped:100",
 "status":"started","severity":"critical","title":"…","detail":"…","started":1800000000,"ended":null}]}
```

Another module of the node may have something to tell that is not an alert, like the weekly
summary of [`oxhive-advice`](../oxhive-advice/README.md). It goes to every destination through the
same queue, with `status` and `key` as `notice`, `severity` as `note`, and no end:
`POST /v1/notices` with `{"title","text"}` and the token in `DATA/watch/notice.token`, which is
good for nothing else. `POST /v1/notices/NAME` tells only the destination of that name, and
answers `404` if there is none, also in versions without it: it never ends up telling everybody.

It never follows redirects, ignores proxies and only connects to public addresses, checked
when connecting. `allow_private` opens private networks and this machine, never link-local ones.

**Chat.** From the page only: Slack (also Mattermost and Rocket.Chat), Microsoft Teams, Discord, Telegram, ntfy and
Gotify, each with the body that it takes, at most 3500 bytes of text (1900 in Discord), and without a signature. The names
that machines choose go as code or plain text, so they call nobody and open nothing. The addresses follow the same rules
as those of a webhook.

**E-mail.** SMTP always with TLS and a checked certificate; without them, nothing is sent.

Those of `watch.toml` have their secrets in files, read when it starts. The interface only shows
the host of a webhook, because many services put a password in the rest.

**From the page.** An administrator of the whole node can add and remove destinations without
touching any file. It needs the browser, the password and a second factor at that moment: whoever
receives the alerts knows what fails here, and the node connects to where they say. An account of
the company cannot do it, because this node does not know whether it has a second factor.

- They are kept in `destinations.json`, with their secrets, readable only by the user of the
  service. The secrets are not shown again, nor written in the logs or in the audit log.
- `watch.toml` is never written from the page. What it has is shown as such, and is changed there.
  If both have the same name, the one of `watch.toml` counts and the page says so.
- An address of this node, also a public one, or of a private network is refused unless that is
  accepted when adding it. Link-local ones never are. It is looked at again on the very address of
  each connection, for mail too. Plain `http://` only goes to addresses inside.
- An earlier version does not read `destinations.json` and leaves it as it is: meanwhile nobody is
  told there, and on updating again they come back. What a later version wrote and this one does
  not understand is kept, and said.
- An authority of your own for the certificate can only be given in `watch.toml`.

## Metrics

`GET /metrics` on `127.0.0.1:8094`, with the token in `DATA/watch/metrics.token`, which is good
for nothing else. For a Prometheus on another machine, add `--metrics-listen IP:PORT`: that
address serves the metrics and nothing else. It is not encrypted, so use a network you trust or
an HTTPS proxy.

```yaml
scrape_configs:
  - job_name: oxhive
    authorization: { credentials_file: /etc/prometheus/oxhive.token }
    static_configs: [{ targets: ["127.0.0.1:8094"] }]
```

## Limitations

- If the whole node goes down, only the other nodes of its cluster can tell. Each node sends its
  own messages: with destinations on all of them, all of them tell.
- The rules, and the destinations of `watch.toml`, change in that file and need a restart of the module.
- With the alert of `disk_space` under way, nothing new is sent if it gets worse.

## Tests

`cargo test -p oxhive-watch`: a made-up clock for the life of the alerts, and fake web and mail
servers on this machine for the deliveries. Nothing leaves it.
