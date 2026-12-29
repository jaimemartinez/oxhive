# Automation

[Español](es/72-automation.md)

At the end of this chapter you can do with a script what you do with the page: make machines, ask every morning about the backups, and receive the alerts in a
program of yours. You need to know a little of the terminal, and what a [machine](10-machines.md) and a [backup](30-backups.md) are.

Every script of this chapter was run as it is written here, on a node of tests, and the answers are its own. Only the ports and the names of the computers were changed.

## The idea: the page has no secrets

The page does everything by asking the node through an address, `/api`. A script can ask the same things there, in the same way. There is nothing that only the page can do with a machine.

What is different is who asks. A person signs in with a password. A script uses a **token**: a long key that you create for it, with a role, and that you can revoke without touching anything else.

What takes time does not make the script wait with the line open. Oxhive answers at once with the number of a task, and the script asks how it goes.

![The script asks for a machine, gets the number of a task, and asks about it until it says ok or error](img/72-task.svg)

## Step by step: the first question

**1. Create a token.** In the menu with your name, open your account, and in **API tokens** create one. It asks for:

- **Name**: that of the script, and not yours. It is how you will recognize it in the [audit](54-audit.md).
- The role, and whether it is for all the machines or only for some.
- **Expires**: in how many days. Give it an end, and a note in your calendar.

![Viewer if it only reads, operator if it starts or backs up, administrator only of its machines if possible](img/72-token.svg)

The token is shown once, and begins with `oxh_`. It never has more access than you. If your role goes down, its own does too.

**2. Keep it in a file that only you can read**, and not in the script. What is written in a command can be seen by the other users of that computer, and stays in the history. Two files, in the computer where the scripts run:

```sh
umask 077
nano ~/oxhive.token
```

Paste the token there and save. Then:

```sh
printf 'header = "Authorization: Bearer %s"\ncacert = "%s/oxhive.pem"\n' "$(cat ~/oxhive.token)" "$HOME" > ~/oxhive.curl
```

**3. Bring the certificate**, if the node made its own. Ask for it, and compare its fingerprint with the one that you see in **Nodes**, **Certificate**:

```sh
openssl s_client -connect node.example.com:8443 -servername node.example.com </dev/null 2>/dev/null | openssl x509 > ~/oxhive.pem
openssl x509 -in ~/oxhive.pem -noout -fingerprint -sha256
```

> **Careful.** Do not use `curl -k`. It accepts any computer that answers, and gives it your token.

**4. Ask.**

```sh
export OXHIVE=https://node.example.com:8443
curl -sS -K ~/oxhive.curl $OXHIVE/api/vms | jq -r '.[] | [.id, .settings.name, .status] | @tsv'
```

```text
100	web-01	stopped
101	class-01	stopped
102	class-02	stopped
103	class-03	stopped
```

`jq` reads the answers, which are JSON. It is in Debian and Ubuntu: `sudo apt install jq`.

The node says how it is in the same way:

```sh
curl -sS -K ~/oxhive.curl $OXHIVE/api/node | jq '{hostname, version, cores, cpu_percent, memory_total, memory_used, nfs}'
```

```text
{
  "hostname": "north",
  "version": "0.1.0",
  "cores": 6,
  "cpu_percent": 99.84076690673828,
  "memory_total": 12541427712,
  "memory_used": 9589334016,
  "nfs": null
}
```

The whole answer also has the system, how many seconds the node has been on, and what it can do: UEFI, TPM, bridges, machines for ARM. `nfs` is who the node is for the servers of NFS: its name in `host` and, in `own`, a second name if it has one. It is `null` while the node has not used NFS. Two nodes that say the same there must not share a drive, because the server takes them for one.

A token that only sees some machines gets `null` in `cpu_percent` and `memory_used`: the load of the whole node would tell that there are others.

## Do something, and wait until it ends

This is a request to create a machine, and its answer:

```sh
curl -K ~/oxhive.curl -H 'Content-Type: application/json' $OXHIVE/api/vms \
  -d '{"settings": {"name": "web-01", "cores": 1, "memory_mib": 128}, "disks": [{"size_gib": 1}]}'
```

```json
{"task":3}
```

It says that it has been accepted, and not that it is done. The most common mistake of a script is to stop there. These two functions, in a file `ox.sh`, do it well, and the other scripts use them:

```sh
# ox METHOD ROUTE [BODY]: one request. OXHIVE and the file oxhive.curl say to whom and as whom.
ox() {
  curl -sS --fail-with-body -K "$HOME/oxhive.curl" -H 'Content-Type: application/json' \
    -X "$1" "$OXHIVE/api$2" ${3:+-d "$3"}
}

# ox_do METHOD ROUTE [BODY]: a request that starts a task. It ends when the task does, and fails if it fails.
ox_do() {
  local answer task state at=
  case $2 in /at/*) at=${2#/at/}; at=/at/${at%%/*} ;; esac   # the task is in the node that does it
  answer=$(ox "$@") || { echo "$answer" >&2; return 1; }
  task=$(jq .task <<<"$answer")
  while :; do
    answer=$(ox GET "$at/tasks/$task") || { echo "$answer" >&2; return 1; }
    state=$(jq -r .state <<<"$answer")
    [ "$state" = running ] || break
    sleep 1
  done
  jq -r '"\(.action): \(.state) \(.message // "")"' <<<"$answer"
  [ "$state" = ok ]
}
```

With them, the second line only runs if the first one ended well:

```sh
. ./ox.sh
ox_do POST /vms/100/power/start && echo "it is on"
```

And an error is not lost. This is a machine that was already on:

```text
start: error The machine is already running
```

## Make the machines of a classroom

A good script can be run twice. This one makes only what is missing, so if it is cut in the middle, run it again:

```sh
#!/bin/bash
# Makes the machines of a classroom that are missing. Those that exist are not touched.
set -euo pipefail
. ./ox.sh
there=$(ox GET /vms | jq -r '.[].settings.name')
for n in 01 02 03; do
  name=class-$n
  if grep -qx "$name" <<<"$there"; then echo "$name is already there"; continue; fi
  ox_do POST /vms "{\"settings\": {\"name\": \"$name\", \"cores\": 1, \"memory_mib\": 128, \"tags\": [\"classroom\"]},
    \"disks\": [{\"size_gib\": 1}]}"
done
```

The first time, and the second:

```text
create: ok
create: ok
create: ok
```

```text
class-01 is already there
class-02 is already there
class-03 is already there
```

They have the tag `classroom`, so later you can find them together. To make them with their system already installed, start from a [template](11-templates-and-cloud-init.md).

## Ask every morning whether the backups are good

It fails if a machine has no backup of the last 26 hours that was read back well. It uses only what Python brings:

```python
#!/usr/bin/env python3
"""Fails if a machine has no backup of the last 26 hours that was read back well."""
import json, os, ssl, sys, time, urllib.request

ADDRESS = os.environ["OXHIVE"]
TOKEN = open(os.path.expanduser("~/oxhive.token")).read().strip()
TRUST = ssl.create_default_context(cafile=os.path.expanduser("~/oxhive.pem"))

def ask(route):
    request = urllib.request.Request(ADDRESS + "/api" + route, headers={"Authorization": "Bearer " + TOKEN})
    with urllib.request.urlopen(request, context=TRUST, timeout=30) as answer:
        return json.load(answer)

machines, backups = ask("/vms"), ask("/backups")
if backups.get("error"):
    sys.exit("The backups cannot be read: " + backups["error"])

limit, bad = time.time() - 26 * 3600, 0
for m in machines:
    good = [b["created"] for b in backups["items"]
            if b["vm"] == m["id"] and b["verified"] and b["verified"]["damaged"] == 0]
    if not good or max(good) < limit:
        bad += 1
        print(m["settings"]["name"], "has no good backup" if not good else "has an old one: " + time.ctime(max(good)))
print(f"{len(machines)} machines, {bad} without a recent backup")
sys.exit(1 if bad else 0)
```

Before making any, and after:

```text
web-01 has no good backup
class-01 has no good backup
class-02 has no good backup
class-03 has no good backup
4 machines, 4 without a recent backup
```

```text
4 machines, 0 without a recent backup
```

It ends with 1 when something is missing, which is what other programs look at. A token with the role of viewer is enough. To run it every day at eight with `cron`, add this line with `crontab -e`. If that computer can send mail, `cron` sends you what it says:

```text
0 8 * * * OXHIVE=https://node.example.com:8443 python3 /home/ana/backups.py
```

> **Good to know.** Look at the first lines of the script that ask for `error`. If the backups cannot be read, the list comes empty. A script that does not look at that says that all is well on the worst day.

## Receive the alerts in a program

Oxhive can send each alert to an address of yours. Everybody can write to an address, so each message is signed with a secret that only the two know. The program checks it, and that it is not an old message repeated:

```python
#!/usr/bin/env python3
"""Receives the alerts of Oxhive, checks who signs them, and writes them down."""
import base64, hashlib, hmac, json, time
from http.server import BaseHTTPRequestHandler, HTTPServer

secret = open("hook.secret").read().strip()
# The one that the page of Oxhive gives begins with whsec_, and the rest of it is in base64.
KEY = base64.b64decode(secret[6:]) if secret.startswith("whsec_") else secret.encode()

class Hook(BaseHTTPRequestHandler):
    def do_POST(self):
        body = self.rfile.read(int(self.headers["Content-Length"]))
        name, when = self.headers.get("webhook-id", ""), self.headers.get("webhook-timestamp", "0")
        mine = hmac.new(KEY, f"{name}.{when}.".encode() + body, hashlib.sha256).digest()
        given = [s[3:] for s in self.headers.get("webhook-signature", "").split() if s.startswith("v1,")]
        fresh = when.isdigit() and abs(time.time() - int(when)) < 300
        well = fresh and any(hmac.compare_digest(base64.b64encode(mine).decode(), s) for s in given)
        self.send_response(204 if well else 401)
        self.end_headers()
        if well:
            for a in json.loads(body)["alerts"]:
                print(a["status"], a["severity"], a["title"], sep=" | ", flush=True)

    def log_message(self, *_):
        pass

HTTPServer(("127.0.0.1", 9000), Hook).serve_forever()
```

Save it as `hook.py` where it is going to run. Then add it in the page:

1. In **Alerts**, choose **Add…** beside **Who is told**. It asks for your [second factor](53-second-factor-and-passkeys.md).
2. In **By**, choose **Webhook**. Give it a name, such as `operations`, and the address: `http://127.0.0.1:9000/oxhive` if the program runs in the node itself.
3. Copy the **Secret** to the file `hook.secret`, beside `hook.py`. It is not shown again. You can also write one of your own, of 16 letters or more.
4. Tick **It is this node or a server inside my network** if that is where the program is. For any other computer the address has to begin with `https://`.
5. Write your password and the code, and choose **Add**.
6. Start the program with `python3 hook.py`, and choose **Try it** in the row of `operations`. The program writes:

```text
started | warning | Test message
```

The same can be written in the node, in `/etc/oxhive/watch.toml`, with the secret in `/etc/oxhive/hook.secret`. It is the way to do the same in many nodes with a script. Restart Oxhive afterwards:

```toml
[[webhooks]]
name = "operations"
url = "http://127.0.0.1:9000/oxhive"
secret_file = "hook.secret"
allow_private = true
```

`allow_private` does here what the tick does in the page.

With a false signature it answers `401` and writes nothing. That was tried too.

The same message may arrive twice. If your program does something with it, such as opening a ticket, remember the `webhook-id` and leave out the repeated ones. The body is this:

```json
{"id":"…","at":1800000000,"node":"north","test":false,"alerts":[{"key":"vm_stopped:100","status":"started",
 "severity":"critical","title":"…","detail":"…","started":1800000000,"ended":null}]}
```

## Prometheus

If you already use it, a token of viewer is enough. The names of the figures begin with `oxhive_`:

```yaml
scrape_configs:
  - job_name: oxhive
    scheme: https
    metrics_path: /api/metrics
    authorization: { credentials_file: /etc/prometheus/oxhive.token }
    tls_config: { ca_file: /etc/prometheus/oxhive.pem }
    static_configs: [{ targets: ["node.example.com:8443"] }]
```

```text
oxhive_node_cpu_cores 6
oxhive_node_memory_total_bytes 12541427712
oxhive_node_cpu_usage_ratio 0.8921810913085938
…
```

A Prometheus 2.45 read a node with these lines, without errors. With Oxhive stopped, its `up` was 0 and the figures were missing.

What is not known is missing, and is never a zero. Make your alerts there say so too.

## Good habits

- **One token for each script**, with the least that it needs. If one is lost, you revoke that one.
- **Say which machine you mean.** A number is used again after a machine is deleted. With `?machine=` and its `identity`, which `/vms` gives, Oxhive refuses if it is no longer the same one:

  ```json
  {"error":"Machine 100 is not the one that was shown: its number is of another one now. Nothing was done"}
  ```

- **Do not ask for everything each second.** The lists carry an `ETag`. Send it back in `If-None-Match`, and while nothing changes the answer is `304`, without a body.
- **Try it first on a machine that does not matter**, above all what deletes.
- **What deletes does not ask.** The page asks you to write the name. The API does what it is told.

## Every function and every setting

There are 208 addresses. All of them, with what each one needs, sends and answers, are in the [page of the API](../API.md), which is written from the program itself. For other programs, the same is in `/api/openapi.json`. These are the rules that are the same in all:

| What | How |
|---|---|
| Who asks | `Authorization: Bearer oxh_…` |
| What is sent | JSON, with `Content-Type: application/json` |
| Read, create or do, change, delete | `GET`, `POST`, `PUT`, `DELETE` |
| Sizes and times | Bytes, unless the name ends in `_mib` or `_gib`. Seconds since 1970, UTC |
| `200`, `204` | Done. `204` has no body |
| `202` | It is a task: `{"task": 12}`. Ask for `/tasks/12` until `state` is `ok` or `error` |
| `304` | Nothing changed since the `ETag` that you sent |
| `400`, `422` | Something in what you sent is wrong |
| `401` | The token is not valid, or has expired |
| `403` | Its role is not enough, or this cannot be done with a token |
| `404` | It does not exist, or the token does not see it |
| `409` | It cannot be done now |
| Another node that this one manages | `/at/FINGERPRINT` before the route: `/api/at/FINGERPRINT/vms`. The task it starts is there too: `/api/at/FINGERPRINT/tasks/12` |

| Of a token | In the API |
|---|---|
| Name, role, machines, days | `POST /account/tokens`, only from the page |
| List of yours, without the keys | `GET /account/tokens`, only from the page |
| **Revoke…** | `DELETE /account/tokens/{token}`, only from the page |

A token cannot touch users, passwords, other tokens, paired nodes or the keys of the backups. So one that is stolen cannot make itself a second one. When you change your password, all your tokens are revoked.

What each part needs is in its chapter, at the end, with its routes.

## What goes wrong

| What it says | What it is | What to do |
|---|---|---|
| `SSL certificate problem` | curl does not trust the node | Step 3. If the node changed its certificate, bring the new one |
| *Your role does not allow this: it needs “Start, stop and pause”* | The token is a viewer | One with more role, if that script should do it |
| *This cannot be done with a token* | Users, tokens and the rest | Only in the page |
| *Failed to deserialize the JSON body into the target type: settings: missing field `name`…* | A field is missing, and it says which | Look at it in the [page of the API](../API.md#what-is-sent) |
| *Machine 999 does not exist* | Or that token does not see it | Look at which machines it was given |
| It works from the terminal and not from `cron` | `cron` does not know your variables, nor your folder | Write `OXHIVE` and whole paths in its line |

The four with their sentence in italics were seen in the trial.

## Try it

**1.** Write one line that says how many machines are on.

<details><summary>Answer</summary>

```sh
curl -sS -K ~/oxhive.curl $OXHIVE/api/vms | jq '[.[] | select(.status == "running")] | length'
```

</details>

**2.** A script starts five machines, one after another, with `curl` alone. It says that all went well, and two are off. What is missing?

<details><summary>Answer</summary>

It took the `202` for the end. Each start is a task, and two of them ended in `error` afterwards. With `ox_do` it waits for each one and says why. Those two are in **Activity**, with their reason.

</details>

**3.** Luis leaves the company. The night backups were started by a script of his. What do you look at before disabling his user?

<details><summary>Answer</summary>

The token of the script is his, so it stops with his user. First create another one, of a user made for the scripts, change the file, and see that it works one night. The automatic backups of Oxhive itself do not depend on any user.

</details>

## To know more

- [The API](../API.md): every address, one by one.
- [Alerts](../../crates/oxhive-watch/README.md#deliveries): how messages are signed and tried again.
- [Who may do what](../ACCESS.md), for the roles of the tokens.
- If something does not work as it should, [Find a fault](80-find-a-fault.md).
