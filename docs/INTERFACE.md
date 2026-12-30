# The web interface

For whoever changes `crates/oxhive-vm/ui`. It settles disputes: if a change goes against something
here, change this page first, with the reason.

## Who it is for

A person who looks after machines for a living and has this open all day, and the same person at
night with a phone and a machine that does not answer. Both know what a disk is. Neither knows, or
should need to know, what our programs are called.

## Principles

1. **What is wrong comes first, with what to do about it.** Then the machines. What is fine needs few
   words, and what finished well needs none.
2. **Never better than it is known.** "No problems found" and never "Everything is fine". What does not
   answer is shown as it was, with its age. What nobody watches is said to be unwatched.
3. **A signal says what it is.** A mark has a number or a word, and a name for screen readers. Colour
   and shape only reinforce it. Something turned off is not an alarm.
4. **No dead ends.** Each page that cannot do something says why, what still works and the exact next
   step. Each disabled action says what is missing, without a mouse too.
5. **Ask for what only the person knows.** A machine needs a name, a system and a size. Everything else
   has a value that is right for that system, can be seen before accepting, and is one click away.
6. **Words of the person, not of our code.** "Services" and not "modules". The table is below.
7. **Undo is better than asking; asking is better than losing.** A question names what is lost. Typing
   the name is only for what destroys data that has no other copy known here.
8. **Things stay where they were.** The menu does not change with the page, the state or the number of
   machines. Refreshing never moves the focus, the selection or the scroll.
9. **Dense, not crowded.** Rows of 31 px with a mouse and targets of 44 px for a finger. No text to praise
   the product, no picture that says nothing, no frame inside a frame.
10. **Whole with a keyboard, a screen reader, at 200 % and at 375 px.** Motion only where it explains a
    change, and none if the system asks for less.

## Map

One menu, always the same, in groups that are only separated by space:

| Group | Page | What a person does there |
|---|---|---|
| | **Overview** `#/` | Is everything all right? What do I do? Then every machine |
| What machines use | **Storage** | Where disks are, how much is left |
| | **Networks** | Who reaches whom |
| | **Images** | Installation discs, and disks from other platforms |
| Protection | **Backups** | How often, where, restoring |
| | **Availability** | What happens to a machine if its node fails |
| | **Alerts** | What is wrong, who is told |
| The place itself | **Nodes** | Load and services of each node, pairing, cluster |
| | **Users** | People, company account, directory, audit |

Below it are the machines, which can be grouped by node, tag or state, folded and filtered. The count
of each group is always seen, folded or not. On the first screen that list is folded, because the page
is the same list with more in it; it is unfolded on the others, to go from one machine to another. Whoever
folds or unfolds it is remembered, apart for each of the two.

Each machine is in one and only one of: with problems, on, off, template, not known. The counts of the
filters add up to all of them.

Pages that are looked at together are tabs of one entry (`Images`: discs and disk images. `Nodes`: nodes,
placement, cluster, services. `Users`: users, company account, directory, audit). The bar above has the search, what is going
on and the account.

With several nodes, a page about one node says which one, and has the choice in the same place. Going
to another page keeps the node.

### Adding a page

One entry in `ui/pages.js`: its address, its name, its group, who may see it, the function that makes it
and, optionally, `sign(N)`, which returns what a person has to know (`bad`, `warn` or `note`, a title, a
detail and an action); `load(N)` reads what `sign` needs while the page is not open. The menu, the tabs, the search and the first screen come from there. A page is
`{ el, update, stop }`: `update` is called on each refresh and must only touch what changed.

### Marks

One shape for each meaning, the same in the menu, in the tables and in the lists: a disc is on, an empty
circle is off, two bars are paused, a diamond is a problem, a triangle is something to look at, a dashed
circle is not known, and a moving ring is on its way.

The button beside a problem is its cure, or the first step of it ("Free space", "Start"), and "Open" is the
second. If the cure cannot be done now, "Open" is the only one.

### What cannot be done from here

What changes how the node starts (another folder for the backups, a passphrase, listening to other nodes)
is never done from the browser, and passphrases never go through it. `ui/steps.js` gives the exact steps
instead, with the values of the person already in them and a button to copy each one. `off()` is for the
page of a service that is not running: why it matters, what still works, how to turn it on.

### Settings of a machine

Name, tags, note and automatic start change at once. For a running machine the dialog says, before
saving, what else changes now and what waits for its next start, with the reason; its page says what is
waiting, with "Restart now..." and "Forget the change" ([how](RUNNING.md)). Detaching a disk keeps it, in
"Detached disks"; only "Delete" loses it. Tags give no
permission; they are to find, sort and group.

**System** says which one a machine carries, and [one table](SYSTEMS.md) says what is recommended for it. In *New machine* it is filled in from
the disc, and whoever only presses *Create* sees one line with what the machine will have. What a person changed is never replaced; *Back to what is recommended* undoes it.
In the page of a machine there is one plain line, only if something important is far from it, and its button shows what would change before
anything does. It is a suggestion: it is not a notice, it is not counted as a problem, and it can be put away.

### Fields, texts and errors

Beside a box goes its unit, a word or two ("GiB", "cores of the node"). What has to be explained of it goes
below, from side to side, and so does a long explanation in the column of a machine: it is never squeezed
beside a value. What advances has its text in one line and its bar below. A button without a frame is
aligned by its text, because the text is all that is seen of it.

An error stays until somebody closes it: whoever was looking elsewhere would not know that something failed.
Four at most are kept, and the same one is not repeated. Times are written with a clock of 24 hours everywhere.

If the system asks for more contrast, less movement or colours of its own, the page follows it. With colours
of the system there are no grounds, so what only a ground would say (the entry that is chosen, a bar) has a
frame.

### Phones, tablets and larger letters

Sizes are in `rem`, and the widths where the page changes its shape in `em` or `rem`: with larger letters set in the browser all of it grows,
as with a smaller window. Only lines and frames are in points. Safari of an iPhone does not tell the page the size of letters of the system, so
`closer()` in `ui/app.js` asks for it and brings the page closer by as much, up to twice.

The keyboard of a phone covers the page and does not make it smaller. `--seen` is the height that it leaves, and is what to use instead of
`100dvh`; `--below` is what it covers, and `--above` how far down Safari left what is seen. Lying down it leaves
less than a dialog or a screen needs: `.low` then takes away what can wait. A field has letters of 16 px at least for a finger, or Safari enlarges the page when it is touched.
What a browser does not have, as full screen on an iPhone, is not offered.

`packaging/trial/phones.mjs` opens the page in Safari of an iPhone, an iPad and a Mac and in Firefox, over made-up data, and looks for what
leaves the window, does not fit, is small for a finger or has no name ([the workflow](../.github/workflows/phones.yml)). With a Chrome at hand:
`CHROME=... node packaging/trial/phones.mjs chrome FOLDER`.

### Keyboard

Ctrl+K searches machines, pages and actions. The best answer goes first, what was used last wins among
equals, and what loses something is always apart, at the end, and never chosen beforehand. Alt+N is a new
machine and Alt+A the tasks. None of them works while the screen of a machine has the keyboard. In a menu,
the first letters of an entry lead to it.

## Words

| We say | We do not say | |
|---|---|---|
| machine | VM, guest, instance | "guest" only for the system inside |
| node | host, server, hypervisor | |
| shut down / force stop | stop, power off | One asks the system, the other cuts the power |
| restart / reset | reboot | The same difference |
| service | module | The programs of Oxhive on a node |
| installation disc | ISO, media | "ISO" is said once, beside it |
| disk image | appliance, OVA | What was made on another platform |
| location | datastore, storage ID | |
| copy / linked machine | clone, linked clone | |
| second copy | off-site, replica | |
| tasks | activity, jobs, log | What Oxhive is doing and did |
| GiB | MiB for memory | MiB only below 1 GiB |

Buttons say what will happen ("Delete 3 disks"), never "OK" or "Yes". An ellipsis means that something
else is asked before it is done, in a button as much as in a menu; the dialog and its own button do not have it. No exclamation marks, no "please", no "successfully".

## What the common tasks cost

Thirty-one tasks that people really come for, done in a browser on two nodes with real machines by
`packaging/trial/tasks.mjs`, always from the first page. Each has three figures: what is pressed, the
fields that are written and the pages that are gone through. `packaging/trial/tasks.json` has the most
that each one may cost, and the workflow `tasks.yml` fails when one needs more. Whoever makes a task
shorter lowers its figures there.

| Task | Before | Now |
|---|---|---|
| Enter for the first time | 1, 2, 0 | 1, 2, 0 |
| Create a machine with Linux | did not finish | 4, 2, 0 |
| Create a machine with Windows 11 | did not finish | 4, 2, 0 |
| Open the screen of a machine and put a text in it | 3, 1, 1 | 3, 1, 1 |
| Give a machine more memory while it runs | not measured | 3, 1, 1 |
| Make a disk bigger, until its system uses it | 4, 1, 1, and did not say how the system inside uses it | 5, 2, 1 |
| Take a snapshot before an update, and go back | not measured | 8, 1, 1 |
| Make backups by themselves every night | 3, 1, 1 | 3, 1, 1 |
| Get one file back from a backup | 5, 1, 2 | 5, 1, 2 |
| Bring a whole machine back from its backup | 4, 0, 1 | 4, 0, 1 |
| Know why a machine is slow | 1, 0, 1, and nothing said why | 1, 0, 1 |
| Know why a machine has no network | 1, 0, 1, and nothing said why | 1, 0, 1 |
| Know what fills the drive | 3, 0, 1 | 3, 0, 1 |
| Open a port of a machine | not measured | 5, 1, 1 |
| Put a machine in the network of the office | the service was off | 8, 5, 2 |
| Let a colleague use two machines and nothing else | not measured | 5, 4, 1 |
| Add another node | 13, 7, 2 | 9, 2, 2 |
| Move a machine that runs to another node | 3, 0, 0 | 3, 0, 0 |
| Empty a node, to change its memory | 2, 0, 1, and could not with two nodes | 5, 0, 1 |
| Know what happened last night | 2, 0, 2, in three places | 3, 0, 1 |
| Know what will fail soon | 2, 0, 2 | 2, 0, 2 |
| Copy a machine ten times | not measured | 4, 1, 0 |
| Bring a machine from another platform | 5, 0, 2 | 5, 0, 2 |
| Start a container whose data outlives it | the service was off | 3, 2, 0 |
| Update the node, up to where the new version is chosen | not measured | 3, 0, 2 |
| Change the password | 4, 3, 1 | 4, 3, 1 |
| Come back in without the telephone of the second factor | not measured | 6, 2, 1 |
| Read an alert on a telephone and act | the first page did not say it | 1, 0, 0 |
| Undo a mistake: the wrong settings | not measured | 4, 1, 1 |
| Know whether the backups would really work | 4, 0, 1 | 3, 0, 1 |
| Shut everything down in order | 2, 0, 0, and the node itself was not spoken of | 4, 0, 1 |

In the two that create a machine, one press and one field are of a fault in the window: it does not
recognise the system of a disc that is chosen from the computer. The trial says so until it is corrected.

The network of the office and the container are counted with their services on. In a node where nobody
turned them on, that still has to be done first in a terminal, and the page says how.

A button that asked for something says so by itself after 90 ms, with a ring and `aria-busy`, and a second
press meanwhile does nothing: `answered()` in `ui/lib.js` does it for every `btn` and every dialog.
A window that waits for something long says after 3 s that it is being done and that it goes on if the
window is closed. If it fails with the window closed, that is said in the page.

Time budget, on a normal node and network: the first screen useful in 1 s, a click answered within
100 ms (at least by saying that it began), and nothing that waits for a drive or for another node
holds up the rest of the page.

## How it is built

Plain modules, one style sheet, nothing from outside, and `default-src 'self'` as the policy, so no
inline style or script. Text is only inserted as text. Everything uses the public API. Texts are in
English and stay beside the page that shows them.

What it asks for at rest is kept small, because it is open all day and sometimes over a phone:

- The page is given as three files: the page itself, its style and all its modules in one, compressed. Their
  names change with what is in them, so the browser keeps them until then (`src/whole.rs`, `build.rs`).
- With the tab hidden it asks for nothing.
- `api()` keeps the last answers in memory and sends their `ETag`: a list that did not change is a `304`.
  It returns a new object each time, so a page may change what it gets.
- What no page shows is not asked for. Charts ask for their own series, when they are seen.
- Measured with 200 machines whose use was made to change all the time, in kbit/s at rest: 33 (it was
  1183), and with 12 machines 14 (it was 94).
