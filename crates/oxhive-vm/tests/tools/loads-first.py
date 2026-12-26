#!/usr/bin/env python3
"""A copy of a program that loads a library before the rest of its own, without anybody telling it when it starts.

    loads-first.py PROGRAM COPY

A confined QEMU cannot be told: the launcher empties its environment, and Landlock hides /etc/ld.so.preload and lets it run nothing
else. The library goes in a folder of the system with the name that this says, which is a word that the program already has, so that
nothing in it moves. For two-readers.c. Only for ELF of 64 bits, little-endian."""
import struct, sys

NAME, NEEDED, STRTAB, STRSZ, DEBUG = b"epoll_wait", 1, 5, 10, 21
data = bytearray(open(sys.argv[1], "rb").read())
assert data[:6] == b"\x7fELF\x02\x01", "not an ELF of 64 bits"
at, size, count = struct.unpack_from("<Q", data, 32)[0], *struct.unpack_from("<HH", data, 54)
parts = [struct.unpack_from("<IIQQQQ", data, at + i * size) for i in range(count)]  # type, flags, offset, address, physical, size


def place(address):
    return next(p[2] + address - p[3] for p in parts if p[0] == 1 and p[3] <= address < p[3] + p[5])


dynamic = next(p for p in parts if p[0] == 2)
entries = [struct.unpack_from("<QQ", data, dynamic[2] + i * 16) for i in range(dynamic[5] // 16)]
said = dict(entries)
names = place(said[STRTAB])
word = data.index(b"\0" + NAME + b"\0", names, names + said[STRSZ]) + 1 - names
# The one of the debuggers gives its room: the program does not need it.
gone = next(i for i, e in enumerate(entries) if e[0] == DEBUG)
entries = [(NEEDED, word)] + entries[:gone] + entries[gone + 1:]
for i, e in enumerate(entries):
    struct.pack_into("<QQ", data, dynamic[2] + i * 16, *e)
open(sys.argv[2], "wb").write(data)
print(NAME.decode())
