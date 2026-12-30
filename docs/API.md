# API

Everything the web interface does goes through this API, at `/api` of the address of the node. This
page is written from the code by a test of `oxhive-vm`: do not edit it. The same, for programs, is at
`/api/openapi.json`.

## How to use it

Create a token in *My account*, *API tokens*, with the least role that is enough and, if you can, only
for some machines and for some days. Send it with each request:

```sh
export OXHIVE=https://node.example.com:8443 TOKEN=oxh_YOUR_TOKEN
curl -H "Authorization: Bearer $TOKEN" $OXHIVE/api/vms
```

With the certificate that Oxhive makes for itself, give curl a copy of it that you have checked
(`--cacert FILE`) instead of turning the check off.

- What takes time answers `202` with the number of a task, `{"task": 12}`: ask for `/api/tasks/12` until
  its `state` is `ok` or `error`.
- Errors answer `{"error": "why"}`. `401` is that the token is not valid, `403` that its role is not
  enough, `404` that it does not exist or that the token does not see it, `409` that it cannot be done
  now, and `400` or `422` that something in the request is wrong.
- What starts or stops a machine besides what it says, such as returning to a snapshot with its memory or
  starting from a backup, takes the permission `vm-power` too. The built-in roles that may do it have it.
- A request that changes something with a cookie instead of a token needs the header `x-oxhive: 1`.
- The number of a machine is used again after it is deleted. With `?machine=IDENTITY`, the `identity` that
  `/api/vms` gives, any route of a machine answers `409` and does nothing if the number is of another one.
- Two may change the same machine at once. Send with the new settings those that you were shown, in `seen`: what the
  others changed since stays, and only what both changed is refused, with who changed it if you may see the log. Or send
  the `revision` of the machine in `?revision=`, and nothing is done if it is another one by then. Without either, what
  you send replaces what there is ([how](RUNNING.md#two-people-at-once)).
- What is replaced whole and is not a machine is shown with a `revision` too: the rules of backups, snapshots and copies to
  another site, the users, the plans, the catalogue, the settings of the company account, of the directory, of remote access
  and of the costs, how a node should be, and the places inside the network. Send it back in `?revision=` when you change it, and nothing is done
  if somebody changed it since: it answers `409`, or the task ends in `error`. Those of the backups are in `revisions`,
  where `none` is of a machine without a rule of its own.
- Sizes are in bytes, unless their name ends in `_mib` or `_gib`, and times in Unix seconds.
- Lists carry an `ETag`. Whoever asks for the same one often sends it back in `If-None-Match`, and gets a
  `304` without a body while nothing changes. With `Accept-Encoding: gzip`, answers are compressed.
- To ask another node that this one manages, put `/at/FINGERPRINT` before the route:
  `/api/at/FINGERPRINT/vms` ([how](NODES.md)). *Not from another node* marks what does not go through.

```sh
# Create a machine and follow its task
curl -H "Authorization: Bearer $TOKEN" -H 'Content-Type: application/json' $OXHIVE/api/vms \
  -d '{"settings": {"name": "web-01", "cores": 2, "memory_mib": 2048}, "disks": [{"size_gib": 20}]}'
curl -H "Authorization: Bearer $TOKEN" $OXHIVE/api/tasks/12

# Start it, back it up and see what it used in the last day
curl -X POST -H "Authorization: Bearer $TOKEN" $OXHIVE/api/vms/100/power/start
curl -X POST -H "Authorization: Bearer $TOKEN" $OXHIVE/api/vms/100/backups
curl -H "Authorization: Bearer $TOKEN" "$OXHIVE/api/vms/100/metrics?range=day"

# Upload an ISO image
curl -T debian.iso -H "Authorization: Bearer $TOKEN" $OXHIVE/api/isos/debian.iso
```

What a read answers is described in words: it is built by hand, and has no type to take it from.

## Machines

| Route | | Needs | Sends | Answers |
|---|---|---|---|---|
| `GET /vms/{id}/actions` | What the rules will do next with a machine | Viewer of the machine |  | `200` |
| `GET /vms/{id}/metrics` | The use of the machine over a time: average and highest of each point, null if it was not measured | Viewer of the machine | `?` [Range](#range) | `200` |
| `POST /vms/{id}/devices` | Give `device` to machine `id` | Administrator of the machine | [GivenDevice](#givendevice) | `202`, a task |
| `PUT /vms/{id}/devices/{slot}` | Change whether machine `id` starts without its device `slot` | Administrator of the machine | [DeviceChange](#devicechange) | `204` |
| `DELETE /vms/{id}/devices/{slot}` | Take device `slot` away from machine `id` | Administrator of the machine |  | `202`, a task |
| `GET /vms` | The machines: settings, state and use | Viewer, with what they see |  | `200` |
| `POST /vms` | Create machine `settings.name` | Administrator of all, or whoever may create machines in a project | `?` [Alone](#alone), [NewVm](#newvm) | `202`, a task |
| `GET /vms/{id}` | A machine: settings, state and use | Viewer of the machine |  | `200` |
| `PUT /vms/{id}` | Configure machine `id` | Administrator of the machine | `?` [UpdateWhen](#updatewhen), [NewSettings](#newsettings) | `202`, a task |
| `DELETE /vms/{id}` | Delete machine `id` | Administrator of the machine | `?` [Looked](#looked) | `202`, a task |
| `POST /vms/{id}/power/{action}` | Change the power of machine `id`: `start`, `start-menu`, `start-without-devices`, `stop`, `shutdown`, `reset`, `pause`, `suspend`, `resume`, `reboot` | Operator of the machine |  | `202`, a task |
| `POST /vms/{id}/trim` | Release the unused space of machine `id` | Operator of the machine |  | `202`, a task |
| `POST /vms/{id}/clone` | Copy machine `id` to `name` | Administrator of all | `?` [Alone](#alone), [NewClone](#newclone) | `202`, a task |
| `POST /vms/{id}/clone/cancel` | Cancel the copy of machine `id` | Administrator of the machine |  | `204` |
| `GET /vms/{id}/folders` | The folders that this node shares, those that the machine wants, and what is missing | Administrator of all |  | `200` |
| `PUT /vms/{id}/folders` | Give the machine these folders of the node, and no other. If it is running, from its next start | Administrator of all | [NewFolders](#newfolders) | `202`, a task |
| `GET /vms/{id}/export` | What would stay behind if the machine were exported, and the export under way | Administrator of the machine |  | `200` |
| `POST /vms/{id}/export` | Export machine `id` | Administrator of the machine | [NewExport](#newexport) | `202`, a task |
| `GET /vms/{id}/export/file` | The file of the export, once it is ready. If the connection is cut, it can be asked for again | Administrator of the machine |  | `200` |
| `POST /vms/{id}/export/cancel` | Cancel the export of machine `id` | Administrator of the machine |  | `204` |
| `POST /vms/{id}/copies` | Copy machine `id` as it is now to `name` | Administrator of all | [NewCopies](#newcopies) | `202`, a task |
| `POST /vms/{id}/copies/separate` | Separate the copies of machine `id` | Administrator of all |  | `202`, a task |
| `POST /vms/{id}/separate` | Separate machine `id` from the one that it was copied from | Administrator of the machine |  | `202`, a task |
| `POST /vms/{id}/migrate` | Move machine `id` to `to` | Administrator of all | [Trip](#trip) | `202`, a task |
| `POST /vms/{id}/migrate/check` | Whether the machine could move to another node, and what is against it. `people` says who has the machine here and would not have it there, or is null | Administrator of all | [Target](#target) | `200` |
| `POST /vms/{id}/migrate/cancel` | Cancel the migration of machine `id` | Administrator of all |  | `204` |
| `POST /vms/{id}/migrate/pause` | While the machine is being moved, accept that it is stopped for longer than was chosen. What was copied is kept. In the machine, `migration.would_ms` says for how long it would be stopped now, if that is more than `migration.pause_ms` | Administrator of all | [LongerPause](#longerpause) | `204` |
| `GET /vms/{id}/links` | The template of a machine, or the machines linked to it; and the one that it was copied from while it ran, or the copies that share its disks | Viewer of the machine |  | `200` |
| `PUT /vms/{id}/template` | Change whether machine `id` is a template | Administrator of the machine | `?` [Looked](#looked), [Template](#template) | `202`, a task |
| `PUT /vms/{id}/guest` | Change the initial configuration of machine `id` | Administrator of the machine | `?` [Looked](#looked), [NewGuest](#newguest) or null | `202`, a task |
| `PUT /vms/{id}/security` | Change Secure Boot and TPM of machine `id` | Administrator of the machine | `?` [Looked](#looked), [Security](#security) | `202`, a task |
| `POST /vms/{id}/arriving/session` | Sign in again in the ESXi or vCenter that the disks of a machine come from, which waits meanwhile. The address is the one that it was brought from. If its certificate has changed, it answers with the fingerprint that a person has to accept | Administrator of all. Not from another node | [NewSession](#newsession) | `200` |
| `POST /vms/{id}/disks` | Add a disk to machine `id` | Administrator of the machine | `?` [Looked](#looked), [NewDisk](#newdisk) | `202`, a task |
| `POST /vms/{id}/repair` | Check and repair the disks of machine `id` | Administrator of the machine | [Repair](#repair) | `202`, a task |
| `POST /vms/{id}/disks/{index}/resize` | Grow disk `index` of machine `id` | Administrator of the machine | `?` [Looked](#looked), [Resize](#resize) | `202`, a task |
| `POST /vms/{id}/disks/{index}/move` | Move disk `index` of machine `id` to another location | Administrator of the machine | `?` [Looked](#looked), [Move](#move) | `202`, a task |
| `POST /vms/{id}/disks/{index}/bus` | Change the kind of disk `index` of machine `id` | Administrator of the machine | [DiskBus](#diskbus) | `202`, a task |
| `POST /vms/{id}/encrypt` | Encrypt the disks of machine `id` | Administrator of the machine |  | `202`, a task |
| `POST /vms/{id}/disks/{index}/detach` | Detach disk `index` of machine `id` | Administrator of the machine | [Detach](#detach) | `202`, a task |
| `POST /vms/{id}/detached/{index}/attach` | Attach the detached disk `index` of machine `id` | Administrator of the machine | [Attach](#attach) | `202`, a task |
| `DELETE /vms/{id}/detached/{index}` | Delete the detached disk `index` of machine `id` | Administrator of the machine |  | `202`, a task |
| `POST /vms/{id}/changes/check` | What would change now with those settings, and what would wait for the next start and why | Administrator of the machine | [NewSettings](#newsettings) | `200` |
| `PUT /vms/{id}/disc` | Change the disc of machine `id` | Administrator of the machine | [Disc](#disc) | `202`, a task |
| `POST /vms/{id}/move/cancel` | Cancel moving a disk of machine `id` | Administrator of the machine |  | `204` |
| `GET /vms/{id}/snapshots` | The snapshots of a machine. `automatic` are those made by a rule, which deletes them | Viewer of the machine |  | `200` |
| `GET /snapshot-rule` | When automatic snapshots are made and which stay, the machines with a rule of their own, and those that get none until there is free space, with what could be deleted | Viewer, with what they see |  | `200` |
| `PUT /snapshot-rule` | Change the rule of every machine without one of its own | Administrator of all | [SnapshotRule](#snapshotrule) | `202`, a task |
| `POST /snapshot-rule/preview` | Which snapshots a rule would delete, what that would free and what there would be in time, without changing anything | Administrator of all | [SnapshotRule](#snapshotrule) | `200` |
| `GET /vms/{id}/snapshot-rule` | The same for one machine, and when its last one was made and its next one will be | Viewer of the machine |  | `200` |
| `PUT /vms/{id}/snapshot-rule` | Give the machine a rule of its own, or none to follow the general one | Administrator of the machine | [OwnSnapshotRule](#ownsnapshotrule) | `202`, a task |
| `POST /vms/{id}/snapshot-rule/preview` | The same for one machine | Administrator of the machine | [SnapshotRule](#snapshotrule) | `200` |
| `GET /vms/{id}/memory` | Of a machine that runs, why it cannot be suspended. Of a suspended one, since when, what its memory takes up and why it cannot go on with it | Viewer of the machine |  | `200` |
| `DELETE /vms/{id}/memory` | Forget the memory of a suspended machine: it will start from its disks, as after a power cut | Operator of the machine |  | `202`, a task |
| `POST /vms/{id}/snapshots` | Create snapshot `name` of machine `id` | Operator of the machine | [NewSnapshot](#newsnapshot) | `202`, a task |
| `DELETE /vms/{id}/snapshots/{name}` | Delete snapshot `name` of machine `id` | Operator of the machine |  | `202`, a task |
| `POST /vms/{id}/snapshots/{name}/rollback` | Return machine `id` to snapshot `name` | Operator of the machine | `?` [Return](#return) | `202`, a task |
| `POST /vms/{id}/backups` | Back up machine `id` | Operator of the machine |  | `202`, a task |
| `POST /vms/{id}/backups/cancel` | Cancel the backup of machine `id` | Operator of the machine |  | `204` |
| `PUT /vms/{id}/backups/policy` | Change how long the backups of machine `id` stay | Administrator of the machine | [OneRule](#onerule) | `202`, a task |
| `PUT /vms/{id}/replica` | Copy the machine to the place of the second copy all the time, with a limit on how far behind the copy may be. `GET /backups` says how far it is | Administrator of the machine | [ReplicaRule](#replicarule) | `202`, a task |
| `POST /vms/{id}/start-anyway` | Start a machine that the other site could have, without asking it | Administrator of the machine |  | `202`, a task |
| `DELETE /vms/{id}/replica` | Stop copying machine `id` to the other site | Administrator of the machine |  | `202`, a task |
| `POST /vms/{id}/backups/policy/preview` | The same for one machine | Administrator of the machine | [RulePreview](#rulepreview) | `200` |
| `GET /vms/{id}/looks` | What was found in each good backup of the machine that ransomware would leave, since when, and what was not looked at | Operator of the machine |  | `200` |
| `POST /vms/{id}/looks` | Look for signs of an attack in the backups of machine `id` | Operator of the machine |  | `202`, a task |
| `POST /vms/{id}/looks/accept` | Let the rule delete backups of machine `id` again | Administrator of the machine |  | `204` |
| `POST /vms/{id}/backups/claim` | Say that the backups of this number made before machines had an identity are of the machine that has it now | Administrator of all |  | `204` |
| `POST /vms/{id}/connect` | Connect the isolated machine `id` to its networks | Administrator of the machine |  | `204` |
| `DELETE /vms/{id}/had` | Stop showing what the original of machine `id` had | Administrator of the machine |  | `204` |
| `POST /vms/{id}/restored/keep` | Keep machine `id` as it was restored, and delete what it had | Administrator of the machine |  | `202`, a task |
| `POST /vms/{id}/restored/back` | Take machine `id` back to before it was restored | Administrator of the machine |  | `202`, a task |
| `GET /vms/{id}/screen` | What the machine has on screen, as a PNG image | Operator of the machine |  | `200`, PNG |
| `GET /vms/{id}/console` | The live screen and keyboard of the machine, over a WebSocket ([how](SCREEN.md)) | Operator of the machine |  | `200` |
| `GET /vms/{id}/serial` | The serial port of the machine as text, over a WebSocket ([how](SCREEN.md)) | Operator of the machine |  | `200` |
| `POST /vms/{id}/input` | Type or use the mouse in the machine | Operator of the machine | list of [Input](#input) | `204` |

## Rules

| Route | | Needs | Sends | Answers |
|---|---|---|---|---|
| `GET /actions` | The rules that do something at an hour ([how](SCHEDULE.md)) or when something happens ([how](REACTIONS.md)): those that whoever asks may touch, with their next dates and how the last times went. Also the events that there are, and the destinations that whoever asks may use | Viewer, with what they see |  | `200` |
| `POST /actions` | Make a rule. Not with a token nor from another node | Operator, with what they see | [NewAction](#newaction) | `200` |
| `POST /actions/preview` | The next dates of a rule, the machines that it would touch, those that it would not and the rules that say something else at the same minute. Of one that waits for something, how many of the last tasks it would have acted on. Nothing is saved | Operator, with what they see | [ActionPreview](#actionpreview) | `200` |
| `PUT /actions/{rule}` | Change a rule, and answer for it from then on. Not with a token nor from another node | Operator, with what they see | [ChangedAction](#changedaction) | `204` |
| `DELETE /actions/{rule}` | Delete a rule | Operator, with what they see |  | `204` |
| `POST /actions/{rule}/pause` | Pause a rule or go on with it, from its next time. Going on is not done with a token nor from another node | Operator, with what they see | [ActionPause](#actionpause) | `204` |
| `POST /actions/{rule}/skip` | Leave out the next time of a rule, or do it after all | Operator, with what they see | [ActionSkip](#actionskip) | `204` |
| `POST /actions/{rule}/dismiss` | Dismiss what is said of the last time of a rule | Operator, with what they see |  | `204` |
| `POST /actions/{rule}/try` | Send the message of a rule, marked as a test. Nothing is done to a machine. Not with a token nor from another node | Operator, with what they see |  | `200` |

## Catalogue

| Route | | Needs | Sends | Answers |
|---|---|---|---|---|
| `GET /catalogue` | The cards that whoever asks may use, with their sizes and their longest time ([how](SELF-SERVICE.md)). To administrators of everything, all of them, with where the machines of each project go | Viewer, with what they see |  | `200` |
| `PUT /catalogue/{offer}` | Write a card of the catalogue. What was asked for with the one that there was has to be asked for again. Not with a token nor from another node | Administrator, only from the browser | [NewOffer](#newoffer) | `204` |
| `DELETE /catalogue/{offer}` | Take a card away. The machines made from it stay as they are. Not with a token nor from another node | Administrator, only from the browser |  | `204` |
| `GET /requests` | What whoever asks has asked for, and what they decide about, with its price. Also the machines that have an end | Viewer, with what they see |  | `200` |
| `POST /requests` | Ask for a machine of a card. It is made at once if nobody has to approve it, and otherwise it waits up to 7 days. Not with a token nor from another node | Operator, with what they see, and only from the browser | [NewRequest](#newrequest) | `200` |
| `POST /requests/price` | What a card would cost in a month, and whether it fits in the project. What has no price is null, and it is said | Operator, with what they see | [PriceAsked](#priceasked) | `200` |
| `POST /requests/longer` | Ask for a later end for a machine, also once it has ended. Not with a token nor from another node | Operator, with what they see, and only from the browser | [KeepLonger](#keeplonger) | `200` |
| `DELETE /requests/{request}` | Take back what one asked for, while it waits | Operator, with what they see, and only from the browser |  | `204` |
| `POST /requests/{request}/approve` | Say yes to what somebody else asked for. It is made once, if they may still ask for it, their card is the same and it fits. Not with a token nor from another node | Administrator, with what they see, and only from the browser | [Approval](#approval) | `200` |
| `POST /requests/{request}/refuse` | Say no, with the reason that whoever asked reads. Not with a token nor from another node | Administrator, with what they see, and only from the browser | [Refusal](#refusal) | `204` |

## Containers

| Route | | Needs | Sends | Answers |
|---|---|---|---|---|
| `GET /containers` | The containers: `state` is `ok` and `data` has them, `absent` if the module is not on this node, or `error` with a `message` | Viewer, with what they see |  | `200` |
| `POST /containers` | Create container `settings.name` | Administrator of all | [NewContainer](#newcontainer) | `202`, a task |
| `GET /containers/status` | Whether containers can run on this node and, if not, why; the free space and the download under way | Viewer of all |  | `200` |
| `GET /containers/images` | The images on this node, and the containers made from each | Viewer of all |  | `200` |
| `POST /containers/images` | Download a container image | Administrator of all | [NewImage](#newimage) | `202`, a task |
| `POST /containers/images/cancel` | Cancel the download of a container image | Administrator of all |  | `204` |
| `DELETE /containers/images/{image}` | Delete the container image `image` | Administrator of all |  | `202`, a task |
| `GET /containers/systems` | The systems that can be downloaded, asked to the server of images | Administrator of all |  | `200` |
| `GET /containers/volumes` | The volumes, with the container that has each | Viewer of all |  | `200` |
| `POST /containers/volumes` | Create the volume `name` | Administrator of all | [NewVolume](#newvolume) | `202`, a task |
| `DELETE /containers/volumes/{name}` | Delete the volume `name` | Administrator of all |  | `202`, a task |
| `POST /containers/volumes/{name}/resize` | Grow the volume `name` | Administrator of all | [Resize](#resize) | `202`, a task |
| `PUT /containers/volumes/{name}/tags` | Change the tags of the volume `name` | Administrator of all | [TagsOfBox](#tagsofbox) | `204` |
| `GET /containers/{id}` | A container: settings, state and use. The values of its secrets are never given | Viewer of the machine |  | `200` |
| `PUT /containers/{id}` | Configure container `id` | Administrator of the machine | [ChangedContainer](#changedcontainer) | `202`, a task |
| `DELETE /containers/{id}` | Delete container `id` | Administrator of the machine |  | `202`, a task |
| `PUT /containers/{id}/tags` | Change the tags of container `id` | Administrator of the machine | [TagsOfBox](#tagsofbox) | `204` |
| `POST /containers/{id}/power/{action}` | Send “`action`” to container `id` | Operator of the machine |  | `202`, a task |
| `GET /containers/{id}/logs` | What it wrote, in base64, and `next` to ask for what follows | Operator of the machine | `?` [LogFrom](#logfrom) | `200` |
| `GET /containers/{id}/metrics` | The use of the container over a time: average and highest of each point, null if it was not measured | Viewer of the machine | `?` [UsageRange](#usagerange) | `200` |
| `POST /containers/{id}/terminal` | Open a terminal in container `id` | Operator of the machine | [TermSize](#termsize) | `200` |
| `GET /containers/{id}/terminal/{term}` | What the terminal wrote from the byte `at`, in base64. It waits up to 20 seconds for something new | Operator of the machine | `?` [TermFrom](#termfrom) | `200` |
| `POST /containers/{id}/terminal/{term}` | Type in a terminal: `data` is what was typed, in base64 | Operator of the machine | [TermInput](#terminput) | `204` |
| `PUT /containers/{id}/terminal/{term}` | Tell the size of the page to a terminal | Operator of the machine | [TermSize](#termsize) | `204` |
| `DELETE /containers/{id}/terminal/{term}` | Close a terminal | Operator of the machine |  | `204` |
| `POST /containers/{id}/snapshots` | Create snapshot `name` of container `id` | Operator of the machine | [BoxName](#boxname) | `202`, a task |
| `DELETE /containers/{id}/snapshots/{name}` | Delete snapshot `name` of container `id` | Operator of the machine |  | `202`, a task |
| `POST /containers/{id}/snapshots/{name}/rollback` | Return container `id` to snapshot `name` | Operator of the machine |  | `202`, a task |
| `POST /containers/{id}/copy` | Copy container `id` to `name` | Administrator of all | [BoxName](#boxname) | `202`, a task |
| `POST /containers/{id}/connect` | Connect the restored container `id` to its networks | Administrator of the machine |  | `202`, a task |
| `POST /containers/{id}/backups` | Back up container `id` | Operator of the machine |  | `202`, a task |
| `POST /containers/{id}/backups/cancel` | Cancel the backup of container `id` | Operator of the machine |  | `204` |

## Backups

| Route | | Needs | Sends | Answers |
|---|---|---|---|---|
| `GET /backups` | The backups and how they are made. `repositories.drives` has the drives that the system mounts, with their units, and in `hard_lines` the lines of the service that keep it from starting without the drive of the backups. In `items`, `check` is `waiting` while a new backup waits to be read back, `running` while it is read, and null after that | Viewer, with what they see |  | `200` |
| `PUT /backups/policy` | Change the automatic backups | Administrator of all | [NewPolicy](#newpolicy) | `202`, a task |
| `POST /backups/policy/preview` | Which backups a rule would delete and which stay, and why, without changing anything | Administrator of all | [RulePreview](#rulepreview) | `200` |
| `POST /backups/hours/preview` | What some hours for the automatic backups mean, without changing anything: the next time, the longest that a machine could go without a backup, and how long one of each takes by the last ones | Administrator of all | [HoursPreview](#hourspreview) | `200` |
| `PUT /backups/{backup}/protection` | Protect backup `backup` for `days` days | Administrator of the machine | [Protection](#protection) | `202`, a task |
| `DELETE /backups/{backup}` | Delete backup `backup` | Administrator of the machine |  | `202`, a task |
| `GET /backups/{backup}/earlier` | What deleting all the backups of the machine that this one is of, which was deleted here, would do: which would go, which stay and why, and the bytes that they take and that would be freed | Administrator of all |  | `200` |
| `DELETE /backups/{backup}/earlier` | Delete them. The last one that is whole stays until the machine that has the number now has a verified one of its own | Administrator of all |  | `202`, a task |
| `GET /backups/{backup}/files` | The file systems in the disks of a backup, and what is wrong with each one | Operator of the machine |  | `200` |
| `GET /backups/{backup}/files/{volume}` | A folder inside a backup. Without `node`, the first one of the file system; with `find`, only the names that contain it | Operator of the machine | `?` [Folder](#folder) | `200` |
| `GET /backups/{backup}/files/{volume}/{node}` | A file inside a backup, as it was | Operator of the machine | `?` [SaveAs](#saveas) | `200` |
| `GET /backups/{backup}/files/{volume}/zip` | A folder inside a backup as a zip file, whole or only what `only` says | Operator of the machine | `?` [Bundle](#bundle) | `200` |
| `POST /backups/{backup}/run` | Start a machine from backup `backup` | Operator of all | [RunBackup](#runbackup) | `202`, a task |
| `POST /backups/{backup}/put-back` | Restore backup `backup` over its machine | Administrator of the machine | [PutBack](#putback) | `202`, a task |
| `POST /backups/{backup}/verify` | Verify backup `backup` | Operator of the machine |  | `202`, a task |
| `POST /backups/{backup}/restore` | Restore backup `backup` | Operator of all | [Restore](#restore) | `202`, a task |
| `POST /backups/{backup}/trial` | Test backup `backup` | Operator of all |  | `202`, a task |
| `POST /backups/{backup}/trial/cancel` | Cancel the test of backup `backup` | Operator of all |  | `204` |
| `GET /backups/{backup}/trial/screen` | The screen of the test of a backup, as a PNG image | Operator of the machine |  | `200`, PNG |
| `PUT /backups/trials` | Change the automatic test restores | Administrator of all | [TrialPolicy](#trialpolicy) | `202`, a task |
| `POST /backups/previous` | Bring the backups of the previous repository | Administrator of all |  | `202`, a task |
| `DELETE /backups/previous` | Leave the previous repository | Administrator of all |  | `202`, a task |
| `GET /backups/copy` | The second copies of the backups | Viewer of all |  | `200` |
| `POST /backups/copy` | Copy the backups to the second repository | Operator of all |  | `202`, a task |
| `POST /backups/copy/cancel` | Cancel the copies | Operator of all |  | `204` |
| `PUT /backups/copy/place` | Copy the backups to S3-compatible storage or to another server. It is tried first, and the answer says what the key can do there and whether there is a repository already | Administrator, only from the browser | [Destination](#destination) | `200` |
| `DELETE /backups/copy/place` | Stop copying the backups far away | Administrator, only from the browser |  | `202`, a task |
| `GET /backups/received` | The servers that keep their backups in this node | Administrator, only from the browser |  | `200` |
| `POST /backups/received` | Accept the backups of another server. The answer has, only this time, the code to paste there | Administrator, only from the browser | [Sender](#sender) | `200` |
| `DELETE /backups/received/{name}` | Stop accepting the backups of key `name` | Administrator, only from the browser |  | `204` |
| `DELETE /backups/copy/{backup}` | Delete the second copy `backup` | Administrator of all |  | `202`, a task |
| `POST /backups/copy/{backup}/verify` | Verify the second copy `backup` | Operator of all |  | `202`, a task |
| `POST /backups/copy/{backup}/restore` | Restore the second copy `backup` | Operator of all | [Restore](#restore) | `202`, a task |
| `POST /backups/key/{place}` | See a new recovery key for the backups (`place`) | Administrator, only from the browser | [NewRepository](#newrepository) | `200` |
| `PUT /backups/key/{place}` | Create an encrypted repository (`place`) | Administrator, only from the browser | [NewRepository](#newrepository) | `202`, a task |

## Other sites

| Route | | Needs | Sends | Answers |
|---|---|---|---|---|
| `GET /sites` | The other servers whose copies are here, their machines and how old the last copy of each is, who has each one there and would not have it here, the plans, and what each run of a plan did | Administrator, only from the browser |  | `200` |
| `PUT /sites/{name}/key` | Give the recovery key of the copies of another server, so that its machines can start here | Administrator, only from the browser | [SiteKey](#sitekey) | `204` |
| `DELETE /sites/{name}/key` | Close the copies of site `name` | Administrator, only from the browser |  | `204` |
| `POST /sites/{name}/machines/{identity}/give-back` | Let the other site start the machine again. Refused while it is a machine here | Administrator, only from the browser |  | `202`, a task |
| `PUT /plans/{name}` | Which machines of the other site go on here, in what order, with which networks, and how they are called here | Administrator, only from the browser | [NewPlan](#newplan) | `204` |
| `DELETE /plans/{name}` | Delete the plan `name` | Administrator, only from the browser |  | `204` |
| `POST /plans/{name}/run` | Rehearse the plan without network, move the machines without losing anything, or take them over if the other site is gone | Administrator, only from the browser | [PlanRun](#planrun) | `202`, a task |
| `POST /plans/{name}/cancel` | Cancel the plan `name` | Administrator, only from the browser |  | `204` |

## Images

| Route | | Needs | Sends | Answers |
|---|---|---|---|---|
| `GET /imports` | The images and backups of Proxmox VE that were uploaded to import, and those being converted | Administrator of all |  | `200` |
| `POST /imports/look` | What there is in a backup of Proxmox VE and how much its disks may take, from its beginning, before uploading the rest | Administrator of all | the file | `200` |
| `PUT /imports/{name}` | Upload the image `name` | Administrator of all | the file | `201` |
| `GET /imports/{name}/upload` | Whether an image with that name and size would be taken now, and if not, why | Administrator of all | `?` [Coming](#coming) | `204` |
| `POST /imports/{name}` | Import the image `name` | Administrator of all | [NewImport](#newimport) | `202`, a task |
| `POST /arm/linux` | Create a machine with Debian or Ubuntu for ARM on a node with an Intel or AMD processor. Its kernel is of the node's own kind and only its programs are translated, so it is several times faster than a machine that is ARM as a whole | Administrator of all | [NewLinux](#newlinux) | `202`, a task |
| `DELETE /imports/{name}` | Delete the image `name` | Administrator of all |  | `204` |
| `POST /imports/{name}/cancel` | Cancel the import of `name` | Administrator of all |  | `204` |
| `POST /origins` | Connect to Proxmox VE, ESXi or vCenter, only to read. Answers with its machines or, if its certificate is not trusted, with the fingerprint that a person has to accept | Administrator of all. Not from another node | [NewOrigin](#neworigin) | `200` |
| `GET /origins/{origin}` | Its machines, and those that are arriving. The connection is forgotten after half an hour without use | Administrator of all. Not from another node |  | `200` |
| `DELETE /origins/{origin}` | Disconnect | Administrator of all. Not from another node |  | `204` |
| `POST /origins/{origin}/room` | Whether there is room here for several of its machines, before any of them comes: what each drive needs, and what it has free | Administrator of all. Not from another node | [Asked](#asked) | `200` |
| `GET /origins/{origin}/machines/{machine}` | What a machine has there, what does not come, what will be different, and whether it can start here while its disks arrive | Administrator of all. Not from another node |  | `200` |
| `POST /origins/{origin}/machines/{machine}` | Bring it: its disks come from there, if it gives them, or from images that are already in this node, one for each. `networks` says where each of its cards goes and which ones keep their hardware address. With `start` it starts at once and its disks arrive while it runs ([more](BRING.md#starting-it-while-its-disks-arrive)) | Administrator of all. Not from another node | [NewBring](#newbring) | `202`, a task |
| `POST /origins/{origin}/machines/{machine}/cancel` | Stop bringing it | Administrator of all. Not from another node |  | `204` |
| `GET /isos` | The ISO images | Viewer, with what they see |  | `200` |
| `GET /systems` | What is recommended for each system that a machine may carry, and whether it was tried ([more](SYSTEMS.md)). With `later`, VirtIO is better in everything once its drivers are inside | Viewer, with what they see |  | `200` |
| `PUT /isos/{name}` | Upload the ISO `name` | Administrator of all | `?` [Published](#published), the file | `201` |
| `GET /isos/{name}/upload` | Whether a disc with that name and size would be taken now, and if not, why | Administrator of all | `?` [Coming](#coming) | `204` |
| `DELETE /isos/{name}` | Delete the ISO `name` | Administrator of all |  | `204` |
| `GET /downloads` | The images that the node downloads by itself: `state` is `queued`, `downloading`, `waiting` for another try, `checking`, `ready` or `stopped`, with its `problem` | Administrator of all |  | `200` |
| `POST /downloads` | Download an image from its address, checked against its `sum` (SHA-256 or SHA-512) or against the list at the address `sums`. Without any of them, `unchecked` has to be true | Administrator of all | [NewDownload](#newdownload) | `202`, a task |
| `POST /downloads/look` | What there is at an address, and the published sum if it is found beside it. If it is a place inside the network that nobody allowed, the answer has only `inside`, and `never` if it is this node itself | Administrator of all | [LookAt](#lookat) | `200` |
| `PUT /downloads/inside` | The places of the inner network, as `host:port`, from which images may be downloaded | Administrator, only from the browser | [Inside](#inside) | `204` |
| `DELETE /downloads/{name}` | Cancel a download, or forget it. A file that is whole stays | Administrator of all |  | `204` |
| `POST /downloads/{name}/resume` | Go on with a download that stopped | Administrator of all |  | `202`, a task |

## Storage and networks

| Route | | Needs | Sends | Answers |
|---|---|---|---|---|
| `GET /networks` | The virtual networks and what they are waiting for. Only their names for whoever sees some machines | Viewer, with what they see |  | `200` |
| `GET /networks/map` | What there is between the cards of this node and its machines, and what fails, each thing in its place: `pieces` (cards and groups of cards), `out` (those by which the node itself goes out), `networks`, and `ways`, how many machines are on each set of networks. It names no machine but those with a fault, and at most 50 faults; `more_faults` counts the rest. Whoever sees some machines gets only those and their networks ([more](NETWORK-MAP.md)) | Viewer, with what they see |  | `200` |
| `GET /networks/map/machines` | The machines and containers of the map, with their cards, up to 200 at a time: those with a fault first, and then by name | Viewer, with what they see | `?` [Ask](#ask) | `200` |
| `GET /networks/drawing` | How the last order of `POST /networks/drawing` goes, or null: each step with its `state` (`waits`, `doing`, `confirm`, `done` or `failed`), and `confirm`, the change of the networks that undoes itself unless it is confirmed with `POST /networks/confirm`. Only whoever gave the order, or sees the whole node, is told | Viewer, with what they see |  | `200` |
| `POST /networks/drawing` | Applies at once a change of the networks, of the networks between nodes and of the cards of machines and containers. All of it is checked before anything is touched, with the permission that each piece asks for by itself. It is done in order, and stops at the first step that fails | Viewer, with what they see | [Drawing](#drawing) | `202`, a task |
| `POST /networks/drawing/check` | What `POST /networks/drawing` would do, without doing it: its `steps` in order, what the networks do, what waits in each machine, and `problems`, all that keeps it from being done | Viewer, with what they see | [Drawing](#drawing) | `200` |
| `PUT /networks` | Change the networks | Administrator of all | [Edit](#edit) | `202`, a task |
| `POST /networks/preview` | What a change of the networks would do, without doing it | Administrator of all | [Edit](#edit) | `200` |
| `POST /networks/confirm` | Keep the network change | Administrator of all | [Confirm](#confirm) | `202`, a task |
| `POST /networks/revert` | Undo the network change | Administrator of all |  | `202`, a task |
| `POST /networks/groups/{id}/forget` | Leave machine or container `id` out of the groups where it was | Administrator of all |  | `204` |
| `POST /networks/explain` | Whether a machine may reach another one, and why | Viewer of all | [Question](#question) | `200` |
| `POST /networks/follow` | Why what a machine sends does not arrive, or what is sent to it: each step, up to the first one that stops it. A step that the node cannot tell is `unknown` | Viewer of all | [Question](#question) | `200` |
| `POST /networks/try` | Follows one real packet for up to 20 seconds, while somebody tries the connection: whether it leaves, which rule drops it, whether it arrives and what is answered | Administrator of all | [Question](#question) | `200` |
| `GET /networks/captures` | The captures of what goes by the card of a machine, which delete themselves after an hour | Administrator of all |  | `200` |
| `POST /networks/captures` | Captures what goes by the card of a machine on a network, up to 300 seconds and 100 MiB. Only the headers, unless `whole` is asked for: whole packets can hold passwords | Administrator of all | [NewCapture](#newcapture) | `200` |
| `GET /networks/captures/{capture}` | One that ended, as a pcap file | Administrator of all |  | `200`, a file |
| `DELETE /networks/captures/{capture}` | Deletes it, and ends it if it goes on | Administrator of all |  | `204` |
| `POST /networks/captures/{capture}/stop` | Ends it, and keeps what there is | Administrator of all |  | `204` |
| `GET /networks/talks` | Who talks to whom, and how much. It is counted from the first question until a minute after the last one | Viewer of all |  | `200` |
| `GET /networks/services` | Services that several machines give together: where each one is, and which machines answer | Viewer of all |  | `200` |
| `GET /networks/seen` | The networks of this node where who calls whom is kept for 35 days | Administrator of all |  | `200` |
| `GET /networks/seen/{network}` | What was seen on the network from this node, on which days, and what was not covered. Reading it is written in the audit log | Administrator of all |  | `200` |
| `PUT /networks/seen/{network}` | Turns keeping it on or off. Off, what there is stays until its days pass | Administrator of all | [Turn](#turn) | `200` |
| `DELETE /networks/seen/{network}` | Deletes what was seen on the network. It cannot be brought back | Administrator of all |  | `200` |
| `GET /networks/drafts/{rule}` | For a wide rule: what was seen of its machines and what was not covered, narrow rules proposed from it, its draft, and what the draft would have stopped | Administrator of all |  | `200` |
| `PUT /networks/drafts/{rule}` | Writes the draft. It changes nothing in what may pass, and it is refused if it would let in something that the wide rule does not | Administrator of all | [Drafted](#drafted) | `200` |
| `DELETE /networks/drafts/{rule}` | Throws the draft away | Administrator of all |  | `200` |
| `GET /networks/past` | The rules that there were until each change of the last 35 days, from the last one. To go back to them, change the networks as always | Administrator of all |  | `200` |
| `GET /networks/shared` | The networks that span several nodes, and how this one is connected to the others | Viewer of all |  | `200` |
| `POST /networks/shared` | Create the network between nodes `name` | Administrator of all | [NewShared](#newshared) | `202`, a task |
| `PUT /networks/shared/{id}` | Change the network between nodes `id` | Administrator of all | [SharedChange](#sharedchange) | `202`, a task |
| `DELETE /networks/shared/{id}` | Leave the network between nodes `id` | Administrator of all |  | `202`, a task |
| `POST /networks/shared/{id}/accept` | Accept the network between nodes `id` | Administrator of all |  | `202`, a task |
| `POST /networks/shared/{id}/resolve` | Choose a version of the network between nodes `id` | Administrator of all | [Choice](#choice) | `202`, a task |
| `GET /storage` | The storage locations, with their space. Only their names for whoever sees some machines | Viewer, with what they see |  | `200` |
| `POST /storage` | Add the storage location `name` | Administrator of all | [NewLocation](#newlocation) | `202`, a task |
| `GET /storage/pools` | The LVM and ZFS pools that the administrator of the node allows, for a new location | Administrator of all |  | `200` |
| `GET /storage/replicated` | The locations kept in several nodes: how each node and each disk is, in words, and what is left of a rebuild | Viewer of all |  | `200` |
| `POST /storage/replicated` | Join the replicated location `name` | Administrator of all | [NewReplicated](#newreplicated) | `202`, a task |
| `DELETE /storage/replicated/{name}` | Leave the replicated location `name` | Administrator of all |  | `202`, a task |
| `DELETE /storage/replicated/{name}/disks/{volume}` | Delete disk `volume` from the replicated location `name`, on every node | Administrator of all |  | `202`, a task |
| `POST /storage/replicated/{name}/disks/{volume}/go-on` | Uses again a disk that stopped because one node holds newer data that the others have forgotten. What only that node has is given up | Administrator of all |  | `202`, a task |
| `GET /storage/replicated/{name}/disks/{volume}/aside` | What was put aside of a disk: data that only one node still had, of blocks whose last confirmed version was lost. Each run of it with its place in the disk and its size in bytes, the node that had it, and since when; `seen` names all of it | Administrator of all |  | `200` |
| `GET /storage/replicated/{name}/disks/{volume}/aside/file` | All that was put aside of a disk, in a tar with a file for each run and a list that explains them | Administrator of all |  | `200` |
| `POST /storage/replicated/{name}/disks/{volume}/aside/discard` | Discards for good what was put aside of a disk. `seen` is the one that was read: if anything changed since then, nothing is discarded | Administrator of all | [SeenAside](#seenaside) | `202`, a task |
| `DELETE /storage/{name}` | Remove the storage location `name` | Administrator of all |  | `202`, a task |
| `PUT /storage/{name}/safe-writes` | What a person knows of a network drive: whether its server keeps in a power cut what it confirms (`yes`, `no`, `unknown`) | Administrator of all | [SafeWritesAnswer](#safewritesanswer) | `204` |
| `PUT /storage/{name}/write-safely` | Whether each write of the disks in an iSCSI or NVMe drive is kept by its server before it is confirmed. The disks that are there are written again with all their blocks; `safely.left` in `GET /storage` has those that are not, and why | Administrator of all | [WriteSafely](#writesafely) | `202`, a task |
| `GET /shares` | The network drives that the node keeps connected, without asking their servers. `user` is the number of the user that writes there | Administrator of all |  | `200` |
| `POST /shares` | Connect a network drive, NFS 4, SMB 3, iSCSI or NVMe over TCP, and make it a storage location with that name. For one that is there, it changes its user and password. The password is never answered | Administrator of all | [NewShare](#newshare) | `202`, a task |
| `POST /shares/examine` | What is in an iSCSI or NVMe drive, without changing it: `nothing`, `ours` (with the `node` that did not leave it well) or `other`. To erase it, its `seal` has to be given back. `cache` is whether the drive says that it confirms what is only in its memory | Administrator of all | [NewShare](#newshare) | `200` |
| `DELETE /shares/{name}` | Forget the location, if no machine has disks there, and disconnect its drive. What is in it stays. `force` leaves behind a server that is gone | Administrator of all | `?` [Leaving](#leaving) | `202`, a task |
| `DELETE /storage/{name}/unused/{volume}` | Delete volume `volume`, which no machine has, from location `name` | Administrator of all |  | `202`, a task |
| `GET /encryption` | How this node opens its encrypted disks: `state` is `never`, `closed`, `open` or `lost`, and `no_tpm` says why the TPM cannot be used, or null ([more](ENCRYPTION.md)) | Administrator of all |  | `200` |
| `POST /encryption` | Choose how this node opens its encrypted disks | Administrator, only from the browser | [NewEncryption](#newencryption) | `204` |
| `POST /encryption/open` | Open the encrypted disks of this node | Administrator, only from the browser | [OpenDisks](#opendisks) | `204` |
| `PUT /encryption/opening` | Change how this node opens its encrypted disks | Administrator, only from the browser | [Opens](#opens) | `204` |
| `POST /encryption/recovery` | See a new recovery key for the encrypted disks | Administrator, only from the browser |  | `200` |
| `PUT /encryption/recovery` | Change the recovery key of the encrypted disks | Administrator, only from the browser | [Recovery](#recovery) | `204` |
| `POST /encryption/recovery/try` | Try the recovery key of the encrypted disks | Administrator, only from the browser | [Recovery](#recovery) | `204` |
| `POST /encryption/learn` | Open the disks that another node encrypted in `location` | Administrator, only from the browser | [LearnKeys](#learnkeys) | `200` |

## The node

| Route | | Needs | Sends | Answers |
|---|---|---|---|---|
| `GET /node` | The node: system, load, memory and what it supports. `nfs` is who it is for NFS servers: its host name and, in `own`, another name if it has one. It is null if it has not used NFS | Viewer, with what they see |  | `200` |
| `GET /history` | Processor and memory of the node and of each machine in the last 10 minutes, in percent | Viewer, with what they see |  | `200` |
| `GET /metrics` | What is known now of the node and the machines, in the text format of Prometheus | Viewer, with what they see |  | `200`, text |
| `GET /node/metrics` | The use of the node over a time: average and highest of each point, null if it was not measured | Viewer of all | `?` [Range](#range) | `200` |
| `GET /openapi.json` | This API, described in OpenAPI 3.1 | Anyone |  | `200` |
| `GET /cluster` | The state of the cluster module. `failures_tolerated` is how many more nodes may fail now, with the ones that answer; before, it was counted as if all of them did, which is now `failures_tolerated_with_all`. `missing` has the names of those that vote and do not answer | Viewer of all |  | `200` |
| `PUT /cluster/nodes/{id}/maintenance` | Change the maintenance of node `id` | Administrator of all | [Maintenance](#maintenance) | `202`, a task |
| `GET /cluster/nodes/{id}/removal` | What removing node `id` for ever would do, without doing it: the ones that vote before and after, the ones that do not answer (`off`), its protected machines, those without a deadline, which wait for a person if it does not answer (`waiting`), the ones that could start only there (`only_there`), its networks between nodes, and in `refused` why it cannot be done now. `busy` is that it only has to be emptied first | Administrator of all |  | `200` |
| `DELETE /cluster/nodes/{id}` | Remove node `id` from the cluster for ever, for one that does not answer or has no protected machines. What was protected there starts elsewhere only after its lease has ended | Administrator of all. Not from another node | [RemoveNode](#removenode) | `204` |
| `POST /cluster/leave/plan` | What emptying this node and taking it out of the cluster would do, without doing it | Administrator of all |  | `200` |
| `POST /cluster/leave` | Empty this node, and then take it out of the cluster for ever. Until it is out, `DELETE /ha/maintenance/{node}` cancels it. What is not protected goes on running on it | Administrator of all. Not from another node | [LeaveCluster](#leavecluster) | `204` |
| `GET /cluster/vote` | Where the third vote of a cluster of two nodes could be: the storage locations of this node, and why each one cannot have it (`why_not`), or why nothing can be chosen now (`refused`). The one that there is, is the `third` of `GET /cluster` | Administrator of all |  | `200` |
| `PUT /cluster/vote` | Give the third vote to a storage location that both nodes have, `{ "drive": "its mark" }`, or to a witness, `{ "witness": { "code", "name" } }`. It is tried from both nodes first, and it takes the place of the one that there was | Administrator of all | [Vote](#vote) | `204` |
| `DELETE /cluster/vote` | Take the third vote away. With two nodes, the loss of either one stops the protected machines of both from then on | Administrator of all |  | `204` |
| `GET /ha` | Which machines are protected, whether they could start on another node now and why not, and the state of the nodes. A machine with `left_on` had no deadline when that node stopped answering, so it may still run there and it waits for a person | Viewer of all |  | `200` |
| `PUT /ha/machines/{id}` | Protect machine `id` with high availability | Administrator of all | [Protect](#protect) | `204` |
| `DELETE /ha/machines/{id}` | Remove the high availability of machine `id` | Administrator of all |  | `204` |
| `POST /ha/machines/{id}/places` | To which nodes a protected machine of this node could be moved now, and why not to the others. `people` is who would lose it on each one, or null. It changes nothing | Administrator of all |  | `200` |
| `POST /ha/machines/{id}/move` | Move a protected machine to another node, whichever node has it. It answers once it is written down: how it goes is the `wish` of the machine in `GET /ha`. The last one that failed stays in `failed_wish`, with its reason. While its `state` is `waiting` it goes on protected where it is, and `why` says what it waits for, for up to five minutes. It is not protected while it moves | Administrator of all | [MoveProtected](#moveprotected) | `204` |
| `DELETE /ha/machines/{id}/move` | Cancel the move of a protected machine that has not begun. One that has begun is cancelled in its node, as any other: `POST /vms/{id}/migrate/cancel` | Administrator of all |  | `204` |
| `POST /ha/machines/{id}/start-elsewhere` | Say that a machine that waits for a person, as its `left_on` tells, no longer runs on that node, so that another one starts it, which also takes the permission to start the machine. Refused while that node answers. If it is not true, two copies write on the same disk and damage it | Administrator of all | [StartElsewhere](#startelsewhere) | `204` |
| `POST /ha/plan` | What emptying this node for maintenance would do, without doing it. `stops` are the machines that it would shut down, and `undecided` what is not known yet: the maintenance does not begin until it is known, or until it is said of each one that it stays (`leave`) or is shut down (`stop`). `people` is who would lose some machine | Administrator of all |  | `200` |
| `POST /ha/maintenance` | Empty this node for maintenance | Administrator of all | [Maintain](#maintain) | `204` |
| `DELETE /ha/maintenance/{node}` | End the maintenance of node `node` | Administrator of all |  | `204` |
| `POST /ha/maintenance/{node}/restart` | Let machine `machine` be shut down to empty node `node` | Administrator of all | [Restart](#restart) | `204` |
| `GET /modules` | The modules, as the supervisor sees them | Viewer of all |  | `200` |
| `GET /drives` | The drives of the node and how they are, with the reason when it is not known | Viewer of all |  | `200` |
| `GET /drives/mirror` | The drives of the system: the halves of its mirror, how each one is, whether the node can start from it, what is being filled or compared, and the other drives of the node with why each one could not be put in it. `state` is `ok`, `none` (this node was not installed with a mirror) or `error` | Administrator of all |  | `200` |
| `POST /drives/mirror/put` | Put a drive in the mirror of the system: its first second one, or in place of one that failed. What it has is erased. `seal` is the one that it had when it was shown: if something of it changed since, it is refused. `words` is what `asks_for` says, if it has something: the last four characters of its serial number, or its size. `old` is the one that it takes the place of, if that one still works: it is used until the new one has everything. It asks for the second factor, if there is one | Administrator of all | [MirrorPut](#mirrorput) | `204` |
| `POST /drives/mirror/out` | Stop using a drive of the system, to take it out. It is refused if the other one does not have everything. It asks for the second factor, if there is one | Administrator of all | [MirrorOut](#mirrorout) | `204` |
| `POST /drives/mirror/check` | Compare the two drives of the system now, or leave it for another time | Administrator of all | [MirrorCheck](#mirrorcheck) | `204` |
| `POST /drives/mirror/even` | Make the two drives of the system the same again, where they are not. It asks for the second factor, if there is one | Administrator of all | [MirrorEven](#mirroreven) | `204` |
| `POST /drives/mirror/pace` | Fill or compare as fast as the drives can, or slowly enough for the machines not to notice | Administrator of all | [MirrorPace](#mirrorpace) | `204` |
| `POST /drives/mirror/blink` | Read a drive now and then for a while, so that its light says which one it is | Administrator of all | [MirrorBlink](#mirrorblink) | `204` |
| `GET /devices` | The USB devices and the cards of the node: what each one is, where it is, the machine that has it, and why it cannot be given if it cannot | Administrator of all |  | `200` |
| `GET /logs` | The messages of the modules, the services, the machines and what was done, from new to old. `next` goes in `before` for the older ones, and `missing` says what could not be read | Administrator of all | `?` [Search](#search) | `200` |
| `GET /logs/report` | A text with the state and the logs of the node to send to somebody, without passwords, names or addresses | Administrator of all |  | `200` |
| `GET /setup` | How the node is set up, how it should be, since when it differs, and the change that waits to be confirmed | Administrator of all |  | `200` |
| `PUT /setup/definition` | What a site chooses: its servers of time (`ntp`) and of names (`dns`), and whether equal memory is kept once (`ksm`, null not to look at it) | Administrator of all | [NodeDefinition](#nodedefinition) | `204` |
| `PUT /setup/kept/{point}` | Keep something as it is, with the reason. It counts only for the value `is`: if it changes, it is told again | Administrator of all | [KeepSo](#keepso) | `204` |
| `DELETE /setup/kept/{point}` | Tell again that it differs | Administrator of all |  | `204` |
| `POST /setup/show` | The exact change that would repair those points, or that would leave the time zone `zone` for `time.zone`. It touches nothing | Administrator of all | [SetupChoice](#setupchoice) | `200` |
| `POST /setup/make` | Make the change that was shown, by its `sum`. If it can cut the way to the node it undoes itself after `seconds` unless it is confirmed. It asks for the second factor, if there is one | Administrator of all | [MakeChange](#makechange) | `200` |
| `POST /setup/confirm` | Keep the change that waits | Administrator of all | [WaitingChange](#waitingchange) | `204` |
| `POST /setup/drop` | Undo the change that waits | Administrator of all | [WaitingChange](#waitingchange) | `204` |
| `POST /setup/back/show` | The change that would put a thing back as it was before Oxhive changed it | Administrator of all | [ShowBack](#showback) | `200` |
| `POST /setup/back` | Put it back, by the `sum` of what was shown. It asks for the second factor, if there is one | Administrator of all | [BackChange](#backchange) | `200` |
| `GET /setup/power` | What restarting or switching off the node would take with it: the machines that are on, what is half done and what its cluster would lose | Administrator of all |  | `200` |
| `POST /setup/power` | Restart the node, or switch it off. The machines shut down first. It asks for the second factor, if there is one, and it is refused with something half done unless `anyway` says that it does not matter | Administrator of all | [NodePowerChange](#nodepowerchange) | `204` |
| `GET /setup/parts` | What comes turned off, the networks of one's own and the containers: whether each one is on, what it lacks and what uses it | Administrator of all |  | `200` |
| `POST /setup/parts` | Turn one of them on, now and in each start of the node, or off. It asks for the second factor, if there is one. It is not turned off while a machine, a container or a network uses it, and then it says which | Administrator of all | [NodePartChange](#nodepartchange) | `200` |
| `GET /ups` | The UPS of the node: where it is asked for, what it says, and what the node does on battery. `watch` is null if there is none, and `now.state` is `mains`, `battery`, `unknown` or `waiting` | Administrator of all |  | `200` |
| `DELETE /ups` | Stop using the UPS | Administrator of all |  | `204` |
| `PUT /ups/watch` | Use a UPS that a server of NUT looks after. It is asked first, and nothing changes if it does not answer. It asks for the second factor, if there is one | Administrator of all | [NewUpsWatch](#newupswatch) | `204` |
| `GET /updates` | The installed version of Oxhive, the one that is ready and the last update, step by step | Administrator of all |  | `200` |
| `PUT /updates/package` | Upload a package (.deb) of Oxhive as the body. `size` is its bytes, and `signature` the text of its .minisig file | Administrator of all | `?` [Package](#package), the file | `200` |
| `DELETE /updates/package` | Discard the package that was uploaded | Administrator of all |  | `204` |
| `POST /updates/start` | Change to the version that was uploaded. It answers before it begins, and the server restarts meanwhile | Administrator of all | [StartUpdate](#startupdate) | `204` |
| `POST /updates/back` | Return to the version before | Administrator of all | [ReturnTo](#returnto) | `204` |
| `POST /updates/nodes` | Update several nodes to the version that was uploaded here, one after another and this one last. It stops at the first problem | Administrator of all. Not from another node | [NewRollout](#newrollout) | `204` |
| `DELETE /updates/nodes` | Stop after the node that is being updated | Administrator of all. Not from another node |  | `204` |
| `GET /https` | The HTTPS certificate of the node and, if an authority gives it, when it is asked for again and why it failed. Null without HTTPS | Administrator of all |  | `200` |
| `POST /https/renew` | Ask the authority now, if the certificate is due | Administrator of all |  | `202`, a task |
| `GET /balance` | The rules between machines and whether each one is met, how busy each node is, and which move is worth it, with its reasons | Viewer of all |  | `200` |
| `GET /processors` | The processors that machines can have here (`levels`), the one that all the nodes share (`shared`), what is lost with each one, and for each other node whether it counts and what it holds back | Viewer of all |  | `200` |
| `PUT /balance/rules` | Replace all the rules between machines. It moves and stops nothing. Refused if they cannot be met at once; what they look like is in [their design](BALANCE.md) | Administrator of all | [WriteRules](#writerules) | `204` |
| `POST /balance/rules/check` | What would happen with these rules: which ones are not met now, and what would stay off if a node failed. It changes nothing | Administrator of all | [DraftRules](#draftrules) | `200` |
| `PUT /balance/settings` | From how much work a move is advised | Administrator of all | [WorkLimit](#worklimit) | `204` |
| `PUT /balance/way` | Whether the moves that are advised are only said, or also made by themselves, at any time or at certain hours | Administrator of all | [BalanceWay](#balanceway) | `204` |
| `POST /balance/dismiss` | Put away an advised move for 30 days | Administrator of all | [MoveAdvice](#moveadvice) | `204` |
| `POST /balance/restore` | Bring back every advised move that was put away | Administrator of all |  | `204` |
| `GET /tasks` | The last tasks, from new to old. Of a machine or a container that you do not see there is nothing | Viewer, with what they see |  | `200` |
| `GET /tasks/{id}` | A task: `state` is `running`, `ok` or `error`, and then `message` says why. `about` is the name of what it is about, and `place` from where or to where it goes. While it goes on, `progress` has the bytes `done` of `total` (0 if it is not known), what it is `doing` and whether it is `waiting` or `stopping`, and `cancel` is the request that stops it, if you may send it. `made` is the machine that it made, while it exists | Viewer, with what they see |  | `200` |

## Alerts

| Route | | Needs | Sends | Answers |
|---|---|---|---|---|
| `GET /alerts` | The alerts under way, the silences and the destinations | Viewer of all |  | `200` |
| `POST /alerts/silences` | Silence the alert `target` | Operator of all | [Silence](#silence) | `202`, a task |
| `DELETE /alerts/silences/{id}` | End silence `id` | Operator of all |  | `202`, a task |
| `POST /alerts/{key}/accept` | Accept the alert `key` | Operator of all |  | `202`, a task |
| `POST /alerts/destinations` | Send the alerts to `destination.name` | Administrator, only from the browser | [NewAlertDestination](#newalertdestination) | `200` |
| `DELETE /alerts/destinations/{name}` | Stop sending the alerts to `name` | Administrator, only from the browser |  | `204` |
| `PUT /alerts/destinations/{name}/everyone` | Say whether everybody who makes rules may send messages to a destination, or only administrators | Administrator, only from the browser | [Shared](#shared) | `204` |
| `POST /alerts/destinations/{name}/test` | Send a test alert to `name` | Administrator of all |  | `202`, a task |

## Capacity and costs

| Route | | Needs | Sends | Answers |
|---|---|---|---|---|
| `GET /advice` | What will run out, what is wasted and what is not known yet, from the most important to the least | Viewer of all | `?` [Sight](#sight) | `200` |
| `GET /advice/costs` | What the node and each machine cost in a month, at the prices that were given | Viewer of all |  | `200` |
| `GET /advice/report` | A table for a spreadsheet, in CSV | Viewer of all | `?` [Sheet](#sheet) | `200` |
| `POST /advice/what-if` | Whether everything would fit if a node failed, was replaced or got more machines. It looks again first, and `old` says why if it could not. It changes nothing. The questions are in [the module](../crates/oxhive-advice/README.md) | Viewer of all | anything | `200` |
| `POST /advice/refresh` | Look again now at one machine or at everything | Operator of all | [Reread](#reread) | `202`, a task |
| `POST /advice/{key}/dismiss` | Put away the advice `key` | Operator of all | [PutAway](#putaway) | `202`, a task |
| `DELETE /advice/{key}/dismiss` | Bring back the advice `key` | Operator of all |  | `202`, a task |
| `PUT /advice/settings` | Change the prices and groups of the costs | Administrator of all | anything | `202`, a task |

## Other nodes

| Route | | Needs | Sends | Answers |
|---|---|---|---|---|
| `POST /moves/{id}/decide` | Settle the migration `id` by hand | Administrator of all | [Decision](#decision) | `202`, a task |
| `GET /nodes` | The paired nodes and the migrations | Viewer of all |  | `200` |
| `POST /nodes` | Pair this node with `name` | Administrator, only from the browser | [Peer](#peer) | `202`, a task |
| `PUT /nodes/listen` | Let paired nodes reach this one at port `port` | Administrator, only from the browser | [Opening](#opening) | `204` |
| `DELETE /nodes/listen` | Stop letting other nodes reach this one | Administrator, only from the browser |  | `204` |
| `DELETE /nodes/{fingerprint}` | Unpair node `name` | Administrator, only from the browser |  | `202`, a task |
| `PUT /nodes/{fingerprint}/manage` | Change what node `name` may do here | Administrator, only from the browser | [Grant](#grant) | `202`, a task |
| `GET /fleet` | What is known now of the paired nodes, without waiting for them | Viewer of all. Not from another node |  | `200` |
| `GET /at/{node}/{*path}` | Ask another node for the route `path`, as if it was asked there | Viewer of all. Not from another node |  | `200` |
| `POST /at/{node}/{*path}` | Ask another node for the route `path`, as if it was asked there | Viewer of all. Not from another node |  | `200` |
| `PUT /at/{node}/{*path}` | Ask another node for the route `path`, as if it was asked there | Viewer of all. Not from another node |  | `200` |
| `DELETE /at/{node}/{*path}` | Ask another node for the route `path`, as if it was asked there | Viewer of all. Not from another node |  | `200` |

## Audit

| Route | | Needs | Sends | Answers |
|---|---|---|---|---|
| `GET /audit` | The audit log, from new to old, by pages | Administrator of all | `?` [Filter](#filter) | `200` |
| `GET /audit/verify` | Whether a record of the audit log was changed or removed | Administrator of all |  | `200` |
| `GET /audit/export` | The audit log as a file, in JSON lines or CSV | Administrator of all | `?` [Filter](#filter) | `200`, a file |
| `GET /audit/away` | The log server that gets the audit log, since when it does not arrive and why, and how many records wait ([more](AUDIT.md#sent-to-another-computer)) | Administrator of all |  | `200` |
| `PUT /audit/away` | Send the audit log to a log server with syslog over TLS, from what is kept here on. It asks for the second factor, if there is one | Administrator, only from the browser | [NewAway](#newaway) | `204` |
| `DELETE /audit/away` | Send the audit log nowhere else. It asks for the second factor, if there is one | Administrator, only from the browser | [OnlyProof](#onlyproof) | `204` |

## Users and accounts

| Route | | Needs | Sends | Answers |
|---|---|---|---|---|
| `GET /me` | Who is asking, and what they may do | Anyone |  | `200` |
| `POST /logout` | Log out | Anyone |  | `204` |
| `PUT /account/password` | Change your own password | Only from the browser | [NewPassword](#newpassword) | `204` |
| `POST /account/totp` | Start setting up your second factor | Only from the browser | [Proof](#proof) | `200` |
| `PUT /account/totp` | Turn on your second factor | Only from the browser | [Proof](#proof) | `200` |
| `DELETE /account/totp` | Turn off your second factor | Only from the browser | [Proof](#proof) | `204` |
| `POST /account/second-factor` | Ask for a passkey, to use it in the place of a code. Null if none works at this address | Only from the browser |  | `200` |
| `PUT /account/second-factor` | Ask for your passkeys after your password | Only from the browser | [Proof](#proof) | `200` |
| `GET /account/passkeys` | Your passkeys, and whether they can be used at this address | Only from the browser |  | `200` |
| `POST /account/passkeys` | Start adding a passkey | Only from the browser | [Proof](#proof) | `200` |
| `PUT /account/passkeys` | Add the passkey `name` | Only from the browser | [NewPasskey](#newpasskey) | `204` |
| `DELETE /account/passkeys/{passkey}` | Remove the passkey `name` | Only from the browser | [Proof](#proof) | `204` |
| `GET /account/devices` | Your devices for remote access, and the machines that they reach. Without their private keys, which this server never has | Only from the browser |  | `200` |
| `POST /account/devices` | Add the device `name` for remote access | Only from the browser | [NewDevice](#newdevice) | `200` |
| `DELETE /account/devices/{device}` | Remove the device `name` from remote access | Only from the browser |  | `200` |
| `GET /account/tokens` | The API tokens of whoever asks, without their secrets | Only from the browser |  | `200` |
| `POST /account/tokens` | Create the API token `name` | Only from the browser | [NewToken](#newtoken) | `200` |
| `DELETE /account/tokens/{token}` | Revoke the API token `name` | Only from the browser |  | `204` |
| `GET /account/sign-ins` | The recent sign-ins of whoever asks | Only from the browser |  | `200` |
| `POST /account/company` | Start linking your user to the company account | Only from the browser | [Password](#password) | `200` |
| `DELETE /account/company` | Unlink your user from the company account | Only from the browser | [Password](#password) | `204` |
| `GET /users` | The users and their access | Administrator, only from the browser |  | `200` |
| `POST /users` | Create user `name` | Administrator, only from the browser | [NewUser](#newuser) | `204` |
| `PUT /users/{name}` | Change user `name` | Administrator, only from the browser | [UserChange](#userchange) | `204` |
| `DELETE /users/{name}` | Delete user `name` | Administrator, only from the browser |  | `204` |
| `DELETE /users/{name}/totp` | Turn off the second factor of `name` | Administrator, only from the browser |  | `204` |
| `DELETE /users/{name}/company` | Unlink user `name` from the company account | Administrator, only from the browser |  | `204` |
| `GET /vpn` | The devices of everybody, the settings of remote access, and what is open to it | Administrator, only from the browser |  | `200` |
| `PUT /vpn/settings` | Change the settings of remote access | Administrator, only from the browser | [RemoteAccess](#remoteaccess) | `200` |
| `DELETE /vpn/{user}/{device}` | Cut the device `name` of `user` | Administrator, only from the browser |  | `200` |
| `GET /sign-in` | What is asked of everybody to sign in: whether a second factor is required, after how long a session that nobody uses ends, and how long one lasts at most ([more](ACCESS.md#the-rules)) | Administrator, only from the browser |  | `200` |
| `PUT /sign-in` | Change what is asked of everybody to sign in. Requiring a second factor takes having one here, and any change asks for it | Administrator, only from the browser | [NewRules](#newrules) | `204` |
| `GET /access` | The roles, the groups, what is given to each person and the machines that each tag gives access to | Administrator, only from the browser |  | `200` |
| `PUT /access/roles/{name}` | Change the role `name` | Administrator, only from the browser | [NewRole](#newrole) | `204` |
| `DELETE /access/roles/{name}` | Delete the role `name` | Administrator, only from the browser |  | `204` |
| `PUT /access/groups/{name}` | Change the group `name` | Administrator, only from the browser | [NewGroup](#newgroup) | `204` |
| `DELETE /access/groups/{name}` | Delete the group `name` | Administrator, only from the browser |  | `204` |
| `PUT /access/people/{name}` | Change the roles given to `name` | Administrator, only from the browser | [NewGrants](#newgrants) | `204` |
| `POST /access/tags` | Let the tag `tag` give access to machines | Administrator, only from the browser | [Acceptance](#acceptance) | `204` |
| `POST /access/tags/forget` | Forget what the tag `tag` had and is no longer there | Administrator, only from the browser | [Missing](#missing) | `204` |
| `GET /projects` | The projects of whoever asks: the limits of each one and what its machines have together | Viewer, with what they see |  | `200` |
| `PUT /projects/{tag}` | Set the most that the machines with a tag have together, which makes it a project | Administrator, only from the browser | [NewLimits](#newlimits) | `204` |
| `DELETE /projects/{tag}` | Take away the limits of a project. Its machines stay, and nobody creates more there by that tag | Administrator, only from the browser |  | `204` |
| `POST /access/preview` | Who would gain and lose what with a change, without making it | Administrator, only from the browser | [Change](#change) | `200` |
| `POST /access/explain` | Why somebody can or cannot do each thing, and which roles would let them | Administrator, only from the browser | [Why](#why) | `200` |
| `GET /oidc` | The settings of the company account, without its secret | Administrator, only from the browser |  | `200` |
| `PUT /oidc` | Change the settings of the company account | Administrator, only from the browser | [Config](#config) | `204` |
| `DELETE /oidc` | Remove the settings of the company account | Administrator, only from the browser |  | `204` |
| `POST /oidc/check` | Try the settings of the company account | Administrator, only from the browser | [Config](#config) | `200` |
| `GET /directory` | The settings of the LDAP directory or Active Directory, without its secret | Administrator, only from the browser |  | `200` |
| `PUT /directory` | Change the settings of the directory | Administrator, only from the browser | [DirectorySettings](#directorysettings) | `204` |
| `DELETE /directory` | Remove the settings of the directory | Administrator, only from the browser |  | `204` |
| `POST /directory/check` | Try the settings of the directory | Administrator, only from the browser | [DirectoryTrial](#directorytrial) | `200` |

## What is sent

What is not required has a usual value, or is left as it is.

### Acceptance

| Field | Type | |
|---|---|---|
| `tag` | text | Required. |
| `machines` | list of number | Required. Machines and containers. They already have that tag, but somebody else put it. |
| `volumes` | list of text | Volumes of containers with that tag, by name. |

### Access

| Field | Type | |
|---|---|---|
| `role` | [Role](#role) | Required. |
| `vms` | list of number or null | Required. Null means every machine and the node itself. It has to be written out: forgetting it must not grant everything. |

### Act

- `start`
- `stop`
- `restart`

### ActionPause

| Field | Type | |
|---|---|---|
| `paused` | yes or no | Required. |

### ActionPreview

| Field | Type | |
|---|---|---|
| `action` | [NewAction](#newaction) | Required. |
| `rule` | text or null | The one that is being changed, which is not compared with itself. |

### ActionSkip

| Field | Type | |
|---|---|---|
| `at` | number or null | Required. The `at` of its next time, or null to do it after all. |

### Address

With `"mode": "dhcp"`

With `"mode": "static"`

| Field | Type | |
|---|---|---|
| `address` | text | Required. With its prefix length: `192.0.2.10/24`. |
| `gateway` | IP address or null |  |
| `dns` | list of IP address |  |

### AlertDestination

Who is told of the alerts.

With `"kind": "webhook"`: An address that receives each message, signed as in Standard Webhooks.

| Field | Type | |
|---|---|---|
| `name` | text | Required. Up to 32 lowercase letters, digits or `-`. |
| `url` | text | Required. With `https://`. Afterwards only its host is shown. |
| `secret` | text | Required. From 16 to 200 characters. It is never shown again. |
| `inside` | yes or no | Accepts an address of this node or of a private network, which is refused without it. |

With `"kind": "email"`: Mail through a server, always encrypted.

| Field | Type | |
|---|---|---|
| `name` | text | Required. Up to 32 lowercase letters, digits or `-`. |
| `server` | text | Required. |
| `port` | number or null | 465 or 587 if it is not given, as `tls` says. |
| `tls` | text | Required. `implicit`, encrypted from the start, or `starttls`. |
| `from` | text | Required. |
| `to` | list of text | Required. |
| `user` | text or null |  |
| `password` | text or null | Of that server. It is never shown again. |
| `inside` | yes or no | Accepts an address of this node or of a private network, which is refused without it. |

With `"kind": "chat"`: A chat service, or one that tells phones. Each message is written as that service wants.

| Field | Type | |
|---|---|---|
| `name` | text | Required. Up to 32 lowercase letters, digits or `-`. |
| `service` | text | Required. `slack` (also for Mattermost and Rocket.Chat), `discord`, `teams`, `telegram`, `ntfy` or `gotify`. |
| `url` | text or null | The one that the service gives. That of `ntfy` ends with the topic, and that of `gotify` is the one of its server. None for `telegram`. |
| `token` | text or null | Of the bot of `telegram`, of the application of `gotify`, or to write in a topic of `ntfy`. It is never shown again. |
| `to` | text or null | Only for `telegram`: the number of the chat, or the `@name` of a channel. |
| `inside` | yes or no | Accepts an address of this node or of a private network, which is refused without it. |

### Alone

| Field | Type | |
|---|---|---|
| `unique_name` | yes or no | Refuse it if there is already a machine with that name, or one is being created. |

### Approval

| Field | Type | |
|---|---|---|
| `until` | date, like `2030-01-31` or null | An earlier last day than the one that was asked for. |

### Arch

The processor that a machine has, which may not be the one of its node.

- `x86_64`
- `aarch64`
- `arm`: Of 32 bits.

### ArmSystem

- `debian-13`
- `ubuntu-24.04`

### Ask

| Field | Type | |
|---|---|---|
| `on` | text or null | Only those with a card on one of these, with commas: `nat`, `net:NAME`, `bridge:NAME`, or `none` for those without cards. |
| `q` | text or null | Part of its name, or its whole number, tag or address. |
| `tag` | text or null | Only those with this tag. |
| `id` | number or null | Only this one. |
| `faults` | yes or no or null | `true`: only those with a fault. |
| `from` | number or null | How many are left out at the beginning. |
| `limit` | number or null | 200 at most. |

### Asked

| Field | Type | |
|---|---|---|
| `machines` | list of [AskedOne](#askedone) | Required. |

### AskedOne

| Field | Type | |
|---|---|---|
| `machine` | text | Required. |
| `images` | list of text | Images already in this node, if its disks come from them. |
| `locations` | list of text or null |  |
| `start` | yes or no | If it starts while its disks arrive. |

### Assertion

What the browser gives when a passkey is used. Everything in base64url.

| Field | Type | |
|---|---|---|
| `id` | text | Required. |
| `client_data` | text | Required. |
| `authenticator_data` | text | Required. |
| `signature` | text | Required. |
| `user_handle` | text or null | What the device calls the user, if it says it. |

### Attach

| Field | Type | |
|---|---|---|
| `to` | number or null | Another machine of this node. Without it, the one it was in. |

### Autostart

Start together with the node.

| Field | Type | |
|---|---|---|
| `order` | number | Lowest first. Those with the same one start together, except after one with a wait; then by id. |
| `delay_secs` | number | Wait before starting the next one. |

### BackChange

| Field | Type | |
|---|---|---|
| `thing` | text | Required. |
| `sum` | text | Required. |
| `seconds` | number or null | Until it is undone if nobody confirms it. Only counts for what can cut the way to the node. |
| `accept` | text or null | Of `way` in a cluster: the `cluster.accept` that was shown, if there was one. |
| `proof` | [Proof](#proof) |  |

### BackupHours

As somebody asks for them. Without `from`, at any hour.

| Field | Type | |
|---|---|---|
| `from` | hour, like `08:00` or null | By the clock of the node, as `22:00`; null for any hour. |
| `until` | hour, like `08:00` or null | None begins from this hour on; null for no end. |
| `missed` | [Missed](#missed) | What is done with the ones that this node missed because it was off. |

### BalanceWay

| Field | Type | |
|---|---|---|
| `itself` | yes or no | Required. What is advised is also done. Otherwise, it is only said. |
| `from` | number or null | Only between these minutes of the day, in UTC. At any time without them. |
| `to` | number or null |  |
| `protected` | yes or no | Also the machines that high availability protects, which are without protection while they move. |
| `pause` | number or null | A machine that its last move stopped for longer than these milliseconds is only moved for a rule that must be met. 1000 by default. |

### Between

A network between nodes.

With `"do": "create"`

| Field | Type | |
|---|---|---|
| `network` | [NewShared](#newshared) | Required. |

With `"do": "change"`

| Field | Type | |
|---|---|---|
| `id` | text | Required. |
| `revision` | text | Required. |
| `change` | [SharedEdit](#sharededit) | Required. |

With `"do": "accept"`: One that another node has just made may still be on its way, and it is waited for. `name` says what will come with it. Before the other node has made it there is no `id` yet, and it can only be looked at.

| Field | Type | |
|---|---|---|
| `id` | text |  |
| `name` | text | Required. |

With `"do": "leave"`: This node leaves it, once nothing here is on it.

| Field | Type | |
|---|---|---|
| `id` | text | Required. |

### Boot

- `disk`: Disk first; if it is empty, the firmware moves on to the CD.
- `cdrom`
- `device`: The drives of the node that it was given, then the disks and the CD. It is only accepted if it has one.

### BoxAutostart

| Field | Type | |
|---|---|---|
| `order` | number |  |
| `delay_secs` | number |  |

### BoxName

| Field | Type | |
|---|---|---|
| `name` | text | Required. |

### BoxNetwork

With `"mode": "nat"`

| Field | Type | |
|---|---|---|
| `ports` | list of [Port](#port) |  |

With `"mode": "named"`: Of `oxhive-net`, which filters it like that of a machine.

| Field | Type | |
|---|---|---|
| `network` | text | Required. |
| `address` | IPv4 address or null | Needed unless the network gives them. |
| `mac` | text or null | Set here, never by whoever asks. |

### BoxSettings

| Field | Type | |
|---|---|---|
| `name` | text | Required. |
| `cpu` | number | Required. Hundredths of a processor. |
| `memory_mib` | number | Required. |
| `disk_gib` | number | Required. |
| `tasks` | number | Processes and threads. |
| `command` | list of text | Instead of what the image says. |
| `env` | list of [Env](#env) |  |
| `mounts` | list of [Mount](#mount) |  |
| `networks` | list of [BoxNetwork](#boxnetwork) |  |
| `autostart` | [BoxAutostart](#boxautostart) or null |  |
| `restart` | yes or no | Starts it again if it ends by itself. |
| `protocols` | [Protocols](#protocols) or null | What its programs may use of the network. One made before this was chosen has none, which is as `any`. |
| `connection_limit` | number or null | The most connections that each of its cards may have open at once. Without it, the usual of the node. |

### Bundle

| Field | Type | |
|---|---|---|
| `node` | number or null |  |
| `only` | text or null | Entries of the folder, separated by commas; without them, all. |
| `name` | text or null |  |

### Bus

- `virtio`
- `sata`
- `pvscsi`: Only for a machine that comes from another platform with it: its system has the driver from the first moment. It is a controller more that a guest can attack, so a new machine does not get it.

### Button

- `left`
- `middle`
- `right`
- `wheel-up`
- `wheel-down`

### Card

A network card.

| Field | Type | |
|---|---|---|
| `slot` | number or null | Its address comes from here and not from its position, so that it does not change when another card is removed. A new card has none until it is saved. If as many cards are saved as there were, those that come without it keep that of the card in their position. |
| `mac` | [CardMac](#cardmac) or null | Address of its own, when it cannot come from the number of the machine. Never taken from a request. |
| `hardware_address` | text or null | The hardware address (MAC) that it is asked to have, as `00:50:56:12:34:56`. Empty, the one that Oxhive gives it. Without it, as it was. It takes an administrator of the whole node, and is only changed with the machine off. What it has is in `mac`, or comes from the number of the machine: this is never in an answer. |
| `model` | [CardModel](#cardmodel) or null | Without it, VirtIO in a new card, and in one that there was, the one that it is. A version that does not know it refuses the machine, instead of giving its system another card. |
| | | The fields of [Network](#network) |

### CardMac

| Field | Type | |
|---|---|---|
| `of` | number | Required. Number that the addresses of the machine come from: a copy, which has another one, does not inherit it. |
| `address` | text | Required. |

### CardModel

What the system inside sees. The rules, the limits and the counts of its network are the same with all of them. All but VirtIO are only connected and taken out with the machine off, and are not in machines for ARM. Which one for what, and how safe each is, in docs/NETWORKS.md.

- `virtio`: The fast one. Its system needs the driver, which Linux and the BSDs have.
- `e1000e`: Intel 82574L, of 2008. Windows has its driver since 8.
- `e1000`: Intel PRO/1000 MT, the 82540EM of 2002.
- `rtl8139`: Realtek, of 100 Mbit per second. Windows has its driver since 2000.
- `vmxnet3`: The own one of VMware. For a machine that comes from there with its driver.

### Change

A change of who may do what. Exactly one of `role`, `group`, `person` and `project`.

| Field | Type | |
|---|---|---|
| `role` | [RoleChange](#rolechange) or null |  |
| `group` | [GroupChange](#groupchange) or null |  |
| `person` | [PersonChange](#personchange) or null |  |
| `project` | [ProjectChange](#projectchange) or null |  |

### ChangedAction

| Field | Type | |
|---|---|---|
| `seen` | [NewAction](#newaction) or null | The rule that you were shown before changing it, in the same words. What others changed since is kept, and is said in `theirs`. What both changed is not saved, nor anything else: it answers 409, like the settings of a machine. |
| | | The fields of [NewAction](#newaction) |

### ChangedContainer

| Field | Type | |
|---|---|---|
| `seen` | [BoxSettings](#boxsettings) or null | The settings that you were shown before changing them. It is the same as with those of a machine: what others changed since is kept, and what both changed answers 409. That somebody changed the value of a secret is not seen. |
| | | The fields of [BoxSettings](#boxsettings) |

### Choice

| Field | Type | |
|---|---|---|
| `revision` | text | Required. |
| `node` | text | Required. Fingerprint of the one that has the other version. |
| `ours` | yes or no | Required. Whether the version of this node stays. |

### Chosen

One of the two.

| Field | Type | |
|---|---|---|
| `machines` | list of number or null | Numbers of the machines. |
| `tag` | text or null | Those that have the tag, or are of the project, when the time comes. |
| `all` | yes or no | Any that whoever asks may see. Only for events, and the only one for those that are not of a machine. |

### Coming

| Field | Type | |
|---|---|---|
| `size` | number | Required. In bytes. |

### Config

| Field | Type | |
|---|---|---|
| `enabled` | yes or no | Required. |
| `name` | text | Required. On the button to sign in. |
| `issuer` | text | Required. |
| `client_id` | text | Required. |
| `client_secret` | text or null | Empty for a client without one. From the browser, null keeps the one there was. |
| `address` | text | Required. How browsers reach this server. |
| `scopes` | text | Besides `openid`. |
| `claim` | text | Required. Where the groups are. |
| `rules` | list of [Rule](#rule) | Required. The first one that matches counts; without any, there is no access. |
| `session_hours` | number | Required. |
| `ca` | text | Certificates of the authority of the company, in PEM. |

### Confirm

| Field | Type | |
|---|---|---|
| `id` | text | Required. |

### Decision

| Field | Type | |
|---|---|---|
| `here` | yes or no | Required. The machine stays on this node; otherwise, its copy here is deleted. |

### Deed

- `start`
- `stop`
- `restart`
- `snapshot`
- `tell`: A message to one of the destinations of the alerts.

### Destination

Where to copy the backups, as somebody writes it.

| Field | Type | |
|---|---|---|
| `url` | text | Required. With `https://`, or `http://` in a network that nobody else can touch. |
| `bucket` | text | Required. |
| `folder` | text | Inside the bucket, so that several servers can share it. |
| `region` | text or null |  |
| `key` | text or null | Without it, the ones that it has now, while the address and the bucket are the same. |
| `secret` | text or null |  |
| `limit` | number or null | KiB each second of the copies that go there; null for all that there is. |
| `limit_back` | number or null | KiB each second of what is read from there, as when a machine is restored; null for all that there is, whatever `limit` says. |
| `ca` | text or null | Certificate of that server, in PEM, if no known authority signed it. |
| `opens` | text or null | Passphrase or recovery key of the repository that is already there. |
| `keep` | [Keep](#keep) or null | How many copies stay of what is deleted here; null keeps all of them. |
| `lock_days` | number or null | For how many days nobody can delete each copy, not even with this key. Only in a storage with Object Lock: another Oxhive server decides that by itself. Null for none. |
| `go_back` | number or null | First, all that was deleted or written over there from this moment on is put back as it was. Unix milliseconds, as in the `points` of `GET /backups/copy`. |

### Detach

| Field | Type | |
|---|---|---|
| `sure` | yes or no | Even if the system of the machine uses it, or if that is not known. |

### DeviceChange

| Field | Type | |
|---|---|---|
| `optional` | yes or no | Required. Start the machine also when it is not there. |

### DirectoryKind

- `active`: Active Directory, or Samba in its place.
- `other`: Any other LDAP server.

### DirectorySettings

| Field | Type | |
|---|---|---|
| `enabled` | yes or no | Required. |
| `name` | text | Required. On the page to sign in. |
| `kind` | [DirectoryKind](#directorykind) | Required. |
| `servers` | list of text | Required. `ldaps://`, or `ldap://` to begin the encryption with StartTLS. The next one is only used if one does not answer. |
| `account` | text | Required. The account that looks for people, by its distinguished name. |
| `secret` | text or null | From the browser, null keeps the one there was. |
| `base` | text | Required. Where people are. |
| `groups_base` | text | Where the groups are, if it is another place. |
| `login` | text | Required. The attribute with the name that people type. |
| `id` | text | The attribute that never changes nor is given to somebody else. Not asked for with Active Directory. |
| `filter` | text | Besides, whoever does not match this LDAP filter does not exist. |
| `rules` | list of [Rule](#rule) | Required. By the distinguished name of the group. The first one that matches counts; without any, there is no access. |
| `session_hours` | number | Required. |
| `ca` | text | Certificates of the authority of the company, in PEM. |

### DirectoryTrial

What to try, before saving it.

| Field | Type | |
|---|---|---|
| `settings` | [DirectorySettings](#directorysettings) | Required. |
| `person` | text | Somebody to look for, without their password. |

### Disc

| Field | Type | |
|---|---|---|
| `iso` | text or null | Required. Null to leave the drive empty. |
| `force` | yes or no | Take out the one there is even if the system of the machine is using it. |

### DiskBus

| Field | Type | |
|---|---|---|
| `bus` | [Bus](#bus) | Required. Its system has to have the driver already, or it does not start until this is changed back. |

### Disks

- `stay`: Without copying them, or it does not move.
- `copy`

### DraftRules

| Field | Type | |
|---|---|---|
| `rules` | anything | Required. All of them, as they would be. |

### Drafted

| Field | Type | |
|---|---|---|
| `rules` | list of anything | Required. |

### Drawing

| Field | Type | |
|---|---|---|
| `networks` | [Drawn](#drawn) or null | Those of this node, as in `PUT /networks`. Without it they stay as they are. One that goes away may still have cards: those of `guests`, that leave it first. |
| `between` | list of [Between](#between) |  |
| `guests` | list of [Guest](#guest) | Machines and containers whose cards change. |
| `accept_risk` | yes or no | Goes on although the node could be left out of reach. |

### Drawn

| Field | Type | |
|---|---|---|
| `revision` | text | Required. The one given by `GET /networks`. |
| `intent` | anything | Required. |

### Edit

| Field | Type | |
|---|---|---|
| `revision` | text | Required. The one given by `GET /networks`. |
| `intent` | anything | Required. |
| `accept_risk` | yes or no |  |

### Env

| Field | Type | |
|---|---|---|
| `name` | text | Required. |
| `value` | text or null | A secret is never given back: without a value, the one it had stays. |
| `secret` | yes or no |  |

### Exit

What the machines of a group may begin. Those that no such rule names begin whatever they want.

| Field | Type | |
|---|---|---|
| `name` | text | Required. |
| `from` | text | Required. |
| `to` | [Goal](#goal) | Required. |
| `services` | list of text |  |

### FileFormat

- `ova`: The machine, for VMware, VirtualBox and others.
- `qcow2`
- `raw`

### Filter

| Field | Type | |
|---|---|---|
| `user` | text or null |  |
| `action` | text or null | Its id, or the start of several, like `vm.`. |
| `vm` | text or null | Number or name. |
| `result` | text or null |  |
| `since` | number or null | Unix seconds, both included. |
| `until` | number or null |  |
| `q` | text or null |  |
| `before` | number or null | From the `next` of the previous page. |
| `limit` | number or null |  |
| `format` | text or null |  |

### Firmware

- `bios`
- `uefi`

### Folder

| Field | Type | |
|---|---|---|
| `node` | number or null | The one of an entry of another folder. |
| `find` | text or null |  |

### Forward

| Field | Type | |
|---|---|---|
| `host` | number | Required. |
| `guest` | number | Required. |

### Given

A role over something.

| Field | Type | |
|---|---|---|
| `role` | text | Required. `viewer`, `operator`, `administrator`, `user` (of networks and storage locations) or one of one's own. |
| `on` | [Over](#over) | Required. |

### GivenDevice

| Field | Type | |
|---|---|---|
| `device` | text | Required. The `serial` of `GET /devices`, to know it in any port, or the `port`, to know it by where it is. |
| `optional` | yes or no | Start the machine also when it is not there. Otherwise the start says that it is missing. |

### Goal

- `group(_string)`
- `cidr(_string)`
- `cidr6(_string)`
- `anywhere`
- `nowhere`

### Grant

| Field | Type | |
|---|---|---|
| `role` | [Role](#role) or null | Required. Null for nothing. It has to be written out. |

### Group

| Field | Type | |
|---|---|---|
| `name` | text | Required. |
| `macs` | list of text | Required. Machines have a number on each node, but always the same card. |

### GroupChange

| Field | Type | |
|---|---|---|
| `name` | text | Required. |
| `to` | [GroupOfPeople](#groupofpeople) or null | Required. Null to delete it. |

### GroupOfPeople

People who are given the same.

| Field | Type | |
|---|---|---|
| `members` | list of text | Required. |
| `grants` | list of [Given](#given) | Required. |

### Guest

| Field | Type | |
|---|---|---|
| `id` | number | Required. |
| `had` | list of anything | Required. All its cards as they were shown, those that wait for its next start if some do. If they are others by now, nothing is done. |
| `networks` | list of anything | Required. All its cards as they have to be. |

### Happening

Something that happens in this node.

- `started`
- `shut_down`
- `restarted`
- `created`
- `deleted`
- `copied`
- `moved`
- `restored`
- `imported`
- `exported`
- `backup`
- `snapshot`
- `vm_stopped`
- `vm_memory`
- `backup_missing`
- `attack`
- `disk_space`
- `module`
- `audit`
- `drive_failing`
- `drive_worn`
- `node_memory`
- `no_data`
- `sign_in_failed`
- `access_changed`
- `network_changed`

### HoursPreview

Nothing is changed by asking.

| Field | Type | |
|---|---|---|
| `every_hours` | number | Required. Hours between automatic backups. |
| `hours` | [BackupHours](#backuphours) | Required. |

### How

- `ok`: A task that ended well.
- `failed`
- `begins`: An alert.
- `ends`
- `happens`: Something of the audit log.

### Importance

What a machine is for.

- `critical`: Goes before the others, and is the last to be stopped if the node runs out of memory.
- `normal`
- `background`: Takes what the others leave, and is the first to be stopped if the node runs out of memory.

### Input

With `"type": "key"`: `code` is the name that QEMU gives to the key: `a`, `1`, `ret`, `spc`, `esc`, `shift`, `ctrl`, `f10`.

| Field | Type | |
|---|---|---|
| `code` | text | Required. |
| `down` | yes or no | Required. |

With `"type": "move"`: Absolute coordinates, 0..=32767.

| Field | Type | |
|---|---|---|
| `x` | number | Required. |
| `y` | number | Required. |

With `"type": "button"`

| Field | Type | |
|---|---|---|
| `button` | [Button](#button) | Required. |
| `down` | yes or no | Required. |

### Inside

| Field | Type | |
|---|---|---|
| `places` | list of text | Required. `host:port` each one, as in the address. |

### Keep

How many good backups stay: the newest ones, and the newest of each of the last days, weeks, months and years that have one. A backup stays if any of them wants it.

| Field | Type | |
|---|---|---|
| `last` | number | Required. |
| `daily` | number | Required. |
| `weekly` | number | Required. |
| `monthly` | number | Required. |
| `yearly` | number | Required. |

### KeepLonger

| Field | Type | |
|---|---|---|
| `vm` | number | Required. Number of the machine. |
| `until` | date, like `2030-01-31` | Required. Its new last day. |
| `why` | text | Required. Why it is still needed. |

### KeepSo

| Field | Type | |
|---|---|---|
| `is` | text | Required. How it was when it was decided. |
| `reason` | text | Required. |

### Kind

- `proxmox`
- `vsphere`

### LearnKeys

The recovery key of the node that encrypted what is in that location.

| Field | Type | |
|---|---|---|
| `location` | text | Required. |
| `recovery` | text | Required. |

### LeaveCluster

| Field | Type | |
|---|---|---|
| `plan` | text | Required. The `id` of the plan that was shown. |
| `accept_risk` | yes or no | Needed if the plan has risks. |
| `accept_stops` | yes or no | Needed if the plan shuts machines down, which are those in its `stops`. |
| `accept_power_cut` | list of number | The numbers of those whose power is cut if they have not shut down after 90 s. The others go on running then, and the node does not leave. |
| `stop` | list of number | The numbers of those in `undecided` that are shut down and started on another node, although it is not known whether they could be moved running. |
| `proof` | [Proof](#proof) | Not asked of whoever signs in with a company account: they must have signed in within the last 15 minutes. |

### Leaving

| Field | Type | |
|---|---|---|
| `force` | yes or no | Although its server does not answer: what had not reached it is lost. |

### LogFrom

| Field | Type | |
|---|---|---|
| `after` | number or null | The `next` of the last answer; without it, the last part. |

### LongerPause

| Field | Type | |
|---|---|---|
| `pause_ms` | number | Required. The machine may be stopped if it is expected to be for less than these ms, up to 10000. |

### LookAt

| Field | Type | |
|---|---|---|
| `url` | text | Required. |

### Looked

| Field | Type | |
|---|---|---|
| `revision` | text or null | The `revision` that the machine had when you looked at it: if it is another one by the time the change is made, nothing is done. |
| `machine` | text or null | The `identity` of the machine that you mean. |

### Maintain

| Field | Type | |
|---|---|---|
| `plan` | text | Required. The `id` of the plan that was shown. |
| `accept_risk` | yes or no | Needed if the plan has risks. |
| `accept_stops` | yes or no | Needed if the plan shuts machines down, which are those in its `stops`. This, `stop` and `accept_power_cut` also take the permission to start and stop machines. |
| `accept_power_cut` | list of number | The numbers of those whose power is cut if they have not shut down after 90 s. The others go on running then, and the maintenance waits and says which one it is. |
| `leave` | list of number | The numbers of those in `undecided` or `stops` that go on running here. The node is not ready to be switched off meanwhile. |
| `stop` | list of number | The numbers of those in `undecided` that are shut down and started on another node, although it is not known whether they could be moved running. |

### Maintenance

| Field | Type | |
|---|---|---|
| `active` | yes or no | Required. |

### MakeChange

| Field | Type | |
|---|---|---|
| `thing` | text | Required. |
| `points` | list of text | Required. |
| `cards` | [WayCards](#waycards) or null |  |
| `zone` | text or null | The same that was shown. |
| `sum` | text | Required. Of what was shown: another change is refused. |
| `seconds` | number or null | The time to confirm it. 180 without it. |
| `accept` | text or null | Of `way` in a cluster: the `cluster.accept` that was shown, if there was one. |
| `proof` | [Proof](#proof) | The code or the passkey of whoever has a second factor. |

### MirrorBlink

| Field | Type | |
|---|---|---|
| `id` | text | Required. |

### MirrorCheck

| Field | Type | |
|---|---|---|
| `on` | yes or no | Required. Without it, the one that is going on waits for another time. |

### MirrorEven

| Field | Type | |
|---|---|---|
| `proof` | [Proof](#proof) | The code or the passkey of whoever has a second factor. |

### MirrorOut

| Field | Type | |
|---|---|---|
| `id` | text | Required. |
| `proof` | [Proof](#proof) | The code or the passkey of whoever has a second factor. |

### MirrorPace

| Field | Type | |
|---|---|---|
| `fast` | yes or no | Required. As fast as the drives can. Without it, slowly enough for the machines not to notice. |

### MirrorPut

A drive for the mirror, as it was shown.

| Field | Type | |
|---|---|---|
| `id` | text | Required. |
| `seal` | text | Required. The one that the drive had when it was shown. |
| `words` | text | What was asked for to accept that what it has is erased. |
| `old` | text or null | The one that it takes the place of, if that one is still in use. |
| `proof` | [Proof](#proof) | The code or the passkey of whoever has a second factor. |

### Missed

- `now`: As soon as the node is back, whatever hour it is.
- `wait`: In the next turn.

### Missing

| Field | Type | |
|---|---|---|
| `tag` | text | Required. |

### Mount

| Field | Type | |
|---|---|---|
| `volume` | text | Required. |
| `path` | text | Required. |
| `read_only` | yes or no |  |

### Move

| Field | Type | |
|---|---|---|
| `location` | text or null | Required. Null for the data folder. It must be said: by mistake a disk would move there. |
| `risk` | yes or no | Copies it while the machine runs although it is not known whether its QEMU can lose a write then. |

### MoveAdvice

| Field | Type | |
|---|---|---|
| `proposal` | text | Required. The `key` of a proposal. |

### MoveProtected

| Field | Type | |
|---|---|---|
| `to` | number | Required. The number of a node of the cluster. |
| `restart` | yes or no | If it cannot move while it runs, shut it down and start it there. It also takes the permission to start and stop the machine. |
| `accept_power_cut` | yes or no | With `restart`: if it has not shut down after 90 s, cut its power. Without it, it goes on running where it is. |

### NameHere

How a machine is called here.

| Field | Type | |
|---|---|---|
| `name` | text or null | Null for the one that it has there or, if somebody has it here, another one. |
| `number` | number or null | Null for the one that it has there or, if somebody has it here, the first free one. |

### Network

With `"mode": "user"`: User-space NAT; ports are published only on 127.0.0.1.

| Field | Type | |
|---|---|---|
| `forwards` | list of [Forward](#forward) |  |

With `"mode": "bridge"`: Existing host bridge (Linux only).

| Field | Type | |
|---|---|---|
| `bridge` | text | Required. |

With `"mode": "named"`: Network of `oxhive-net`, which filters what the card may send and receive.

| Field | Type | |
|---|---|---|
| `network` | text | Required. |
| `addresses` | list of IPv4 address | The only ones it may use. Without any, those of the network that nobody has fixed. |
| `any_address` | yes or no | Turns off the protection against false addresses: for routers and nested machines. |
| `dhcp_server` | yes or no | Turns off the protection against unexpected DHCP servers. |

### NetworkRule

| Field | Type | |
|---|---|---|
| `name` | text | Required. |
| `from` | [Source](#source) | Required. |
| `to` | text | Required. |
| `services` | list of text | Required. |

### NewAction

| Field | Type | |
|---|---|---|
| `name` | text | Required. |
| `on` | [Chosen](#chosen) | Required. |
| `when` | [When](#when) | Required. |
| `zone` | text | Required. Name of the time zone, like `Europe/Madrid`. |
| `cut_minutes` | number or null | Minutes after which the power is cut to a machine that does not shut down; null for never. |
| `then` | [NewThen](#newthen) or null | Only with `when.kind` `event`, which needs it. |

### NewAlertDestination

| Field | Type | |
|---|---|---|
| `destination` | [AlertDestination](#alertdestination) | Required. |
| `proof` | [Proof](#proof) | Required. The password and the second factor of whoever asks, who must have one. |

### NewAndroid

What only an Android asks, when it is made.

| Field | Type | |
|---|---|---|
| `shape` | [Shape](#shape) | Its screen does not follow the window: it is drawn by the processor, and a larger one is slower. |
| `language` | text or null | As browsers say it, `es-ES`. |
| `timezone` | text or null | As `Europe/Madrid`. |
| `arm` | yes or no | Also applications that only have code for ARM, translated while they run. Experimental. |

### NewAway

| Field | Type | |
|---|---|---|
| `host` | text | Required. |
| `port` | number or null |  |
| `ca` | text or null | Without it, the one that there is stays. Empty for the authorities that everybody knows. |
| `proof` | [Proof](#proof) | The code or the passkey of whoever has a second factor. |

### NewBring

| Field | Type | |
|---|---|---|
| `id` | number or null |  |
| `name` | text or null |  |
| `images` | list of text | Images already in this node, one for each disk and in its order. If empty, the platform gives them. |
| `locations` | list of text or null |  |
| `networks` | list of [NewCard](#newcard) or null | Without this, all its cards, each with NAT and a new address. |
| `start` | yes or no | It starts at once, and its disks arrive while it runs. Only from ESXi and vCenter. |

### NewCapture

| Field | Type | |
|---|---|---|
| `machine` | number | Required. |
| `network` | text | Required. |
| `seconds` | number | Required. |
| `mib` | number | Required. |
| `whole` | yes or no | Not only the headers. |

### NewCard

A network card of the machine there, and where it goes here.

| Field | Type | |
|---|---|---|
| `card` | number | Required. Which of its cards, in the order in which it shows them, from 0. |
| `keep_address` | yes or no | With the hardware address (MAC) that it has there. |
| | | The fields of [Network](#network) |

### NewClone

| Field | Type | |
|---|---|---|
| `id` | number or null |  |
| `name` | text | Required. |
| `linked` | yes or no | Shares the disks of the template and stores only the differences. |
| `guest` | [NewGuest](#newguest) or null | By default, the one of the original with another host name. |
| `locations` | list of text or null | One for all the disks or one for each; if empty, where those of the original are. |

### NewContainer

| Field | Type | |
|---|---|---|
| `settings` | [BoxSettings](#boxsettings) | Required. |
| `image` | text | Required. Name or checksum of an image that is already on the node. |
| `tags` | list of text | Like those of a machine. The module does not know them. |

### NewCopies

| Field | Type | |
|---|---|---|
| `name` | text | Required. With several, each one gets a number after it. |
| `count` | number |  |
| `start` | yes or no | Without the permission to start machines they are made too, and left off. |
| `separate` | yes or no | They do not go on sharing the disks of the original. |
| `locations` | list of text or null | One for all the disks or one for each; if empty, where those of the original are. |

### NewDevice

| Field | Type | |
|---|---|---|
| `name` | text | Required. |
| `key` | text | Required. Its public key, in base64. The private one stays on the device. |
| `proof` | [Proof](#proof) | Not asked of whoever signs in with a company account: they must have signed in within the last 15 minutes. |

### NewDisk

What is asked for. Files are always chosen here, never by whoever asks.

| Field | Type | |
|---|---|---|
| `size_gib` | number | Required. |
| `bus` | [Bus](#bus) |  |
| `location` | text or null | None for the data folder. |
| `encrypted` | yes or no or null | If nobody says it, like the other disks of its machine. |

### NewDownload

| Field | Type | |
|---|---|---|
| `url` | text | Required. |
| `name` | text | Required. |
| `sum` | text or null | The SHA-256 or SHA-512 that its author published. |
| `sums` | text or null | Or the address of the list that has it. |
| `unchecked` | yes or no | Without any of them, it has to be said. |

### NewEncryption

How this node opens its encrypted disks after a restart, and the recovery key that was shown before.

| Field | Type | |
|---|---|---|
| `recovery` | text | Required. |
| `opens` | [Opens](#opens) | Required. |

### NewExport

| Field | Type | |
|---|---|---|
| `format` | [FileFormat](#fileformat) | Required. |
| `disk` | number or null | In `qcow2` and `raw`, only this one. Without it, all of them: in a tar file if there are several. |
| `uncompressed` | yes or no | In an OVA, without compressing: it is ready at once and takes longer to arrive. |

### NewFolders

All that it will have: whichever is not here is taken away.

| Field | Type | |
|---|---|---|
| `folders` | list of [SharedFolder](#sharedfolder) | Required. |
| `seen` | list of [SharedFolder](#sharedfolder) or null | Those that you were shown. With them, what others changed since is kept, and only a folder that both changed is refused, with 409 and the same answer as the settings of a machine. |

### NewGrants

| Field | Type | |
|---|---|---|
| `grants` | list of [Given](#given) | Required. |
| `seen` | text or null | The one of `POST /access/preview`: if this no longer does the same, it is refused. |

### NewGroup

| Field | Type | |
|---|---|---|
| `members` | list of text | Required. |
| `grants` | list of [Given](#given) | Required. |
| `seen` | text or null | The one of `POST /access/preview`: if this no longer does the same, it is refused. |

### NewGuest

As requested.

| Field | Type | |
|---|---|---|
| `hostname` | text | Required. |
| `user` | text | Required. |
| `ssh_keys` | list of text |  |
| `password` | text or null | Absent, the one already set is kept; empty, it is removed. |
| `network` | [Address](#address) |  |
| `agent` | yes or no |  |

### NewImage

| Field | Type | |
|---|---|---|
| `reference` | text | Required. Like `docker.io/library/nginx:latest` or `system:debian/trixie`. |
| `user` | text | Only for this download: they are not kept. |
| `password` | text |  |
| `platform` | text or null | Like `linux/386`, of those that `GET /containers/status` says. Without it, that of the node. |

### NewImport

Whatever is absent comes from the image or, failing that, gets a common value.

| Field | Type | |
|---|---|---|
| `id` | number or null |  |
| `name` | text or null |  |
| `cores` | number or null |  |
| `memory_mib` | number or null |  |
| `firmware` | [Firmware](#firmware) or null |  |
| `arch` | [Arch](#arch) or null | The processor that what is inside is for: an image does not say it. |
| `bus` | [Bus](#bus) or null | SATA by default: a system installed elsewhere may lack the VirtIO drivers. In those for ARM, VirtIO. |
| `guest` | [NewGuest](#newguest) or null |  |
| `locations` | list of text or null | One for all the disks or one for each; if empty, the data folder. |
| `missing_as_zeros` | yes or no | Only to rescue what there is of an image that is cut short: what is missing becomes zeros. Without it, it is refused. |
| `encrypted` | yes or no or null | If nobody says it, like the image. |

### NewLimits

| Field | Type | |
|---|---|---|
| `limits` | [ProjectLimits](#projectlimits) | Required. |
| `snapshots` | number or null | The most snapshots that each container of the project keeps: 8 if nobody said another number. Without it, as it was. |
| `seen` | text or null | The one of `POST /access/preview`: if this no longer does the same, it is refused. |

### NewLinux

| Field | Type | |
|---|---|---|
| `id` | number or null |  |
| `name` | text | Required. |
| `system` | [ArmSystem](#armsystem) | Required. |
| `programs` | [Programs](#programs) | Required. `arm64`, or `armhf` for programs of 32 bits. |
| `compiler` | yes or no | C and C++ compilers of the node's own kind, which write the same programs for ARM without being translated. |
| `cores` | number | Required. |
| `memory_mib` | number | Required. |
| `disk_gib` | number | Required. |
| `location` | text or null |  |
| `encrypted` | yes or no or null |  |
| `networks` | list of [Card](#card) or null | Its system is made with packages from the Internet: it needs a way out in its first start. Absent, one card by NAT. |
| `guest` | [NewGuest](#newguest) | Required. |
| `start` | yes or no | It is made for ARM in its first start. |

### NewLocation

| Field | Type | |
|---|---|---|
| `name` | text | Required. |
| `path` | text or null | One of the two: a folder, or a pool of `GET /storage/pools`. |
| `pool` | text or null |  |

### NewOffer

A card of the catalogue, as it is written.

| Field | Type | |
|---|---|---|
| `name` | text | Required. |
| `about` | text | Required. What it is, in a sentence. |
| `template` | number | Required. Number of the template. |
| `sizes` | list of [OfferSize](#offersize) | Required. |
| `days` | number | Required. The longest time that a machine gets at once, in days. |
| `zone` | text | Required. Name of the time zone of its dates, like `Europe/Madrid`. |
| `projects` | for each text, [Place](#place) | Required. The projects that see it, by their tag. |

### NewOrigin

| Field | Type | |
|---|---|---|
| `kind` | [Kind](#kind) | Required. |
| `address` | text | Required. |
| `user` | text | Required. |
| `password` | text | Required. The password, or the secret of a token of Proxmox VE. It is not kept. |
| `fingerprint` | text or null | SHA-256 of its certificate, if a person has looked at it there and it is that one. |

### NewPasskey

What the browser gives for a new passkey. Everything in base64url, except the name.

| Field | Type | |
|---|---|---|
| `name` | text | Required. To tell it from the others. |
| `client_data` | text | Required. |
| `authenticator_data` | text | Required. |
| `public_key` | text | Required. As `getPublicKey()` gives it. |

### NewPassword

| Field | Type | |
|---|---|---|
| `current` | text | Required. |
| `new` | text | Required. |
| `keep_passkeys` | list of text | The ids of the passkeys that stay. The others are removed. |

### NewPlan

A plan as somebody asks for it.

| Field | Type | |
|---|---|---|
| `site` | text | Required. |
| `steps` | list of [PlanStep](#planstep) | Required. |
| `networks` | for each text, text | Networks of there, and which ones they are here. Empty is no network. |
| `here` | for each text, [NameHere](#namehere) or null | Names and numbers here of its machines, by their identity. Null leaves them as they are. |

### NewPolicy

The general policy, as somebody asks for it.

| Field | Type | |
|---|---|---|
| `every_hours` | number or null | Hours between automatic backups; null turns them off. |
| `keep` | [Keep](#keep) | Required. Good automatic backups kept for each machine. A number means that many of the newest. |
| `protect_days` | number or null | Days during which nobody can delete a new backup; null for none. |
| `hours` | [BackupHours](#backuphours) or null | At which hours they begin; null leaves them as they are. |

### NewReplicated

A location kept in several nodes. Each of them gets the same, except for what it provides.

| Field | Type | |
|---|---|---|
| `id` | text | Required. Random, chosen by whoever creates it. |
| `name` | text | Required. |
| `rev` | number | Required. Grows with each change of its nodes. |
| `members` | list of [ReplicatedNode](#replicatednode) | Required. |
| `failures` | number | Required. How many nodes can fail without stopping the disks that do not say otherwise. |
| `location` | text or null | Where this node keeps its part: one of its locations that is a folder, or null for the data folder. Only counts when it joins, like the space, which it needs then. |
| `capacity_mib` | number or null |  |

### NewRepository

To create an encrypted repository where there is none. The recovery key is given only in the reply to the first request, and nothing is created until the second one brings it back.

| Field | Type | |
|---|---|---|
| `recovery` | text |  |
| `again` | yes or no | Accepts that the repository there was before is lost. |

### NewRequest

| Field | Type | |
|---|---|---|
| `offer` | text | Required. The card of the catalogue. |
| `project` | text | Required. The project that it is for, by its tag. |
| `size` | text | Required. Name of one of the sizes of the card. |
| `name` | text | Required. The name of the machine. |
| `until` | date, like `2030-01-31` | Required. Its last day. |
| `why` | text | Required. What it is for. |
| `key` | text or null | A public SSH key that opens it, if its card takes one. |

### NewRole

| Field | Type | |
|---|---|---|
| `permissions` | list of [Permission](#permission) | Required. |
| `seen` | text or null | The one of `POST /access/preview`: if this no longer does the same, it is refused. |

### NewRollout

| Field | Type | |
|---|---|---|
| `version` | text | Required. |
| `nodes` | list of text | Required. The fingerprints of the others, in order. This node is always the last one. |
| `maintenance` | yes or no | Required. Empty each one first, where there is high availability. |

### NewRules

| Field | Type | |
|---|---|---|
| `second_factor` | [Require](#require) | Required. |
| `idle_minutes` | number or null | Required. Null for never. |
| `longest_hours` | number | Required. |
| `proof` | [Proof](#proof) |  |

### NewSession

To go on reading the disks of one that already runs here.

| Field | Type | |
|---|---|---|
| `user` | text or null | If nobody says it, the same as before. |
| `password` | text | Required. It is not kept. |
| `fingerprint` | text or null |  |

### NewSettings

| Field | Type | |
|---|---|---|
| `seen` | [Settings](#settings) or null | The settings that you were shown before changing them. What others changed since is kept, and `theirs` in the answer says what it was. What both changed is not saved, nor anything else: it answers 409, with `clashes` (each `field`, what you had `seen`, `theirs` and `mine`), `now` to send as `seen` the next time, and `joined`, that is all the rest already put together. Without it, what is sent replaces what there is. |
| | | The fields of [Settings](#settings) |

### NewShare

| Field | Type | |
|---|---|---|
| `name` | text | The one of the storage location that it will be. To examine a drive it is not needed. |
| `kind` | [ShareKind](#sharekind) | Required. |
| `server` | text | Required. |
| `folder` | text | Required. In NFS, the complete path of the folder in the server. In SMB, the name of the shared folder. In iSCSI and NVMe, the name of the target. |
| `port` | number or null | Of iSCSI and NVMe, if it is not the usual one. |
| `number` | number or null | Which of the drives of the target: 0 is the first one in iSCSI, and 1 in NVMe. |
| `user` | text or null |  |
| `domain` | text or null |  |
| `password` | text or null |  |
| `safe_writes` | [SafeWrites](#safewrites) or null | Whether its server keeps in a power cut what it confirms: it does not say it until it is on its drive, or a battery protects its memory. |
| `erase` | text or null | Everything in this drive of blocks is lost: the `seal` of what was seen when it was examined. |
| `take` | yes or no | Another node had this drive and did not leave it well, and somebody made sure that it is off. |

### NewShared

| Field | Type | |
|---|---|---|
| `name` | text | Required. |
| `cidr` | text | Required. |
| `members` | list of text | Required. |
| `gateway` | IPv4 address or null |  |
| `dns` | list of IPv4 address |  |
| `names` | yes or no |  |
| `ipv6` | text | As when it is changed: a /64, or `auto`. |
| `shares` | number |  |
| `mtu` | number |  |

### NewSnapshot

| Field | Type | |
|---|---|---|
| `name` | text | Required. |
| `memory` | yes or no | With its memory too, to return to it running. Only of a running machine. |

### NewThen

What is done when something happens.

| Field | Type | |
|---|---|---|
| `what` | [Deed](#deed) | Required. |
| `machine` | number or null | Number of the machine that it is done to; null for the one of the event. |
| `destination` | text or null | Name of the destination of the alerts that is told. |
| `reason` | yes or no | Whether the message says why it failed, which may name paths and servers. |

### NewToken

| Field | Type | |
|---|---|---|
| `password` | text | Required. |
| `name` | text | Required. |
| `days` | number or null | Required. Null for one that does not expire. |
| `access` | [Access](#access) | Required. |

### NewUpsWatch

| Field | Type | |
|---|---|---|
| `watch` | [UpsWatch](#upswatch) | Required. |
| `proof` | [Proof](#proof) | The code or the passkey of whoever has a second factor. |

### NewUser

| Field | Type | |
|---|---|---|
| `name` | text | Required. |
| `password` | text | Required. |
| `access` | [Access](#access) | Required. |

### NewVm

| Field | Type | |
|---|---|---|
| `id` | number or null |  |
| `settings` | [Settings](#settings) | Required. |
| `disks` | list of [NewDisk](#newdisk) |  |
| `guest` | [NewGuest](#newguest) or null |  |
| `android` | [NewAndroid](#newandroid) or null | It is an Android, which this node downloads and prepares. Its only disk in `disks` is the one for what people keep. |

### NewVolume

| Field | Type | |
|---|---|---|
| `name` | text | Required. |
| `size_gib` | number | Required. |
| `tags` | list of text |  |

### NodeDefinition

| Field | Type | |
|---|---|---|
| `ntp` | list of text | Required. |
| `dns` | list of IP address | Required. |
| `ksm` | yes or no or null |  |

### NodePartChange

| Field | Type | |
|---|---|---|
| `part` | text | Required. `networks` or `containers`. |
| `to` | text | Required. `on` or `off`. |
| `proof` | [Proof](#proof) | The code or the passkey of whoever has a second factor. |

### NodePowerChange

| Field | Type | |
|---|---|---|
| `how` | text | Required. `restart` or `off`. |
| `anyway` | yes or no | Also with tasks half done. |
| `proof` | [Proof](#proof) | The code or the passkey of whoever has a second factor. |

### OfferSize

One of the sizes to choose from.

| Field | Type | |
|---|---|---|
| `name` | text | Required. |
| `cores` | number | Required. |
| `memory_mib` | number | Required. |

### OneRule

Its own rule, or none to follow the general one.

| Field | Type | |
|---|---|---|
| `rule` | [OwnRule](#ownrule) or null |  |

### OnlyProof

| Field | Type | |
|---|---|---|
| `proof` | [Proof](#proof) |  |

### OpenDisks

The passphrase of the encrypted disks, or their recovery key.

| Field | Type | |
|---|---|---|
| `secret` | text | Required. |

### Opening

| Field | Type | |
|---|---|---|
| `port` | number | Required. |

### Opens

How a person wants this node to open its disks.

With `"by": "tpm"`

With `"by": "passphrase"`

| Field | Type | |
|---|---|---|
| `passphrase` | text | Required. |

With `"by": "file"`: A new file, which is made here.

| Field | Type | |
|---|---|---|
| `path` | text | Required. |

### Over

What a role is given over.

With `"kind": "all"`: Every machine and the node itself.

With `"kind": "machines"`

| Field | Type | |
|---|---|---|
| `machines` | list of number | Required. |

With `"kind": "tag"`: The machines with that tag, once somebody who gives access has accepted each one.

| Field | Type | |
|---|---|---|
| `tag` | text | Required. |

With `"kind": "network"`

| Field | Type | |
|---|---|---|
| `network` | text | Required. |

With `"kind": "location"`

| Field | Type | |
|---|---|---|
| `location` | text or null | Required. Null for the data folder. It has to be written out. |

### OwnRule

What one machine does differently.

| Field | Type | |
|---|---|---|
| `keep` | [Keep](#keep) | Required. |
| `protect_days` | number or null |  |

### OwnSnapshotRule

Its own rule, or null to follow the general one.

| Field | Type | |
|---|---|---|
| `rule` | [SnapshotRule](#snapshotrule) or null |  |

### Package

| Field | Type | |
|---|---|---|
| `size` | number | Required. Its bytes, to know that it arrived whole. |
| `signature` | text | Required. The text of its .minisig file. |

### Password

| Field | Type | |
|---|---|---|
| `password` | text | Required. |

### Peer

| Field | Type | |
|---|---|---|
| `name` | text | Required. |
| `fingerprint` | text | Required. SHA-256 of its certificate, in hexadecimal: this is its identity. |
| `address` | text or null | Where it listens. Without one it can send machines to this node but not receive them. |

### Permission

One thing that a role may include.

- `vm-view`
- `vm-console`
- `vm-reach`
- `vm-terminal`
- `vm-power`
- `vm-snapshot`
- `vm-backup`
- `vm-configure`
- `vm-delete`
- `vm-delete-backups`
- `vm-files`
- `vm-put-back`
- `vm-replicate`
- `vm-start-anyway`
- `vm-clone`
- `vm-export`
- `vm-ask`
- `vm-approve`
- `vm-migrate`
- `vm-priority`
- `folder-share`
- `vm-create`
- `vm-restore`
- `network-use`
- `storage-use`
- `devices-use`
- `node-view`
- `alerts-handle`
- `backups-copy`
- `backups-manage`
- `images-manage`
- `storage-manage`
- `networks-manage`
- `availability-manage`
- `traffic-capture`
- `traffic-history`
- `logs-view`
- `audit-view`

### PersonChange

| Field | Type | |
|---|---|---|
| `name` | text | Required. |
| `access` | [Access](#access) or null | The access of the user itself, only to look at what would change: it is saved with the user. |
| `grants` | list of [Given](#given) or null | Null for the ones there are. |

### Place

Where the machines of a project go, and whether somebody has to say yes.

| Field | Type | |
|---|---|---|
| `network` | text or null | Required. Null for machines without a network card. It has to be written out. |
| `location` | text or null | Required. Null for the data folder. It has to be written out. |
| `approval` | yes or no | Whether each request waits for somebody to approve it. Without it, what fits in the limits of the project is made at once. |

### PlanRun

| Field | Type | |
|---|---|---|
| `way` | [Way](#way) | Required. |
| `other_is_off` | yes or no | Somebody knows that the machines are not running there. Only to take them. |

### PlanStep

| Field | Type | |
|---|---|---|
| `machines` | list of text | Required. Identities of the machines, which start one after another. |
| `wait_seconds` | number | Before the next step. |
| `wait_guest` | yes or no | Wait also until their guests answer. |

### Pointer

- `tablet`: Knows where it is, over USB.
- `mouse`: Only knows how much it moves. For systems without USB.

### Port

| Field | Type | |
|---|---|---|
| `host` | number | Required. |
| `guest` | number | Required. |
| `protocol` | [Protocol](#protocol) |  |
| `open` | yes or no | Also from other machines, not only from the node itself. |

### PriceAsked

| Field | Type | |
|---|---|---|
| `offer` | text | Required. The card of the catalogue. |
| `project` | text | Required. |
| `size` | text | Required. Name of one of the sizes of the card. |

### Programs

For which processor the programs of a system are, when it is not that of its kernel. See `guest-arm.sh`.

- `arm64`
- `armhf`: ARM of 32 bits, version 7.

### ProjectChange

| Field | Type | |
|---|---|---|
| `tag` | text | Required. |
| `limits` | [ProjectLimits](#projectlimits) or null | Required. Null to take them away. |
| `snapshots` | number or null | The most snapshots that each container keeps. Without it, as it was. |

### ProjectLimits

The most that the machines and containers of a project have together. Null is without limit, and has to be written out.

| Field | Type | |
|---|---|---|
| `machines` | number or null | Required. |
| `cores` | number or null | Required. |
| `memory_mib` | number or null | Required. |
| `disk_gib` | number or null | Required. |

### Proof

| Field | Type | |
|---|---|---|
| `password` | text |  |
| `code` | text |  |
| `passkey` | [Assertion](#assertion) or null | In the place of the code. |

### Protect

| Field | Type | |
|---|---|---|
| `order` | number | Those with lower numbers start first. |

### Protection

| Field | Type | |
|---|---|---|
| `days` | number | Required. From now. |

### Protocol

- `tcp`
- `udp`

### Protocols

- `usual`: TCP, UDP and ping, with IPv4 and IPv6. Only programs of 64 bits.
- `any`: Whatever the kernel of the node has, and programs of 32 bits too.

### Published

| Field | Type | |
|---|---|---|
| `sha256` | text or null | The SHA-256 that its author published: what arrives with another one is not kept. |
| `as_it_is` | yes or no | Kept even if it is shorter than its own header says. With the right `sha256` it is not needed. |

### PutAway

| Field | Type | |
|---|---|---|
| `reason` | text |  |

### PutBack

Over the machine that it was made from.

| Field | Type | |
|---|---|---|
| `disks` | list of number | Numbers of the disks; if empty, the whole machine. |
| `start` | yes or no | It starts at once from the backup, and the disks arrive meanwhile. It also takes the permission to start the machine. |

### Question

| Field | Type | |
|---|---|---|
| `from` | text | Required. |
| `to` | text | Required. |
| `service` | text | Required. |

### Range

| Field | Type | |
|---|---|---|
| `range` | text | Required. `hour`, `day`, `week`, `month`, `year` or `detail` (the year by two hours), up to now. |

### Recovery

| Field | Type | |
|---|---|---|
| `recovery` | text | Required. |

### Refusal

| Field | Type | |
|---|---|---|
| `why` | text | Required. Whoever asked reads it. |

### RemoteAccess

| Field | Type | |
|---|---|---|
| `on` | yes or no | Required. |
| `address` | text | Required. Where the devices find this node from outside: a name or an address. |
| `port` | number | Required. UDP. The same number has to arrive here through the router, if there is one. |
| `range` | text | Required. Addresses of the devices, which only they use. |

### RemoveNode

| Field | Type | |
|---|---|---|
| `name` | text | Required. Its name, written by whoever removes it. |
| `proof` | [Proof](#proof) | Not asked of whoever signs in with a company account: they must have signed in within the last 15 minutes. |

### Repair

| Field | Type | |
|---|---|---|
| `location` | text or null | Where a copy of each damaged disk is kept before touching it. None is the data folder. Without room for it, nothing is repaired. |
| `unchecked` | yes or no | Does not check nor repair anything, and lets the machine start like that. Refused if a disk is known to be damaged. |

### ReplicaRule

| Field | Type | |
|---|---|---|
| `max_lag_minutes` | number | Required. How far behind the copy may be, at most. |
| `hands_over` | yes or no | The other site can ask for the machine: then it shuts down here, sends its last changes and does not start here again. |

### ReplicatedNode

| Field | Type | |
|---|---|---|
| `slot` | number | Required. Its number in the location, from 1 to 255. |
| `fingerprint` | text | Required. |
| `name` | text | Required. |
| `address` | text | Required. Where its store listens, as host:port. |
| `witness` | yes or no | It votes but keeps no data. |
| `replaced` | yes or no | It takes the place of another one, whose data it does not have. |
| `place` | text | The rack, room or building that would fail with it. The copies of a disk go to different ones. |

### Require

- `nobody`
- `administrators`: Whoever may do something that only administrators do, even if it is on one machine.
- `everybody`

### Reread

| Field | Type | |
|---|---|---|
| `vm` | number or null | Only this machine and the node; without it, everything. |

### Resize

| Field | Type | |
|---|---|---|
| `size_gib` | number | Required. |

### Resources

What a machine gets of its node when others want the same. It changes at any time, also while it runs.

| Field | Type | |
|---|---|---|
| `importance` | [Importance](#importance) | Required. |
| `cpu_share` | number or null | Its share of the processor for each core, in percent of what a normal machine gets. Null for the one of its importance. |
| `cpu_limit` | number or null | The most processor that it may use even if there is more free: 100 is one core of the node. Null without limit. |
| `disk_limit` | number or null | The most that all its disks may read and write together, in MiB per second. Null without limit. |
| `disk_operations` | number or null | The most operations per second of all its disks together. Null without limit. |
| `network_limit` | number or null | The most that each of its cards may send, and the most that it may be sent, in Mbit per second. It counts on the networks of the node, not on NAT nor on a bridge. Null without limit. |
| `cpu_guaranteed` | number or null | The processor that it has whenever it wants it, whatever the others do: 100 is one core of the node. Refused if the node has promised too much already. Null without a guarantee. |
| `memory_guaranteed` | number or null | Memory in MiB that is never taken from it. While a machine of the node has some, no other one is started that would leave the node without memory for all of them. Null without a guarantee. |
| `connection_limit` | number or null | The most connections that each of its cards may have open at once, counted by its node on the networks of the node. Null for the usual, the eighth part of what the node can follow. |

### Restart

| Field | Type | |
|---|---|---|
| `machine` | number | Required. The number of the machine that waits. |
| `accept_power_cut` | yes or no | Cut its power if it has not shut down after 90 s. Needed for one that was already asked to and does not do it. |

### Restore

| Field | Type | |
|---|---|---|
| `id` | number or null | Id of the new machine; by default the original one if it is free. |
| `new_address` | yes or no | Gives it a network address of its own instead of the one it had. |
| `locations` | list of text or null | One for all the disks or one for each; if empty, where they were. |

### Return

| Field | Type | |
|---|---|---|
| `memory` | yes or no | To the memory that it had too: it goes on running from that moment. It also takes the permission to start the machine. |

### ReturnTo

| Field | Type | |
|---|---|---|
| `version` | text | Required. |

### Role

Each role includes the ones before it.

- `viewer`
- `operator`
- `administrator`

### RoleChange

| Field | Type | |
|---|---|---|
| `name` | text | Required. |
| `permissions` | list of [Permission](#permission) or null | Required. Null to delete it. |

### Rule

| Field | Type | |
|---|---|---|
| `group` | text | Required. |
| `access` | [Access](#access) | Required. |

### RulePreview

Nothing is changed by asking.

| Field | Type | |
|---|---|---|
| `keep` | [Keep](#keep) | Required. |

### RunBackup

| Field | Type | |
|---|---|---|
| `id` | number or null |  |
| `new_address` | yes or no |  |
| `locations` | list of text or null |  |
| `isolated` | yes or no | Without network, until somebody connects it. |

### SafeWrites

Whether the server of a network drive says that something is written only once it would survive its own power cut. It cannot be seen from here, so it is what a person answered.

- `yes`
- `no`
- `unknown`

### SafeWritesAnswer

| Field | Type | |
|---|---|---|
| `answer` | [SafeWrites](#safewrites) | Required. |

### SaveAs

| Field | Type | |
|---|---|---|
| `name` | text or null | Name for whoever downloads it. |

### Search

| Field | Type | |
|---|---|---|
| `source` | text or null | Only this one; without it, all. |
| `vm` | number or null | Only what is about this machine. |
| `q` | text or null | Every word has to be there, in any order. |
| `problems` | yes or no | Only warnings and errors. |
| `before` | number or null | Older than this, in Unix milliseconds. |
| `after` | number or null | Not older than this, to follow what is new. |
| `limit` | number or null | How many, up to 1000. |

### Security

| Field | Type | |
|---|---|---|
| `secure_boot` | yes or no | Required. |
| `tpm` | yes or no | Required. |
| `certificates_2023` | yes or no | Adds the certificates of Microsoft of 2023 to those that the machine trusts, if it has Secure Boot. It changes what its TPM measures, so BitLocker asks for its recovery key the next time unless it was suspended. |

### Seen

What a machine is seen and used with. Without it, what machines had before it could be chosen.

| Field | Type | |
|---|---|---|
| `card` | [VideoCard](#videocard) | Required. |
| `pointer` | [Pointer](#pointer) | Required. |
| `tools` | yes or no | Required. A port for the tools that systems have for the clipboard and the size of the screen. |
| `sound` | yes or no | Required. A sound card, heard in the page by whoever asks. |

### SeenAside

What was read before deciding: see `aside_replicated`.

| Field | Type | |
|---|---|---|
| `seen` | text | Required. |

### Sender

Another server that will send its backups here.

| Field | Type | |
|---|---|---|
| `name` | text | Required. Its folder: lowercase letters, digits and hyphens. |
| `deletes` | yes or no | It may delete and replace too. Without it, nobody destroys from there what is already here. |
| `most_gib` | number or null |  |
| `address` | text or null | Name or address by which that server finds this node. Without it, the last one. |
| `port` | number or null |  |
| `lock_days` | number or null | For how many days nobody can delete what arrives, with any key nor from the page of this node. |
| `change` | yes or no | It sends its backups here already, and only those days change. More of them count for what is here too, and fewer only for what arrives later. |

### Settings

The part that can be edited while the VM is stopped (`name`, `autostart`, `tags`, `note` and `resources`, at any time).

| Field | Type | |
|---|---|---|
| `name` | text | Required. |
| `cores` | number | Required. |
| `memory_mib` | number | Required. |
| `arch` | [Arch](#arch) or null | Fixed when it is created. It is only written if it is not x86_64: thus the machines there were do not change, and a node too old to know about others refuses them instead of starting them wrong. |
| `iso` | text or null |  |
| `firmware` | [Firmware](#firmware) |  |
| `boot` | [Boot](#boot) |  |
| `secure_boot` | yes or no | Firmware that only starts signed systems, with the keys of Microsoft. |
| `tpm` | yes or no | TPM 2.0, with its own identity and state. |
| `networks` | list of [Card](#card) |  |
| `autostart` | [Autostart](#autostart) or null |  |
| `screen` | [Seen](#seen) |  |
| `system` | [System](#system) | What it carries: Windows waits and keeps the time with less work if it knows where it is. |
| `os` | text or null | Which system it carries, by its id in `GET /systems`: what is recommended for it comes from there. If it does not come, it stays as it was. In a new machine, what is not said of the rest is what is recommended for it. |
| `tags` | list of text | Words to find it and to group it with others. One that gives access to people only counts once an administrator of everything accepts it for this machine. |
| `note` | text | What whoever looks after it should know. |
| `resources` | [Resources](#resources) or null | What it gets of the node when others want the same. If it does not come, it stays as it was; `{}` is a normal machine without limits. It takes a permission of its own. |
| `give_back` | yes or no or null | Whether the memory that its guest has free goes back to the node. New machines do, if every paired node could receive them while they run; those from before have to be asked to, because it is one device more. If it does not come, it stays as it was. |
| `nested` | yes or no or null | Whether its system can run virtual machines of its own, as Hyper-V, WSL 2 or the memory integrity of Windows do. It opens one more part of the kernel of the node to it. New machines do not have it unless it is asked for; those from before do. If it does not come, it stays as it was. |
| `processor` | text or null | What its processor has, each time that it is switched on: `shared`, the best that all the nodes of the cluster have, so that it can go to any of them while it runs; `node`, all that its node has, and then it only goes to one with the same processor and the same QEMU; or one of those of `GET /processors`, by its `id`. New machines have the first one, and those from before the second. If it does not come, it stays as it was. |
| `folders` | list of [SharedFolder](#sharedfolder) or null | Folders of the node that it sees. If they do not come, they stay as they were. They are changed in a place of their own, with their own permission. An older node refuses the machine instead of starting it without them. |

### SetupChoice

| Field | Type | |
|---|---|---|
| `thing` | text | Required. `time`, `names`, `ssh`, `updates`, `kernel`, `services`, `firewall` or `way`. |
| `points` | list of text | Required. |
| `cards` | [WayCards](#waycards) or null | Only for `way`, whose only point is `way.cards`. |
| `zone` | text or null | For `time.zone`: the one that is chosen, as `Europe/Madrid`, or `UTC`. |

### Shape

- `tablet`
- `phone`
- `computer`: As the screen of a computer. Its processors draw twice as many points.

### ShareKind

- `nfs`
- `smb`
- `iscsi`
- `nvme`

### Shared

| Field | Type | |
|---|---|---|
| `everyone` | yes or no | Required. Whether everybody who makes rules may send messages to it. |

### SharedChange

| Field | Type | |
|---|---|---|
| `revision` | text | Required. The one given by `GET /networks/shared`. |
| `change` | [SharedEdit](#sharededit) | Required. |

### SharedEdit

What a person may change.

| Field | Type | |
|---|---|---|
| `gateway` | IPv4 address or null |  |
| `dns` | list of IPv4 address |  |
| `names` | yes or no or null | Without it, as it was: whoever does not know of them must not turn them off. |
| `ipv6` | text or null | A /64, `auto` for one of its own, or empty to turn it off. Without it, as it was. |
| `members` | list of text | Required. Fingerprints, with this node among them. |
| `groups` | list of [Group](#group) |  |
| `rules` | list of [NetworkRule](#networkrule) |  |
| `exits` | list of [Exit](#exit) or null | Without it, as they were. |

### SharedFolder

By the name that the administrator of the node gave it, which is also what the guest mounts.

| Field | Type | |
|---|---|---|
| `name` | text | Required. |
| `write` | yes or no | Without it, the machine can only read it. |

### Sheet

| Field | Type | |
|---|---|---|
| `what` | text | Required. `machines` or `advice`. |

### ShowBack

| Field | Type | |
|---|---|---|
| `thing` | text | Required. |

### Sight

| Field | Type | |
|---|---|---|
| `fresh` | yes or no | Look again before answering, unless it has just looked and nothing changed since. |

### Silence

| Field | Type | |
|---|---|---|
| `target` | text | Required. |
| `minutes` | number | Required. |
| `reason` | text |  |

### SiteKey

| Field | Type | |
|---|---|---|
| `secret` | text | Required. The recovery key or the passphrase of its copies. |

### SnapshotRule

| Field | Type | |
|---|---|---|
| `every_hours` | number or null | Hours between automatic snapshots; null for none. |
| `keep` | [Keep](#keep) | Required. How many stay: the newest, and one for each of the last days, weeks, months and years. |

### Source

Only one of them.

| Field | Type | |
|---|---|---|
| `group` | text or null |  |
| `cidr` | text or null |  |

### StartElsewhere

| Field | Type | |
|---|---|---|
| `node` | number | Required. The number in `left_on`: the node on which it no longer runs. |
| `it_is_off_there` | yes or no | It has to be `true`: that node is off, or the machine was stopped there, and it is not going to run there again. If it still runs, two copies write on the same disk and damage it. |

### StartUpdate

| Field | Type | |
|---|---|---|
| `version` | text | Required. |
| `no_return` | yes or no | It is known that there is no way back, because the format of the data changes. |

### System

What system it carries, as far as its virtual processor has to know.

- `other`: Linux, BSD, or not known.
- `windows`: It is told that it runs on a hypervisor, in the words that it understands.
- `android`: One made for machines, with its shell in the first console: from there it is given our tools.

### TagsOfBox

The next tags of a container or a volume.

| Field | Type | |
|---|---|---|
| `tags` | list of text | Required. |
| `seen` | list of text or null | Those that you were shown. With them only what you put or took away changes, and the others stay as they are now. |

### Target

| Field | Type | |
|---|---|---|
| `node` | text | Required. |
| `location` | text or null |  |
| `disks` | [Disks](#disks) or null |  |

### Template

| Field | Type | |
|---|---|---|
| `active` | yes or no | Required. |

### TermFrom

| Field | Type | |
|---|---|---|
| `at` | number | The `next` of the last answer. |

### TermInput

| Field | Type | |
|---|---|---|
| `data` | text | Required. What was typed, in base64. |

### TermSize

| Field | Type | |
|---|---|---|
| `rows` | number | Required. |
| `cols` | number | Required. |

### TrialPolicy

| Field | Type | |
|---|---|---|
| `every_days` | number or null | Days between the tests of each machine; null turns them off. |

### Trip

| Field | Type | |
|---|---|---|
| `node` | text | Required. Fingerprint of the target. |
| `limit_mib` | number or null | MiB per second; without limit by default. |
| `patience_secs` | number or null | Seconds without getting closer to the end before giving up. |
| `pause_ms` | number or null | The machine is only stopped if it is expected to be for less than these ms; 300 by default, and with replicated disks what the nodes that keep them take besides, up to 1000 in all unless the plan to empty the node said more. |
| `never_slow` | yes or no | Without slowing the machine down if it changes faster than it is copied: it gives up instead. |
| `location` | text or null | Storage location of the target for its disks; none for its data folder. |
| `disks` | [Disks](#disks) or null | Whether its disks are copied. If not said, they stay where they are if the target sees them too. |
| `lose` | yes or no | Also where part of what was chosen for it does not count, because that node has an earlier version. |
| `risk` | yes or no | Copies its disks while it runs although it is not known whether its QEMU can lose a write then. |

### Turn

| Field | Type | |
|---|---|---|
| `on` | yes or no | Required. |

### UpdateAt

- `next-start`
- `now`

### UpdateWhen

| Field | Type | |
|---|---|---|
| `at` | [UpdateAt](#updateat) or null | `next-start` keeps for the next start what cannot change while the machine runs. It has to be shut down and started from here: restarting from inside is not enough. The same settings it has now forget what was waiting. `now` changes at once what can be, and only what is left waits: `POST /vms/{id}/changes/check` says which is which. |
| `revision` | text or null | The `revision` that the machine had when you looked at it: if it is another one by the time the change is made, nothing is done. To keep what others changed instead, send `seen`. |
| `machine` | text or null | The `identity` of the machine that you mean. |

### UpsWatch

Where the battery is asked for, and what to do.

| Field | Type | |
|---|---|---|
| `host` | text | Required. The name or address of the server of NUT. |
| `port` | number | 3493 if it is not given. |
| `name` | text | Required. What that server calls it. |
| `minutes` | number or null | Minutes on battery until the node goes off. Null: only when little battery is left. |
| `off` | yes or no | Required. Whether the node goes off. Without it, it is only told. |

### UsageRange

| Field | Type | |
|---|---|---|
| `range` | text | Required. `hour`, `day`, `week`, `month` or `year`, up to now. |

### UserChange

| Field | Type | |
|---|---|---|
| `access` | [Access](#access) | Required. |
| `disabled` | yes or no | Required. |
| `password` | text or null |  |

### VideoCard

- `standard`: Any system shows something with it.
- `virtio`: Takes the size of the window. Linux has its driver; Windows, in the VirtIO disc.
- `cirrus`: For systems older than 2000.

### Vote

Only one of them.

| Field | Type | |
|---|---|---|
| `drive` | text or null | The `mark` of a location that both nodes have. |
| `witness` | [Witness](#witness) or null |  |

### WaitingChange

| Field | Type | |
|---|---|---|
| `id` | text | Required. |

### Way

- `rehearse`
- `move`
- `take`

### WayCards

Two cards for the way to the node: the one that it uses now, and the one that comes in.

| Field | Type | |
|---|---|---|
| `card` | text | Required. |
| `with` | text | Required. |
| `mode` | [WayMode](#waymode) | `backup` without it. |

### WayMode

`backup`: the new one works and the other one waits. `lacp`: both at once, and the switch needs those ports in one group.

- `backup`
- `lacp`

### When

With `"kind": "between"`: On from one hour to another, which is of the next day if it is earlier.

| Field | Type | |
|---|---|---|
| `days` | list of days, from 1 (Monday) to 7 (Sunday) | Required. |
| `from` | hour, like `08:00` | Required. |
| `to` | hour, like `08:00` | Required. |

With `"kind": "every"`

| Field | Type | |
|---|---|---|
| `act` | [Act](#act) | Required. |
| `days` | list of days, from 1 (Monday) to 7 (Sunday) | Required. |
| `at` | hour, like `08:00` | Required. |

With `"kind": "once"`

| Field | Type | |
|---|---|---|
| `act` | [Act](#act) | Required. |
| `date` | date, like `2030-01-31` | Required. |
| `at` | hour, like `08:00` | Required. |

With `"kind": "end"`: The machine has no more time: it is shut down, and stays off until it gets another date. Only the catalogue makes these, and they are of the project of the machine.

| Field | Type | |
|---|---|---|
| `date` | date, like `2030-01-31` | Required. |
| `at` | hour, like `08:00` | Required. |
| `project` | text | Required. |
| `offer` | text | Required. The card that it came from. |
| `space` | text or null | What its disks cost in a month, in words. |

With `"kind": "event"`: When something happens in this node. What is done then is in `then`.

| Field | Type | |
|---|---|---|
| `event` | [Happening](#happening) | Required. |
| `how` | [How](#how) | Required. |

### Why

About what: a machine, a network, a storage location, new machines of a project or, without any of them, the whole node.

| Field | Type | |
|---|---|---|
| `user` | text | Required. |
| `machine` | number or null |  |
| `network` | text or null |  |
| `location` | text or null |  |
| `data_folder` | yes or no | Instead of `location`, for the folder where disks go by default. |
| `project` | text or null |  |

### Witness

| Field | Type | |
|---|---|---|
| `code` | text | Required. The one that the witness gave. It is used once. |
| `name` | text | Required. How it is called in the pages. |

### WorkLimit

| Field | Type | |
|---|---|---|
| `limit` | number | Required. Percent of its processor from which a node has too much work: 50 to 95. |

### WriteRules

| Field | Type | |
|---|---|---|
| `rules` | anything | Required. All of them: the ones that are missing are deleted. |
| `version` | number | Required. The `version` that was read with them. If somebody has changed them since, it is refused. |

### WriteSafely

| Field | Type | |
|---|---|---|
| `on` | yes or no | Required. The disks that are there are written again, one by one, with all their blocks. With it on, asking again does those that are left. |
