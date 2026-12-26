# Asking for machines

Somebody who knows nothing about processors or networks can get a machine: they choose a card, say what it is for and
until when, and it is made. An administrator decides beforehand what each card gives, and to which projects.

## The catalogue

A card is written by an administrator of everything, from the web interface. It has:

| | |
|---|---|
| A name and a sentence | What the person reads: *Web server. Debian with nginx* |
| A template | The machine is a linked copy of it, with a new identity |
| From 1 to 6 sizes | A name, cores and memory. The disks are those of the template |
| The longest time | In days, counted from the day on which it is asked for |
| Its projects | For each one, the network and the storage location, and whether each request waits for somebody to approve it |

A project is a tag with limits ([access](ACCESS.md)). Without approval, what fits in the limits is made at once: the limits are already a decision.

The card remembers which template it was, and how. If the template is deleted, or its settings, its number or size of disks or its initial configuration change, the card gives nothing until an administrator
saves it again. What changes *inside* its disks is not noticed.

**What a machine gets comes from the card, never from whoever asks.** They only choose the name, the size, the last day and, if the template has an initial configuration, a public SSH key. The machine has one
network card, with every protection, or none. Folders of the node, limits of its own and starting with the node are not copied from the template.

## Who may do what

| Permission | What for |
|---|---|
| Ask for machines of the catalogue in a project, and to keep them longer | Given over the tag. Operators have it over what they are given |
| Approve or refuse what others ask for in a project | Given over the tag. Administrators have it over what they are given |

- Asking gives no other permission. To see the machine and turn it on, they also need the ones of machines over the same tag.
- **Nobody approves what they asked for**, whatever they may do.
- Whoever could create a machine directly in that project does not wait for anybody.
- Asking and deciding are done from the web interface of the node, by one of its users: neither with a token nor from another node.

## What happens with a request

| It is | Because |
|---|---|
| Waiting | Somebody has to approve it. It takes no room: that is counted when it is made |
| Being made, and then ready | Somebody said yes, or nobody had to |
| Refused | With a reason, that whoever asked reads |
| Lapsed | Nobody decided in 7 days, the card changed, or whoever asked may not ask there any more. It is asked for again |
| Failed | With the reason. If Oxhive ended in the middle, it is not repeated by itself: look at whether the machine is there |

A request is noted as being made before anything is touched, so one approval never makes two machines. If the project has no room, the request goes on waiting.

Whoever approves sees who asks, for what, until when, what it costs in a month and what that person already has. They can approve it until an earlier day.

## What it costs

With the [advice module](ADVICE.md) and at least one price, a card says what it would cost in a month: its part of the hardware and of the energy at rest, by its memory, as if it were always on, and its space with the
disks full. The work of its processor is not counted, because it is not known before. What has no price is said, and is never shown as zero.

## The end of a machine

Every machine of the catalogue has a last day. It is a [rule](SCHEDULE.md) of its project, not of a person, so it goes on when whoever asked for it leaves.

| When | What happens |
|---|---|
| 7 days and 1 day before | An alert, which goes to the destinations of the alerts. The page also says it. If the day was chosen with less than a week to go, only the one of the day before |
| The last day, at 20:00 in the zone of the card | Its system is asked to shut down. If it does not, it is left on, and that is said |
| After that | It stays off, and does not start until it has another date, nor returns to a snapshot with memory, which would leave it running. **It is never deleted by itself**. Each month an alert says that it is still there, and what its disks cost if there was a price |

- Asking to keep it longer works before the end and after it. With approval in its project, it waits as any other request.
- If Oxhive was not running at that moment, it is done when it starts again.
- Whoever uses the machine cannot pause or delete its end. An administrator of everything can, in *Rules*.

## What it does not do yet

- Deleting machines that ended, with their backup.
- Telling each person by mail: notices are in the page and in the destinations of the alerts.
- Containers, and cards that give several machines.
- **The end does not go with a machine to another node.** It is said before moving it. There it goes on without a last day.
- Machines protected by high availability: rules do not reach them, and their end is said but not done.

## What was tried

With the server and real requests of several people at once: that whoever asks can create nothing in other ways, that nobody approves their own,
that two yeses at once make one machine, that twelve requests at once do not go past the limits of the project, that a yes is worth nothing
once the card, the template or the access of whoever asked has changed, and that what was being made when Oxhive ended is said and not repeated.
The last day, its notices and the months after it were tried with the clock of the test moved forward, and not by waiting.

## Going back a version

An earlier version does not read `catalogue.json` or `requests.json`, and leaves them as they are. The ends stay in `actions.json` as rules of a later version, which it says and does not follow: machines stay on.
A role that had one of the two new permissions works there without it.
