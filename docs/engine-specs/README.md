# Descriptions for whoever writes the engine

Each page here says what a part of QEMU does, seen from outside, so that somebody who has not opened its source can write one that does the
same. [RECORD.md](RECORD.md) has the rules and who read what. What a public document already says is not repeated: the page names the document and its section, and tells
only what QEMU does in another way or what the document leaves open.

## The form

A page is called after the part (`qtest.md`, `ioapic.md`). Its sections, in this order; one with nothing to say is left out:

1. **What it is**, in two or three lines, with what the tests and Oxhive use of it, and what nobody uses.
2. **Public documents**: title, version and section.
3. **What it is made with**: options that a person can give it, by the names that they write in the command line, with their values, what each has by itself, and what is refused and with which words if a test reads them.
4. **What is seen**: registers with their address, width, what they have after a reset and what a read or a write does; messages, their form and their answers; files, their bytes.
5. **States and orders**: what has to happen before what, what is seen in between, what a reset does.
6. **Limits and faults**: the most and the least of everything, and what it does with what is wrong.
7. **What is kept** when the machine moves or sleeps, as facts that have to survive.
8. **What the tests ask**: which tests judge it, and what they look at that is in no document.
9. **Rules to be careful with**: what is easy to do badly, as the rule that ours follows, with the test that would notice. Never what QEMU does badly nor anything that points at the difference: a fault of QEMU is told in private to whoever looks after it, and is not in a page.

Not in a page, ever: code or something that reads as code with other words, names of functions, types, variables or files of QEMU that nobody sees from outside, how it is divided,
in which order it does what nobody can tell from outside, and comments of its source. A number goes in only if it can be seen from outside. When something can be found by asking the
running program, it is found that way, and the page says how.

At the end of the page: `Described from:` with the date, the version and either the files that were opened or `only from outside`. The same goes in RECORD.md.
