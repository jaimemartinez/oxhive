# Every day

[Español](es/70-every-day.md)

At the end of this chapter you will have a routine: what to look at each day, each week and each month, and who is told when something fails while nobody
looks. You need at least one node with machines, and [backups](30-backups.md).

A [trial](../../packaging/trial/everyday.py) did this chapter on a computer with its own mail server and a browser. The alert of a machine that stopped was real. The mail was sent with both kinds of encryption. **Add…**, **Try it**, **Remove…**, **Silence…**, **End now** and **It is meant to be stopped** were pressed in the page. The advice, the logs and the use over time were asked through the API. The other alerts of the table, putting advice away and the prices were not tried there: what is said of them was read in the program.

## The idea: the node tells you, and you check what it cannot know

Most of the work is done by the node itself. It looks at everything every few seconds and says when something is wrong. Two things are left for you: that the warning reaches a person, and
what no program can know, such as whether a restored machine is really the one you needed.

![Two minutes each day, fifteen each week and one hour each month, with what to look at in each](img/70-rounds.svg)

## First: that somebody is told

At first the alerts are only on the page. If nobody opens it, nobody knows. Do this on the first day.

![The alerts of north go by mail or web to ana; if north goes off, south, of its cluster, sends it](img/70-alert.svg)

1. Open **Alerts** and choose **Send them by mail or to a chat…**. Later the button is **Add…**, beside **Who is told**. You need to be an administrator with a [second factor](53-second-factor-and-passkeys.md): whoever receives the alerts
   knows what fails here. If you do not have one, the dialog has the link to turn it on.
2. In **By**, leave **Mail**. For a chat or a phone, see [below](#to-a-chat-or-a-phone). A webhook is the address of a program of yours that receives each alert: [Automation](72-automation.md#receive-the-alerts-in-a-program) has one.
3. Fill it in:

   | Field | What to write |
   |---|---|
   | **Name** | What you will recognise it by, such as `admins`. Lowercase letters, digits and `-` |
   | **Sent to** | `admins@example.com`. Several are possible, with commas between them |
   | **Sent from** | `oxhive@example.com`. Many servers only accept the address of the user that logs in |
   | **Mail server**, **Encryption** | `smtp.example.com`, and the kind that your provider says. Without encryption nothing is sent |
   | **User of the server**, **Password of the server** | Those of that mail account, both or neither |

4. If the mail server is in your own network, tick **It is this node or a server inside my network**.
5. Write your password of Oxhive and the code, and choose **Add**.
6. Choose **Try it** in its row. A test message is sent, and the dialog waits until it has left or says why it did not.

**How to know that it went well.** The test arrives. If it does not, the list of destinations says **Failing**, with the reason. This is what a small program received here, and how it wrote it down:

```text
started | warning | Test message
```

And this is the mail of a machine that was ended by force. The alert was on the page 41 seconds after that. The messages leave together every 30 seconds, so the mail takes a little more:

```text
Subject: [Oxhive north] Machine falls was ended by the system or from outside

CRITICAL: Machine falls was ended by the system or from outside
Something outside Oxhive ended its process.
Since 2026-12-25 21:56 UTC
```

[Automation](72-automation.md#receive-the-alerts-in-a-program) has that program.

### To a chat or a phone

In **By**, choose the service. The page asks for what that one needs, and the rest is the same as for mail.

| Service | What you need from it |
|---|---|
| **Slack, Mattermost or Rocket.Chat** | The address of an incoming webhook of the channel |
| **Microsoft Teams** | The address of a workflow that sends webhook alerts to the channel. The old connectors no longer exist |
| **Discord** | The address of a webhook of the channel |
| **Telegram** | The token of a bot, which BotFather gives, and the number of the chat |
| **ntfy** | The address of the topic, such as `https://ntfy.sh/the-topic`, and a token if the topic asks for it |
| **Gotify** | The address of your server and the token of an application |

ntfy and Gotify ring louder when the alert is critical, and more softly when it ends. The name of a machine never calls people in the chat, nor becomes a link in it.

> **Careful.** The messages carry the names of your machines and what fails in them, and the service reads them. On a public ntfy server, so does anybody who knows the topic. If that is too much, use a server of your own.

We tried it against servers of ours that answer as these services do, and not yet against the services themselves. A chat is added from the page only, not in the file.

### The same, in a file

It can also be written in the node, in `/etc/oxhive/watch.toml`. Use this if you prepare many nodes with a script, if your account is of the company, which this node cannot ask for a second factor, or if the certificate of your mail
server is signed by an authority of your own. In the dialog, **Write it in the file of the node instead…** gives the lines ready to copy. These are some for mail:

```toml
[[email]]
name = "admins"
server = "smtp.example.com"
tls = "implicit"
from = "Oxhive <oxhive@example.com>"
to = ["admins@example.com"]
user = "oxhive@example.com"
password_file = "mail.password"
```

Write the password in the file `mail.password`, beside it, and let only the service read both, as the page says. Then restart Oxhive with `systemctl restart oxhive`, and use **Try it** as above. What is in the file is changed in the
file: in the list, those from the page have **Remove…** and those from the file do not.

> **Careful.** If the whole node goes off, it cannot tell anybody. In a cluster the other nodes tell, if they have a destination too. With one node alone, have something outside ask for its page now and then.

## Each day: two minutes

Open the first page. It has the problems of all the nodes that you manage, from the worst to the least: **Problem** needs you now, **Take a look** can wait some hours, and **Worth doing** is advice.

![The first page, with one problem at the top, its reason and a button](img/80-problem.png)

- *No problems found*, and nothing says that something could not be looked at: you are done.
- A problem: open it. It says what it is and has the button. If the cause is not clear, [Find a fault](80-find-a-fault.md).
- It says that something is **not known**: that is not good news. Somebody stopped measuring, and that comes first.

To know what happened while you slept, open **Activity**, **Show all**, and choose **Last night**: what was done and what went wrong, in the order in which it happened.

Then **Backups**: is the last one of each machine from last night? [Automation](72-automation.md#ask-every-morning-whether-the-backups-are-good) has a script that asks it for you.

## Each week: fifteen minutes

**1. Capacity.** In **Nodes**, **Capacity**. It says what is going to run out, between which dates, and why it thinks so. It needs four weeks of history before it says a date, and until then it says from when it will know:

```text
Not known yet: it takes 4 weeks of history. Known from 22 Jan 2027
```

It also says what is wasted: machines that nobody uses, others that are larger than they need, old snapshots. It never does anything by itself. Each piece of advice has the button beside it, and it shows first what will be done.

What you do not want to see again, put it away with **Put away…** and a reason. It comes back only if it gets clearly worse.

**2. The drives.** In **Storage**: a drive that is wearing out says it months before, if you look. See [Health of the drives](23-health-of-the-drives.md).

**3. The silences.** In **Alerts**: is any of them still needed? A silence always ends, in 30 days at most. A machine that is meant to be off is not silenced: **It is meant to be stopped** ends its alert.

**4. The activity.** What ended badly, and what you do not recognize. If you do not know who did something, the [audit](54-audit.md) does.

## Each month: one hour

**1. Restore a machine.** Choose one, a different one each month. Restore it without network and open it: is it the one that you expected, with its data of yesterday? This is the only proof that backups work. [Restore](31-restore.md) says how.

**2. Update.** Oxhive, and the Linux of each node. The [next chapter](71-updates.md) says what stops and what does not.

**3. People.** Who left? Look at the users, their roles and the tokens of the scripts. See [People and roles](50-people-and-roles.md).

**4. What if.** In **Capacity**, **What if** answers whether everything would fit if a node failed, or if you added ten machines like one of yours. Here, with one small node:

```text
No: there is room for 1 of 10
```

With high availability, ask for the failure of each node, one at a time. The answer changes each time that you add a machine.

## Look back in time

The page of each machine and of each node has its use in the last hour, day, week, month and year: processor, memory, drives and network.

- Each point has the average **and the highest**. A peak of two seconds is still there a year later.
- A gap is not a zero. It means that nobody measured: the machine was off, or Oxhive was stopped.
- The memory of a machine is what QEMU takes, and not what its programs use inside.
- The space is what its disks take in the location, and not how full they are inside.

When somebody says "it has been slow since Tuesday", look at the month and see what changed on Tuesday. Without that habit, memory deceives.

If you already have Prometheus, Oxhive gives it the same figures: [Automation](72-automation.md#prometheus).

## Read the logs

**Nodes**, **Logs** has together, by time, what every part of Oxhive said on that node: the services, QEMU of each machine, and what was asked.

- **Only problems** leaves what says that it is a warning or an error. It goes by words, so it may leave one out.
- Choose a machine, and it shows only what names it.
- Above the list it says what could not be read. An empty list with something unread is not good news.
- What looks like a password or a key is replaced by `(hidden)`.

The logs do not fill the drive: each service keeps 10 MiB and three older copies.

**Report…** makes one text with the state of the node and its logs, for whoever helps you. Names and addresses are changed for others that are the same in the whole text. This is how one begins:

```text
Report of Oxhive. What looks like a password or a key was removed, and names and addresses replaced by others
that are the same in the whole text. Read it before you send it: a program can write anything in its log.
…
== Services ==
vm: running, 0 restarts, last exit: none
watch: running, 0 restarts, last exit: none
advice: running, 0 restarts, last exit: none
```

Oxhive sends it to nobody. Read it before you send it: it replaces what it recognizes, and there may be something else.

## Every function and every setting

### Alerts

| Alert | When | How long it must last |
|---|---|---|
| Machine stopped without being asked to | It was running, and nobody asked Oxhive to stop it. The alert says *stopped by itself* if it was switched off from inside or failed, and *was ended by the system or from outside* if something else on the node ended its process | 30 seconds |
| Machine stopped for its memory | The system ended its process for lack of memory. It ends when somebody says **I have seen it**, or one day later if the machine runs again | At once |
| Disk inside a machine almost full | Its [guest agent](10-machines.md#the-guest-agent) says that a file system is 90% full with less than 20 GiB free, or it will be full within 24 hours at the present rate. It ends below 85% | 5 minutes |
| Power of the node, as its UPS says | It is on battery, the UPS has not answered for a minute, or its battery has to be changed | At once |
| Container ended or does not stay up | It ended by itself with an error, or was started three times and did not last ten minutes | 1 minute |
| Disk or volume of a container almost full | 90% or more is used. It ends below 85% | 5 minutes |
| Disk space running out | Less than 10% free, or full within 24 hours at the present rate, or not available | 5 minutes |
| Backup missing or damaged | One is damaged, or with automatic backups there is none good in one and a half intervals | 1 minute |
| Backups look like an attack | The last one of a machine looks like the work of ransomware | At once |
| Backups cannot be read | The repository does not answer, or the record of a backup is damaged | 1 minute |
| Module keeps failing | A service failed three times in a row, or does not answer | 1 minute |
| Node does not answer | Another node of the cluster, not in maintenance | 2 minutes |
| Cluster does not save changes | There is a majority, but it does not write in time | 1 minute |
| The disk is too slow for the cluster | 0.25 seconds or more for each write | 1 minute |
| The audit log cannot be written | | 1 minute |
| A drive is failing | It says so itself, or it has no spare space left | At once |
| A drive is worn | Sectors that cannot be read, or 90% of its life used | 1 minute |
| Scheduled action not done | A rule could not do everything that it had to | At once |
| There is no news | The one that measures does not answer | 2 minutes |

| In the page | What it does | Who | In the API |
|---|---|---|---|
| **Alerts** | Those under way, those that ended, who is told | Viewer | `GET /alerts` |
| **Silence…** | Nobody is told that it begins, for a time and with a reason. It is still on the page. If its beginning was already told, its end is told too | Operator | `POST /alerts/silences` |
| **End now** | Ends a silence | Operator | `DELETE /alerts/silences/{id}` |
| **It is meant to be stopped** | Accepts that a machine or a container is off | Operator | `POST /alerts/{key}/accept` |
| **I have seen it** | Ends the alert of a machine that was stopped for its memory | Operator | `POST /alerts/{key}/accept` |
| **Add…** | Sends the alerts to somebody else too. It asks for the password and the second factor | Administrator of the whole node | `POST /alerts/destinations`, only from the browser |
| **Try it** | Sends a test to a destination, and waits until it arrives | Administrator | `POST /alerts/destinations/{name}/test` |
| **Remove…** | Nothing more is sent there, not even what was waiting. Its secret is deleted | Administrator of the whole node | `DELETE /alerts/destinations/{name}`, only from the browser |

| In `watch.toml` | What it is |
|---|---|
| `[rules]` `disabled` | Rules that are off, such as `["backup"]`, or one machine of a rule: `["vm_stopped:104"]` |
| `[rules]` `disk_free_percent`, `disk_full_hours` | 10 and 24 if you do not change them |
| `[[webhooks]]` `name`, `url`, `secret_file` | Where, and the file with the secret that signs, of 16 letters or more |
| `[[webhooks]]` `allow_private` | Allows an address of your own network, or without encryption |
| `[[webhooks]]` `ca_file` | The certificate of a private authority |
| `[[email]]` `name`, `server`, `port`, `tls` | `implicit` is port 465, and `starttls` is 587. Without encryption nothing is sent |
| `[[email]]` `from`, `to` | Several addresses are possible in `to` |
| `[[email]]` `user`, `password_file` | Together, or neither |
| `[[email]]` `ca_file` | The certificate of your own authority, in PEM, if no public one signed that of the server |

`oxhive-watch check` says whether the file is right, without starting anything:

```text
The configuration is valid. Destinations: operations
```

A message that cannot be delivered is tried again during three days. In the trial the password of the mail was wrong when the machine stopped. **Alerts** said why, *authentication failed*, and the message arrived once the password was right and Oxhive had restarted. There is one message when something begins and one when it ends.

### Capacity

| In the page | What it does | Who | In the API |
|---|---|---|---|
| **Capacity** | What will run out, what is wasted, what is not known yet | Viewer | `GET /advice` |
| **What if** | A node fails, more machines, another node in its place, a machine elsewhere | Viewer | `POST /advice/what-if` |
| **Put away…**, **Bring back** | Hides one piece of advice, and undoes it | Operator | `/advice/{key}/dismiss` |
| **Cost of each machine** | With the prices that you give | Viewer | `GET /advice/costs` |
| **Prices, groups and summary…** | Prices, machines that are added up, and a summary each Monday | Administrator | `PUT /advice/settings` |
| **Spreadsheet** | The machines with their use and cost, or the advice | Viewer | `GET /advice/report` |
| Not in the page | Look again now | Operator | `POST /advice/refresh` |

### Use, logs and activity

| In the page | What it does | Who | In the API |
|---|---|---|---|
| The use of a machine | Last hour, day, week, month or year | Viewer | `GET /vms/{id}/metrics` |
| The use of a node | The same | Viewer | `GET /node/metrics` |
| The last 10 minutes | Processor and memory of the node and of each machine, in percent, every 5 seconds | Viewer, with what they see | `GET /history` |
| **Logs** | Everything that was said, by time | Administrator | `GET /logs` |
| **Report…** | One text for whoever helps you | Administrator | `GET /logs/report` |
| **Activity** | The last 200 things that were asked | Viewer | `GET /tasks` |

`GET /history` answers with everything at once, the newest figure last. It starts empty each time that Oxhive restarts, and a machine that is off has zeros. The memory of a machine is what it takes from the node now, against what you gave it. For a longer time, use the two rows above it, with `?range=` and `hour`, `day`, `week`, `month` or `year`.

## When the current goes: a UPS

A UPS is a battery between the socket and the node. If the node can ask it, the machines are shut down before the battery ends, and you are told. Without that, they all end at once.

The node asks a server of [NUT](https://networkupstools.org) (Network UPS Tools), which is whoever has the cable of the UPS: a NAS, a firewall such as pfSense or OPNsense, or this node with the package `nut` of Debian. That server has to let the
address of the node read it.

1. In **Nodes**, open **UPS** and choose **Use a UPS…**.
2. Write the **Server** and the **Name of the UPS there**. Many NAS call it `ups`. If the name is another, the page says which ones there are.
3. In **When the current goes**, choose one:
   - **Go off when little battery is left**: when the UPS says so. It is the usual one.
   - **Go off after some minutes, or before if little is left**: for a battery that has to last for several nodes, or that lies.
   - **Only tell it**: the node stays on.
4. Write your code, if you have a second factor, and choose **Save**. The UPS is asked first, and if it does not answer nothing is saved.

**How to know that it went well.** The page says **There is current**, and how full the battery is. The alert *The node is on battery* arrives as soon as you pull the plug of the UPS.

What it does, and what it does not:

- The machines are shut down in order, as when the node is switched off by hand. It takes up to 5 minutes, so the battery has to last that long when it begins.
- If the current comes back before, nothing happens and the count begins again.
- If the UPS does not answer, the node does not go off, however long it lasts. Only if it was on battery when it stopped answering do the minutes go on counting.
- Once the node is going off, it goes off, although the current is back. For it to start alone afterwards, look in its firmware for what it does when the current returns.
- What the UPS says travels without encryption. Ask it only on a network of yours.

A [trial](../../packaging/trial/ups.sh) reads the server of NUT of Debian 13, with a battery made of a file: with current, without it, with little left, and with that server gone. We have not tried it with a real UPS yet, nor seen a server go off by it. Pull the plug once, with machines that do not matter.

## Restart or switch off the node

In **Nodes**, open the menu of the node and choose **Restart the node…** or **Switch off the node…**. You need to be an administrator, at the browser. Before anything happens, the page says:

- Which machines are on. They shut down first, in order, and one that does not end in 90 seconds is cut off.
- Which of them nobody starts again with the node.
- Which of them another node starts, because they are protected.
- What is half done, such as a backup. With something half done it is refused, unless you say that it does not matter.
- Whether the cluster is left without a majority.

If the system is installing packages at that moment, the node says no, and why. After a restart, the machines that start with the node come back with it, and the others wait for you.

> **Careful.** Nobody can switch a node on from here. That takes its button, or the remote card of the computer.

We have not tried it on a real server yet.

## What goes wrong

| What it says | What it is | What to do |
|---|---|---|
| *Nobody is watching this node* | The service of alerts is not running | [A service that fails](80-find-a-fault.md#12-a-service-that-fails) |
| *Alerts are not sent to anybody* | There is no destination | The first part of this chapter |
| *Alerts do not reach admins* | The mail server, the chat or the webhook refuses them | The reason is beside it. Correct it, and send a test |
| *Not known yet: it takes 4 weeks of history* | It is not a fault | Wait |
| *Processor of the node: no room left* | At its busiest hours there is none left | See which machine takes it, and move one |
| *the service that reads the node (oxhive-node) is not running* | The logs of the system and the drives cannot be read | `systemctl status oxhive-node` says why, and `systemctl start oxhive-node` starts it |

## Try it

**1.** You go on holiday for two weeks. What do you do on the last day so that somebody else can take care of it?

<details><summary>Answer</summary>

Give them a user of their own, with the role that they need, and see that they can get in. Add their address to `to` and send a test that they confirm. Tell them the two minutes of each day, where the backups are and who has the recovery key. Do not leave them your password.

</details>

**2.** An alert says every night that `test-3` stopped, because its user shuts it down when leaving. What do you do?

<details><summary>Answer</summary>

It is a machine that somebody switches off from inside, so each time it counts as not asked. A silence of 30 days hides it, and hides a real fault too. Better: that its user shuts it down from the page, or turn off that rule for that machine alone, with `disabled = ["vm_stopped:NUMBER"]`.

</details>

**3.** The graph of last month shows `db` at 20% of processor on average. Its owner says that each morning it is slow. Who is right?

<details><summary>Answer</summary>

Perhaps both. The average of a month hides an hour each morning. Look at the line of the highest, and then at one day. If at nine it is at 100%, there it is.

</details>

## To know more

- [Alerts](../../crates/oxhive-watch/README.md), [advice and costs](../ADVICE.md), with how often its dates are right, [use over time](../METRICS.md) and [logs](../LOGS.md).
- The next chapter, [Updates](71-updates.md).
