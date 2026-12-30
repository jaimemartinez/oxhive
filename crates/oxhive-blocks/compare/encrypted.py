#!/usr/bin/env python3
"""As against.py, for encrypted disks: each cipher and mode there and back, passwords of many rounds, and small writes, by turns with the spread.

    encrypted.py QEMU-IMG QEMU-IO OXHIVE-IMG OXHIVE-IO FOLDER [--rounds N] [--size MIB] [--only PATTERN]

FOLDER is better in memory: here the drive is not what is measured. All goes on one processor (`taskset`), as threads that share a core count twice.
"""

import argparse
import random
import re
import subprocess
from pathlib import Path

from against import M, middle, most, run, sure

CIPHERS = [(c, m) for c in ("aes-128", "aes-256", "serpent-128", "serpent-256", "twofish-128", "twofish-256", "cast5-128") for m in ("xts", "cbc", "ctr") if (c, m) != ("cast5-128", "xts")]
# As `cryptsetup luksFormat` makes them, so that both open the same one.
HASHES = ("sha1", "sha256", "sha512")
ROUNDS = 2_000_000


def main():
    p = argparse.ArgumentParser()
    for name in ("theirs", "theirs_io", "ours", "ours_io"):
        p.add_argument(name)
    p.add_argument("folder", type=Path)
    p.add_argument("--rounds", type=int, default=21)
    p.add_argument("--size", type=int, default=64)
    p.add_argument("--only", default="")
    o = p.parse_args()
    at = o.folder
    at.mkdir(parents=True)
    chance = random.Random(1)
    (at / "password").write_text("letmein")
    (at / "plain").write_bytes(chance.randbytes(o.size * M))
    (at / "small").write_text("".join(f"write -q -P {n % 250 + 1} {chance.randrange(o.size * M - 4000)} 4000\n" for n in range(20_000)))
    secret = ["--object", f"secret,id=s0,file={at / 'password'}"]
    disk = lambda name: f"driver=luks,file.filename={at / name},key-secret=s0"
    img, io = {"QEMU": o.theirs, "ours": o.ours}, {"QEMU": o.theirs_io, "ours": o.ours_io}
    works = []
    for c, m in CIPHERS:
        name = f"{c}-{m}"
        subprocess.run([o.ours, "create", "-q", *secret, "-f", "luks", "-o", f"key-secret=s0,iter-time=1,cipher-alg={c},cipher-mode={m}", at / name, f"{o.size}M"], check=True)
        works.append((f"{name}, to", img, ["convert", *secret, "-n", "-f", "raw", at / "plain", "--target-image-opts", disk(name)]))
        works.append((f"{name}, from", img, ["convert", *secret, "--image-opts", disk(name), "-O", "raw", at / "back"]))
    for h in HASHES:
        with open(at / h, "wb") as f:
            f.truncate(4 * M)
        subprocess.run(["cryptsetup", "luksFormat", "--type", "luks1", "-q", "--pbkdf-force-iterations", str(ROUNDS), "-h", h, "-c", "aes-xts-plain64", "-s", "512", at / h, at / "password"], check=True)
        works.append((f"open, {ROUNDS} rounds of {h}", io, [*secret, "-r", "-c", "read 0 512", "--image-opts", disk(h)]))
    works.append(("20000 writes of 4000 bytes, aes-256-xts", io, [*secret, "--image-opts", disk("aes-256-xts")]))
    print(f"{o.size} MiB, {o.rounds} rounds by turns on one processor. Seconds of processor, ours / QEMU between which two numbers (95 %), MiB\n")
    for name, both, args in works:
        if not re.search(o.only, name):
            continue
        shell = ["sh", "-c", 'exec "$0" "$@"' + (f" <{at / 'small'}" if name.startswith("20000") else "")]
        got = {who: [] for who in both}
        for turn in range(o.rounds + 1):
            for who in list(both) if turn % 2 else reversed(both):
                _, used = run("taskset", ["-c", "1", *shell, both[who], *args])
                if turn:
                    got[who].append(used)
        low, high = sure(got["ours"], got["QEMU"])
        memory = {who: most(shell[0], [*shell[1:], both[who], *args], at) for who in both}
        say = lambda who: middle(got[who], lambda s: f"{s:.3f}")
        print(f"| {name} | {say('QEMU')} | {say('ours')} | {low:.2f}-{high:.2f} | {memory['QEMU']:.0f} | {memory['ours']:.0f} |", flush=True)
        if name.endswith("from") and (at / "back").read_bytes() != (at / "plain").read_bytes():
            raise SystemExit(f"{name}: it is something else")


if __name__ == "__main__":
    main()
