# Scheduled actions

What machines do by themselves at an hour: "these from Monday to Friday, on at 8 and off at 20",
"restart this one on Sunday night", "start it once tomorrow at 6". A rule is for some machines, or for
all those with a tag, which is also how projects are written. The page is Rules, next to the machines. Those
that act when something happens are in [REACTIONS.md](REACTIONS.md).

Before a rule is saved, and in its page afterwards, are its next ten dates in words, with the machines
that it touches now, those that it leaves alone and why, and the rules that say something else at the
same minute.

| What is easy to get wrong | Here |
|---|---|
| Whoever made the rule left months ago, and it goes on with their permission | What its owner may do is looked at each time, machine by machine. Without that permission it does nothing and says so. Somebody new with the same name does not get it |
| The system ignores the order to shut down, and its power is cut | After ten minutes it is left running and that is said. Cutting it has to be chosen in the rule, with its minutes |
| Somebody starts a machine by hand and the schedule stops it | A rule acts at its hours and does not watch in between. What a person did after its hour stays until the next one |
| The node was off at that hour, and on its return does everything that it missed | A start, a stop or a restart that is more than ten minutes late is only said. Of a rule with two hours, what counts now is done, once |
| The server fails while it is acting, and acts again on its return | The time is written down as taken before anything is touched. What was left halfway is told, and not repeated |
| The clocks change, and it happens twice, or never | It happens once: see below |
| Two rules say opposite things at the same minute | Neither does anything, and both say it. The preview tells before |

[Instance Scheduler on AWS](https://docs.aws.amazon.com/solutions/latest/instance-scheduler-on-aws/schedule-reference.html)
lets one choose: with `enforced` it undoes what a person did by hand, and with `stop_new_instances`, on
unless it is changed, a machine that gets the tag outside its hours is stopped at once. Here neither
exists: a machine that gets a tag is first touched at the next hour of the rule.

## Hours

Each rule has its time zone, by name, like `Europe/Madrid`. An hour is done at the first moment when the
clock on the wall has reached it. So one that the clocks jump over in spring is done at the jump, and one
that happens twice in autumn is done the first time. The dates that are shown say it when it applies.

The zones come from the system (the package `tzdata`), which is where changes of law arrive. If the zone
cannot be read the rule does not run and says so. It is never taken as UTC.

If the clock of the node goes back a little, nothing is repeated. If it goes back more than a day, because
it had been wrong, the rules count again from the new time.

## What is done

* **Start.** One machine after another. What is on already stays as it is. If it is busy, with a backup or
  a move, it is waited for up to 15 minutes. A node in maintenance starts nothing.
* **Shut down.** The system is asked, and has ten minutes. One that is paused is not touched. If somebody
  uses the power of the machine meanwhile, the rule lets go.
* **Restart.** The system is asked in the same way, and its power is never cut. One that is off stays off.
* **Two at once.** Those that agree are one. A start and a restart at the same minute are a start.

With a rule of two hours, a machine that should be on starts also when the node comes back from a power cut,
even if it does not start with the node, and one that should be off is not started. A person who used its
power after that hour wins here too.

Everything is a task, and is in the audit log with the rule and its owner ([AUDIT.md](AUDIT.md)). There is a
notice only when something was not done, until it goes well or somebody dismisses it.

## Who

Making a rule, changing it or letting it go on after a pause needs a session on that node, and permission
over the power of every machine in it. Tokens and other nodes cannot, not even with every permission: a rule
would go on after the token is taken away. Pausing, leaving out the next time and deleting need only the
permission. Whoever changes a rule becomes its owner. Nobody sees a rule over machines that they may not use;
on the page of a machine there is the hour, without the name of the rule.

Whoever can put a tag on a machine puts it in the rule of that tag, if the owner of the rule may use it.

A person whose groups come from a directory has here those of the last time that they signed in.

## When a machine moves to another node

Its hours go with it. As soon as it works there, each rule over it is sent, only for that machine, and if
it was chosen one by one it leaves the rule here. What a rule said while it was on its way is done there,
once. A rule for a tag stays here for the others, and there it is only for the machine that arrived.

Whose permission it has there is decided by the node that receives it, which looks for the same person by
their company account ([DIRECTORY.md](DIRECTORY.md)), and for what they may do there. The same name in both
nodes does not count: it may be somebody else. So a rule stops for that machine if whoever made it only has
an account of the node, may not use the machine there, or is disabled, or if the other node has an earlier
version. That is said before the move, with its hours, in the list of what the move changes. The rule stays
at the first node, says that the machine is not there, and works again if it comes back.

If the connection fails in between, it is sent again until the other node answers.

## Files and limits

`actions.json` has the rules and `actions-done.json` what was done. Earlier versions do not look at them, so
going back loses only the rules, and the machines stay as they are. If either cannot be read
no rule runs, it is said, and the file is not touched. A rule that was written by a later version is not
followed, because it may say something that this one ignores: it is said, it stays as it was, and the
others go on.

* Machines protected by high availability cannot be chosen, and those with the tag are left alone: their
  state belongs to the cluster ([HA.md](HA.md)).
* Containers have none yet.
