# Use over time

The page of a machine and that of a node show what they used in the last hour, day, week, month or
year. The code is in `crates/oxhive-vm/src/metrics.rs` (what is kept), `src/manager/measure.rs` (what
is measured) and `ui/usage.js`.

## What is measured, and by whom

| | Machine | Node |
|---|---|---|
| Processor | By the host: the QEMU process, over all its cores | All cores |
| Memory | By the host: what QEMU takes, **not** what the programs of the guest use | In use |
| Disk speed and latency | By QEMU, outside the guest | The physical drives (Linux) |
| Space | What the files of its disks take, **not** how full they are inside. In a linked machine, only its differences. Not known if one of them is on an LVM or ZFS volume | Used on the drive of the data folder |
| Network | By the host if all its cards are on a bridge or a virtual network (Linux). Behind NAT the host cannot tell, so it is what the **guest agent** says, which may be anything; without an agent, nothing | The physical cards (Linux) |

The page says it too. Partitions, LVM, RAID, bridges and tunnels of the node are not added, because
they would count the same twice. On Windows the drives and the network of the node are not measured.

The processor and the memory are looked at every 2 seconds and the rest every 10, so these are the
shortest peaks that can be seen. The latency is the time of all the operations divided by how many
there were; its highest is that of the worst 10 seconds, not of the worst operation.

Something not measured leaves a gap, never a zero: the machine was off, Oxhive was stopped, QEMU or
the guest did not answer.

## What is kept

| For | A record every | Shown |
|---|---|---|
| 1 hour | 10 s | 360 points |
| 1 day | 1 min | 1440 points |
| 31 days | 10 min | the week as it is, 1008 points; the month by 30 min, 1488 |
| 366 days | 2 h | by day (of UTC), 366 points. Whole, 4392 points, only through the API (`range=detail`): [the advice](ADVICE.md) needs it |

Each step is a multiple of the previous one, and gives about as many points as a chart has pixels:
more would not be seen, and fewer would hide something. The month is kept finer than it is drawn
because the week comes from it, and the year is drawn by days because with less
each day and its night would make a solid block. Each record has the average and **the highest** of each thing, so a peak of
2 seconds is still there a year later; only when it was is less exact. All are added up from the
samples themselves and not from the previous step.

A file has the same size from the first day: **1.5 MiB for each machine** that has been on and 1.5 MiB for the
node. 200 machines are 300 MiB, today and in ten years. The room is taken when the file is made, so
a drive that fills up later does not stop it.

## Writing little, and power cuts

Every 5 minutes, and when Oxhive closes, each machine that is on writes some 6 KiB in 5 places.
Nothing is written for the ones that are off. Nothing is forced to the disk (`fsync`) after
the file is made: the system puts the writes together when it suits it.

That is safe because every record has its own time and checksum, and its place comes from the time.
There is no index nor end of file that could be left wrong. What a cut leaves halfway counts as not
measured. The records that are still being added up, and the last finished one of each step, go in one of two places by
turns, so that one of them is always whole and a cut does not lose the 2 hours under way. In all, a
power cut loses the last 5 minutes and what the system had not written yet, usually half a minute more. The tests
cut the writes at random places and in any order.

If the clock goes back, the same time is measured twice, and what has more samples stays. A
jump forward leaves a gap and, if it was a mistake, what was measured then is not shown.

Collecting never holds up the rest. It is a task apart, each machine is asked on its own with a time limit, and only a
thread waits for each drive that does not answer. If the history cannot be written, the page says so
and it stays in memory: the last hour of 10 s and more of the rest.

## The processor of the node

It is everything that is not idle or waiting for a drive, with the time that the machines run, from `/proc/stat`. If the
node is itself a machine, what its host took for others counts as used too, because nobody here can have it.

Versions before this one left out the time of the machines, so the history of the node from then shows far too little, and
is not corrected. That of each machine was right. The step up on the day of the update is a single change, which
the advice does not count as growth.

## When a machine is deleted, copied or moved

The history is in the folder of the machine, `vms/ID/metrics.bin`, so it goes away with it, however
that ends, and another machine with the same number starts with nothing. It is not in backups: a
restored machine, like a copy, is another one and starts with nothing too.

**A machine that moves to another node starts again there**, and what it used on this one is
deleted with it. The processor is a percentage of the cores of each node and the latency is that of its drives, so in a
single line they would seem the same thing. Whoever needs it across nodes should keep it in
Prometheus.

## Prometheus

`/api/metrics` gives what is known now, without asking any machine or drive. Make an API token with
the role *Viewer* in *My account*:

```yaml
scrape_configs:
  - job_name: oxhive
    scheme: https
    metrics_path: /api/metrics
    authorization: { credentials_file: /etc/prometheus/oxhive.token }
    static_configs: [{ targets: ["node.example.com:8443"] }]
```

A token limited to some machines only gives those, and nothing of the node. The labels are the number
of the machine (`vm`), its `state`, one of 4, and the `source` of the network, `host` or `guest`. The name is only in
`oxhive_vm_info`, so that a new name does not begin all the series again. Something not known
is left out, and a stopped machine has no use.

What each machine gets of the processor, how long it waited for it and how long it was at its own limit are in
`oxhive_vm_cpu_least_cores`, `oxhive_vm_cpu_waited_seconds_total` and `oxhive_vm_cpu_held_seconds_total`
([what they mean](RESOURCES.md)). `oxhive_vm_connection_limit` and `oxhive_vm_connections_refused_total` are of its [open connections](NETWORKS.md#how-many-connections-each-card-may-have). `oxhive_vm_guarantee_kept` is 0 while something that was guaranteed to a machine is not kept, and
`oxhive_vm_memory_available_bytes` and `oxhive_vm_memory_returned_bytes` are what its system could still give to a program and what it was asked
back for the others. They are not kept in the history.

`oxhive_vm_file_system_used_bytes` and `oxhive_vm_file_system_size_bytes`, with the `path` of each one, are how full the file systems inside
are, as the guest agent says once a minute. Discs, packages and the partitions that Windows keeps for itself are left out, and at most 16 are
told, the fullest ones. A guest without an agent has none, and neither has a ZFS inside, which the agent does not see. The page of the machine shows them in **Guest**, and
[there is an alert](../crates/oxhive-watch/README.md#alerts) before one is full.

[`oxhive-watch`](../crates/oxhive-watch/README.md) has metrics of its own with the state of the
backups, the modules and the alerts. What is in both has the same name and means the same.

## Not done

- What the guest itself sees of its memory, and how full its file systems were before now: that is only known, and told to Prometheus, while it runs.
- Metrics for each disk or card: they are added up.
- Copying the history to another node, or into a backup.
