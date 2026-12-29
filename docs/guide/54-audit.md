# Audit

[Español](es/54-audit.md)

At the end of this chapter you will be able to answer "who deleted that machine?", and to prove that nobody has touched the answer. You need to know [who can do what](50-people-and-roles.md).

## The idea

Oxhive writes down **who did what, when, from where, and with what result**. It does it by itself, there is nothing to turn on, and there is no button to delete a record.

It writes twice for each action: once before beginning and once at the end. If the power fails in the middle, the first one is there, and the result is shown as **Unknown**. That is better than nothing: you know what was being done.

### How a change is noticed

![Each record has a mark worked out from itself and the one before, so a changed name no longer matches](img/54-chain.svg)

The mark is a hash: a number that comes out the same from the same text, and completely different if one letter changes. That is why nobody can touch a record in the middle without it being seen.

But look at what is written below in the drawing. Somebody with all the power in the node **can** write everything again. Nothing inside the node can prevent that, in Oxhive or in any other program. It is noticed with something that is not in the node:

![One line kept in another place shows later whether the log is still the same up to there](img/54-one-line.svg)

## A real case: a machine is missing

It is Monday, and db-1 is not there.

**1.** Open **Audit**. It is under **Users**. Administrators of everything see it, and [whoever you let](#somebody-who-only-looks). Below the title it has already checked the whole log: "None was changed or removed".

**2.** In **Machine** write `db-1` or its number, and press Enter. The number is worth more, because names change. In **Action** you can choose "Deleted machine …".

**3.** Read the line. It says the person, the machine, and beside it the address and the result. Press it to see the rest: when it began and ended, and if it was in the browser, with an API token, from another node or on the command line.

**4.** Now look at that person. Clear the filter, write their name in **User**, and look at what else they did that day. Is there an entry from an address that is not theirs? Did it fail several times before entering?

**5.** Take it out, if somebody else has to see it: **Export**, **For a spreadsheet (CSV)**. It takes what the filter shows, and all of it, not only the page that you see. The hours in the file are in UTC.

> **Careful.** The log says which **user** it was, not which person. A session left open on a computer, a password that three people know, a token copied in a script: all of them sign with the name of their owner. Give each person their own user, and each program its own token.

And one name can be two people: if marta was deleted and then another marta was made, the records of both say `marta`. That is why whoever leaves is [disabled and not deleted](50-people-and-roles.md).

## What is there and what is not

| It is written | It is not written |
|---|---|
| Every action that changes something | What is only looked at: opening a page, reading a list |
| Who enters, and who tries and does not | The password that was tried |
| What somebody asked for and was not allowed to do | |
| That somebody opened a console, and when they stopped | What they typed or saw there |
| That a token was used, with its name | The token |
| That this log was exported, and that a recovery key was shown | The recovery key |
| What Oxhive does alone: automatic starts, backups, a node that takes over a machine | |
| A new password from the command line of the node | |

What happens **inside** a machine is not here. Oxhive does not know who entered Windows, or what they deleted there. That is in the log of each system.

When somebody tries to enter with a name that does not exist, it writes that it happened but not the name, because it is often a password written in the wrong field.

The reason of a failure is not in the log, because it could quote what was sent. The page shows it while [the activity](03-the-page.md) still has it.

## When you did it from another node

If you have [several nodes joined](60-several-nodes.md), each one has its own log, and an action from one to the other is in **both**. In the one where you were: "ana asked node node-b to delete machine 102". In the one that did it: the same action as always, by `ana@node-a`.

How it ended is in the second one. In the first one, the result **Sent** only says that the other node accepted it.

## If it cannot be written

A log that stops in silence is of no use: whoever wanted to do something without a trace would only have to fill the drive. So when it cannot be written:

- **What cannot be undone, and what changes who can do what, is refused.** Deleting, going back to a snapshot, users, tokens, networks, locations.
- **The rest goes on.** You can start and stop machines, because leaving the shop closed would be worse. The page warns, and an alert is raised.
- When it can be written again, it says how many records are missing.

It is almost always a full drive. Make room, and it goes on by itself.

## Prove it later

**1.** In **Audit**, press **Prove it later**. It gives one line, a number and a long mark. Keep it out of the node: in your mail, in your password manager, on paper.

**2.** On the day that you need it, in the node:

```sh
runuser -u oxhive -- /usr/lib/oxhive/oxhive-vm --data /var/lib/oxhive audit verify --head LINE
```

It can be done with Oxhive running. We did it with a log of 39 records. As it was:

```text
39 records in 1 files, from 1 to 39
Since 2026-12-25T15:34:05Z
The chain is whole
Last record: 39:bb3038616397741f0714f461471924999a00dce70fbc39ee1bed1a6b116ded0c
```

With a record changed by hand:

```text
PROBLEM: 000000000001.log: record 34, or the one before it, was changed
THE LOG WAS CHANGED OR DAMAGED
```

With a line removed, and with the last four cut:

```text
PROBLEM: 000000000001.log: records 34 to 34 are missing
```

```text
PROBLEM: the end is missing: record 39 was the last one, and now it is 35
```

How often to keep a line? What was written **after** the last one that you kept is worth as much as the node. Once a week is little work. If you want it without work, let another computer do it:

- With Prometheus in another computer it is already done. `oxhive_audit_records` and `oxhive_audit_check` are the number and the beginning of the mark, and Prometheus keeps them with their hour. [Every day](70-every-day.md) explains how to connect it.
- With a program of yours, `GET /audit` gives it in `head`.

## Send it to another computer

A line kept outside shows that somebody rewrote the log. A copy outside also says **what it said**. Oxhive sends each record to a log server as it is written, so whoever takes the node later cannot erase it there.

**1.** In the other computer, a program that takes syslog with TLS. If you have none, rsyslog is in nearly every Linux: [these are the lines that it needs](../AUDIT.md#sent-to-another-computer). It needs a certificate with its name. Let only your nodes reach its port 6514.

**2.** In **Audit**, press **Log server…**. Write its name. If the certificate comes from an authority of yours, paste it in **Own authority**. Press **Send the log there**. It gets everything that is kept, and then each record.

**3.** Look below the title: "Sent to logs.example.com". If it does not arrive, it says since when and why.

If that computer is off, nothing stops here: the records wait and are sent later. After 15 minutes there is an alert. Some may arrive twice after a cut.

> **Careful.** Whoever is root on the node can stop sending. What had already gone is safe, and that is what matters: how they entered.

To check that nothing is missing in what arrived, with the program `oxhive-vm` in any computer:

```sh
oxhive-vm audit verify --received /var/log/oxhive-audit.log
```

## Somebody who only looks

An accountant, or whoever reviews the company, does not have to be administrator. Make [a role of your own](50-people-and-roles.md) with one single permission, **Read the audit log**, and give it to them over everything. They read the log and see the list of machines, and cannot change anything.

If a program of theirs has to read it, they make a token with the role **Administrator** over everything. It sounds like too much, but a token never has more than its owner, so this one also only reads. With the role **Viewer** the answer is "Your role does not allow this: it needs “Read the audit log”".

## Read it with a program

```sh
curl -H "Authorization: Bearer $TOKEN" 'https://oxhive.example.com:8443/api/audit?user=marta&limit=1'
```

Each record comes like this:

```json
{
  "action": "vm.delete",
  "actor": { "kind": "user", "user": "marta" },
  "at": 1798216695,
  "from": "192.0.2.31",
  "id": 396,
  "result": "refused",
  "text": "marta was not allowed to delete machine 100 base",
  "vm": { "id": 100, "name": "base" }
}
```

In `next` is the number for the following page, to give it back in `before`. The first answer also has `actions`, the list of every action that there can be. We left out here some empty fields.

## Every setting

### The filter of the page

| Field | In the API | Good to know |
|---|---|---|
| **Search** | `q` | Any text of the record |
| **User** | `user` | It also finds who tried to enter with that name: "Somebody as marta could not log in" |
| **Machine** | `vm` | Its number or its name |
| **Action** | `action` | In the API, also the start of several: `vm.` |
| **Result** | `result` | `ok`, `refused`, `failed`, `running`, `unknown` |
| **From**, **To** | `since`, `until` | Whole days, in the hour of your computer. In the API, seconds since 1970 |

| Button | What it does |
|---|---|
| **Export** | A file with everything that the filter leaves: CSV for a spreadsheet, or JSON lines for programs |
| **Prove it later** | The line to keep in another place |
| **Show older** | The following page |
| **Clear** | Takes the filter away |

Each person sees their own **Recent logins** in **My account**, without being administrator: the last 20, good or bad.

### The routes

`GET /audit`, `GET /audit/verify` (the same check as the page) and `GET /audit/export` with `format=csv` or `format=jsonl`. One export at a time. And `GET /account/sign-ins`, each one their own, only from the browser.

### How much is kept

| Option of the module `vm` | What it does | If you say nothing |
|---|---|---|
| `--audit-mib` | The most that it takes, in MiB. When there is no more room, the oldest eighth goes | 64 |
| `--audit-days` | The most that it lasts, in days | While there is room |

They go in `args`, in `/etc/oxhive/oxhive.toml`, as in [Install it](01-install.md). In our trial, 39 short records took about 8 KB. 64 MiB are then about 300,000 records like those, and fewer if they are longer. If a law or a contract tells you how long to keep it, count your own: with **From** and **To** you see how many there are in a month.

> **Good to know.** The log is in the folder `audit` of the data. If the drive of the node dies, it goes with it. If you need it for years, export it every month to another place.

Failed entries from one address are written up to 100 at once, and then one a minute. That way nobody pushes out the old records by trying passwords.

## What goes wrong

| What you see | What it means | What to do |
|---|---|---|
| The log cannot be written: … Until it can, nothing can be deleted and no permission changed; the rest works without a record. | Almost always, a full drive | Make room. It goes on by itself |
| The log was changed or damaged | A record was touched, or the drive is failing | Read the lines below, which say which record. Export what there is, look at the state of [the drive](23-health-of-the-drives.md), and ask yourself who enters the node |
| The end is missing: record … was the last one, and now it is … | Somebody cut it, or an old copy of the data was put back | If you have just [restored the node](81-disasters.md), it is that. If not, treat it as an intrusion |
| Record … is no longer kept, so it cannot be compared | Your line is older than what is kept | Compare with a newer one, and give the log more room |
| Nothing matches. | The filter leaves nothing | **Clear**, and begin with one field only |
| Another export is still under way | One at a time | Wait for it to end |
| The result is **Unknown** | The server or the node stopped before it ended | Look at how the machine is |

## Try it

**1.** Marta says that she did not delete db-1, and the log says that it was her, "With an API token". What do you do first?

<details><summary>Answer</summary>

Open the record: it says the name of the token and the address. Revoke that token, and look for who had it. The filter **User** shows what else was done with her name. She may well be telling the truth.

</details>

**2.** Somebody who was root on the node for a month has left. The check says "The chain is whole". Is it enough?

<details><summary>Answer</summary>

No. Root can write the log again with good marks. Compare it with a line that was kept out of the node before that month and with another from after. Without one, the log does not prove anything about that person. Keep one today.

</details>

**3.** Try to enter with a user and a wrong password. Look for it in the log. What does it say of who it was?

<details><summary>Answer</summary>

"Somebody as marta could not log in", with the address. It does not say that it was marta, because whoever it was did not prove it.

</details>

## To know more

- [The audit log](../AUDIT.md): what is written before what, and what the check proves and does not.
- [Hardening](55-hardening.md): who enters the node, which is what the log cannot protect against.
- [Every day](70-every-day.md), with the alerts, one of them for when it cannot be written.
