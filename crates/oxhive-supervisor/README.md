# oxhive-supervisor

The `oxhive` executable starts each module as an independent process and watches it. If one
fails, the others never notice.

```
oxhive run                            # oxhive-vm, oxhive-watch and oxhive-advice, the ones next to oxhive
oxhive run --config oxhive.toml       # the modules in the file
oxhive status [--config F | --listen IP:PORT] [--json]
```

[oxhive.example.toml](oxhive.example.toml) documents every option with its default value.
Each module has a `name`, a `command` and, if needed, `args`, `env` and `health_url`
(only `http://` on loopback).

## Behaviour

- **Restart.** The wait doubles after each failure, with a cap and some randomness. After
  `max_failures` failures within the window, the module becomes `failed` and is retried only
  every `failed_retry_secs`. After `reset_after_secs` of good health, the past is forgotten.
  Any exit we did not ask for counts as a failure, even with code 0.
- **Hangs.** If `health_url` stops returning `200` several times in a row, it is restarted.
  One that uses the processor, reads or writes meanwhile is slow, and not hung: `silent_since` says since
  when, and it is restarted if that lasts `slow_secs`. While one of its threads waits for a drive it is not
  restarted at all, because it could not end either. `oxhive-cluster` and `oxhive-ha` do not get that time:
  the protected machines of the node depend on them.
  While the whole server is stopped waiting for memory (Linux, `/proc/pressure/memory`) it is given up to five
  minutes: a new process would not answer either.
- **Stop.** `--supervised` is added at launch; stopping means closing standard input. After
  `stop_grace_secs` only that process is killed, never its children: VMs keep running.
  A second copy is never started while the first is still alive.
- **Log.** `DATA/logs/NAME.log`, rotated by size. The initial `oxhive-vm` password shows up
  there. The module writes straight to the file, without pipes, so a VM that inherits the
  output blocks nothing.
- **Status.** `GET /status` and `GET /healthz` on `127.0.0.1:8090`, read-only. Arguments and
  environment variables are not shown. If the port is taken, the modules work all the same.

Modules receive the data folder (`--data`) in `OXHIVE_DATA`.

## Limitations

- Rotation copies and truncates: whatever is written at that instant may be lost, and since it
  is checked once per second the file can exceed the limit. Each rotation keeps the tail.
- If the supervisor dies abruptly, the modules see stdin close and stop by themselves. One that
  ignores it is orphaned: a new supervisor does not adopt it.
- If it is started with more priority than usual (`Nice=-10` in the unit), only `oxhive-cluster` and
  `oxhive-ha` keep it. They are known by the name of their program.
- If systemd hands over the control group (`Delegate=` and `DelegateSubgroup=manager`), those two go in one of their own,
  `first`, before anything else. If it cannot be made they start in `manager`, and the log says so. With `OXHIVE_WITHOUT_FIRST=1`
  in the environment they always do.
- Configuration changes require restarting `oxhive`.
- With systemd, use `KillMode=process`; with any other value, systemd would also kill the VMs.
- On Windows, if something starts `oxhive` inside a *job object* that kills its processes when
  closed, the VMs will go down with it.

## Tests

`cargo test -p oxhive-supervisor` uses real processes: `examples/fake_module.rs` can exit,
hang, ignore the shutdown request or leave a child running.
