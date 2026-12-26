# oxhive-advice

When things will run out, what is wasted, what if, and what each machine costs, as a separate
process. It only reads: over loopback, from the public API of `oxhive-vm`, with a token that opens
nine routes and none that changes anything. If it dies, the machines and the rest go on, and the
page Capacity says that it is not there.

How it judges, and how often it is right: [docs/ADVICE.md](../../docs/ADVICE.md).

```
oxhive-advice serve                   # the supervisor starts it by default
```

| Option | Default |
|---|---|
| `--listen` | `127.0.0.1:8097`, always on this machine |
| `--vm` | `127.0.0.1:8080` |
| `--data`, `OXHIVE_DATA` | `.oxhive` in the home folder |
| `--supervised` | Shut down when standard input closes |

It keeps in `DATA/advice`:

- `settings.json`: prices, groups and whether there is a weekly summary. Changed from the page.
- `state.json`: since when each thing is said, what was put away and by whom, and what nobody else
  keeps: the space used each day in each storage location, the cores that each machine had and the
  power that the node measured.
- `reader.token`, to read from `oxhive-vm`, and `api.token` and `api.addr`, for `oxhive-vm` to ask it.

## API

With the token, and only for `oxhive-vm`, which decides who may ask what.

| Route | |
|---|---|
| `GET /healthz` | Without a token. 503 if it stops looking |
| `GET /v1/advice` | Advice, what can run out, what is not known yet, what was put away. With `?fresh=true` it looks again first |
| `GET /v1/costs` | Prices, groups and the cost of a month |
| `POST /v1/what-if` | `{"what":"fail","node"}`, `{"what":"add","count","cores","memory_mib","disk_gib"}`, `{"what":"replace","node","cores","memory_mib"}` or `{"what":"move","vm","node","to"}`. It looks again first. `at` is when it looked, and `old` why that may no longer be true, or `null` |
| `POST`, `DELETE /v1/advice/{key}/dismiss` | Put away, bring back |
| `PUT /v1/settings` | `{"prices":{"currency","hardware","years","energy_kwh","idle_watts","busy_watts","space_tib"},"groups":[{"name","machines":["web-*"]}],"weekly":false}`. Everything is optional, and what is left out is taken away |
| `POST /v1/refresh` | `{"vm":100}` or `{}`: look again now |
| `GET /v1/report?what=machines` | Or `advice`. CSV |

## Tests

`cargo test -p oxhive-advice`: histories whose end is known, and the whole module against a made-up
`oxhive-vm` that fails when it is told to. With `-- --nocapture` they print the figures of
docs/ADVICE.md, and with `MACHINES=1000` what it costs with that many.
