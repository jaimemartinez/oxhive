# The firewall

At the end of this chapter you will be able to open exactly the doors that your machines need, and to find out why a
connection does not work. You need to know what an address and a port are ([network ideas](40-network-ideas.md)), and how
to create a network and give a machine a card on it ([networks of a node](41-networks-of-a-node.md)).

## The idea

A program that offers something waits at a numbered **port** of its machine. A web page waits at port 80 or 443. A
PostgreSQL database waits at 5432. A **firewall** decides which calls get as far as that port.

In Oxhive the firewall is not inside the machine. It is in the node, at the card of each machine, so the guest cannot turn it
off. It works like this:

- **Nobody may call a machine, until a rule says so.** That includes the other machines of the same network and of the same
  group.
<!-- pending: rules for what goes out -->
- **A machine may call others.** On its way out nothing is limited by a rule. What it calls has a door of its own.
- **Answers need no rule.** If web-1 may call db-1, what db-1 answers goes back.

![Of three calls to the database, only the one that a rule allows gets past its card](img/43-the-door.svg)

Rules are not written between addresses. You put machines in **groups** with the name of what they do, and then write one
sentence: *web may reach db on tcp/5432*. When there is a second web machine, you add it to the group, and the rules stay as they are.

`tcp` and `udp` are the two ways in which programs talk over a network. Which one is used, and at what port, is in the manual of the program.
`icmp` is what `ping` uses, and it has no port.

> **Good to know.** This firewall is for cards that are on a network of Oxhive. A card with **NAT** or on a bridge that you made
> by hand does not go through it.

## A real case: a shop and its database

A small shop has a web page and a database. The page must be seen from the office. The database holds the orders, and only the web machine
should reach it.

![The office reaches web-1, and only web-1 has a card on the network where the database is](img/43-two-networks.svg)

There are two networks:

| Network | Reaches | Addresses | Why |
|---|---|---|---|
| `office` | A physical network | `192.0.2.0/24` | The laptops of the office are on it |
| `inside` | Only this node, which also gives addresses and names | `10.10.0.0/24` | For what nobody outside should see |

web-1 has a card on each one. db-1 has only one, on `inside`. This is already a protection: from the office there is no path to the
database, whatever the rules say.

<!-- pending: all the cards are set up at the first start -->
> **Good to know.** The initial configuration of a machine only sets up its first card. In web-1 the first is the one of `office`, with the fixed address
> 192.0.2.20. The second one has to be turned on inside, once.

In web-1, with the address of the card (MAC) that its page shows for `inside`, write `/etc/netplan/60-inside.yaml`, and then run `sudo netplan apply`:

```yaml
network:
  version: 2
  ethernets:
    inside:
      match: {macaddress: "52:54:00:20:00:65"}
      dhcp4: true
```

The node gives it an address, and `ip -br a` shows both cards with theirs. In our trial the one of `inside` was 10.10.0.128.

### Two small programs to practise with

You can follow this with a real web server and a real database. To try the firewall it is enough that something listens, so here
are two programs of a few lines. Both machines ran Ubuntu 24.04, which already has Python.

In db-1, save this as `db.py` and start it with `python3 db.py 0.0.0.0`:

```python
import socketserver, sys
class Answer(socketserver.BaseRequestHandler):
    def handle(self):
        self.request.sendall(b"12 orders\n")
        self.request.recv(100)
socketserver.ThreadingTCPServer.allow_reuse_address = True
socketserver.ThreadingTCPServer((sys.argv[1], 5432), Answer).serve_forever()
```

In web-1, save this as `web.py` and start it with `sudo python3 web.py`:

```python
import http.server, socket
class Page(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        try:
            with socket.create_connection(("db-1.inside.internal", 5432), 3) as s:
                text = "The shop has " + s.recv(100).decode()
        except OSError as e:
            text = f"The shop cannot reach its database: {e}\n"
        self.send_response(200)
        self.end_headers()
        self.wfile.write(text.encode())
http.server.ThreadingHTTPServer(("0.0.0.0", 80), Page).serve_forever()
```

The page asks the database for the number of orders. If it cannot, it says why.

### 1. Nothing is open yet

From a laptop of the office, ask for the page:

```sh
curl -m 5 http://192.0.2.20
```

```text
curl: (28) Connection timed out after 5001 milliseconds
```

The program is running, and still nobody answers. Oxhive does not refuse the call, it drops it. That is why the laptop waits
until it gets tired. Remember this wait: it is the sign of a closed firewall.

### 2. Two groups

1. Open **Networks** and look for **Groups**. Press **New group**.
2. In **Name** write `web`, and mark web-1. Press **Continue**.
3. Oxhive shows what the change would do before it is made. Here it says "Nothing has to change on the node.", because no rule uses
   the group yet. Press **Apply**.
4. Do the same with a group `db` that has db-1.

### 3. The office may reach the page

1. In **Who may reach whom**, press **New rule**.
2. In **Who**, choose **Some addresses**, and in **Addresses** write `192.0.2.0/24`.
3. In **May reach** choose `web`. In **On** write `tcp/80`.
4. Leave **Name** empty: it will be called `addresses-to-web`. In this example we wrote `office-to-web`.
5. Press **Continue**. "This will be done on the node:" has a single step, which loads the firewall. Press **Apply**.

Ask for the page again:

```text
The shop cannot reach its database: timed out
```

That is a step forward. The laptop reaches web-1, and it is now web-1 that waits in vain for db-1.

### 4. Ask before you open

You already suspect what is missing. You do not have to guess: in **Check a connection**, write web-1, db-1 and `tcp/5432`, and press
**Check**.

```text
No   No rule allows it and inbound traffic is denied by default.
     Decided at the entrance to db-1 (network inside)
```

It says two things: why, and at which door. The answer comes from the same rules that the node has loaded. No packet is sent, so you can
ask about a machine that is off, or about a program that you have not installed yet.

### 5. The page may reach the database

Add the second rule: **Who** `web`, **May reach** `db`, **On** `tcp/5432`. Here it is called `web-to-db`. 

![The dialog New rule: who is web, may reach db, on tcp/5432, and the name is optional](img/43-new-rule.png)

Then ask for the page from the laptop:

```text
The shop has 12 orders
```

And **Check a connection** now names the rule:

![The check of web-1 to db-1 on tcp/5432 says Yes, because the rule web-to-db allows it](img/43-check.png)

```text
Yes  Rule 'web-to-db' allows it.
     Decided at the entrance to db-1 (network inside)
```

These are the two rules and the two groups, as the page has them:

![Two rules, from the office to web and from web to db, and the groups db and web with a machine each](img/43-networks-page.png)

### 6. Check what must stay closed

An open door is noticed when it is missing. One that should be closed is noticed by nobody. Ask about those too, whenever you finish a change:

| From | To | On | Answer |
|---|---|---|---|
| 192.0.2.50, a laptop | db-1 | `tcp/5432` | No. Network inside is not connected to any physical network, so there is no path to the outside. |
| 192.0.2.50 | web-1 | `tcp/22` | No. No rule allows it and inbound traffic is denied by default. |
| db-1 | web-1 | `tcp/80` | No. A rule goes in one direction only. |
| web-1 | db-1 | `icmp` | No. The rule is for port 5432, and `ping` is something else. |
| 198.51.100.7, somebody outside | web-1 | `tcp/80` | No. The rule is only for the addresses of the office. |

The fourth line is a common trap. `ping` does not get an answer from db-1, and the database works perfectly. **To know whether a port is open,
try that port**, for example with `nc -vz -w 3 db-1.inside.internal 5432` in web-1.

<!-- pending: the way that decides, and the others folded -->
When you ask about a machine with two cards, there is an answer for each network. It is enough that one of them says Yes.

## Why does it not work?

When a connection fails, the first clue is how it fails. Waiting and being refused are different faults.

![Four questions, from the answer of Oxhive to a second firewall inside the machine](img/43-why-not.svg)

### It is refused at once

In db-1 we stopped the program and started it with `127.0.0.1` instead of `0.0.0.0`. That address means "only this machine". Many
databases are installed like that. The page then says:

```text
The shop cannot reach its database: [Errno 111] Connection refused
```

**Check a connection** still says Yes, and it is right: the call got to db-1. It was the system of db-1 that answered that nobody waits
at that port. Do not touch the firewall. Look in db-1 at what is listening:

```sh
ss -ltn | grep 5432
```

```text
LISTEN 0      5          127.0.0.1:5432      0.0.0.0:*
```

With `0.0.0.0:5432`, or with the address of db-1, it is reached from outside.

### It waits, and the check says Yes

Then the call got past the firewall of the node, and nobody answered. Either the machine is off or has another address, or it has a
firewall of its own. In db-1 we turned on `ufw`, the one of Ubuntu, with only port 22 open. The page went back to "timed out", and **Check a
connection** still said Yes, because it does not see inside the machine. With `sudo ufw allow 5432/tcp` in db-1 the orders came back.

There is no need for a second firewall inside. If you keep it, open each port in both.

### See who is really talking

**Conversations** shows what goes through the networks of the node at this moment. Press **Show them**, and ask for the page a few times:

| From | To | Service | Network |
|---|---|---|---|
| 192.0.2.50 | web-1 192.0.2.20 | tcp/80 | office |
| web-1 10.10.0.128 | db-1 10.10.0.129 | tcp/5432 | inside |
| web-1 10.10.0.128 | Node node-a 10.10.0.254 | udp/53 | inside |

The third line is web-1 asking the node for the address of db-1. Nobody wrote a rule for that: a network where the node gives addresses and
names lets those questions through.

What the firewall stops is not in this list. So it answers a question: if the call is here, the firewall let it in. It also shows calls that
you did not expect, for example a machine that talks to an address that nobody knows. It only counts while you look, and it does not read what
is said.

## Changing the rules of machines that are working

- **A change takes effect at once** and nothing is restarted.
- **To take away a rule does not cut what is open.** We removed `web-to-db` while web-1 had a connection to the database. The connection went on, and
  a new one was not let in. If you need to cut it now, restart the program or the machine that has it.
- **A change of the rules alone does not undo itself.** Other changes of the networks do, unless the node is still
  reached afterwards ([networks of a node](41-networks-of-a-node.md)). The rules are only about the machines, so they cannot leave you out of the node.
- **To move a rule without a gap**, add the new one, check it, and then delete the old one.
- Each change is in the [audit log](54-audit.md), with who made it.

## How to keep it readable

- Name groups after what machines do (`web`, `db`, `backup`), not after where they are.
- A machine can be in several groups. It is better to have three groups with a clear meaning than one called `servers`.
- Open one port, not a range, unless the program needs it. `tcp/1-65535` is the same as having no firewall.
- For administration (SSH, port 22) write a rule of its own from the addresses of whoever manages, or use
  [remote access](45-remote-access.md) and open nothing.
- `0.0.0.0/0` means everybody. It is right for a public web page, and for little else.

## Every setting

All of this is in **Networks**. To see it, one must be able to see the whole node. To change it, one needs the permission "Change networks and the
firewall" ([people and roles](50-people-and-roles.md)).

### Groups

| Setting | What it is for | Keep in mind |
|---|---|---|
| **Name** | How the rules call it | Up to 32 letters, digits, `.`, `-` or `_`. It cannot be changed later |
| The machines | Who is in it | A machine that is off can be in it. Containers are in the list too, and templates are not <!-- pending: containers in the list of the page --> |
| **Edit** | Add or take out machines | All the rules of the group count for the new one from that moment |
| **Delete** | Take the group away | Only if no rule uses it. The menu says "Delete (used by a rule)" |

### Rules

| Setting | What it is for | Keep in mind |
|---|---|---|
| **Who** | A group, or **Some addresses** | A group is recognised by the card of its machines, not by the address that they say to have |
| **Addresses** | One address (`192.0.2.50`) or a block (`192.0.2.0/24`), of IPv4 or IPv6 | Also covers machines with those addresses. IPv4 and IPv6 need a rule each |
| **May reach** | The group that is called | Always a group, also for a single machine |
| **On** | One or several: `tcp/443`, `udp/5000-5010`, `icmp` | Separated by commas or spaces. Numbers only, not names such as `https` |
| **Name** | How the answers of Oxhive call it | Optional. No two rules have the same one |

Rules only open. There is no rule that forbids, so their order does not matter: if one allows a call, it enters.

These groups and rules are of one node. A network between nodes has its own, which are the same on all of them
([networks between nodes](42-networks-between-nodes.md)). What changes with IPv6 is in [its chapter](44-ipv6.md).

### Check a connection

| Field | What to write |
|---|---|
| From, to | The name or the number of a machine, or an IPv4 address. One of the two has to be a machine |
| On | A single service: `tcp/443`, `udp/53` or `icmp` |

There are three answers. **Yes** and **No** you have seen. **It depends** appears when a rule is for some addresses, and the machine that calls has none fixed and could
have one of those or another. We saw it with a rule for `10.10.0.0/25`, which is half of the network, in a network where nobody told Oxhive the address of web-1:

```text
It depends  Rule 'half' covers only some of the IPs the source may use; give it fixed IPs.
            Decided at the entrance to db-1 (network inside)
```

Do what it says: write the address of that machine in its card. Where the node gives the addresses, Oxhive knows them, and the answer is Yes or No.

### From a program

The page uses the same [API](../API.md) that you can use. To ask a question, a token that can read the whole node is enough:

```sh
curl -H "Authorization: Bearer $TOKEN" -H 'Content-Type: application/json' \
  $OXHIVE/api/networks/explain -d '{"from": "vm-101", "to": "vm-102", "service": "tcp/5432"}'
```

It answers this, in a single line:

```json
{
  "verdict": "allowed",
  "summary": "YES: vm-101 → vm-102 over tcp/5432. Rule 'web-to-db' allows it. Decided at: the entrance to vm-102 (network inside).",
  "paths": [
    {
      "network": "inside",
      "verdict": "allowed",
      "rule": "web-to-db",
      "point": "the entrance to vm-102 (network inside)",
      "detail": "Rule 'web-to-db' allows it."
    }
  ]
}
```

Here a machine is `vm-` and its number. The `verdict` is `allowed`, `blocked` or `depends_on_ip`. This makes a good check for every night: ask about what must be open and about what must be closed.

| Route | What it does |
|---|---|
| `GET /networks` | Groups, rules and networks, with their `revision` |
| `POST /networks/preview` | What a change would do, without doing it |
| `PUT /networks` | Makes the change. It carries the `revision` that you read, so that you do not write over the change of another person |
| `POST /networks/explain` | Whether one may reach the other, and why |
| `GET /networks/talks` | The conversations. The first question starts the count, so ask twice |

## What goes wrong

| Message | What it means | What to do |
|---|---|---|
| No rule allows it and inbound traffic is denied by default. | The door is closed, as it is at the start | Write the rule, or put the machine in the group that has it |
| They share no network and Oxhive does not route between networks. Connect them to a common one. | A rule is of no use here: there is no path | Give one of them a card on the network of the other, or put a router between them |
| Network inside is not connected to any physical network, so there is no path to the outside. | You asked about an address outside from a network that does not leave the node | If it has to be reached, give the machine a card on a network that goes out |
| Rule x has no effect: web and new share no network | A warning. The rule is right, but no machine of one group sees one of the other | Look at the cards of the machines, or at whether the group is empty |
| Invalid service: "https". Use tcp/443, udp/5000-5010 or icmp | **On** takes numbers | Write `tcp/443` |
| 192.0.2.10/24 is not the start of the block; did you mean 192.0.2.0/24? | A block is written from its first address | For the whole block, take what it proposes. For that machine alone, write `192.0.2.10` |
| Duplicate rule: web-to-db | There is another one with that name | Choose another name, or leave it empty |
| Somebody changed the networks in the meantime. Look at them again before going on. | Another person made a change while you wrote yours | Close, look at what there is now, and repeat it |
| Ask about a single port, for example tcp/443 | **Check a connection** does not take ranges | Ask about one of them |
| I do not know "printer": use the name of a machine with a network, or an IPv4 address | No machine with a card on these networks has that name | Look at the name. A machine that only has NAT is not here |
| Neither end is a machine: Oxhive does not filter that traffic | You asked about two addresses that are not of machines | What there is between them is up to your router |
| br_netfilter is active (Docker usually enables it): the host's IP firewall also filters traffic between VMs and may block it. | A warning. There is a second firewall in the node, which Oxhive neither reads nor changes | If **Check a connection** says Yes and the call does not arrive, look there. It is better not to run Docker on the node itself |

<!-- pending: the messages say machine and have no Invalid JSON -->
The messages say VM where the page says machine. Some of them arrive with "Invalid JSON:" in front and a line and a column behind. Those
parts are of no use to you: read what is in the middle. We have not seen the last message of the table in our trial. It is taken from the program.

## Try it

**1.** You want web-1 to be able to `ping` db-1, to know from a script whether it is on. Which rule is needed? May db-1 then `ping` web-1?

<details><summary>Answer</summary>

**Who** `web`, **May reach** `db`, **On** `icmp`. db-1 answers web-1, because answers need no rule. In the other direction it is still closed, because db-1
would be the one that calls:

```text
web-1$ ping -c 2 -W 1 db-1.inside.internal
2 packets transmitted, 2 received, 0% packet loss
db-1$ ping -c 2 -W 1 web-1.inside.internal
2 packets transmitted, 0 received, 100% packet loss
```

</details>

**2.** The page is not ready yet, and only the laptop 192.0.2.50 should see it. What do you change, and how do you check it?

<details><summary>Answer</summary>

Edit `office-to-web` and write `192.0.2.50` in **Addresses**, without a block. Then check two things: that the laptop still enters, and that another address of
the office, such as 192.0.2.1, gets a No.

</details>

**3.** Somebody writes to you: "The report program cannot reach the database, it says *Connection refused*. Can you open the firewall?" What do you answer?

<details><summary>Answer</summary>

That the firewall is not the cause. When it is closed, the call waits until it times out. If it was refused, the call arrived, and nothing was listening at
that port of the database machine. Ask whether the program is running, at which port, and whether it listens only on 127.0.0.1. And look at
**Check a connection** before you write it, to be sure.

</details>

## To know more

- [Networks between nodes](42-networks-between-nodes.md), where the same rules count on every node.
- [Hardening](55-hardening.md): what else to close.
- [Find a fault](80-find-a-fault.md), when it is not clear that the network is the cause.
- Inside: [how the filter is made and what it does not do](../../crates/oxhive-net/README.md).
