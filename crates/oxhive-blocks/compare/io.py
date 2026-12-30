#!/usr/bin/env python3
"""Gives the same commands to the qemu-io of the system and to ours, by turns, and says every difference.

    io.py ORIGINAL OURS [--random N] [--seed N] [--only TEXT] [--without REGEX] [--every]
    io.py ORIGINAL --show [--only TEXT]

Compared are standard output, standard error and the two in one pipe, the status, and what is left in the image: its bytes if it is raw, what is read of
it and its map if it is qcow2. Times and rates are taken off. The faults of the original that ours does not repeat are in KNOWN, by name.
It ends with 1 if there is a difference that is not known, and also if one that is known is no longer seen. Needs qemu-img of the system.
"""

import argparse
import collections
import hashlib
import itertools
import json
import os
import random
import re
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

LARGEST = 2147483136
NUMBERS = """0 1 511 512 1k 1K 1.5k 1.1k 1.9999k 1.0k 1. 1.k .5k 1.5 1.5b 1b 0x200 0X200 0x 0x1k 0x1b 0x1e 0x1.8 -1 -0 +512 9e 8e 7e 7.9e 08 010 k 1kk 1kb 1KiB 1e3 1e
1m 0.5m 1g 1t 1p 0.0001k 1.0000001k 9223372036854775807 9223372036854775808 18446744073709551615 18446744073709551616 99999999999999999999999 9223372036854774784
nan inf 1x 1,5k 1_0 \t512 512\t 0b11 2147483136 2147483137 2147483648 2g 1023 1025 1048575 1048576 1048577""".replace("\n", " ").split(" ")
NUMBERS = [n.replace("\\t", "\t") for n in NUMBERS]
PATTERNS = ["0", "1", "255", "256", "-1", "+5", "0xff", "0x100", "0XaB", "010", "08", "0", "1k", "x", "0x", "1.5", "\t7", "7\t", "99999999999999999999", "-0"]

# Name, its other name, and arguments that are right for an image of 1 MiB.
COMMANDS = [
    ("abort", None, ""), ("aio_discard", None, "0 64k"), ("aio_flush", None, ""), ("aio_read", None, "0 4k"), ("aio_write", None, "0 4k"),
    ("alloc", "a", "0"), ("break", None, "read_aio A"), ("close", "c", ""), ("discard", "d", "0 64k"), ("flush", "f", ""), ("help", "?", ""),
    ("info", "i", ""), ("length", "l", ""), ("map", None, ""), ("open", "o", "disk"), ("quit", "q", ""), ("read", "r", "0 4k"), ("readv", None, "0 4k"),
    ("remove_break", None, "A"), ("reopen", None, ""), ("resume", None, "A"), ("sigraise", None, "0"), ("sleep", None, "0"), ("truncate", "t", "1m"),
    ("wait_break", None, "A"), ("write", "w", "0 4k"), ("writev", None, "0 4k"), ("zone_append", "zap", "0 4k 4k"), ("zone_close", "zc", "0 64k"),
    ("zone_finish", "zf", "0 64k"), ("zone_open", "zo", "0 64k"), ("zone_report", "zrp", "0 1"), ("zone_reset", "zrs", "0 64k"),
]
OPTIONS = {
    "read": "bCpqrv", "readv": "Cqrv", "write": "bcCfnpqruz", "writev": "Cfqr", "aio_read": "Ciqrv", "aio_write": "Cfiqruz", "discard": "Cq", "aio_discard": "Cq",
}


class Case(collections.namedtuple("Case", "image args stdin")):
    def __str__(self):
        text = f"[{self.image}] " + " ".join(repr(a) if re.search(r"[^\w./=-]", a) or not a else a for a in self.args)
        return text + (f" < {self.stdin!r}" if self.stdin is not None else "")


def of(image, *commands, start=()):
    """The commands with -c, in a program with `disk` open."""
    args = [*start]
    for command in commands:
        args += ["-c", command]
    return Case(image, (*args, "-f", image.split("-")[0], "disk") if image else tuple(args), None)


def typed(image, text):
    return Case(image, ("-f", image.split("-")[0], "disk") if image else (), text if isinstance(text, bytes) else text.encode())


def counted():
    """Every command with every number of arguments."""
    for name, other, right in COMMANDS:
        for n in (*range(7), 25):
            if name not in ("wait_break", "sigraise") or n != 1:
                yield of("raw", " ".join([name] + ["0"] * n), "length")
        yield of("", f"{name} {right}".strip(), "sleep 0")
        yield of("", " ".join([name] + ["0"] * 9))
        if name not in ("wait_break",):
            for each in filter(None, (name, other)):
                for image in ("raw", "qcow2"):
                    yield of(image, f"{each} {right}".strip(), "read 0 512")
                    yield of(image, f"{each} {right}".strip(), "read 0 512", start=["-r"])


def optioned():
    for name, _, right in COMMANDS:
        if name in ("wait_break", "help", "sigraise", "abort"):
            continue
        for bad in ("-x", "--", "--foo", "-", "-P", "-1", "-é"):
            yield of("raw", f"{name} {bad} {right}".strip())
            yield of("raw", f"{name} {right} {bad}".strip())
    for name in OPTIONS:
        for tail in ("-P", "-qP", "-P0xcd", "-P 0xcd", "-qP0xcd", "-qP 0xcd", "-- -P"):
            yield of("raw", "write 0 64k", f"{name} 0 4k {tail}", "read -v 0 32")
    for tail in ("-s", "-l", "-s 1", "-l 1", "-P 1 -s 1", "-P 1 -l 1", "-P 1 -s 1k -l 1k", "-P 1 -s 4k", "-P 1 -s 5k", "-P 1 -s 1k -l 4k", "-P 0 -s 1k -l 4k",
                 "-P 1 -l 0", "-P 1 -s x", "-P 1 -l x", "-P 0 -l 5k", "-P 0 -l 9e", "-s x -P x", "-P x -s x", "-P 0xcd -s 1k", "-P 0xcd -s 1k -l 1", "-l 5k", "-P 1 -s -1"):
        yield of("raw", "write 1k 1k", f"read {tail} 0 4k")
        yield of("raw", "write 1k 1k", f"read -v {tail} 0 40")


def numbered():
    for n in NUMBERS:
        for line in ("read {} 512", "read 0 {}", "read -- {} 512", "readv {} 512", "readv 0 512 {}", "write {} 512", "write 0 {}", "writev 0 {}", "discard {} 512", "discard 0 {}",
                     "write -z 0 {}", "write -zn 0 {}", "write -zn {} 512", "alloc {}", "alloc 0 {}", "sleep {}", "zone_report {} 1", "zone_report 0 {}", "zone_open {} 1",
                     "zone_open 0 {}", "zone_append {} 1", "zone_append 0 {}", "aio_read 0 {}", "aio_write 0 {}", "aio_discard 0 {}", "read -b 0 {}", "read -b {} 512", "write -c 0 {}"):
            if not (line.startswith("sleep") and re.fullmatch(r"\s*\+?\d{4,}\s*", n)):
                yield of("raw", line.format(n))
        yield of("raw", f"truncate {n}", "length")
        yield of("qcow2", f"truncate {n}", "length")
        yield of("raw", f"sigraise {n}" if n not in ("512", "1", "0x1") else "length", "length")
    for n in ("x", "65", "66", "64", "15", "2", "6", "9", "34"):
        yield of("raw", "write 0 512", f"sigraise {n}", "length")
    for p in PATTERNS:
        for line in ("read -P {} 0 512", "write -P {} 0 512", "readv -P {} 0 512", "writev -P {} 0 512", "aio_read -P {} 0 512", "aio_write -P {} 0 512"):
            yield of("raw", line.format(p), "read -v 0 16")
    for size in (0, 1, 1023, 1024, 1536, 1025, 1048575, 1048576, 2**30 - 1, 2**30, 2**30 + 2**20, 2**30 + 2**19, 2**40 - 1, 5 * 2**40 + 2**30, 2**43 + 512):
        yield of("raw", f"truncate {size}", "length", "alloc 0", "map")


def combined():
    """The options of a transfer by twos and threes: which complaint comes first."""
    for name, letters in OPTIONS.items():
        for n in range(1, 4):
            for some in itertools.combinations(letters + ("P" if name.startswith(("read", "write")) else ""), n):
                flags = " ".join("-P 3" if c == "P" else f"-{c}" for c in some)
                yield of("qcow2", f"{name} {flags} 64k 64k", "aio_flush", "read -v 64k 32")
                if n == 2:
                    yield of("raw", f"{name} {flags} 100 100")
                    yield of("raw", f"{name} {flags} x y")
                    yield of("raw", f"{name} {flags} 0 3g")
                    yield of("raw", f"{name} {flags} 0")
    for flags in ("", "-z", "-P 1", "-c", "-b", "-r", "-z -r"):
        for file in ("source", "nothere", "empty", "."):
            yield of("raw", f"write {flags} -s {file} 512 4k", "read -v 512 32", "read -v 4k 32")
    yield of("raw", "write -s source 0 3", "write -s source 100 11", "read -v 0 128")


def edges():
    for image, end in (("raw", 2**20), ("raw-odd", 1000), ("qcow2", 2**20), ("qcow2-backed", 2**20)):
        for name in OPTIONS:
            for at, n in ((end - 512, 512), (end - 512, 513), (end, 0), (end, 1), (end + 1, 0), (end + 4096, 512), (0, end), (0, end + 1), (0, 0), (end - 1, 1), (end + 23, 1), (100, 1)):
                yield of(image, f"{name} {max(at, 0)} {n}", "aio_flush", "length", "map")
        for line in ("alloc 0", f"alloc 0 {end}", f"alloc 0 {end * 2}", f"alloc {end}", f"alloc {end} 1k", f"alloc {end * 2} 1k", f"alloc {end - 1} 5", "alloc 1 1", "alloc 100k 100k", "map", "info", "length"):
            yield of(image, line)
            yield of(image, "write 128k 64k", "write -z 256k 64k", "discard 128k 32k", line)
        yield of(image, "read -v 0 40", "read -v 5 16", "read -v 5 17", f"read -v {end - 20} 20", "read -v 3 0")
        yield of(image, "write -P 65 0 100", "write -P 9 100 5", "read -v 90 30", "readv -v 90 3 30 1")
    for mode in ("off", "metadata", "falloc", "full", "x", ""):
        for image in ("raw", "qcow2"):
            yield of(image, f"truncate -m {mode} 2m", "length", "map")
    yield of("raw", "truncate -m full")
    yield of("raw", "truncate 2m 3m")
    yield of("raw", "write 1m 512", "truncate 512k", "length", "truncate 1m", "read -P 0 512k 512k", "write 1m 0")


def started():
    lists = """-h|-V|--help|--version|-x|--foo|--n|--no|--cm|--cmd|--cmd=length|--cmd length|-c|-c length|--read-only=1|-d x|-d ignore|-d off|-d unmap|-d on|-i x|-i threads|-i native|-k
-t x|-t none|-t off|-t directsync|-t writeback|-t unsafe|-t writethrough|-n|-m|-C|-C -r|-U|-U -r|-s|-r|-f|-f nothere|-T|--image-opts|--object|--object x|--object nothere,id=a
--object secret|--object secret,id=a,data=b|-rn|-rnc length|-crn|-t=none|--cache none|--cache=none|--aio=x|--discard=x|--format=raw|--form raw""".replace("\n", "|").split("|")
    for line in lists:
        words = tuple(line.split(" "))
        last = ("-c", "write 0 4k", "-c", "read -v 0 16")
        yield Case("raw", (*words, *last), None)
        yield Case("raw", (*words, *last, "disk"), None)
        yield Case("raw", ("disk", *last, *words), None)
        yield Case("raw", (*words, *last, "nothere"), None)
    for args in (("a", "b"), ("disk", "disk"), ("",), (".",), ("-f", "qcow2", "disk"), ("--", "-x"), ("disk", "--", "-c")):
        yield Case("raw", ("-c", "length", *args), None)
    for name in ("disk", "driver=raw,file.filename=disk", "driver=raw,file=disk", "driver=raw,file.driver=file,file.filename=disk", "file.filename=nothere", "driver=x,file.filename=disk",
                 "driver=raw", "", "x=y", "driver=raw,file.filename=disk,x=y", "driver=raw,file.filename=disk,read-only=on", "driver=raw,file.filename=disk,force-share=on"):
        for first in ((), ("-r",), ("-U", "-r"), ("-f", "raw"), ("-t", "none")):
            yield Case("raw", ("--image-opts", *first, "-c", "write 0 4k", "-c", "info", name), None)
    yield Case("raw", ("-c", "length", "json:{\"driver\":\"raw\",\"file\":{\"driver\":\"file\",\"filename\":\"disk\"}}"), None)


def opened():
    for line in ("disk", "-r disk", "-s disk", "-n disk", "-C disk", "-k disk", "-U disk", "-rU disk", "-t x disk", "-i x disk", "-d x disk", "-t none disk", "-i threads disk", "-d off disk",
                 "nothere", "", "-o driver=raw disk", "-o driver=raw,file.filename=disk", "-o driver=raw -o file.filename=disk", "-o driver=raw -o driver=qcow2 disk", "-o x=y disk", "-o x disk",
                 "-o read-only=on disk", "-r -o read-only=off disk", "-o", "disk disk", "-x disk", "-o driver=qcow2 disk"):
        yield of("", f"open {line}".strip(), "write 0 512", "info", "close", "length")
        yield Case("raw", ("--image-opts", "-c", f"open {line}".strip(), "-c", "info"), None)
        yield of("raw", f"open {line}".strip(), "length")
        yield Case("raw", ("-c", "close", "-c", f"open {line}".strip(), "-c", "length", "-f", "raw", "disk"), None)
        yield Case("raw", ("-c", f"open {line}".strip(), "-c", "write 0 512", "-c", "length", "-c", "info"), None)
    for line in ("", "-r", "-w", "-rw", "-r -r", "-c x", "-c none", "-c writeback", "-c unsafe", "-o x=y", "-o read-only=on", "-r -o read-only=on", "-o driver=qcow2", "-o driver=raw",
                 "-c none -o cache.direct=on", "-o cache.direct=on", "-o cache.writeback=off", "-o cache.no-flush=on", "x", "-x", "-o", "-c", "-o x", "-o detect-zeroes=on"):
        for image in ("raw", "qcow2"):
            for start in ((), ("-r",)):
                yield of(image, "write 0 4k", f"reopen {line}".strip(), "write 4k 4k", "read 0 8k", "reopen -w", "write -P 1 0 4k", "reopen -r", "read -v 0 16", start=start)
    yield of("raw", "aio_write 0 64k", "reopen -r", "read -P 0xcd 0 64k")
    # Options of what is below, and what stays of one `reopen` in the next.
    for image in ("raw", "qcow2", "qcow2-backed"):
        for line in ("driver=file", "driver=raw", "driver=x", "node-name=a", "filename=disk", "filename=other", "x=y", "cache.direct=on", "read-only=on", "locking=off"):
            for child in ("file", "backing", "file.file", "backing.file"):
                yield of(image, f"reopen -o {child}.{line}", "write 0 4k", "read -v 0 16")
        yield of(image, "reopen -o node-name=a", "write 0 4k")
        yield of(image, "reopen -o cache.direct=on", "reopen", "read 0 100", "reopen -o cache.no-flush=on", "write 0 100", "reopen -c writeback", "reopen", "write 0 512")
    for line in ("lazy-refcounts=on", "lazy-refcounts=x", "overlap-check=all", "overlap-check=x", "cache-size=1M", "l2-cache-size=x", "discard=unmap", "discard=x", "x=y,lazy-refcounts=on"):
        yield of("qcow2", f"reopen -o {line}", "write 0 4k", "reopen", "write 64k 4k")
    yield of("raw", "aio_write 0 64k", "close")
    yield of("raw", "aio_write 0 64k")


def typed_in():
    for text in ("", "\n", "length", "length\n", "\n\nlength\n   \n", "  length  \nread   0    512\n", "read\t0 512\n", "length\r\n", "quit\nlength\n", "q x y\nlength\n", "nope\nlength\n", "NOPE\n",
                 "read 0\nread 0 4k\n", "read 0 512 " + "x" * 2000 + "\nlength\n", " " * 1022 + "length\nlength\n", " " * 1020 + "length\n", "length" + " " * 1100 + "length\n", b"length\0 x\nlength\n",
                 "write 0 4k\nread -v 0 32\nread 1m 1\nlength\n", "aio_write 0 4k\naio_flush\nlength\n", "help nope\nhelp\nhelp read write\n", "'length'\n", "\"read\" 0 1\n", "close\nlength\nclose\n",
                 "read -v 0 5000\nread -v 0 60000\nnope\nread x 1\n", "?\n", "sleep 1\nlength"):
        yield typed("raw", text)
        yield typed("", text)
    yield Case("raw", ("-f", "raw", "-c", "length", "disk"), b"map\n")
    # More than what the C library keeps before it writes.
    for n in (500, 1000, 1007, 1008, 2000, 40000):
        yield of("raw", f"read -v 0 {n}", "nope", "read x 1", f"read -v 0 {n}", "nope")
    yield of("raw", *["read 0 512", "nope"] * 60)
    yield of("raw", *["read x 512", "nope", "length"] * 90)


def sent():
    for lines in (["aio_write 0 64k", "aio_flush", "read -P 0xcd 0 64k"], ["aio_write -P 1 0 64k", "aio_flush", "aio_read -P 2 0 64k", "aio_flush", "length"], ["aio_read 0 64k", "length"],
                  ["aio_read 2m 64k", "length"], ["aio_write 2m 64k", "aio_flush", "length"], ["aio_discard 2m 64k", "length"], ["aio_read -v 0 32", "aio_flush"], ["aio_read -qv 0 32"],
                  ["aio_write -z 0 1m", "aio_flush", "map"], ["aio_write -zu 0 1m", "aio_flush", "map"], ["aio_write -z 0 1k 1k"], ["aio_write -u 0 1k"], ["aio_write -z -P 5 0 1k", "aio_flush"],
                  ["aio_write -i 0 1k"], ["aio_read -i"], ["aio_read -x -i 0 1"], ["aio_read -i -x 0 1"], ["aio_write -P 300 -i 0 1"], ["aio_discard 0 1m", "aio_flush"],
                  ["aio_write 0 4k 8k 1k", "aio_flush", "map"], ["aio_read 0 4k", "sleep 100", "length"], ["aio_read 0 4k", "nope", "read 0 512"], ["aio_read 0 4k", "flush", "length"]):
        for image in ("raw", "qcow2"):
            yield of(image, *lines)
            yield of(image, *lines, start=["-r"])
            yield typed(image, "\n".join(lines) + "\naio_flush\nlength\n")


def debugged():
    start = ["--image-opts"]
    for name in ("driver=raw,file.driver=blkdebug,file.image.driver=file,file.image.filename=disk",):
        def debug(*commands, options=""):
            args = [x for c in commands for x in ("-c", c)]
            return Case("raw", (*start, *args, name + options), None)
        yield debug("break write_aio A", "aio_write 0 64k", "wait_break A", "length", "resume A", "aio_flush", "read -P 0xcd 0 64k")
        yield debug("break write_aio A", "aio_write 0 64k", "wait_break A", "remove_break A", "aio_flush")
        yield debug("break write_aio A", "aio_write 0 64k", "wait_break A", "aio_read 128k 4k", "sleep 50", "remove_break A", "aio_flush")
        yield debug("break nothere A")
        yield debug("resume A", "remove_break A")
        for event, line in (("write_aio", "write 0 4k"), ("read_aio", "read 0 4k"), ("flush_to_disk", "flush"), ("flush_to_disk", "write 0 4k"), ("pwritev_zero", "write -z 0 64k")):
            for error in (5, 28):
                for once in ("on", "off"):
                    more = f",file.inject-error.0.event={event},file.inject-error.0.errno={error},file.inject-error.0.once={once}"
                    yield debug(line, line, "length", options=more)
                    yield debug("reopen -c writeback", line, "write 0 512", options=more)


def drawn(dice):
    """A run of commands, most of them right."""
    image = dice.choice(["raw", "raw-odd", "qcow2", "qcow2", "qcow2-backed", "qcow2-small"])

    def place():
        return dice.choice([0, 512, 4096, 65536, 65535, 100, 2**20 - 512, 2**20, dice.randrange(2**20), dice.randrange(2048) * 512])

    def size():
        return dice.choice([0, 1, 512, 4096, 65536, 65537, 131072, dice.randrange(2**18), dice.randrange(512) * 512])

    def one():
        name = dice.choice([*OPTIONS, "read", "write", "write", "read", "alloc", "map", "truncate", "flush", "aio_flush", "length", "reopen", "any"])
        if name == "any":
            return dice.choice([f"read {dice.choice(NUMBERS)} {dice.choice(NUMBERS)}", f"write -P {dice.choice(PATTERNS)} 0 512", "nope", "", "read", "write 0 0 0 0 0 0"])
        if name in OPTIONS:
            flags = [f"-{c}" for c in OPTIONS[name] if c not in "bpi" and dice.random() < 0.15]
            if name.startswith(("read", "write", "aio_read", "aio_write")) and "-z" not in flags and dice.random() < 0.6:
                flags += ["-P", str(dice.randrange(4))]
            sizes = [size() for _ in range(dice.choice([1, 1, 2, 5]) if name in ("readv", "writev", "aio_read", "aio_write") else 1)]
            parts = [*flags, str(place()), *map(str, sizes)]
            if dice.random() < 0.1:
                parts = [str(place()), *map(str, sizes), *flags]
            return " ".join([name, *parts])
        if name == "alloc":
            return f"alloc {place()} {size()}"
        if name == "truncate":
            return f"truncate {dice.choice([2**20, 2**21, 2**19, dice.randrange(2**12) * 512])}"
        if name == "reopen":
            return "reopen " + dice.choice(["-r", "-w", "-c none", "-c writeback", "-c writethrough"])
        return name

    commands = [one() for _ in range(dice.randrange(1, 14))]
    # What is sent without waiting may be done in any order: here nothing else touches the disk until it ends.
    commands = [c for line in commands for c in ([line, "aio_flush"] if line.startswith("aio_") else [line])]
    if dice.random() < 0.3:
        return typed(image, "\n".join(commands) + "\n")
    start = [o for o in ("-s", "-n", "-m", "-C", "-r") if dice.random() < 0.08]
    return of(image, *commands, start=start + ([] if dice.random() < 0.7 else ["-t", dice.choice(["none", "writeback", "unsafe", "directsync"])]))


def near(a, b):
    """The same two outputs in one, with each line of the errors less than 300 bytes from its place."""
    places = []
    for one in (a, b):
        rest, found, at = one.joined, [], 0
        for line in one.err.splitlines(True):
            at = rest.find(line, at)
            if at < 0:
                return False
            found.append(at)
            rest = rest[:at] + rest[at + len(line):]
        places.append((rest, found))
    return places[0][0] == places[1][0] == a.out and all(abs(x - y) < 300 for x, y in zip(places[0][1], places[1][1]))


# Name, what it is, and whether a pair of answers (original, ours) of a case shows it.
KNOWN = [
    ("letters", "of an option that is not in ASCII the original says only the first byte", lambda case, a, b: "-é" in str(case) and a.status == b.status and a.image == b.image),
    ("registered", "the original stops by an assertion when memory is registered twice", lambda case, a, b: a.status == -6 and b.status in (0, 1) and "aio_" in str(case)),
    ("many zones", "the original asks for memory for as many zones as it is told, and dies", lambda case, a, b: a.status == -5 and "zone_report" in str(case)),
    ("signal 65", "there is no such signal, and the original does not say it", lambda case, a, b: "sigraise 65" in str(case) and a.status == 0 and b.status == 1),
    ("zeros of a byte", "aio_write -z ignores -P in the original", lambda case, a, b: b"-z and -P cannot be specified" in b.out and b"-z and -P" not in a.out),
    ("last flush", "when the flush of the close failed the original of Debian says nothing, and that of 10.0.16 ends with 0", lambda case, a, b: b"Failed flush for" in b.err and a.err == re.sub(rb"qemu-io: Failed flush for [^\n]*\n", b"", b.err) and (a.out, a.image) == (b.out, b.image)),
    ("zone options", "zone_append does not say that an option is wrong in the original, and may print a null", lambda case, a, b: "zone_append" in str(case) and b"option" in b.err),
    ("either order", "a request that nobody waits for, and the next one, may end in any order", lambda case, a, b: "aio_" in str(case) and sorted(a.out.replace(b"qemu-io> ", b"").split(b"\n")) == sorted(b.out.replace(b"qemu-io> ", b"").split(b"\n")) and (a.err, a.status, a.image) == (b.err, b.status, b.image)),
    ("assertion", "the original stops by an assertion with many pieces that are not aligned", lambda case, a, b: b"Assertion" in a.err and a.status == -6 and b.status in (0, 1)),
    ("temporary layer", "the original cannot open again the file without a name of -s", lambda case, a, b: re.search(rb"Could not open '[^']*/vl\.", a.err) and "'-s'" in repr(case.args)),
    ("odd size", "the original does not go to cache.direct=on with a file that is not of whole sectors", lambda case, a, b: b"without 'resize': Image size is not a multiple of request alignment" in a.err),
    ("old bytes", "what was cut off a cluster comes back in the original when the disk grows again, and is zeros in ours", lambda case, a, b: str(case).count("truncate ") > 1 and case.image.startswith("qcow2") and a[:4] == b[:4]),
    ("half of the zeros", "write -z -n that fails has already changed whole clusters in the original", lambda case, a, b: re.search(r"write [^'\\]*-n", str(case)) and case.image.startswith("qcow2") and a[:4] == b[:4]),
    ("nothing copied", "with -C the original brings a cluster for a read of 0 bytes", lambda case, a, b: "'-C'" in repr(case.args) and re.search(r"read[^'\\]* 0(?:'|\\| -)", str(case)) and a[:4] == b[:4]),
    ("length of the times", "where the output is cut depends on how many letters the rates before have", lambda case, a, b: (a.out, a.err, a.status, a.image) == (b.out, b.err, b.status, b.image) and len(a.out) > 2500 and near(a, b)),
    ("no size", "truncate without a size complains of -m in the original", lambda case, a, b: b"the size is missing" in b.out),
]

# The lines of use, the help and the version are our own.
NAMES = "|".join(re.escape(n) for name, other, _ in COMMANDS for n in (name, other) if n)
OWN_TEXT = [
    (re.compile(rf"^((?:qemu-io> )*)(?:{NAMES})(?: [^\n]*)? -- [^\n]*\n".encode(), re.M), rb"\1USE\n"),
    (re.compile(rb"^Usage: qemu-io .*", re.M | re.S), b"HELP\n"),
    (re.compile(rb"^qemu-io version [^\n]*\n(?:Copyright [^\n]*\n)?", re.M), b"VERSION\n"),
]
HELP = re.compile(r"(?:^|['\\n ])(?:help|\?) \w")


def clean(text, case):
    text = re.sub(rb"[0-9]+ ops; [0-9:.]+(?: sec)? \([^()\n]*/sec and [0-9.inf]+ ops/sec\)", b"X ops; TIME", text)
    text = re.sub(rb"^((?:qemu-io> )*[0-9]+),1,[0-9]+:[0-9]{2}:[0-9]{2}\.[0-9]{2},[0-9.inf]+,[0-9.inf]+$", rb"\1,1,TIME", text, flags=re.M)
    for own, name in OWN_TEXT:
        text = own.sub(name, text)
    text = re.sub(rb"'#block[0-9]+'", b"'#blockN'", text)
    # What is said of one command has no end that can be seen.
    return text.replace(b"qemu-io> ", b"").partition(b"USE\n")[0] if HELP.search(str(case)) else text


Answer = collections.namedtuple("Answer", "out err joined status image")


def run(program, args, stdin, folder, joined, limit=10):
    """Standard output, standard error and the status, which is None if it did not end."""
    try:
        done = subprocess.run(["qemu-io", *args], executable=program, cwd=folder, input=stdin if stdin is not None else b"", stdout=subprocess.PIPE,
                              stderr=subprocess.STDOUT if joined else subprocess.PIPE, timeout=limit, env={"PATH": "/usr/bin:/bin", "LC_ALL": "C.UTF-8", "TMPDIR": str(folder)})
    except subprocess.TimeoutExpired as late:
        return late.stdout or b"", late.stderr or b"", None
    return done.stdout, done.stderr or b"", done.returncode


class Images:
    def __init__(self, folder):
        self.folder = folder
        folder.mkdir()
        dice = random.Random(1)
        (folder / "raw").write_bytes(bytes(2**20))
        (folder / "raw-odd").write_bytes(dice.randbytes(1000))
        (folder / "base").write_bytes(dice.randbytes(2**20))
        (folder / "source").write_bytes(b"0123456789abcdef-")
        (folder / "empty").write_bytes(b"")
        self.make("qcow2", "1M")
        self.make("qcow2-small", "-o", "cluster_size=4k", "1M")
        self.make("qcow2-backed", "-b", "base", "-F", "raw", "1M")

    def make(self, name, *rest):
        subprocess.run(["qemu-img", "create", "-q", "-f", "qcow2", *rest[:-1], name, rest[-1]], cwd=self.folder, check=True)

    def lay(self, image, folder):
        shutil.rmtree(folder, ignore_errors=True)
        folder.mkdir()
        for name in ("base", "source", "empty"):
            os.link(self.folder / name, folder / name)
        shutil.copyfile(self.folder / (image or "raw"), folder / "disk")

    @staticmethod
    def left(image, folder):
        disk = folder / "disk"
        if not image.startswith("qcow2"):
            return hashlib.sha256(disk.read_bytes()).hexdigest() if disk.stat().st_size < 2**30 else str(disk.stat().st_size)
        ask = lambda *a: subprocess.run(["qemu-img", *a], cwd=folder, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
        check = ask("check", "-q", "-f", "qcow2", "disk")
        size = json.loads(ask("info", "--output=json", "-f", "qcow2", "disk").stdout or b"{}").get("virtual-size")
        if size is None or size >= 2**30:
            return f"check {check.returncode}, {size}"
        ask("convert", "-f", "qcow2", "-O", "raw", "disk", "disk.raw")
        # Holes of the file inside of a cluster do not count: only whose each cluster is, and whether it has a place.
        layers = []
        for part in json.loads(ask("map", "--output=json", "-f", "qcow2", "disk").stdout or b"[]"):
            kind = (part["depth"], part["present"], part.get("compressed", False), "offset" in part)
            if layers and layers[-1][0] == kind:
                layers[-1][1] += part["length"]
            else:
                layers.append([kind, part["length"]])
        whole = (folder / "disk.raw").read_bytes() if (folder / "disk.raw").exists() else b""
        return f"check {check.returncode}, " + hashlib.sha256(whole).hexdigest() + f" {layers}"


def answer(program, case, images, folder):
    images.lay(case.image, folder)
    joined = run(program, case.args, case.stdin, folder, True)
    images.lay(case.image, folder)
    out, err, status = run(program, case.args, case.stdin, folder, False)
    return Answer(clean(out, case), clean(err, case), clean(joined[0], case), status, images.left(case.image, folder))


def show(program, cases, images, work):
    for case in cases:
        images.lay(case.image, work)
        out, _, status = run(program, case.args, case.stdin, work, True, 3)
        out = out if len(out) < 1500 else out[:700] + b"\n(...)\n" + out[-500:]
        print(f"## {case}\n{out.decode(errors='backslashreplace').rstrip()}\n=> {status}")


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("original")
    parser.add_argument("ours", nargs="?")
    parser.add_argument("--random", type=int, default=2000, metavar="N")
    parser.add_argument("--seed", type=int, default=1)
    parser.add_argument("--only", default="", metavar="TEXT", help="only the cases that have it")
    parser.add_argument("--without", metavar="REGEX", help="leave out the cases that have it")
    parser.add_argument("--every", action="store_true", help="say all the differences, and not only the first 60")
    parser.add_argument("--show", action="store_true", help="only say what the original answers")
    options = parser.parse_args()

    original, ours = (p and str(Path(p).resolve()) for p in (options.original, options.ours))
    dice = random.Random(options.seed)
    groups = [counted, optioned, numbered, combined, edges, started, opened, typed_in, sent, debugged]
    cases = list(dict.fromkeys(itertools.chain(*(g() for g in groups), (drawn(dice) for _ in range(options.random)))))
    cases = [c for c in cases if options.only in str(c) and not (options.without and re.search(options.without, str(c)))]
    with tempfile.TemporaryDirectory(prefix="io.") as temporary:
        folder = Path(temporary)
        images = Images(folder / "images")
        if options.show:
            show(original, cases, images, folder / "work")
            return 0
        if not options.ours:
            parser.error("which one is ours?")
        different, seen = 0, collections.Counter()
        for n, case in enumerate(cases):
            programs = [original, ours]
            answers = [None, None]
            # By turns, so that neither is always the first.
            for which in (0, 1) if n % 2 == 0 else (1, 0):
                answers[which] = answer(programs[which], case, images, folder / "work")
            if answers[0] == answers[1]:
                continue
            if name := next((name for name, _, shows in KNOWN if shows(case, *answers)), None):
                seen[name] += 1
                continue
            # Which request ends first is not always the same: one of the answers that the original gives is enough.
            if any(answer(original, case, images, folder / "work") == answers[1] for _ in range(4)):
                seen["not always the same"] += 1
                continue
            different += 1
            if different <= 60 or options.every:
                print(f"DIFFERENT {case}")
                for field, theirs, mine in zip(Answer._fields, *answers):
                    if theirs != mine:
                        same = 0
                        if isinstance(theirs, bytes):
                            same = max(len(os.path.commonprefix([theirs, mine])) - 100, 0)
                            theirs, mine = theirs[same:], mine[same:]
                        print(f"  {field}, from {same}:\n    original {theirs!r:.500}\n    ours     {mine!r:.500}")
        unseen = [name for name, _, _ in KNOWN if not seen[name]] if not options.only else []
        print(f"{len(cases)} runs, {different} different" + "".join(f", {n} by '{name}'" for name, n in seen.items()))
        for name in unseen:
            print(f"NOT SEEN: '{name}' is said to be a difference, and no case shows it")
        return 1 if different or unseen or not cases else 0


if __name__ == "__main__":
    sys.exit(main())
