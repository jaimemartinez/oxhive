#!/usr/bin/env python3
"""Gives one date to all that is in a small FAT image: the tools that write it leave there when they ran.

    fatdates.py IMAGE SECONDS

Only for FAT12 and FAT16, with folders of one cluster, as the image that starts in UEFI."""
import struct, sys, time


def even(b, seconds):
    size, per, reserved, copies, top = struct.unpack_from("<HBHBH", b, 11)
    fat, = struct.unpack_from("<H", b, 22)
    if not top or not fat:
        raise SystemExit("it is not FAT12 nor FAT16")
    root = (reserved + copies * fat) * size
    data, cluster = root + top * 32, per * size
    t = time.gmtime(seconds)
    day, hour = (t.tm_year - 1980) << 9 | t.tm_mon << 5 | t.tm_mday, t.tm_hour << 11 | t.tm_min << 5 | t.tm_sec // 2

    def walk(at, entries):
        for e in range(at, at + entries * 32, 32):
            if b[e] == 0:
                return
            # The pieces of a long name have no dates.
            if b[e + 11] == 0x0F:
                continue
            struct.pack_into("<BHHH", b, e + 13, 0, hour, day, day)
            struct.pack_into("<HH", b, e + 22, hour, day)
            if b[e + 11] & 0x10 and b[e] not in b".\xe5":
                walk(data + (struct.unpack_from("<H", b, e + 26)[0] - 2) * cluster, cluster // 32)
        raise SystemExit("a folder has more than fits in one cluster")
    walk(root, top)


if __name__ == "__main__":
    with open(sys.argv[1], "r+b") as f:
        b = bytearray(f.read())
        even(b, int(sys.argv[2]))
        f.seek(0)
        f.write(b)
