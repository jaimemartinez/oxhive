# The screen of the machines

What a machine shows, in the page, as if one sat in front of it.

## What others do, and what this does

| | Usual web consoles | Here |
|---|---|---|
| Way in | QEMU listens on a port or a socket with a ticket, and a proxy joins it to the browser | QEMU listens nowhere. It is handed one end of a connection that already exists, through its control socket |
| Who speaks to QEMU | Code in the browser, written for any VNC server | Only the server, with limits on all that arrives. The browser gets pictures and nothing else |
| Permission | Checked when it is opened | Checked again every two seconds, also when the machine is on another node: a session that is closed closes its screens |
| From key to picture | What VNC gives: QEMU looks at the screen right after the key, when nothing has changed yet, and again 80 ms later | It is asked to look again while somebody works |
| Slow network | Pictures pile up and the pointer arrives late | A picture is only sent when the ones before are drawn. Quality drops first |
| Keys | By symbol, so `ñ` or AltGr depend on both layouts being the same | By the place of the key |
| Several people | All of them type at once | One has the keyboard; the others look, and ask for it |

## The way of a picture

1. QEMU runs with `-vnc none`. When the first person opens the screen, the server makes a pair of
   sockets and gives one to QEMU with `getfd` and `add_client` (on Windows, `get-win32-socket`).
   Nothing appears on disk or on the network, and the confinement of QEMU does not need any hole.
2. `src/screen/rfb.rs` reads what QEMU says. The guest decides sizes, colours and the shape of the
   pointer, so nothing is reserved before it is checked: 8192 points on a side, 5120 × 5120 in
   all, 256 × 256 for the pointer.
3. `src/screen.rs` keeps the last picture and, for each person, which squares of 64 × 64 they lack.
   What changes twice before it is sent is sent once.
4. `src/screen/encode.rs` makes what each browser needs: what scrolled is copied, a flat square is
   one colour, text and windows go exactly with few colours, and only photographs that move go as
   JPEG. As soon as they stop they are sent again without loss.
5. `src/screen/flow.rs` decides when: it measures how fast pictures get drawn and keeps on the way
   only what the network carries, so that a key does not wait behind old pictures. A film (12 or
   more whole squares that do not stop) has a limit of its own, about 4 Mbit/s: first its quality
   drops, then its pictures become fewer, never below 12 each second for that reason. It is sharp
   again when it stops, and whoever presses a key does not wait for it.
6. In the browser a worker has the connection and the drawing. It checks everything again, because
   the picture may come from another node.

At rest nothing is sent, except a sign of life every 15 seconds. A page that is not seen gets
nothing, and after 30 seconds it closes its connection. When nobody looks, five seconds later the
server leaves QEMU, which stops drawing.

## Keyboard and pointer

Keys travel by the place that they have on the keyboard and the guest applies its own layout. If
the window loses the focus, or the connection, all are released. In full screen the browser also
gives Alt+Tab, Ctrl+W and the Windows key to the machine, where it can (Chrome and Edge, over
HTTPS); the menu "Keys" has them for the rest.

The pointer is drawn by the browser with the shape that the guest says, so it follows the hand
whatever the network does. A guest that wants movements and not positions gets them after a click,
and Esc gives the pointer back.

"Type text" writes a text key by key with the layout that is chosen. If a character does not exist
there, nothing is typed and it says which. Marks such as `~`, which Windows keeps waiting for a
letter and Linux does not, are typed as each system needs. The text is not written in any log.

## Size, clipboard and files

These need a program inside, the one that already exists for SPICE: `spice-vdagent` in Linux, and
the guest tools in Windows. We speak its protocol (`src/screen/tools.rs`) over a port of
virtio-serial of our own. QEMU has a device for it, but a machine that has it cannot be moved to
another node while it runs.

- **Size.** With the VirtIO card the guest is told the size of the window, in real points, so it is
  sharp on dense screens. Desktops that do not follow the card are also told through the agent.
  It is only asked for by itself when that program answers inside: the text screen of Linux loses
  its last rows when it is made smaller. Without it, "The machine takes this size" is in the menu.
  In Windows the driver of the card also needs its helper, `vgpusrv`, which is in the disc of
  drivers but which its installer leaves out. When the size is not taken, the page says so and
  offers to leave a small script on the desktop of the machine, which installs it from that disc.
  Its whole text can be read before. It has been tried in Windows Server 2025.
- **Clipboard.** Text only, 1 MiB at most, and only when somebody presses the button. When something
  is copied inside, the page says so and nothing travels until it is asked for. The audit log has
  the direction and the length (`console.clipboard`), never the text.
- **Files.** Dropped on the screen or chosen, one at a time, 4 GiB at most. The guest says if it
  wants it and why not (no room, locked session, nobody logged in). It is read from the browser at
  the pace at which the guest writes it, so nothing piles up in the server. The name loses its
  folders and whatever could write another line in the message.

There is no path in the other direction for files: a guest cannot start anything. An Android has one, because it is ours at both ends:
see below.

## An Android

It has no program of those: a small one of ours (`packaging/phone`) is sent to its shell through the first console each time that it starts, and speaks
the same protocol, with some words more (`src/screen/phone.rs`).

- **Fingers.** All of them, as fingers, each time that the browser draws, and with the moment in which they moved. Android works out from those moments how fast a list
  is thrown: with the ones in which the messages arrive, those that were held on the way and came together could throw it to the other side. The moment is never in
  the future, before the last one, nor older than 2 s, whatever the browser says (`src/screen/pace.rs`). The mouse is one finger, and its other button is Back. Its wheel is a wheel whose notches are
  told little by little, because most lists jump as much as they are told. In what goes by pages each notch is told whole.
- **Keys.** What is written goes as text and not as keys, so the layout does not matter. A letter with an accent goes as the accent and the letter, and what no keyboard of
  Android has goes through its clipboard, which gets back what it had. Escape is Back, Alt+H Home and Alt+S the recent applications. The left Alt
  is not pressed inside.
- **Clipboard.** Ctrl+V pastes there what the browser gives to the page with that key, and Ctrl+C there also brings the text here. It is what the person asked for with
  that key. At any other time nothing travels, as in the other systems.
- **Files out.** The person asks for the list of its downloads, chooses one, and it comes in pieces of 64 KiB, each one asked for by the page. The machine cannot begin it, nor choose the name
  under which it is asked for. It ends in the downloads of the browser and is never opened. 2 GiB at most. The audit log has `console.taken`, with the name.
- **Turned.** The picture always comes from the same side, and the page turns it.

While somebody uses a machine, QEMU is asked for the next picture without waiting for the last one to be taken (1.5 s after each touch), and an Android that is being looked at is always asked so.
Its films may take 30 pictures each second, and 2 MB/s at 1280 × 720 or 4.5 MB/s at 1920 × 1080 and more, but only when the browser is less than 30 ms away and nothing arrives late.

## Sound

Off, until the machine has a sound card and somebody asks to hear it. QEMU gives it to the server
through the same connection as the screen. It travels as IMA ADPCM, about 390 kbit/s while
something sounds and nothing in silence. Late sound is dropped, not queued. The clock of a
machine may run faster than that of the browser, so with more than 0.1 s in hand it is played up to
6 % faster until it catches up. With a Linux guest it was 29 to 68 ms ahead of the ear, and with
Windows Server 2025, whose sound came 4 % fast, 176 ms at most once it had settled (370 to 400
before that correction).

## Text console

The first serial port of each machine is a text console (`src/serial.rs`): text that can be copied
and searched, with what was written before somebody looked (the last 256 KiB). The page interprets
it with `ui/terminal-core.js`, which only knows how to move, colour and erase. What could write in
the clipboard, answer by itself, change the title or open links is ignored.

A Linux guest shows it if its kernel starts with `console=ttyS0`.

The node sends a ping every 15 seconds, also while the machine writes, and closes the console when nothing has come back for 45. A program of yours has to
answer each ping with what the ping carries, as WebSocket asks: it is how much was sent until there, and no more than 256 KiB are sent ahead of the answers. So who reads slowly is not taken for somebody who left.
When the node closes a console it says why, and the page tells it and connects again.

## The hardware of each system

A new machine gets the card and pointer that suit the system that is chosen: VirtIO for the
current ones, standard for others, and Cirrus with a PS/2 mouse for those from before 2000. A BSD
with BIOS gets the standard card, if its disc is known to be of one: with VirtIO the screen of NetBSD stays black there, and that of GhostBSD is cut. A
machine that already exists keeps what it had until somebody changes it.

What a system lacks is said in one line under its screen. For Windows, the page helps to bring the
disc with drivers and tools: it links to the page of its authors, takes the file from the person
and, with the sum that they published, refuses another one. The server does not download it, because
that page does not want programs, and it is not redistributed here.

## The boot menu

"Start in its boot menu" starts the machine with a firmware that waits 20 seconds, opens the screen
at once and offers one button for the menu.

## On a phone

A tap is a click, a long one is the other button, two fingers scroll or enlarge. The screen takes
all that the keyboard of the phone leaves, and "Larger" fills the height so that text can be read.
What is typed becomes keys of the layout that the machine has. That one is a guess at first: it is
the first of the keys, to change it.

## What is recorded

`console.open`, once per visit and with its length, and `console.input` if something was typed or
clicked, never what. `console.give` when the keyboard changes hands because it was asked for. `console.text`, `console.clipboard` and
`console.file`, with the name and size of the file, and `console.taken`, with the name of one that was taken out of an Android.

## Pictures now and then

If there is no live screen, the page asks for whole pictures about four times a second, as before,
and says why: the machine was started by an older version, or the browser is too old.

## What there is not

- One monitor for each machine: QEMU has more, the page does not show them.
- Images and files from the machine to the person, on purpose: they are ways out for a guest. Only from an Android, one file that the person asks for.
- Films with all their pictures, but in an Android: about 14 each second, on purpose. With twice as many (8 Mbit/s,
  only while nobody touched anything) the first key after a while took 78 ms to be seen, and not
  62. Typing comes first.
- Full screen video: each picture of 1920 x 1080 takes several times longer than one of a window,
  in one processor.

## Numbers

From a key to its pixel, median and 90th percentile, in milliseconds, with a guest in text mode. Before
means whole pictures four times a second. The browser had no graphics card, and server and browser
were in one busy computer.

| Network, back and forth | Before | Now |
|---|---|---|
| no delay | 154 / 273 | 38 / 45 |
| 20 ms | 199 / 319 | 58 / 67 |
| 20 ms, 1 % lost | 212 / 350 | 60 / 72 |
| 80 ms | 312 / 437 | 121 / 129 |
| 80 ms, 1 % lost | 326 / 444 | 115 / 129 |
| no delay, ten screens | 166 / 278 | 37 / 50 |

Text that scrolls: 3.3 pictures per second and 1281 kbit/s before, 30.3 and 92 now. At rest, nothing.
While a film of 640 x 360 plays, a key takes 63 to 80 ms without delay, and 151 to 171 with 80 ms.

JPEG images are made with `jpeg-encoder`: this software is based in part on the work of the
Independent JPEG Group.
