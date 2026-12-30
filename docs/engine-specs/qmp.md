# QMP: the channel and its checks

**What it is.** The protocol by which programs give orders to a machine that runs: one JSON object for each order, one for each answer, and events in between. Oxhive
uses it for everything, and nearly every test needs it. This page has the channel, what is refused before an order is carried out, and how the program
describes its own orders. What each order does goes in a page of its own.

## Public documents and free files

- RFC 8259 (JSON) and RFC 3629 (UTF-8).
- The free files of QEMU `monitor/qmp.c`, `monitor/monitor.c`, `monitor/qmp-cmds-control.c` (greeting, capabilities, the queue of orders, events and their
  limit of one each second) and `monitor/fds.c` may be taken over. What they settle is not repeated here.
- **The orders, events and types**, with every name, member and default, are not in a document: they are what `query-qmp-schema` answers. `packaging/engine/answers.py` asks
  for them, one file for each architecture, and the writer gets those files. They are data: ours has to give the same answer, except for the names of types,
  which are numbers and mean nothing.

## What is seen

**What it sends.** One object on each line, in ASCII, ended by CR LF. After `,` and `:` there is one space, and none anywhere else. With `pretty=on` in the monitor each member
goes on a line of its own, four spaces for each level. Only the short escapes `\" \\ \b \f \n \r \t`; any other character under 0x20 or from 0x7F up is `\uXXXX`
with capitals, in two halves if it is above 0xFFFF. A byte that is not UTF-8 goes out as `\uFFFD`. Whole numbers in full; the others with up to 17 digits. The order of members means nothing.

**What it takes**, besides what RFC 8259 says:

- Strings also between single quotes, and the escape `\'` in both kinds.
- Orders one after another, with or without a line end between them. An order is taken as soon as its last bracket closes; a value that is not an object or a list, as soon as it is known to have ended: after `null` or a number something else has to come, a line end for example.
- A whole number is kept exactly from -2^63 to 2^64-1. Beyond that it is a number with decimals. `-0` is 0.
- `\u0000` is accepted and is not the end of the string. Characters that Unicode says are not characters, and halves without their other half, are refused.
- A member that is twice in an object is refused.

**What is refused as JSON.** One answer with the class `GenericError`, without `id`:

| | Text |
|---|---|
| A character that cannot be there | `JSON parse error, stray 'WHAT CAME UNTIL HERE'` |
| Two values with something other than `,` between, in an object | `JSON parse error, expected separator in dict` |
| The same in a list | `JSON parse error, expected separator in list` |
| No `:` after a name | `JSON parse error, missing : in object pair` |
| A name that is not a string | `JSON parse error, key is not a string in object` |
| No value where one goes | `JSON parse error, expecting value` |
| A member twice | `JSON parse error, duplicate key` |
| A word that is not `true`, `false` or `null` | `JSON parse error, invalid keyword 'WORD'` |
| An escape that does not exist | `JSON parse error, invalid escape sequence in string` |
| A bad `\u` | `JSON parse error, \uXXXX is not a valid Unicode character` |
| Bad UTF-8 in a string | `JSON parse error, invalid UTF-8 sequence in string` |
| More than 64 MiB in one order | `JSON token size limit exceeded` |
| More than 2,097,152 words, numbers and signs in one order | `JSON token count limit exceeded` |
| More than 1,024 brackets open at once | `JSON nesting depth limit exceeded` |

Only the first fault of an order is told. **After a character that cannot be there** everything is thrown away until a bracket, `:`, `,`, a control character that is not a tab, or
the bytes 0xFE and 0xFF; from there it reads again. So whoever does not know in which state the channel is can send 0xFF, or another control character, and start clean. A line end inside a string is such a character. If the one on which it stops is bad by itself, as 0xFF is, there is another answer with an error.
What was already open is forgotten. After the other faults it reads again from the next character.

## What is refused as an order

In this order, and each with `id` if the object had one, whatever `id` is:

| | Class | Text |
|---|---|---|
| Not an object | `GenericError` | `QMP input must be a JSON object` |
| `execute` or `exec-oob` is not a string | `GenericError` | `QMP input member 'execute' must be a string` |
| Both at once | `GenericError` | `QMP input member 'exec-oob' clashes with 'execute'` (the second one found goes first in the text) |
| `arguments` is not an object | `GenericError` | `QMP input member 'arguments' must be an object` |
| Another member; also `exec-oob` where it was not agreed | `GenericError` | `QMP input member 'NAME' is unexpected` |
| Neither `execute` nor `exec-oob` | `GenericError` | `QMP input lacks member 'execute'` |
| An order that does not exist | `CommandNotFound` | `The command NAME has not been found`. Before the capabilities are agreed, and with `qmp_capabilities` afterwards, there is more text: see `monitor/qmp.c` |
| Turned off | `CommandNotFound` | `Command NAME has been disabled`, and `: WHY` if there is a reason |
| Out of band, and it does not allow it | `GenericError` | `The command NAME does not support OOB` |
| Before the machine is made (`--preconfig`), and it does not allow it | `GenericError` | `The command 'NAME' is permitted only after machine initialization has completed` |

Faults that are found in one pass over the members (rows 2 to 5) are told by the first that turns up; which one is first when there are several is not fixed.

Then its arguments are checked whole, before anything is done. All are `GenericError`. WHERE is the way to the member from the arguments: `a.b[2].c`.

| | Text |
|---|---|
| One that has to be there is not | `Parameter 'WHERE' is missing` |
| One that it does not know | `Parameter 'WHERE' is unexpected` |
| Of another type | `Invalid parameter type for 'WHERE', expected: TYPE`, with `object`, `array`, `string`, `boolean`, `number`, `integer` or `null` |
| Anything but a whole number of 64 bits, where one goes | `Invalid parameter type for 'WHERE', expected: integer`; for one without a sign or a size, `Parameter 'WHERE' expects uint64` |
| One that does not fit in 8, 16 or 32 bits | `Parameter 'NAME' expects uint8_t`, and so on: `int8_t`, `uint16_t`, `int16_t`, `uint32_t`, `int32_t`. Only its own name, not the way to it |
| A word that is not one of the list | `Parameter 'NAME' does not accept value 'WORD'`. Only its own name |

A negative number is accepted where one of 64 bits without a sign goes, and is read as its two's complement. Sizes and whole numbers of QMP are JSON numbers: `"1M"` or `"5"` are of another type.

## The answers

An order without data answers `{"return": {}}`. Orders are answered in the order in which they came, one at a time, except those out of band. All of the machine's answer, `quit` too. In the
guest's agent, `guest-shutdown`, `guest-suspend-disk`, `guest-suspend-ram` and `guest-suspend-hybrid` do not when all goes well.

Classes of error: `GenericError`, `CommandNotFound`, `DeviceNotActive`, `DeviceNotFound`, `KVMMissingCap`. A program may look at the class. The text is for people, but the tests of the disks compare it whole.

## What is said of itself

`query-qmp-schema` gives a list with an object for each order, event and type, each with `name` and `meta-type`:

| `meta-type` | It has also |
|---|---|
| `builtin` | `json-type`: `string`, `number`, `int`, `boolean`, `null`, `object`, `array`, `value` |
| `enum` | `members`: objects with `name` and maybe `features`; and `values`, the same names alone |
| `array` | `element-type`. Its name is that of the element between brackets |
| `object` | `members`: `name`, `type`, `features`, and `default` if it may be left out (always `null`); for one with variants, `tag`, the member that chooses, and `variants`: `case` and `type` |
| `alternate` | `members`: each with a `type`. The type of JSON that comes says which one it is |
| `command` | `arg-type`, `ret-type`, and `allow-oob` only if it is true |
| `event` | `arg-type` |

The names of orders, events and builtin types are their own; the rest are numbers, so that nobody leans on them. An order without arguments or data names an object without members. Anything may have `features`: the words `deprecated` and `unstable`
have a meaning of their own, the others are of each order.

`-compat` changes what is done with what is marked `deprecated` or `unstable`: `deprecated-input` and `unstable-input` take `accept`, `reject` or `crash` (the program aborts); `deprecated-output` and `unstable-output`, `accept` or
`hide`. All begin as `accept`. What is refused: `Deprecated command NAME disabled by policy` with the class `CommandNotFound` for an order, and with `GenericError` for a `parameter` or a `value`; `Unstable ...` likewise. What is hidden is not in the answers and its events are not sent; values of a list of words are not hidden.

## What the tests ask

`qmp-test`:

- The greeting has `version` (`qemu` with `major`, `minor`, `micro`, and `package`) and `capabilities`, whose first word is `oob`.
- Each kind of bad order, before and after agreeing the capabilities, has one answer with its class, and the next good order is answered well.
- An unknown capability is refused.
- With one order waiting (a `blockdev-add` with `blkdebug` whose file of rules is a pipe that nobody writes in yet), one out of band is answered first; the ones in band, even the bad ones, wait for their turn. So opening that file may not stop the reading of the channel.
- With `--preconfig`: `query-commands` and `query-status` (`prelaunch`) answer, `query-cpus-fast` does not; `x-exit-preconfig` makes the machine, the event `RESUME` comes, and it is refused the second time.

`qmp-cmd-test` reads the schema and gives, one by one and each to a new machine `none`, every order that has no compulsory argument and returns something. All have to answer well, except these, whose class it checks:

| Class | Orders |
|---|---|
| `GenericError` | `query-acpi-ospm-status`, `query-hotpluggable-cpus`, `query-hv-balloon-status-report`, `query-vm-generation-id`, `x-query-usb`, `x-query-jit`, `x-query-opcount`, `xen-event-list`; without VNC, `query-vnc` and `query-vnc-servers` |
| `DeviceNotActive` | `query-balloon` |
| `CommandNotFound` | What the program does not have: `query-spice`, `query-replay` without translation, `query-xen-replication-status` |

It does not try `add-fd`, `query-cpu-definitions`, `query-gic-capabilities`, `query-pci`, `x-query-virtio`, the ones of SEV and SGX, nor `query-vcpu-dirty-limit`. **So the number of its cases comes from the
schema**: an order that is missing in ours does not fail, it disappears, and the inventory notices it because it looks for every case by its name.

It also makes and removes an object (`object-add`, `object-del`): without its size, without type, without `id`, twice with the same `id`, with a size that is a string, with a property that does not exist, and
removing one that is not there. All those are `GenericError`; after each one, doing it well works.

## Objects by their name

The orders `object-add`, `object-del`, `qom-list`, `qom-get`, `qom-set`, `qom-list-types`, `qom-list-properties` and `device-list-properties`:

- An `id` is letters, digits, `-`, `.` and `_`, and begins with a letter: `Parameter 'id' expects an identifier`.
- `invalid object type: TYPE`; `object type 'TYPE' isn't supported by object-add`; `object type 'TYPE' is abstract`.
- Twice the same: `attempt to add duplicate property 'ID' to object (type 'container')`.
- `object 'ID' not found`; `object 'ID' is in use, can not be deleted`.
- A path begins with `/`, or is its last part if there is only one: `Path 'PATH' is ambiguous`, or `Device 'PATH' not found` with the class `DeviceNotFound`.
- `Property 'TYPE.NAME' not found`; `... is not readable`; `... is not writable`.
- Types: `Device 'TYPE' not found` or `Class 'TYPE' not found`, `DeviceNotFound`; `Parameter 'typename' expects a non-abstract device type`, or `a QOM type`.

Described from: 2026-12-29, QEMU 10.0.16. Opened: `qobject/json-lexer.c`, `qobject/json-streamer.c`, `qobject/json-parser.c`, `qobject/json-writer.c`, `qapi/qmp-dispatch.c`, `qapi/introspect.json`,
`qapi/compat.json`, `docs/interop/qmp-spec.rst`, `tests/qtest/qmp-test.c`, `tests/qtest/qmp-cmd-test.c`; parts of `qapi/qobject-input-visitor.c`, `qapi/qapi-visit-core.c`, `qapi/qapi-util.c`, `qapi/qmp-registry.c`, `util/unicode.c`; the
texts of error of `qom/*.c`, `system/qdev-monitor.c`. What the running program answers to each kind of bad order is in the file of `x86_64` of `answers.py`, under `talk`: if this page says another thing, that file is right.

## Compared

`packaging/engine/pages.py` asked this of a QEMU 10.0.16 that runs, and it is as this page says:

- each kind of bad JSON and of bad order
- the form of what it sends, and numbers kept
- orders that do not exist, and arguments
- before the capabilities and before the machine is made

The rest was only read. Of weight: out of order (`exec-oob`), the events that are held back, several channels at once, and the orders that no line above names.
