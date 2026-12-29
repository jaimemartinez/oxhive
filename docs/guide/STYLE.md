# How this guide is written and drawn

For whoever writes a chapter or corrects one. The guide has several authors and must read as if it had one.

## A chapter

1. One paragraph: what the reader will be able to do, and what has to be known before, with links.
2. The idea, with a drawing, before any button.
3. A real case, step by step: what to do, what is seen, how to know that it went well.
4. Every function and every setting. The table with all of them goes at the end of the chapter.
5. What goes wrong: the messages that Oxhive really shows, what they mean and what to do.
6. Try it: two or three exercises, with the answer folded in `<details>`.
7. To know more: the technical pages of [docs](../) and the next chapter.

The file is `NN-name.md`, its title is the only line with one `#`, and it has a row in the map, [README.md](README.md).

## Words

- Second person, present, short sentences, one idea in each. No plays on words: every chapter will exist in Spanish.
- The words of the page: machine, node, location, shut down, force stop, restart, reset, installation disc, disk
  image, linked machine, second copy, activity. Sizes in GiB.
- A new word is explained where it first appears, and is also in [91-words.md](91-words.md).
- Buttons and fields as the page writes them, in bold: **New machine…**. One or two words at the beginning of a paragraph
  or of an item may also be bold, when they help to find it. Not in all the paragraphs of a page. Bold is for nothing else in running text.
- A page is called as in the menu, or as its tab: "In **Images**, open the tab **Disk images**". The check knows both.
- What is typed goes in a block with its language (`sh`, `json`). What the computer answers goes in another, `text`, copied and
  not invented. What was cut is marked with `…`.
- Addresses are from `192.0.2.0/24`, `198.51.100.0/24` or `example.com`. People are invented.
- Everything is tried, with the same commands and the same buttons as the reader. A sentence such as "this was not tried" or "this was
  read in the program" is provisional: it is there only until its trial has run and passed, and the chapter is not finished
  while it has one. `packaging/guide_check.py --untried` shows those that are left. What was tried on virtual servers says so.
- No adjectives of advertising, no emoji, no long dashes, no summary that repeats what was just said.

A warning is a quotation that begins with its kind. There are two, and they are few:

```md
> **Careful.** Restoring over a machine replaces its disks.

> **Good to know.** The first copy takes longer than the next ones.
```

## Drawings

A drawing explains one idea. If it needs two, there are two drawings. They are SVG files written by hand, in `img/`, with the number of
their chapter: `21-move-live.svg`.

![Every piece that the drawings of this guide use, with its meaning](img/kit.svg)

[img/kit.svg](img/kit.svg) has all the pieces. Copy from it the whole `<style>` block, without touching it, and only the `<symbol>` and
`<marker>` that the drawing uses. [packaging/guide_check.py](../../packaging/guide_check.py) compares them with the kit, and
`packaging/guide_check.py --style` puts the block of today in every drawing.

### What a colour means

| Colour | Means | Class of a box | Class of an arrow |
|---|---|---|---|
| Blue | What runs: a machine, a container, and its way when it moves | `run` | `go run` |
| Green blue | Data that is kept: a disk, a location, a snapshot, a backup | `keep`, `copy` | `go keep` |
| Purple | What travels: networks and their traffic | `net` | `go net`, `wire` |
| Grey | Iron: nodes, drives, cards | `iron` | |
| White | People, questions, programs, all the rest | `plain` | `go` |
| Green, amber, red | Only a state: well, careful or waiting, failed | | `cut` |

A state always has its mark (circle, triangle, diamond) and a word. A drawing must be understood in black and white.
A dashed border means that it depends on something else, or that it is not there yet. A dashed arrow is something that is asked now and then.

### Measures

- 720 wide, as high as it needs. `viewBox`, `width` and `height` are written.
- The first shape is the sheet: `<rect class="paper" …>`. That is why it reads well on any background.
- Text of 14 px, never smaller and never turned into shapes. Lines of 1.5, corners of 8, of 5 for a box inside another.
- 24 of margin. Boxes in line, with the same space between them.
- A third more room than the English text needs: letters differ in each system, and Spanish is longer.
- Arrows are straight or turn at right angles, and do not cross a text or another arrow.
- `<title>` and `<desc>` inside, with `role="img"`. The description tells what is seen, not that it is a drawing.
- No scripts, no fonts or pictures from outside.

### The four kinds

**How it is.** Parts, and which is inside or on top of which. What carries is below.

![Two machines with a system of their own and a container that uses that of the node, on the hardware](img/00-node.svg)

**What happens in time.** One lane for each place, time to the right with its units.

![A node loses the network, ends its machine between seconds 17 and 20, and another may start it from second 22](img/00-node-lost.svg)

**Decide.** Questions at the left that are answered with yes or no, answers at the right. Four questions at most.

![Two questions that lead to a snapshot, a backup on another drive, or a backup with a copy elsewhere](img/00-snapshot-or-backup.svg)

**Measured.** Only with figures that are already in [docs](../), with what they were measured on. One axis that begins at zero, units
written, the figure on each bar. It compares what the reader can choose: another drive, another network, with the driver or without it.
How an older version did is for the technical pages. The option that is explained goes in blue, and the other in grey. Below the
picture, one line says where the figures come from and what makes them doubtful.

![A key takes 38 ms to be seen without delay in the network, 58 with 20 ms and 121 with 80 ms](img/14-key-to-picture.svg)

From [SCREEN.md](../SCREEN.md#numbers). Server and browser were in one busy computer,
with a guest in text mode.

### Before handing it in

Look at it in light and in dark, at its real size. Look for text that touches a border, a line over a word, and boxes that are almost in
line but not quite.

## Pictures of the page

PNG in `img/`, with the number of the chapter, in light, from a window 1280 wide, cut to what matters and below 200 KB. The machines, people and
addresses in them are invented. The text beside the picture says what to look at: a picture never replaces a step.

## The alternative text

`![…]` says what the picture tells, in one sentence of 20 to 200 letters, for whoever does not see it. Never "image of" nor the name of the file.

## In Spanish

English is written first and is the one that counts. The translation is in `es/`, with the same file names. Pictures of the page are shared; drawings
with words are in `es/img/`, with the same name. When a picture of the page has English words that the reader needs, the text beside it says what they mean.

- Names of buttons stay in English, as in the page, with their meaning the first time: **Shut down** (apagar).
- Under the title of both chapters goes the line that joins them. It is added together with the translation, so that no link
  leads nowhere: `[Español](es/02-first-machine.md)` in one, `[English](../02-first-machine.md)` in the other.
- It has the same titles, pictures, links and commands as the English one, and `packaging/guide_check.py` compares them. A chapter that is not in
  Spanish yet is linked in English, `../10-machines.md`, and the check asks for the change when its translation exists.
- `packaging/guide_check.py --translated 02-first-machine.md` writes in the Spanish chapter from which commit of the English one it was made,
  and a mark of that text. Commit the English text first. The mark decides whether the translation is old, because a commit gets another number when
  it is put on another branch. When the English changes afterwards, the check says it, and does not fail.
- Commands and programs are the same, letter by letter, with their comments in English: those are what was tried. Figures have a point, as in the page: 0.5.
- Second person, with "tú". A warning begins with `**Cuidado.**` or `**Conviene saber.**`. The same word is always translated in the same way:

| English | Spanish |
|---|---|
| machine, node, location | máquina, nodo, ubicación |
| disk (of a machine), drive (of a node) | disco, unidad |
| snapshot, backup | instantánea, copia de seguridad (or copia) |
| start, shut down, force stop | arrancar, apagar, forzar la parada |
| restart, reset | reiniciar, reinicio forzado |
| passkey, log in | llave de acceso, iniciar sesión |
| passphrase, recovery key | frase de contraseña, clave de recuperación |
| second copy, piece (of a backup) | segunda copia, trozo |
| point (of a copy to another site), stretch (of hours) | punto, tramo |
| rehearse, take over | ensayar, tomar el relevo |
| shared folder, drive of blocks | carpeta compartida, unidad de bloques |
| guest agent, host name | agente invitado, nombre de equipo |
