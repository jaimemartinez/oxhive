# oxhive-balance

Rules between the machines of a cluster, and which move is worth it. It moves nothing by itself. The design and its
reasons are in [docs/BALANCE.md](../../docs/BALANCE.md).

```
oxhive-balance serve --cluster-dir /var/lib/oxhive/cluster
```

It needs `oxhive-cluster` and `oxhive-vm` on the same node, and it has to run on every node. Its address and its tokens are in
`balance` inside the data folder: `api.token` is what `oxhive-vm` uses to ask it, and `reader.token` what it uses to
ask `oxhive-vm`, which only lets it read and ask whether a machine could be moved. `seen.json` is when each machine arrived.

| Route | What |
|---|---|
| `GET /v1/balance` | Rules, how busy each node is, advice |
| `PUT /v1/rules` | `{ rules, version }`, all of them |
| `POST /v1/rules/check` | `{ rules }`: what would happen. It changes nothing |
| `PUT /v1/settings` | `{ limit }`, percent |
| `POST /v1/dismiss`, `POST /v1/restore` | `{ key }`: put advice away for 30 days, and bring all of it back |
| `GET /healthz` | Without token |
