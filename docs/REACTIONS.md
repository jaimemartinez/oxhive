# Reactions

Rules that act when something happens, instead of at an hour:

> When a backup of *shop* fails, tell *team*.
> When *web-1* stops without being asked to, start *web-2*.
> When a machine is created, tell *inventory*.

They are the same rules as the [scheduled ones](SCHEDULE.md), in the same page, Rules, and with the same
owner: each one works with the permission of whoever made it. Before one is saved it says which machines it
waits for, and how many times it would have acted with the last 200 tasks. Afterwards it shows its last ten
times and how each one went.

## What there is to wait for

| What | Where it comes from |
|---|---|
| A machine that starts, is shut down, is restarted, created, deleted, copied, moved, restored, imported or exported; a backup or a snapshot of it. Each one, when it goes well or when it fails | The tasks of this node |
| A machine that stops without being asked to or has no good recent backup; backups that look like an attack; a drive without space, about to fail or wearing out; a module that keeps failing; an audit log that cannot be written; no data. Each one, when it begins or when it ends. Also a machine that the system stops for its memory, only when it begins | The [alerts](../crates/oxhive-watch/README.md), which wait before believing it. Without that service these cannot be chosen |
| Somebody who fails to sign in; changes in users, roles, projects, tokens or networks | The [audit log](AUDIT.md) |

Copying a machine is the same event if it is stopped or if it runs. With several copies in one task, what the rule
does to a machine is done once and not for each copy. A message tells of each one, all together, and a rule that
waits for machines that are created acts on each new one.

A system that shuts itself down from inside is not a task: it is an alert, and so it takes some seconds more.

## What is done

* **Start, shut down or restart** a machine: the one that it happened to or another one. It is done exactly as
  at an hour: the system is asked, and its power is never cut.
* **Take a snapshot.** Up to five of each rule. Then the rule pauses itself and says so, because it deletes none.
* **Send a message** to one of the destinations of the alerts. No address can be written in a rule: anybody who
  makes one could then have the node connect to what is inside the network. An administrator marks, below the
  rules, which destinations the others may use. The message says the rule, the machine, what happened and when.
  Why it failed goes only if the rule asks for it, since it may name folders and servers. *Try it* sends one that
  says that it is a test.

What comes from the audit log can only send a message. Anybody can fail to sign in, so that must never touch a
machine.

## What does not happen

| Danger | Here |
|---|---|
| A rule sets itself off, or another one | What a rule of this kind does is never something that another waits for. What a rule with an hour does may set off one, and that is the end |
| It does so in a roundabout way: it stops one, another one fails because of that, and starts the first | Each rule acts up to 3 times in an hour with the same machine, and 20 in all. Then it pauses itself, there is an alert, and it goes on only when a person says so |
| A hundred messages at once | What happens within 30 seconds goes in one, with how many more there were. Up to 200 things wait, 50 of each rule. The rest is counted and said |
| The node fails in the middle, and it is done twice | That it was taken is on disk before anything is done. What was left halfway is told and not repeated. What was still waiting is done |
| It acts much later, when it is not wanted any more | After 10 minutes no machine is touched. A message still goes, with the time when it happened |
| It undoes what a person has just done | If a person or another rule used the power of that machine after what happened, that stays |
| It starts what a person had stopped, because a power cut made the node forget it | That somebody used the power of a machine is on disk before they are answered |
| It tells what its owner may not see any more | It is looked at when it acts: what they may do with the machine that it touches, and whether they may see the one that it happened to. With their user disabled it does nothing, and if it is deleted the rule stays, stopped |

Messages wait in the service of the alerts, which insists if the other side does not answer, so one may arrive
twice with the same identifier. If that service is not running, sending is tried three times and then it is said.

## Limits

* Nothing can be done *before* something happens: a rule cannot stop nor delay a start.
* One thing to wait for and one thing to do: there are no conditions and no steps.
* A rule cannot delete, restore, move or change a machine, nor force it to stop.
* A machine that the system stops for its memory has also stopped without being asked to, so the rules that wait
  for either act. Its alert goes on until somebody has seen it, or for a day after the machine is back; if it
  happens again meanwhile it is the same alert, and no rule acts.
* Containers are left out, also in the alerts: one that stops, or that has no backup, causes no rule to act, not
  even with a tag or for any machine, and asking for one is refused with the reason. Who is told of those alerts
  is told as always.
* Machines protected by high availability are left out, and a rule only sees its own node. When a machine
  [moves](MIGRATION.md) its rules of this kind stay, and that is said before the move.
* A task that was cut because Oxhive ended is not something that a rule sees.
* Somebody who keeps failing to sign in makes the rule that tells of it reach its limit, and pause itself.

## Files

`actions.json` has the rules, with the scheduled ones. `actions-seen.json` has what waits and the last times, and
`actions-told.json` the destinations that everybody may use. If `actions-seen.json` cannot be read no rule of this
kind acts, it is said, the file is not touched, and the scheduled ones go on. A version that has only scheduled
rules keeps these as they are and does not follow them.
