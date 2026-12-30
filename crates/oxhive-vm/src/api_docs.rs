//! Writes `docs/API.md` and `openapi.json` from the code itself: the routes, `RULES`, `ACTIONS` and
//! the types that the handlers take. A test fails if they are not up to date. What a read answers is
//! the only thing said here, because its handlers build it by hand.
//!
//! After changing a route: `OXHIVE_WRITE_DOCS=1 cargo test -p oxhive-vm --lib api_docs`.

use crate::audit::actions::ACTIONS;
use crate::users::Role;
use crate::users_api::{Need, RULES};
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;
use std::fmt::Write;
use std::path::Path;

/// What each route that changes nothing answers.
const ABOUT: &[(&str, &str)] = &[
    ("GET /me", "Who is asking, and what they may do"),
    ("POST /account/second-factor", "Ask for a passkey, to use it in the place of a code. Null if none works at this address"),
    ("GET /account/passkeys", "Your passkeys, and whether they can be used at this address"),
    ("GET /account/devices", "Your devices for remote access, and the machines that they reach. Without their private keys, which this server never has"),
    ("GET /vpn", "The devices of everybody, the settings of remote access, and what is open to it"),
    ("GET /account/tokens", "The API tokens of whoever asks, without their secrets"),
    ("GET /account/sign-ins", "The recent sign-ins of whoever asks"),
    ("GET /audit", "The audit log, from new to old, by pages"),
    ("GET /audit/verify", "Whether a record of the audit log was changed or removed"),
    ("GET /audit/export", "The audit log as a file, in JSON lines or CSV"),
    ("GET /audit/away", "The log server that gets the audit log, since when it does not arrive and why, and how many records wait ([more](AUDIT.md#sent-to-another-computer))"),
    ("PUT /audit/away", "Send the audit log to a log server with syslog over TLS, from what is kept here on. It asks for the second factor, if there is one"),
    ("DELETE /audit/away", "Send the audit log nowhere else. It asks for the second factor, if there is one"),
    ("GET /sign-in", "What is asked of everybody to sign in: whether a second factor is required, after how long a session that nobody uses ends, and how long one lasts at most ([more](ACCESS.md#the-rules))"),
    ("PUT /sign-in", "Change what is asked of everybody to sign in. Requiring a second factor takes having one here, and any change asks for it"),
    ("GET /users", "The users and their access"),
    ("GET /access", "The roles, the groups, what is given to each person and the machines that each tag gives access to"),
    ("GET /projects", "The projects of whoever asks: the limits of each one and what its machines have together"),
    ("PUT /projects/{tag}", "Set the most that the machines with a tag have together, which makes it a project"),
    ("DELETE /projects/{tag}", "Take away the limits of a project. Its machines stay, and nobody creates more there by that tag"),
    ("POST /access/preview", "Who would gain and lose what with a change, without making it"),
    ("POST /access/explain", "Why somebody can or cannot do each thing, and which roles would let them"),
    ("GET /oidc", "The settings of the company account, without its secret"),
    ("GET /directory", "The settings of the LDAP directory or Active Directory, without its secret"),
    ("GET /node", "The node: system, load, memory and what it supports. `nfs` is who it is for NFS servers: its host name and, in `own`, another name if it has one. It is null if it has not used NFS"),
    ("GET /history", "Processor and memory of the node and of each machine in the last 10 minutes, in percent"),
    ("GET /metrics", "What is known now of the node and the machines, in the text format of Prometheus"),
    ("GET /networks/shared", "The networks that span several nodes, and how this one is connected to the others"),
    ("GET /storage/pools", "The LVM and ZFS pools that the administrator of the node allows, for a new location"),
    ("POST /storage/replicated/{name}/disks/{volume}/go-on", "Uses again a disk that stopped because one node holds newer data that the others have forgotten. What only that node has is given up"),
    ("GET /storage/replicated/{name}/disks/{volume}/aside", "What was put aside of a disk: data that only one node still had, of blocks whose last confirmed version was lost. Each run of it with its place in the disk and its size in bytes, the node that had it, and since when; `seen` names all of it"),
    ("GET /storage/replicated/{name}/disks/{volume}/aside/file", "All that was put aside of a disk, in a tar with a file for each run and a list that explains them"),
    ("POST /storage/replicated/{name}/disks/{volume}/aside/discard", "Discards for good what was put aside of a disk. `seen` is the one that was read: if anything changed since then, nothing is discarded"),
    ("GET /storage/replicated", "The locations kept in several nodes: how each node and each disk is, in words, and what is left of a rebuild"),
    ("GET /node/metrics", "The use of the node over a time: average and highest of each point, null if it was not measured"),
    ("GET /vms/{id}/metrics", "The use of the machine over a time: average and highest of each point, null if it was not measured"),
    ("GET /openapi.json", "This API, described in OpenAPI 3.1"),
    ("GET /cluster", "The state of the cluster module. `failures_tolerated` is how many more nodes may fail now, with the ones that answer; before, it was counted as if all of them did, which is now `failures_tolerated_with_all`. `missing` has the names of those that vote and do not answer"),
    ("GET /cluster/nodes/{id}/removal", "What removing node `id` for ever would do, without doing it: the ones that vote before and after, the ones that do not answer (`off`), its protected machines, those without a deadline, which wait for a person if it does not answer (`waiting`), the ones that could start only there (`only_there`), its networks between nodes, and in `refused` why it cannot be done now. `busy` is that it only has to be emptied first"),
    ("DELETE /cluster/nodes/{id}", "Remove node `id` from the cluster for ever, for one that does not answer or has no protected machines. What was protected there starts elsewhere only after its lease has ended"),
    ("POST /cluster/leave/plan", "What emptying this node and taking it out of the cluster would do, without doing it"),
    ("POST /cluster/leave", "Empty this node, and then take it out of the cluster for ever. Until it is out, `DELETE /ha/maintenance/{node}` cancels it. What is not protected goes on running on it"),
    ("GET /cluster/vote", "Where the third vote of a cluster of two nodes could be: the storage locations of this node, and why each one cannot have it (`why_not`), or why nothing can be chosen now (`refused`). The one that there is, is the `third` of `GET /cluster`"),
    ("PUT /cluster/vote", "Give the third vote to a storage location that both nodes have, `{ \"drive\": \"its mark\" }`, or to a witness, `{ \"witness\": { \"code\", \"name\" } }`. It is tried from both nodes first, and it takes the place of the one that there was"),
    ("DELETE /cluster/vote", "Take the third vote away. With two nodes, the loss of either one stops the protected machines of both from then on"),
    ("GET /ha", "Which machines are protected, whether they could start on another node now and why not, and the state of the nodes. A machine with `left_on` had no deadline when that node stopped answering, so it may still run there and it waits for a person"),
    ("POST /ha/machines/{id}/places", "To which nodes a protected machine of this node could be moved now, and why not to the others. `people` is who would lose it on each one, or null. It changes nothing"),
    ("POST /ha/machines/{id}/move", "Move a protected machine to another node, whichever node has it. It answers once it is written down: how it goes is the `wish` of the machine in `GET /ha`. The last one that failed stays in `failed_wish`, with its reason. While its `state` is `waiting` it goes on protected where it is, and `why` says what it waits for, for up to five minutes. It is not protected while it moves"),
    ("DELETE /ha/machines/{id}/move", "Cancel the move of a protected machine that has not begun. One that has begun is cancelled in its node, as any other: `POST /vms/{id}/migrate/cancel`"),
    ("POST /ha/machines/{id}/start-elsewhere", "Say that a machine that waits for a person, as its `left_on` tells, no longer runs on that node, so that another one starts it, which also takes the permission to start the machine. Refused while that node answers. If it is not true, two copies write on the same disk and damage it"),
    ("POST /ha/plan", "What emptying this node for maintenance would do, without doing it. `stops` are the machines that it would shut down, and `undecided` what is not known yet: the maintenance does not begin until it is known, or until it is said of each one that it stays (`leave`) or is shut down (`stop`). `people` is who would lose some machine"),
    ("GET /networks", "The virtual networks and what they are waiting for. Only their names for whoever sees some machines"),
    ("GET /networks/map", "What there is between the cards of this node and its machines, and what fails, each thing in its place: `pieces` (cards and groups of cards), `out` (those by which the node itself goes out), `networks`, and `ways`, how many machines are on each set of networks. It names no machine but those with a fault, and at most 50 faults; `more_faults` counts the rest. Whoever sees some machines gets only those and their networks ([more](NETWORK-MAP.md))"),
    ("GET /networks/map/machines", "The machines and containers of the map, with their cards, up to 200 at a time: those with a fault first, and then by name"),
    ("GET /networks/drawing", "How the last order of `POST /networks/drawing` goes, or null: each step with its `state` (`waits`, `doing`, `confirm`, `done` or `failed`), and `confirm`, the change of the networks that undoes itself unless it is confirmed with `POST /networks/confirm`. Only whoever gave the order, or sees the whole node, is told"),
    ("POST /networks/drawing", "Applies at once a change of the networks, of the networks between nodes and of the cards of machines and containers. All of it is checked before anything is touched, with the permission that each piece asks for by itself. It is done in order, and stops at the first step that fails"),
    ("POST /networks/drawing/check", "What `POST /networks/drawing` would do, without doing it: its `steps` in order, what the networks do, what waits in each machine, and `problems`, all that keeps it from being done"),
    ("POST /networks/preview", "What a change of the networks would do, without doing it"),
    ("POST /networks/explain", "Whether a machine may reach another one, and why"),
    ("GET /networks/services", "Services that several machines give together: where each one is, and which machines answer"),
    ("POST /networks/follow", "Why what a machine sends does not arrive, or what is sent to it: each step, up to the first one that stops it. A step that the node cannot tell is `unknown`"),
    ("POST /networks/try", "Follows one real packet for up to 20 seconds, while somebody tries the connection: whether it leaves, which rule drops it, whether it arrives and what is answered"),
    ("GET /networks/captures", "The captures of what goes by the card of a machine, which delete themselves after an hour"),
    ("POST /networks/captures", "Captures what goes by the card of a machine on a network, up to 300 seconds and 100 MiB. Only the headers, unless `whole` is asked for: whole packets can hold passwords"),
    ("GET /networks/captures/{capture}", "One that ended, as a pcap file"),
    ("DELETE /networks/captures/{capture}", "Deletes it, and ends it if it goes on"),
    ("POST /networks/captures/{capture}/stop", "Ends it, and keeps what there is"),
    ("GET /networks/seen", "The networks of this node where who calls whom is kept for 35 days"),
    ("GET /networks/seen/{network}", "What was seen on the network from this node, on which days, and what was not covered. Reading it is written in the audit log"),
    ("PUT /networks/seen/{network}", "Turns keeping it on or off. Off, what there is stays until its days pass"),
    ("DELETE /networks/seen/{network}", "Deletes what was seen on the network. It cannot be brought back"),
    ("GET /networks/drafts/{rule}", "For a wide rule: what was seen of its machines and what was not covered, narrow rules proposed from it, its draft, and what the draft would have stopped"),
    ("PUT /networks/drafts/{rule}", "Writes the draft. It changes nothing in what may pass, and it is refused if it would let in something that the wide rule does not"),
    ("DELETE /networks/drafts/{rule}", "Throws the draft away"),
    ("GET /networks/past", "The rules that there were until each change of the last 35 days, from the last one. To go back to them, change the networks as always"),
    ("GET /networks/talks", "Who talks to whom, and how much. It is counted from the first question until a minute after the last one"),
    ("GET /modules", "The modules, as the supervisor sees them"),
    ("GET /encryption", "How this node opens its encrypted disks: `state` is `never`, `closed`, `open` or `lost`, and `no_tpm` says why the TPM cannot be used, or null ([more](ENCRYPTION.md))"),
    ("GET /drives", "The drives of the node and how they are, with the reason when it is not known"),
    ("GET /drives/mirror", "The drives of the system: the halves of its mirror, how each one is, whether the node can start from it, what is being filled or compared, and the other drives of the node with why each one could not be put in it. `state` is `ok`, `none` (this node was not installed with a mirror) or `error`"),
    ("POST /drives/mirror/put", "Put a drive in the mirror of the system: its first second one, or in place of one that failed. What it has is erased. `seal` is the one that it had when it was shown: if something of it changed since, it is refused. `words` is what `asks_for` says, if it has something: the last four characters of its serial number, or its size. `old` is the one that it takes the place of, if that one still works: it is used until the new one has everything. It asks for the second factor, if there is one"),
    ("POST /drives/mirror/out", "Stop using a drive of the system, to take it out. It is refused if the other one does not have everything. It asks for the second factor, if there is one"),
    ("POST /drives/mirror/check", "Compare the two drives of the system now, or leave it for another time"),
    ("POST /drives/mirror/even", "Make the two drives of the system the same again, where they are not. It asks for the second factor, if there is one"),
    ("POST /drives/mirror/pace", "Fill or compare as fast as the drives can, or slowly enough for the machines not to notice"),
    ("POST /drives/mirror/blink", "Read a drive now and then for a while, so that its light says which one it is"),
    ("GET /devices", "The USB devices and the cards of the node: what each one is, where it is, the machine that has it, and why it cannot be given if it cannot"),
    ("GET /logs", "The messages of the modules, the services, the machines and what was done, from new to old. `next` goes in `before` for the older ones, and `missing` says what could not be read"),
    ("GET /logs/report", "A text with the state and the logs of the node to send to somebody, without passwords, names or addresses"),
    ("GET /setup", "How the node is set up, how it should be, since when it differs, and the change that waits to be confirmed"),
    ("PUT /setup/definition", "What a site chooses: its servers of time (`ntp`) and of names (`dns`), and whether equal memory is kept once (`ksm`, null not to look at it)"),
    ("PUT /setup/kept/{point}", "Keep something as it is, with the reason. It counts only for the value `is`: if it changes, it is told again"),
    ("DELETE /setup/kept/{point}", "Tell again that it differs"),
    ("POST /setup/show", "The exact change that would repair those points, or that would leave the time zone `zone` for `time.zone`. It touches nothing"),
    ("POST /setup/make", "Make the change that was shown, by its `sum`. If it can cut the way to the node it undoes itself after `seconds` unless it is confirmed. It asks for the second factor, if there is one"),
    ("POST /setup/confirm", "Keep the change that waits"),
    ("POST /setup/drop", "Undo the change that waits"),
    ("POST /setup/back/show", "The change that would put a thing back as it was before Oxhive changed it"),
    ("POST /setup/back", "Put it back, by the `sum` of what was shown. It asks for the second factor, if there is one"),
    ("GET /setup/power", "What restarting or switching off the node would take with it: the machines that are on, what is half done and what its cluster would lose"),
    ("POST /setup/power", "Restart the node, or switch it off. The machines shut down first. It asks for the second factor, if there is one, and it is refused with something half done unless `anyway` says that it does not matter"),
    ("GET /setup/parts", "What comes turned off, the networks of one's own and the containers: whether each one is on, what it lacks and what uses it"),
    ("POST /setup/parts", "Turn one of them on, now and in each start of the node, or off. It asks for the second factor, if there is one. It is not turned off while a machine, a container or a network uses it, and then it says which"),
    ("GET /ups", "The UPS of the node: where it is asked for, what it says, and what the node does on battery. `watch` is null if there is none, and `now.state` is `mains`, `battery`, `unknown` or `waiting`"),
    ("PUT /ups/watch", "Use a UPS that a server of NUT looks after. It is asked first, and nothing changes if it does not answer. It asks for the second factor, if there is one"),
    ("DELETE /ups", "Stop using the UPS"),
    ("GET /updates", "The installed version of Oxhive, the one that is ready and the last update, step by step"),
    ("PUT /updates/package", "Upload a package (.deb) of Oxhive as the body. `size` is its bytes, and `signature` the text of its .minisig file"),
    ("DELETE /updates/package", "Discard the package that was uploaded"),
    ("POST /updates/start", "Change to the version that was uploaded. It answers before it begins, and the server restarts meanwhile"),
    ("POST /updates/back", "Return to the version before"),
    ("POST /updates/nodes", "Update several nodes to the version that was uploaded here, one after another and this one last. It stops at the first problem"),
    ("DELETE /updates/nodes", "Stop after the node that is being updated"),
    ("GET /https", "The HTTPS certificate of the node and, if an authority gives it, when it is asked for again and why it failed. Null without HTTPS"),
    ("POST /https/renew", "Ask the authority now, if the certificate is due"),
    ("GET /alerts", "The alerts under way, the silences and the destinations"),
    ("GET /processors", "The processors that machines can have here (`levels`), the one that all the nodes share (`shared`), what is lost with each one, and for each other node whether it counts and what it holds back"),
    ("GET /balance", "The rules between machines and whether each one is met, how busy each node is, and which move is worth it, with its reasons"),
    ("PUT /balance/rules", "Replace all the rules between machines. It moves and stops nothing. Refused if they cannot be met at once; what they look like is in [their design](BALANCE.md)"),
    ("POST /balance/rules/check", "What would happen with these rules: which ones are not met now, and what would stay off if a node failed. It changes nothing"),
    ("PUT /balance/settings", "From how much work a move is advised"),
    ("PUT /balance/way", "Whether the moves that are advised are only said, or also made by themselves, at any time or at certain hours"),
    ("POST /balance/dismiss", "Put away an advised move for 30 days"),
    ("POST /balance/restore", "Bring back every advised move that was put away"),
    ("GET /advice", "What will run out, what is wasted and what is not known yet, from the most important to the least"),
    ("GET /advice/costs", "What the node and each machine cost in a month, at the prices that were given"),
    ("GET /advice/report", "A table for a spreadsheet, in CSV"),
    ("POST /advice/what-if", "Whether everything would fit if a node failed, was replaced or got more machines. It looks again first, and `old` says why if it could not. It changes nothing. The questions are in [the module](../crates/oxhive-advice/README.md)"),
    ("POST /advice/refresh", "Look again now at one machine or at everything"),
    ("GET /vms", "The machines: settings, state and use"),
    ("GET /vms/{id}", "A machine: settings, state and use"),
    ("GET /vms/{id}/links", "The template of a machine, or the machines linked to it; and the one that it was copied from while it ran, or the copies that share its disks"),
    ("GET /actions", "The rules that do something at an hour ([how](SCHEDULE.md)) or when something happens ([how](REACTIONS.md)): those that whoever asks may touch, with their next dates and how the last times went. Also the events that there are, and the destinations that whoever asks may use"),
    ("POST /actions", "Make a rule. Not with a token nor from another node"),
    ("POST /actions/preview", "The next dates of a rule, the machines that it would touch, those that it would not and the rules that say something else at the same minute. Of one that waits for something, how many of the last tasks it would have acted on. Nothing is saved"),
    ("PUT /actions/{rule}", "Change a rule, and answer for it from then on. Not with a token nor from another node"),
    ("DELETE /actions/{rule}", "Delete a rule"),
    ("POST /actions/{rule}/pause", "Pause a rule or go on with it, from its next time. Going on is not done with a token nor from another node"),
    ("POST /actions/{rule}/skip", "Leave out the next time of a rule, or do it after all"),
    ("POST /actions/{rule}/dismiss", "Dismiss what is said of the last time of a rule"),
    ("POST /actions/{rule}/try", "Send the message of a rule, marked as a test. Nothing is done to a machine. Not with a token nor from another node"),
    ("PUT /alerts/destinations/{name}/everyone", "Say whether everybody who makes rules may send messages to a destination, or only administrators"),
    ("GET /catalogue", "The cards that whoever asks may use, with their sizes and their longest time ([how](SELF-SERVICE.md)). To administrators of everything, all of them, with where the machines of each project go"),
    ("PUT /catalogue/{offer}", "Write a card of the catalogue. What was asked for with the one that there was has to be asked for again. Not with a token nor from another node"),
    ("DELETE /catalogue/{offer}", "Take a card away. The machines made from it stay as they are. Not with a token nor from another node"),
    ("GET /requests", "What whoever asks has asked for, and what they decide about, with its price. Also the machines that have an end"),
    ("POST /requests", "Ask for a machine of a card. It is made at once if nobody has to approve it, and otherwise it waits up to 7 days. Not with a token nor from another node"),
    ("POST /requests/price", "What a card would cost in a month, and whether it fits in the project. What has no price is null, and it is said"),
    ("POST /requests/longer", "Ask for a later end for a machine, also once it has ended. Not with a token nor from another node"),
    ("DELETE /requests/{request}", "Take back what one asked for, while it waits"),
    ("POST /requests/{request}/approve", "Say yes to what somebody else asked for. It is made once, if they may still ask for it, their card is the same and it fits. Not with a token nor from another node"),
    ("POST /requests/{request}/refuse", "Say no, with the reason that whoever asked reads. Not with a token nor from another node"),
    ("GET /vms/{id}/actions", "What the rules will do next with a machine"),
    ("GET /vms/{id}/snapshots", "The snapshots of a machine. `automatic` are those made by a rule, which deletes them"),
    ("GET /snapshot-rule", "When automatic snapshots are made and which stay, the machines with a rule of their own, and those that get none until there is free space, with what could be deleted"),
    ("PUT /snapshot-rule", "Change the rule of every machine without one of its own"),
    ("POST /snapshot-rule/preview", "Which snapshots a rule would delete, what that would free and what there would be in time, without changing anything"),
    ("GET /vms/{id}/snapshot-rule", "The same for one machine, and when its last one was made and its next one will be"),
    ("PUT /vms/{id}/snapshot-rule", "Give the machine a rule of its own, or none to follow the general one"),
    ("POST /vms/{id}/snapshot-rule/preview", "The same for one machine"),
    ("GET /vms/{id}/memory", "Of a machine that runs, why it cannot be suspended. Of a suspended one, since when, what its memory takes up and why it cannot go on with it"),
    ("DELETE /vms/{id}/memory", "Forget the memory of a suspended machine: it will start from its disks, as after a power cut"),
    ("GET /vms/{id}/screen", "What the machine has on screen, as a PNG image"),
    ("POST /vms/{id}/changes/check", "What would change now with those settings, and what would wait for the next start and why"),
    ("POST /vms/{id}/migrate/pause", "While the machine is being moved, accept that it is stopped for longer than was chosen. What was copied is kept. In the machine, `migration.would_ms` says for how long it would be stopped now, if that is more than `migration.pause_ms`"),
    ("POST /vms/{id}/migrate/check", "Whether the machine could move to another node, and what is against it. `people` says who has the machine here and would not have it there, or is null"),
    ("GET /nodes", "The paired nodes and the migrations"),
    ("GET /fleet", "What is known now of the paired nodes, without waiting for them"),
    ("GET /vms/{id}/folders", "The folders that this node shares, those that the machine wants, and what is missing"),
    ("PUT /vms/{id}/folders", "Give the machine these folders of the node, and no other. If it is running, from its next start"),
    ("GET /vms/{id}/export", "What would stay behind if the machine were exported, and the export under way"),
    ("GET /vms/{id}/export/file", "The file of the export, once it is ready. If the connection is cut, it can be asked for again"),
    ("POST /origins", "Connect to Proxmox VE, ESXi or vCenter, only to read. Answers with its machines or, if its certificate is not trusted, with the fingerprint that a person has to accept"),
    ("GET /origins/{origin}", "Its machines, and those that are arriving. The connection is forgotten after half an hour without use"),
    ("DELETE /origins/{origin}", "Disconnect"),
    ("POST /origins/{origin}/room", "Whether there is room here for several of its machines, before any of them comes: what each drive needs, and what it has free"),
    ("GET /origins/{origin}/machines/{machine}", "What a machine has there, what does not come, what will be different, and whether it can start here while its disks arrive"),
    ("POST /origins/{origin}/machines/{machine}", "Bring it: its disks come from there, if it gives them, or from images that are already in this node, one for each. `networks` says where each of its cards goes and which ones keep their hardware address. With `start` it starts at once and its disks arrive while it runs ([more](BRING.md#starting-it-while-its-disks-arrive))"),
    ("POST /vms/{id}/arriving/session", "Sign in again in the ESXi or vCenter that the disks of a machine come from, which waits meanwhile. The address is the one that it was brought from. If its certificate has changed, it answers with the fingerprint that a person has to accept"),
    ("POST /origins/{origin}/machines/{machine}/cancel", "Stop bringing it"),
    ("POST /imports/look", "What there is in a backup of Proxmox VE and how much its disks may take, from its beginning, before uploading the rest"),
    ("GET /imports", "The images and backups of Proxmox VE that were uploaded to import, and those being converted"),
    ("GET /shares", "The network drives that the node keeps connected, without asking their servers. `user` is the number of the user that writes there"),
    ("POST /shares", "Connect a network drive, NFS 4, SMB 3, iSCSI or NVMe over TCP, and make it a storage location with that name. For one that is there, it changes its user and password. The password is never answered"),
    ("POST /shares/examine", "What is in an iSCSI or NVMe drive, without changing it: `nothing`, `ours` (with the `node` that did not leave it well) or `other`. To erase it, its `seal` has to be given back. `cache` is whether the drive says that it confirms what is only in its memory"),
    ("DELETE /shares/{name}", "Forget the location, if no machine has disks there, and disconnect its drive. What is in it stays. `force` leaves behind a server that is gone"),
    ("PUT /storage/{name}/safe-writes", "What a person knows of a network drive: whether its server keeps in a power cut what it confirms (`yes`, `no`, `unknown`)"),
    ("PUT /storage/{name}/write-safely", "Whether each write of the disks in an iSCSI or NVMe drive is kept by its server before it is confirmed. The disks that are there are written again with all their blocks; `safely.left` in `GET /storage` has those that are not, and why"),
    ("GET /storage", "The storage locations, with their space. Only their names for whoever sees some machines"),
    ("GET /backups", "The backups and how they are made. `repositories.drives` has the drives that the system mounts, with their units, and in `hard_lines` the lines of the service that keep it from starting without the drive of the backups. In `items`, `check` is `waiting` while a new backup waits to be read back, `running` while it is read, and null after that"),
    ("GET /backups/{backup}/earlier", "What deleting all the backups of the machine that this one is of, which was deleted here, would do: which would go, which stay and why, and the bytes that they take and that would be freed"),
    ("DELETE /backups/{backup}/earlier", "Delete them. The last one that is whole stays until the machine that has the number now has a verified one of its own"),
    ("GET /backups/{backup}/files", "The file systems in the disks of a backup, and what is wrong with each one"),
    ("GET /backups/{backup}/files/{volume}", "A folder inside a backup. Without `node`, the first one of the file system; with `find`, only the names that contain it"),
    ("GET /backups/{backup}/files/{volume}/{node}", "A file inside a backup, as it was"),
    ("GET /backups/{backup}/files/{volume}/zip", "A folder inside a backup as a zip file, whole or only what `only` says"),
    ("POST /vms/{id}/backups/claim", "Say that the backups of this number made before machines had an identity are of the machine that has it now"),
    ("GET /vms/{id}/looks", "What was found in each good backup of the machine that ransomware would leave, since when, and what was not looked at"),
    ("GET /backups/copy", "The second copies of the backups"),
    ("GET /backups/received", "The servers that keep their backups in this node"),
    ("POST /backups/received", "Accept the backups of another server. The answer has, only this time, the code to paste there"),
    ("PUT /backups/copy/place", "Copy the backups to S3-compatible storage or to another server. It is tried first, and the answer says what the key can do there and whether there is a repository already"),
    ("POST /backups/policy/preview", "Which backups a rule would delete and which stay, and why, without changing anything"),
    ("POST /vms/{id}/backups/policy/preview", "The same for one machine"),
    ("POST /backups/hours/preview", "What some hours for the automatic backups mean, without changing anything: the next time, the longest that a machine could go without a backup, and how long one of each takes by the last ones"),
    ("GET /sites", "The other servers whose copies are here, their machines and how old the last copy of each is, who has each one there and would not have it here, the plans, and what each run of a plan did"),
    ("PUT /sites/{name}/key", "Give the recovery key of the copies of another server, so that its machines can start here"),
    ("PUT /plans/{name}", "Which machines of the other site go on here, in what order, with which networks, and how they are called here"),
    ("POST /plans/{name}/run", "Rehearse the plan without network, move the machines without losing anything, or take them over if the other site is gone"),
    ("POST /sites/{name}/machines/{identity}/give-back", "Let the other site start the machine again. Refused while it is a machine here"),
    ("POST /vms/{id}/start-anyway", "Start a machine that the other site could have, without asking it"),
    ("PUT /vms/{id}/replica", "Copy the machine to the place of the second copy all the time, with a limit on how far behind the copy may be. `GET /backups` says how far it is"),
    ("GET /backups/{backup}/trial/screen", "The screen of the test of a backup, as a PNG image"),
    ("POST /arm/linux", "Create a machine with Debian or Ubuntu for ARM on a node with an Intel or AMD processor. Its kernel is of the node's own kind and only its programs are translated, so it is several times faster than a machine that is ARM as a whole"),
    ("GET /isos", "The ISO images"),
    ("GET /systems", "What is recommended for each system that a machine may carry, and whether it was tried ([more](SYSTEMS.md)). With `later`, VirtIO is better in everything once its drivers are inside"),
    ("GET /isos/{name}/upload", "Whether a disc with that name and size would be taken now, and if not, why"),
    ("GET /imports/{name}/upload", "Whether an image with that name and size would be taken now, and if not, why"),
    ("GET /downloads", "The images that the node downloads by itself: `state` is `queued`, `downloading`, `waiting` for another try, `checking`, `ready` or `stopped`, with its `problem`"),
    ("POST /downloads", "Download an image from its address, checked against its `sum` (SHA-256 or SHA-512) or against the list at the address `sums`. Without any of them, `unchecked` has to be true"),
    ("POST /downloads/look", "What there is at an address, and the published sum if it is found beside it. If it is a place inside the network that nobody allowed, the answer has only `inside`, and `never` if it is this node itself"),
    ("PUT /downloads/inside", "The places of the inner network, as `host:port`, from which images may be downloaded"),
    ("DELETE /downloads/{name}", "Cancel a download, or forget it. A file that is whole stays"),
    ("POST /downloads/{name}/resume", "Go on with a download that stopped"),
    ("GET /containers", "The containers: `state` is `ok` and `data` has them, `absent` if the module is not on this node, or `error` with a `message`"),
    ("GET /containers/status", "Whether containers can run on this node and, if not, why; the free space and the download under way"),
    ("GET /containers/images", "The images on this node, and the containers made from each"),
    ("GET /containers/systems", "The systems that can be downloaded, asked to the server of images"),
    ("GET /containers/volumes", "The volumes, with the container that has each"),
    ("GET /containers/{id}", "A container: settings, state and use. The values of its secrets are never given"),
    ("GET /containers/{id}/logs", "What it wrote, in base64, and `next` to ask for what follows"),
    ("GET /containers/{id}/metrics", "The use of the container over a time: average and highest of each point, null if it was not measured"),
    ("GET /containers/{id}/terminal/{term}", "What the terminal wrote from the byte `at`, in base64. It waits up to 20 seconds for something new"),
    ("POST /containers/{id}/terminal/{term}", "Type in a terminal: `data` is what was typed, in base64"),
    ("PUT /containers/{id}/terminal/{term}", "Tell the size of the page to a terminal"),
    ("DELETE /containers/{id}/terminal/{term}", "Close a terminal"),
    ("GET /tasks", "The last tasks, from new to old. Of a machine or a container that you do not see there is nothing"),
    ("GET /tasks/{id}", "A task: `state` is `running`, `ok` or `error`, and then `message` says why. `about` is the name of what it is about, and `place` from where or to where it goes. While it goes on, `progress` has the bytes `done` of `total` (0 if it is not known), what it is `doing` and whether it is `waiting` or `stopping`, and `cancel` is the request that stops it, if you may send it. `made` is the machine that it made, while it exists"),
    ("GET /vms/{id}/console", "The live screen and keyboard of the machine, over a WebSocket ([how](SCREEN.md))"),
    ("GET /vms/{id}/serial", "The serial port of the machine as text, over a WebSocket ([how](SCREEN.md))"),
    ("POST /vms/{id}/input", "Type or use the mouse in the machine"),
];

const GROUPS: &[(&str, &[&str])] = &[
    ("Machines", &["/vms", "/snapshot-rule"]),
    ("Rules", &["/actions"]),
    ("Catalogue", &["/catalogue", "/requests"]),
    ("Containers", &["/containers"]),
    ("Backups", &["/backups"]),
    ("Other sites", &["/sites", "/plans"]),
    ("Images", &["/arm", "/isos", "/systems", "/imports", "/origins", "/downloads"]),
    ("Storage and networks", &["/storage", "/encryption", "/shares", "/networks"]),
    ("The node", &["/node", "/history", "/metrics", "/tasks", "/modules", "/drives", "/devices", "/logs", "/setup", "/ups", "/updates", "/https", "/cluster", "/ha", "/balance", "/processors", "/openapi.json"]),
    ("Alerts", &["/alerts"]),
    ("Capacity and costs", &["/advice"]),
    ("Other nodes", &["/nodes", "/moves", "/fleet", "/at"]),
    ("Audit", &["/audit"]),
    ("Users and accounts", &["/me", "/logout", "/account", "/vpn", "/users", "/sign-in", "/access", "/projects", "/oidc", "/directory"]),
];

const INTRO: &str = r##"# API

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
"##;

// ---- Reading the code ----

/// Every file by its path, without its tests.
struct Code(BTreeMap<String, String>);

/// A type of the code, named by its file too.
#[derive(Clone, Debug)]
struct Field {
    name: String,
    kind: String,
    about: String,
    optional: bool,
    flat: bool,
}
#[derive(Debug)]
enum Shape {
    Object(Vec<Field>),
    /// One of these words.
    Words(Vec<(String, String)>),
    /// An object whose field says which one it is.
    Tagged(String, Vec<(String, String, Vec<Field>)>),
}
struct Type {
    file: String,
    about: String,
    shape: Shape,
}

#[derive(Debug, Default)]
struct Handler {
    /// Types in the order of the parameters of the path.
    path: Vec<String>,
    query: Option<String>,
    body: Option<String>,
    upload: bool,
    status: u16,
}

struct Route {
    method: String,
    path: String,
    handler: Handler,
    file: String,
}

/// Cuts at commas that are not inside anything.
fn split(text: &str) -> Vec<String> {
    let (mut out, mut depth, mut word) = (vec![], 0, String::new());
    let mut in_text = false;
    for (i, c) in text.char_indices() {
        match c {
            // The comments may have quotes of their own.
            '"' if !text[..i].rsplit('\n').next().unwrap().trim_start().starts_with("//") => in_text = !in_text,
            _ if in_text || text[..i].rsplit('\n').next().unwrap().trim_start().starts_with("//") => {}
            '(' | '[' | '{' | '<' => depth += 1,
            ')' | ']' | '}' | '>' => depth -= 1,
            ',' if depth == 0 => {
                out.push(std::mem::take(&mut word));
                continue;
            }
            _ => {}
        }
        word.push(c);
    }
    out.push(word);
    out.into_iter().map(|w| w.trim().to_string()).filter(|w| !w.is_empty()).collect()
}

/// What is inside the bracket where `text` begins.
fn inside(text: &str) -> &str {
    let mut depth = 0;
    for (i, c) in text.char_indices() {
        match c {
            '(' | '[' | '{' | '<' => depth += 1,
            ')' | ']' | '}' | '>' => depth -= 1,
            _ => {}
        }
        if depth == 0 {
            return &text[1..i];
        }
    }
    panic!("a bracket does not end: {:.80}", text)
}

/// Comments, attributes and what they are about.
fn dress(mut text: &str) -> (String, String, &str) {
    let (mut about, mut attributes) = (vec![], String::new());
    loop {
        text = text.trim_start();
        if text.starts_with("//") {
            let (line, rest) = text.split_once('\n').unwrap_or((text, ""));
            about.extend(line.strip_prefix("///").map(|l| l.trim().to_string()));
            text = rest;
        } else if text.starts_with("#[") {
            let body = inside(&text[1..]);
            attributes += body;
            text = &text[body.len() + 3..];
        } else {
            return (about.join(" "), attributes, text);
        }
    }
}

fn quoted<'a>(attributes: &'a str, key: &str) -> Option<&'a str> {
    let (_, rest) = attributes.split_once(&format!("{key} = \""))?;
    rest.split('"').next()
}

fn fields(text: &str, attributes: &str) -> Vec<Field> {
    let all = attributes.contains("default)");
    let one = |t: String| {
        let (about, attributes, rest) = dress(&t);
        let (name, kind) = rest.trim_start_matches("pub ").split_once(':').unwrap_or_else(|| panic!("not a field: {rest}"));
        let kind: String = kind.split_whitespace().collect();
        // A field that can be null can also be left out, unless it asks to be there.
        let optional = all || attributes.contains("default") || kind.starts_with("Option<") && !attributes.contains("deserialize_with");
        (!attributes.contains("serde(skip)")).then(|| Field { name: name.trim().into(), kind, about, optional, flat: attributes.contains("flatten") })
    };
    split(text).into_iter().filter_map(one).collect()
}

fn renamed(name: &str, attributes: &str) -> String {
    let words = |by: char| name.char_indices().fold(String::new(), |mut out, (i, c)| {
        if i > 0 && c.is_uppercase() {
            out.push(by);
        }
        out.extend(c.to_lowercase());
        out
    });
    match quoted(attributes, "rename_all") {
        None => name.into(),
        Some("lowercase") => name.to_lowercase(),
        Some("kebab-case") => words('-'),
        Some("snake_case") => words('_'),
        Some(other) => panic!("{other} is not known here"),
    }
}

const BOXES: &str = "oxhive_box/proto.rs";

impl Code {
    fn read() -> Self {
        fn walk(dir: &Path, root: &Path, out: &mut BTreeMap<String, String>) {
            for e in std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().path()) {
                if e.is_dir() {
                    walk(&e, root, out);
                } else if e.extension().is_some_and(|x| x == "rs") {
                    let text = std::fs::read_to_string(&e).unwrap().replace("\r\n", "\n");
                    let text = text.split("#[cfg(test)]\nmod tests {").next().unwrap().to_string();
                    out.insert(e.strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/"), text);
                }
            }
        }
        let (root, mut out) = (Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), BTreeMap::new());
        walk(&root, &root, &mut out);
        // Asked for here as it is there.
        let rule = Path::new(env!("CARGO_MANIFEST_DIR")).join("../oxhive-backup/src/retention.rs");
        out.insert("retention.rs".into(), std::fs::read_to_string(rule).unwrap().replace("\r\n", "\n"));
        out.remove("api_docs.rs");
        // The settings of a container are of its own module, where they have a shorter name.
        let text = std::fs::read_to_string(root.join("../../oxhive-box/src/proto.rs")).unwrap().replace("\r\n", "\n");
        out.insert(BOXES.into(), text.replace("pub struct Settings {", "pub struct BoxSettings {"));
        Self(out)
    }

    /// The routes behind `authorize`, with what their handlers take and answer.
    fn routes(&self) -> Vec<Route> {
        let mut out = vec![];
        for (file, from, to) in [("api.rs", "let private = Router::new()", ".merge(watch::bridge())"), ("watch.rs", "pub fn bridge()", "\n}"), ("ha_api.rs", "pub fn bridge()", "\n}"), ("leave_api.rs", "pub fn bridge()", "\n}"), ("vote_api.rs", "pub fn bridge()", "\n}"), ("folders_api.rs", "pub fn bridge()", "\n}"), ("export_api.rs", "pub fn bridge()", "\n}"), ("origin_api.rs", "pub fn bridge()", "\n}"),
            ("advice.rs", "pub fn bridge()", "\n}"), ("balance.rs", "pub fn bridge()", "\n}"), ("care.rs", "pub fn bridge()", "\n}"), ("devices.rs", "pub fn bridge()", "\n}"), ("downloads.rs", "pub fn bridge()", "\n}"), ("arm_linux.rs", "pub fn bridge()", "\n}"), ("manager/shares.rs", "pub(crate) fn bridge()", "\n}"), ("logs.rs", "pub fn bridge()", "\n}"), ("setup.rs", "pub fn bridge()", "\n}"), ("power.rs", "pub fn bridge()", "\n}"), ("parts.rs", "pub fn bridge()", "\n}"), ("ups.rs", "pub fn bridge()", "\n}"), ("mirror.rs", "pub fn bridge()", "\n}"), ("updates.rs", "pub fn bridge()", "\n}"), ("vpn_api.rs", "pub fn bridge()", "\n}"), ("snapshots_api.rs", "pub fn bridge()", "\n}"), ("actions_api.rs", "pub fn bridge()", "\n}"), ("requests_api.rs", "pub fn bridge()", "\n}"), ("copies_api.rs", "pub fn bridge()", "\n}"), ("containers.rs", "pub fn router()", "\n}")] {
            let text = &self.0[file];
            let text = &text[text.find(from).unwrap()..];
            for r in text[..text.find(to).unwrap()].split(".route").skip(1) {
                let r = inside(r);
                let path = r.split('"').nth(1).unwrap();
                let mut calls = r[r.find("\",").unwrap() + 2..].trim_start();
                while let Some(open) = calls.find('(') {
                    let method = calls[..open].trim_start_matches('.').trim();
                    // `=>` and `->` would close brackets that nobody opened.
                    let body = arrows(&calls[open..]);
                    let body = inside(&body).to_string();
                    calls = &calls[open + body.len() + 2..];
                    if !["layer", "disable"].contains(&method) {
                        let (handler, file) = self.handler(&body, file);
                        out.push(Route { method: method.to_uppercase(), path: path.into(), handler, file });
                    }
                }
            }
        }
        out
    }

    fn handler(&self, call: &str, file: &str) -> (Handler, String) {
        if let Some(rest) = call.trim().strip_prefix("async |") {
            let (takes, body) = rest.split_once('|').unwrap();
            let status = if body.contains("NO_CONTENT") { 204 } else if ["ask(", "change(", "a.run("].iter().any(|w| body.contains(w)) { 202 } else { 200 };
            return (Handler { status, ..takes_of(takes) }, file.into());
        }
        if call.contains('|') || call.trim().is_empty() {
            return (Handler { status: 200, ..Default::default() }, file.into());
        }
        let (module, name) = call.trim().rsplit_once("::").unwrap_or(("", call.trim()));
        let file = if module.is_empty() { file.to_string() } else { format!("{}.rs", module.trim_start_matches("crate::").replace("::", "/")) };
        let text = &self.0[&file];
        let at = text.find(&format!("async fn {name}(")).unwrap_or_else(|| panic!("{call} is not in {file}"));
        let text = arrows(&text[at..text[at..].find("\n}").unwrap() + at]);
        let takes = inside(&text[text.find('(').unwrap()..]);
        let answer = text[text.find(takes).unwrap() + takes.len()..].split('{').next().unwrap();
        // Uploads create a file.
        let status = if answer.contains("Accepted") || answer.contains("(StatusCode, Json<Value>)") && !text.contains("StatusCode::OK") { 202 }
            else if text.contains("receive(") { 201 }
            else if answer.contains("Json") || !text.contains("NO_CONTENT") { 200 } else { 204 };
        (Handler { status, ..takes_of(takes) }, file)
    }

    /// The type called `name` in `file`, which may come from another one.
    fn find(&self, name: &str, file: &str) -> Type {
        let found = |file: &String| {
            let text = &self.0[file];
            ["struct", "enum"].iter().find_map(|word| Some((text.find(&format!("{word} {name} {{"))?, *word)))
        };
        let good = |file: &String| found(file).is_some_and(|(at, _)| self.0[file][..at].rsplit("\n}").next().unwrap().contains("Deserialize"));
        let near = |f: &str| f != BOXES || ["containers.rs", BOXES].contains(&file);
        let all: Vec<&String> = self.0.keys().filter(|f| near(f) && good(f)).collect();
        let imported = |f: &&&String| {
            // By the end of its path if it is next to `file`, and by the beginning from anywhere else.
            let path = f.trim_end_matches(".rs");
            let module = path.strip_prefix(&format!("{}/", file.trim_end_matches(".rs"))).unwrap_or(path).split('/').next().unwrap();
            self.0[file].split("use ").skip(1).map(|u| u.split(';').next().unwrap()).any(|u| u.contains(&format!("{module}::")) && u.contains(name))
        };
        let from = all.iter().find(|f| **f == file).or_else(|| all.iter().find(imported)).or(all.first().filter(|_| all.len() == 1));
        let from = *from.unwrap_or_else(|| panic!("which {name} does {file} use? {all:?}"));
        let (text, (at, word)) = (&self.0[from], found(from).unwrap());
        // Its comments and attributes are the lines before it.
        let mut begin = text[..at].rfind('\n').map_or(0, |i| i + 1);
        while let Some(line) = text[..begin.saturating_sub(1)].rfind('\n').map(|i| i + 1).filter(|i| ["///", "#["].iter().any(|p| text[*i..].starts_with(p))) {
            begin = line;
        }
        let (about, attributes, _) = dress(&text[begin..]);
        // What is for whoever changes the code.
        let about = about.split_inclusive(". ").filter(|s| !s.contains("Debug")).collect::<String>().trim().to_string();
        let body = inside(&text[at + text[at..].find('{').unwrap()..]);
        if word == "struct" {
            return Type { file: from.clone(), about, shape: Shape::Object(fields(body, &attributes)) };
        }
        // `{ "drive": "x" }` or `{ "witness": { ... } }`: written as an object that has one of them.
        let ones: Option<Vec<_>> = split(body).iter().map(|v| {
            let (about, _, rest) = dress(v);
            let at = rest.find(['(', '{']).filter(|i| rest[*i..].starts_with('('))?;
            Some(format!("/// {about}\n{}: Option<{}>,", renamed(rest[..at].trim(), &attributes), inside(&rest[at..])))
        }).collect();
        if let Some(ones) = ones {
            return Type { file: from.clone(), about: format!("{about} Only one of them.").trim().into(), shape: Shape::Object(fields(&ones.join("\n"), "")) };
        }
        let variants: Vec<_> = split(body).into_iter().map(|v| {
            let (about, own, rest) = dress(&v);
            let (name, inner) = rest.split_once('{').map_or((rest, None), |(n, _)| (n.trim(), Some(inside(&rest[rest.find('{').unwrap()..]).to_string())));
            (quoted(&own, "rename").map_or_else(|| renamed(name.trim(), &attributes), Into::into), about, inner)
        }).collect();
        let shape = match quoted(&attributes, "tag") {
            Some(tag) => Shape::Tagged(tag.into(), variants.into_iter().map(|(n, a, i)| (n, a, fields(&i.unwrap_or_default(), ""))).collect()),
            None => Shape::Words(variants.into_iter().map(|(n, a, _)| (n, a)).collect()),
        };
        Type { file: from.clone(), about, shape }
    }
}

fn arrows(text: &str) -> String {
    text.replace("=>", "==").replace("->", "--")
}

fn takes_of(text: &str) -> Handler {
    let mut h = Handler::default();
    for p in split(text) {
        let Some((_, kind)) = p.split_once(": ") else { continue };
        let inner = || inside(&kind[kind.find('<').unwrap()..]).to_string();
        match kind.split('<').next().unwrap() {
            "Path" => h.path = split(inner().trim_start_matches('(').trim_end_matches(')')),
            "Query" => h.query = Some(inner()),
            "Json" => h.body = Some(inner()).map(|b| b.strip_prefix("Filled<").and_then(|b| b.strip_suffix('>')).map_or(b.clone(), Into::into)),
            "Body" => h.upload = true,
            _ => {}
        }
    }
    h
}

// ---- Writing it ----

/// The types met on the way, and the file of each one.
struct Book<'a> {
    code: &'a Code,
    types: BTreeMap<String, Type>,
}

const LISTS: [&str; 2] = ["Vec", "BTreeSet"];

impl Book<'_> {
    /// How a type is written in JSON, for a program.
    fn schema(&mut self, kind: &str, file: &str) -> Value {
        if let Some((outer, _)) = kind.split_once('<') {
            if outer == "BTreeMap" {
                let value = self.schema(&split(inside(&kind[outer.len()..]))[1], file);
                return json!({ "type": "object", "additionalProperties": value });
            }
            let inner = self.schema(inside(&kind[outer.len()..]), file);
            return match outer {
                "Option" => match inner["type"].as_str() {
                    Some(t) => { let mut v = inner.clone(); v["type"] = json!([t, "null"]); v }
                    None => json!({ "anyOf": [inner, { "type": "null" }] }),
                },
                o if LISTS.contains(&o) => json!({ "type": "array", "items": inner }),
                _ => panic!("{kind} is not known here"),
            };
        }
        match kind {
            "String" | "PathBuf" => json!({ "type": "string" }),
            "Ipv4Addr" => json!({ "type": "string", "format": "ipv4" }),
            "IpAddr" => json!({ "type": "string" }),
            "Hour" => json!({ "type": "string", "pattern": "^([01][0-9]|2[0-3]):[0-5][0-9]$" }),
            "Day" => json!({ "type": "string", "format": "date" }),
            "Days" => json!({ "type": "array", "items": { "type": "integer", "minimum": 1, "maximum": 7 }, "minItems": 1 }),
            "bool" => json!({ "type": "boolean" }),
            "u8" => json!({ "type": "integer", "minimum": 0, "maximum": u8::MAX }),
            "u16" => json!({ "type": "integer", "minimum": 0, "maximum": u16::MAX }),
            "u32" | "u64" | "usize" => json!({ "type": "integer", "minimum": 0 }),
            "Value" => json!({}),
            name => {
                self.learn(name, file);
                json!({ "$ref": format!("#/components/schemas/{name}") })
            }
        }
    }

    fn learn(&mut self, name: &str, file: &str) {
        let t = self.code.find(name, file);
        if let Some(old) = self.types.get(name) {
            assert_eq!(old.file, t.file, "two types are called {name}");
            return;
        }
        let kinds: Vec<String> = match &t.shape {
            Shape::Object(f) => f.iter().map(|f| f.kind.clone()).collect(),
            Shape::Words(_) => vec![],
            Shape::Tagged(_, v) => v.iter().flat_map(|v| v.2.iter().map(|f| f.kind.clone())).collect(),
        };
        let from = t.file.clone();
        self.types.insert(name.into(), t);
        kinds.iter().for_each(|k| drop(self.schema(k, &from)));
    }

    fn object(&mut self, fields: &[Field], file: &str, tag: Option<(&str, &str)>) -> Value {
        let (mut properties, mut required, mut all) = (Map::new(), vec![], vec![]);
        if let Some((tag, value)) = tag {
            properties.insert(tag.into(), json!({ "const": value }));
            required.push(json!(tag));
        }
        for f in fields {
            let mut s = self.schema(&f.kind, file);
            if f.flat {
                all.push(s);
                continue;
            }
            if !f.about.is_empty() {
                s["description"] = json!(f.about);
            }
            properties.insert(f.name.clone(), s);
            if !f.optional {
                required.push(json!(f.name));
            }
        }
        let mut v = json!({ "type": "object", "properties": properties });
        if !required.is_empty() {
            v["required"] = json!(required);
        }
        if all.is_empty() {
            return v;
        }
        all.push(v);
        json!({ "allOf": all })
    }

    fn schemas(&mut self) -> Value {
        let mut out = Map::new();
        for name in self.types.keys().cloned().collect::<Vec<_>>() {
            let t = self.types.remove(&name).unwrap();
            let mut v = match &t.shape {
                Shape::Object(f) => self.object(f, &t.file, None),
                Shape::Words(w) => json!({ "type": "string", "enum": w.iter().map(|w| &w.0).collect::<Vec<_>>() }),
                Shape::Tagged(tag, all) => {
                    let list: Vec<_> = all.iter().map(|(n, about, f)| { let mut v = self.object(f, &t.file, Some((tag, n))); if !about.is_empty() { v["description"] = json!(about); } v }).collect();
                    json!({ "oneOf": list })
                }
            };
            if !t.about.is_empty() {
                v["description"] = json!(t.about);
            }
            self.types.insert(name.clone(), t);
            out.insert(name, v);
        }
        Value::Object(out)
    }

    /// The same for a person.
    fn words(&self, kind: &str) -> String {
        if let Some((outer, _)) = kind.split_once('<') {
            if outer == "BTreeMap" {
                let both = split(inside(&kind[outer.len()..]));
                return format!("for each {}, {}", self.words(&both[0]), self.words(&both[1]));
            }
            let inner = self.words(inside(&kind[outer.len()..]));
            return if outer == "Option" { format!("{inner} or null") } else { format!("list of {inner}") };
        }
        match kind {
            "String" | "PathBuf" => "text".into(),
            "Ipv4Addr" => "IPv4 address".into(),
            "IpAddr" => "IP address".into(),
            "Hour" => "hour, like `08:00`".into(),
            "Day" => "date, like `2030-01-31`".into(),
            "Days" => "list of days, from 1 (Monday) to 7 (Sunday)".into(),
            "bool" => "yes or no".into(),
            "u8" | "u16" | "u32" | "u64" | "usize" => "number".into(),
            "Value" => "anything".into(),
            name => format!("[{name}](#{})", name.to_lowercase()),
        }
    }

    fn rows(&self, fields: &[Field]) -> String {
        let mut out = "| Field | Type | |\n|---|---|---|\n".to_string();
        for f in fields {
            let needed = if f.optional { "" } else { "Required. " };
            let _ = if f.flat { writeln!(out, "| | | The fields of {} |", self.words(&f.kind)) } else { writeln!(out, "| `{}` | {} | {} |", f.name, self.words(&f.kind), format!("{needed}{}", f.about).trim()) };
        }
        out
    }

    fn describe(&self, name: &str) -> String {
        let t = &self.types[name];
        let mut out = format!("\n### {name}\n\n");
        if !t.about.is_empty() {
            let _ = writeln!(out, "{}\n", t.about);
        }
        match &t.shape {
            Shape::Object(f) => out += &self.rows(f),
            Shape::Words(w) => w.iter().for_each(|(n, about)| { let _ = writeln!(out, "- `{n}`{}{about}", if about.is_empty() { "" } else { ": " }); }),
            Shape::Tagged(tag, all) => {
                for (n, about, f) in all {
                    let _ = writeln!(out, "With `\"{tag}\": \"{n}\"`{}{about}\n", if about.is_empty() { "" } else { ": " });
                    if !f.is_empty() {
                        let _ = writeln!(out, "{}", self.rows(f));
                    }
                }
            }
        }
        out.trim_end().to_string() + "\n"
    }
}

fn what(method: &str, path: &str) -> String {
    let key = format!("{method} {path}");
    if let Some((_, text)) = ABOUT.iter().find(|(k, _)| *k == key) {
        return text.to_string();
    }
    let text = match path {
        crate::audit::actions::ELSEWHERE => "ask another node for the route `path`, as if it was asked there".to_string(),
        "/vms/{id}/power/{action}" => {
            let all: Vec<_> = powers().map(|a| format!("`{a}`")).collect();
            format!("change the power of machine {{vm}}: {}", all.join(", "))
        }
        _ => ACTIONS.iter().find(|a| a.method == method && a.path == path).map(|a| a.todo.to_string()).filter(|t| !t.is_empty()).unwrap_or_else(|| panic!("{key} needs a line in ABOUT")),
    };
    let text = text.replace("{vm}", "`id`").replace(['{', '}'], "`").replace("their own", "your own").replace("their ", "your ");
    text[..1].to_uppercase() + &text[1..]
}

fn powers() -> impl Iterator<Item = &'static str> {
    // Restarting has no line of its own in the catalogue: it is told by the general one.
    ACTIONS.iter().filter_map(|a| a.path.strip_prefix("/vms/{id}/power/")).filter(|a| !a.starts_with('{')).chain(["reboot"])
}

fn needs(need: &Need) -> String {
    let role = |r: &Role| match r { Role::Viewer => "Viewer", Role::Operator => "Operator", Role::Administrator => "Administrator" };
    match need {
        Need::Known => "Anyone".into(),
        Need::Session => "Only from the browser".into(),
        Need::Users => "Administrator, only from the browser".into(),
        Need::Some(r) => format!("{}, with what they see", role(r)),
        Need::Person(r) => format!("{}, with what they see, and only from the browser", role(r)),
        Need::Node(r) | Need::FromVm(r) => format!("{} of all", role(r)),
        Need::Create(r) => format!("{} of all, or whoever may create machines in a project", role(r)),
        Need::Here(r) => format!("{} of all. Not from another node", role(r)),
        Need::Vm(r) | Need::Backup(r) => format!("{} of the machine", role(r)),
    }
}

fn written() -> (String, String) {
    let code = Code::read();
    let mut book = Book { code: &code, types: BTreeMap::new() };
    let routes = code.routes();
    let find = |m: &str, p: &str| routes.iter().find(|r| r.method == m && r.path == p).unwrap_or_else(|| panic!("{m} {p} is not in the router"));
    let (mut page, mut paths) = (INTRO.to_string(), Map::new());
    let mut told = 0;
    for (title, starts) in GROUPS {
        let _ = writeln!(page, "\n## {title}\n\n| Route | | Needs | Sends | Answers |\n|---|---|---|---|---|");
        let mine = |p: &str| starts.iter().any(|s| p == *s || p.starts_with(&format!("{s}/")));
        for (method, path, need) in RULES.iter().filter(|(_, p, _)| mine(p)) {
            told += 1;
            let (r, text) = (find(method, path), what(method, path));
            let (h, picture) = (&r.handler, path.ends_with("/screen"));
            let mut op = json!({ "summary": text, "description": format!("Needs: {}", needs(need)), "tags": [title] });
            let mut sends = vec![];
            let names: Vec<_> = path.split('/').filter_map(|p| p.strip_prefix('{')?.strip_suffix('}')).collect();
            let mut parameters: Vec<Value> = names.iter().enumerate().map(|(i, name)| {
                let mut schema = json!({ "type": if h.path.get(i).is_some_and(|k| k.starts_with('u')) { "integer" } else { "string" } });
                if path.contains("/power/") && *name == "action" {
                    schema["enum"] = json!(powers().collect::<Vec<_>>());
                }
                json!({ "name": name, "in": "path", "required": true, "schema": schema })
            }).collect();
            if let Some(q) = &h.query {
                book.learn(q, &r.file);
                sends.push(format!("`?` {}", book.words(q)));
                let Type { shape: Shape::Object(list), file, .. } = book.code.find(q, &r.file) else { panic!("{q} is not a struct") };
                for f in list {
                    parameters.push(json!({ "name": f.name, "in": "query", "required": !f.optional, "description": f.about, "schema": book.schema(f.kind.trim_start_matches("Option<").trim_end_matches('>'), &file) }));
                }
            }
            if let Some(b) = &h.body {
                op["requestBody"] = json!({ "required": true, "content": { "application/json": { "schema": book.schema(b, &r.file) } } });
                sends.push(book.words(b));
            }
            if h.upload {
                op["requestBody"] = json!({ "required": true, "content": { "application/octet-stream": {} } });
                sends.push("the file".into());
            }
            if !parameters.is_empty() {
                op["parameters"] = json!(parameters);
            }
            let (kind, answers) = match (h.status, *path) {
                (202, _) => ("application/json", "`202`, a task"),
                (201, _) => ("", "`201`"),
                (204, _) | (_, "/logout") => ("", "`204`"),
                (_, "/metrics") => ("text/plain", "`200`, text"),
                (_, "/audit/export") => ("application/x-ndjson", "`200`, a file"),
                (_, "/networks/captures/{capture}") => ("application/octet-stream", "`200`, a file"),
                _ if picture => ("image/png", "`200`, PNG"),
                _ => ("application/json", "`200`"),
            };
            let schema = if h.status == 202 { json!({ "$ref": "#/components/schemas/Task" }) } else { json!({}) };
            let status = if answers == "`204`" { 204 } else { h.status };
            let mut good = json!({ "description": if h.status == 202 { "Under way: ask for the task" } else { "Done" } });
            if !kind.is_empty() {
                good["content"] = json!({ kind: { "schema": schema } });
            }
            op["responses"] = json!({ status.to_string(): good, "default": { "$ref": "#/components/responses/Error" } });
            let _ = writeln!(page, "| `{method} {path}` | {text} | {} | {} | {answers} |", needs(need), sends.join(", "));
            // What follows is a whole path, which OpenAPI cannot say.
            if !path.contains("{*") {
                paths.entry(*path).or_insert(json!({}))[method.to_lowercase()] = op;
            }
        }
    }
    assert_eq!(told, RULES.len(), "a route is in no group, or in two");
    assert_eq!(routes.len(), RULES.len());
    page += "\n## What is sent\n\nWhat is not required has a usual value, or is left as it is.\n";
    for name in book.types.keys() {
        page += &book.describe(name);
    }
    let mut schemas = book.schemas();
    assert!(schemas.get("Task").is_none());
    schemas["Task"] = json!({ "type": "object", "required": ["task"], "properties": { "task": { "type": "integer", "description": "For /tasks/{id}" } } });
    let all = json!({
        "openapi": "3.1.0",
        "info": { "title": "Oxhive", "version": env!("CARGO_PKG_VERSION"), "license": { "name": "Apache-2.0", "identifier": "Apache-2.0" }, "description": "Written from the code. Before a route, /at/FINGERPRINT asks another node that this one manages. What a read answers has no schema." },
        "servers": [{ "url": "/api" }],
        "security": [{ "token": [] }],
        "tags": GROUPS.iter().map(|(t, _)| json!({ "name": t })).collect::<Vec<_>>(),
        "paths": paths,
        "components": {
            "securitySchemes": { "token": { "type": "http", "scheme": "bearer" } },
            "schemas": schemas,
            "responses": { "Error": { "description": "It was not done", "content": { "application/json": { "schema": { "type": "object", "properties": { "error": { "type": "string" } } } } } } },
        },
    });
    (page, serde_json::to_string_pretty(&all).unwrap() + "\n")
}

#[test]
fn the_reference_says_what_the_code_does() {
    let (page, all) = written();
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let write = std::env::var_os("OXHIVE_WRITE_DOCS").is_some();
    for (path, text) in [(root.join("../../docs/API.md"), page), (root.join("src/openapi.json"), all)] {
        if write {
            std::fs::write(&path, &text).unwrap();
        }
        let now = std::fs::read_to_string(&path).unwrap_or_default().replace("\r\n", "\n");
        assert!(now == text, "{} is old: run `OXHIVE_WRITE_DOCS=1 cargo test -p oxhive-vm --lib api_docs`", path.display());
    }
}

#[test]
fn every_route_is_in_the_reference() {
    // They are being written, and what was compiled in is the old ones.
    if std::env::var_os("OXHIVE_WRITE_DOCS").is_some() {
        return;
    }
    let page = include_str!("../../../docs/API.md");
    let all: Value = serde_json::from_str(include_str!("openapi.json")).unwrap();
    for (method, path, _) in RULES {
        assert!(page.contains(&format!("| `{method} {path}` |")), "{method} {path} is not in docs/API.md");
        assert!(path.contains("{*") || all["paths"][path][method.to_lowercase()].is_object(), "{method} {path} is not in openapi.json");
    }
    // Every name leads somewhere.
    let mut left = vec![&all];
    while let Some(v) = left.pop() {
        if let Some(r) = v["$ref"].as_str() {
            assert!(all.pointer(&r[1..]).is_some(), "{r}");
        }
        left.extend(v.as_array().into_iter().flatten());
        left.extend(v.as_object().into_iter().flat_map(|o| o.values()));
    }
    // What is easy to read wrong: a card is one of its kinds, and null has to be written.
    assert_eq!(all.pointer("/components/schemas/Access/required"), Some(&json!(["role", "vms"])));
    assert_eq!(all.pointer("/components/schemas/Settings/required"), Some(&json!(["name", "cores", "memory_mib"])));
    assert_eq!(all.pointer("/components/schemas/Network/oneOf").unwrap().as_array().unwrap().len(), 3);
}

#[test]
fn nothing_is_told_of_what_does_not_exist() {
    for (key, _) in ABOUT {
        assert!(RULES.iter().any(|(m, p, _)| format!("{m} {p}") == *key), "{key}");
    }
}
