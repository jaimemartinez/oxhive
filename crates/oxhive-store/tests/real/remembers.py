#!/usr/bin/env python3
"""Whether the memory of a computer keeps what is written in it: python3 remembers.py MIB [OUTPUT]

It fills MIB with bytes that are different in each page, reads them again and again, and gives some back and takes others each time.
Lines: `=MEM turns=N bad=K=` every 5 seconds, and `=BAD ...=` for each page that has something else, with what it is."""
import mmap, os, random, sys, time

M, PAGE = 1 << 20, 4096
mib, out = int(sys.argv[1]), sys.argv[2] if len(sys.argv) > 2 else "/dev/stdout"
source, r = os.urandom(3 * M), random.Random()


def say(text):
    with open(out, "ab", 0) as f:
        f.write(f"\n={text}=\n".encode())


def new():
    m, at = mmap.mmap(-1, M, flags=mmap.MAP_PRIVATE | mmap.MAP_ANONYMOUS), r.randrange(2 * M)
    m[:] = source[at:at + M]
    return m, at


def look(i, m, at):
    now, want, bad = m[:], source[at:at + M], 0
    if now == want:
        return 0
    for p in range(0, M, PAGE):
        page = now[p:p + PAGE]
        if page != want[p:p + PAGE]:
            bad += 1
            where = source.find(page[:32])
            what = "zeros" if not any(page) else f"what another place has, {where}" if where >= 0 else f"something else, {page[:32].hex()}"
            again = "the same" if m[p:p + PAGE] == page else "right" if m[p:p + PAGE] == want[p:p + PAGE] else "another thing"
            if bad <= 4:
                say(f"BAD block={i} page={p // PAGE} wrong bytes={sum(a != b for a, b in zip(page, want[p:p + PAGE]))}: {what}; read again: {again}")
    m[:] = want
    return bad


blocks, turns, bad, said = [new() for _ in range(mib)], 0, 0, 0
while True:
    for i, (m, at) in enumerate(blocks):
        bad += look(i, m, at)
    for i in r.sample(range(mib), mib // 16):
        blocks[i][0].close()
        blocks[i] = new()
    turns += 1
    if time.time() - said > 5:
        said = time.time()
        say(f"MEM turns={turns} bad={bad}")
    time.sleep(0.1)
