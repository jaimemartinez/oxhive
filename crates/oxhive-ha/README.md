# oxhive-ha

Keeps the protected machines running, on another node if theirs is lost, **never in two places at
once**, and empties a node before its maintenance. The design, what is really protected and the limits
are in [docs/HA.md](../../docs/HA.md).

> Only on Linux, and only machines whose disks are in a storage location that other nodes also have can
> start on another one. The page *Availability* of the web interface says which ones could now.

```sh
oxhive-ha serve [--data DIR] [--listen 127.0.0.1:8095] [--vm 127.0.0.1:8080] [--supervised]
```

It needs `oxhive-cluster` running on the same node; it finds it through its data folder
(`DIR/cluster`, or `--cluster-dir`). `--lease-secs` and `--kill-secs` have to be the same on every node.

## Local API

Loopback only, with `Authorization: Bearer` and the token in `DIR/ha/api.token`. The address is in
`DIR/ha/api.addr`.

| Request | Body | Effect |
|---|---|---|
| `GET /healthz` | | `200` without a token: the process is alive |
| `GET /readyz` | | `200`, or `503` with the reasons why it cannot protect anything now |
| `GET /v1/ha` | | Nodes, machines and maintenance, with the reason for each decision in plain sentences. `stopped`, in a machine: when it last stopped by itself in the last day, why, and when and where it started again |
| `PUT /v1/machines/{id}` | `{"order":0}` | Protects a running machine of this node, or changes its order. Lower numbers start first |
| `DELETE /v1/machines/{id}` | | Stops protecting it; it goes on running |
| `POST /v1/machines/{id}/places` | | Where a protected machine of this node could be moved, and why not elsewhere. It changes nothing |
| `POST /v1/machines/{id}/move` | `{"to":2,"restart":false,"by":"ana"}` | Moves it to that node, once. With `restart`, if it cannot move while it runs it is shut down and started there. How it goes is its `wish` in the status |
| `PUT /v1/machines/{id}/wanted` | `{"running":true}` | Starts it or shuts it down. It also clears its failures |
| `POST /v1/maintenance/plan` | | What emptying this node would take. Touches nothing |
| `POST /v1/maintenance` | `{"plan":"id","accept_risk":false}` | Carries out the plan that was seen |
| `POST /v1/maintenance/{node}/restart` | `{"machine":100}` | Lets the machine that waits be shut down and started elsewhere |
| `DELETE /v1/maintenance/{node}` | | Ends or cancels the maintenance of any node |

A change is accepted when the cluster has saved it; `GET /v1/ha` tells how it goes. Errors: `409` with
the reason, `504` if it is not known whether it was saved, `401`.

## Tests

`cargo test -p oxhive-ha` simulates thousands of clusters with failures, checks that breaking any of the
rules is noticed, and starts three real nodes. With QEMU, KVM and
binutils, `python3 tests/real/run.py DIR_OF_THE_EXECUTABLES` does it with real machines. See
[how it is tested](../../docs/HA.md#how-it-is-tested).
