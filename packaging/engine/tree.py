#!/usr/bin/env python3
"""A flattened device tree as text, with everything in the order in which it is: tree.py FILE. The format is chapter 5 of the Devicetree Specification."""
import struct, sys


def lines(b):
    """Each node and each property, with its path."""
    magic, _, at, strings = struct.unpack_from(">4I", b)
    if magic != 0xD00DFEED:
        raise ValueError("it is not a device tree")
    path = []
    while True:
        word = struct.unpack_from(">I", b, at)[0]
        at += 4
        if word == 1:
            end = b.index(0, at)
            path.append(b[at:end].decode("latin-1"))
            at = end + 4 & ~3
            yield "/".join(path) or "/", None, None
        elif word == 2:
            path.pop()
        elif word == 3:
            size, name = struct.unpack_from(">II", b, at)
            name = b[strings + name:b.index(0, strings + name)].decode("latin-1")
            yield "/".join(path) or "/", name, b[at + 8:at + 8 + size]
            at = at + 8 + size + 3 & ~3
        elif word == 9:
            return
        elif word != 4:
            raise ValueError(f"{word:#x} at {at - 4:#x}")


def text(value):
    if value and value[-1] == 0 and value[0] and all(32 <= c < 127 or c == 0 for c in value) and b"\0\0" not in value:
        return " ".join(f'"{s.decode()}"' for s in value[:-1].split(b"\0"))
    if len(value) % 4 == 0:
        return "<" + " ".join(f"{n:x}" for n, in struct.iter_unpack(">I", value)) + ">"
    return "[" + value.hex() + "]"


def show(b):
    # The seeds are another each time.
    return [p if name is None else f"    {name} = {'?' if name.endswith('-seed') else text(value)}" for p, name, value in lines(b)]


if __name__ == "__main__":
    print(*show(open(sys.argv[1], "rb").read()), sep="\n")
