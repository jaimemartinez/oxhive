#!/usr/bin/env python3
"""Lists every file of some folders with its sum, to find what is not the same in two images that should be.

    contents.py NAME=FOLDER... > contents.tsv
    contents.py --differ ONE.tsv OTHER.tsv..."""
import hashlib, os, stat, sys


def rows(name, root):
    for at, folders, files in os.walk(root):
        folders.sort()
        for n in sorted(folders + files):
            path = os.path.join(at, n)
            s = os.lstat(path)
            if stat.S_ISREG(s.st_mode):
                with open(path, "rb") as f:
                    what = hashlib.file_digest(f, "sha256").hexdigest()
            else:
                what = "-> " + os.readlink(path) if stat.S_ISLNK(s.st_mode) else "folder" if stat.S_ISDIR(s.st_mode) else "special"
            own = "" if stat.S_ISLNK(s.st_mode) else ",".join(sorted(os.listxattr(path)))
            # The folders of the initrd have the date when it was unpacked here.
            day = "" if name == "initrd" and what == "folder" else int(s.st_mtime)
            yield "\t".join((f"{name}{path[len(root):]!r}", what, f"{s.st_mode:o} {s.st_uid}:{s.st_gid} {day}", own))


def differ(first, *others):
    """The first 60 that are not the same in each, and which of its columns."""
    read = lambda p: {l.split("\t")[0]: l.rstrip("\n").split("\t")[1:] for l in open(p, encoding="utf-8")}
    a, found = read(first), False
    for p in others:
        b = read(p)
        not_same = [k for k in sorted(a.keys() | b.keys()) if a.get(k) != b.get(k)]
        found |= bool(not_same)
        print(f"{p}: {len(not_same)} not the same as in {first}")
        for k in not_same[:60]:
            x, y = a.get(k), b.get(k)
            print("  ", k, "only in one" if not x or not y else ", ".join(n for n, u, v in zip(("content", "permissions or date", "attributes"), x, y) if u != v))
    return found


if __name__ == "__main__":
    if sys.argv[1:2] == ["--differ"]:
        sys.exit(differ(*sys.argv[2:]))
    for one in sys.argv[1:]:
        for r in rows(*one.split("=", 1)):
            print(r)
