# oxhive-placement

Decides which node each VM goes on and **explains why**. It is a pure function: same input,
same output, with no clock, randomness, state or side effects.

```sh
oxhive-placement serve [--listen 127.0.0.1:8083] [--supervised]
oxhive-placement place < request.json     # also maintenance and rebalance
```

HTTP, loopback only: `GET /healthz`, `POST /v1/place`, `/v1/maintenance` and
`/v1/rebalance`. Limits: 16 MiB, 1000 nodes, 20,000 VMs.

```json
{ "cluster": {
    "nodes": [{ "id": "a", "domain": "rack-1", "cpu": 32, "memory_mib": 65536,
                "storage_gib": { "ssd": 2000 }, "reserved": { "cpu": 2, "memory_mib": 4096 },
                "online": true, "maintenance": false }],
    "vms": [{ "id": 101, "cpu": 4, "memory_mib": 8192, "disk_gib": 50, "priority": 1,
              "node": null, "replicas_on": [],
              "intent": { "tolerate": { "level": "domain", "failures": 1 }, "replicas": 3,
                          "class": "ssd", "together": [{ "vm": 102, "required": false }],
                          "apart": [], "movable": true } }, { "id": 102, "cpu": 1, "memory_mib": 512 }] } }
```

Maintenance adds `"node"` and, optionally, `"allow_reduced_redundancy"`; rebalancing takes
`min_spread`, `min_gain` and `max_moves`. A rejection is a 200 reply with its reasons; 422
means inconsistent input.

## Rules

- `reserved` is usage **unrelated** to the listed VMs; the engine adds up the VMs' own.
- Tolerating *f* failures requires 2*f*+1 replicas (a majority), always in distinct domains.
  Without `domain`, each node is its own domain.
- **Reserve:** a VM is only admitted if, in every promised failure combination, the protected
  VMs fit again all at once, with their separations and affinities. Nodes already down count
  as failures spent.
- Deciding that exactly is a bin-packing problem. The engine uses heuristics and a bounded
  search: a "yes" is a checked assignment; a "no" may be wrong.
- **Recovery:** list in `vms` a VM whose node is offline only when you know it no longer runs
  there. If necessary, it spends the reserve and warns.
- `movable: false` prevents moving it while running, not restarting it elsewhere after a
  failure.
- **Maintenance:** steps run one at a time and each one meets the rules. With
  `allow_reduced_redundancy` the node counts as one of the tolerated failures; with three
  nodes and three replicas that is the only way to drain one.
- **Rebalancing:** after applying a complete plan, the next call proposes nothing. With
  `max_moves` the plan may be cut short (`complete: false`).

## Limitations

- It only drains or rebalances by moving single groups: it does not swap VMs to make room.
- A batch is decided one VM at a time: it may reject one that would fit in another layout.
- Large batches that tolerate 2 or more failures are slow: 2000 VMs on 100 nodes at once
  take the better part of a minute (about 2 s with 1 failure).
- The reserve covers CPU and memory, not the space to rebuild lost replicas.
- It ignores performance and networking: only declared amounts count.
- Proposed changes are verified, but each is of a single kind; combinations are not searched.

`cargo test --release -p oxhive-placement -- --nocapture` prints timings and false rejections.
