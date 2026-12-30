# Own
"""What each cluster of an image is: its number, whose it is, its refcount and what it has. For bitmap-places.sh."""
import hashlib, os, struct, sys
f = open(sys.argv[1], "rb"); d = f.read(4096)
size = os.path.getsize(sys.argv[1])
bits, = struct.unpack_from(">I", d, 20); c = 1 << bits
def at(o, n):
    f.seek(o); b = f.read(n); return b + bytes(n - len(b))
def q(b): return struct.unpack(f">{len(b) // 8}Q", b)
l1n, l1at, rt, rtn = struct.unpack_from(">IQQI", d, 36)
is_ = {0: ["header"]}
def use(o, n, what):
    for k in range(o >> bits, (o + n + c - 1) >> bits): is_.setdefault(k, []).append(what)
use(l1at, l1n * 8, "l1")
for x in q(at(l1at, l1n * 8)):
    if x & ~(1 << 63): use(x & 0xfffffffffffe00, c, "l2")
use(rt, rtn * c, "reftable")
counts = {}
for i, x in enumerate(q(at(rt, rtn * c))):
    if x:
        use(x, c, "refblock")
        for j, n in enumerate(struct.unpack(f">{c // 2}H", at(x, c))):
            if n: counts[i * (c // 2) + j] = n
o = struct.unpack_from(">I", d, 100)[0]
while True:
    t, n = struct.unpack_from(">II", d, o)
    if t == 0: break
    if t == 0x23852875:
        nb, _, dsize, dat = struct.unpack_from(">IIQQ", d, o + 8); use(dat, dsize, "directory")
        b = at(dat, dsize); p = 0
        for _ in range(nb):
            tat, tn, fl, ty, g, nl, ex = struct.unpack_from(">QIIBBHI", b, p); name = b[p + 24 + ex:p + 24 + ex + nl].decode()
            table = at(tat, tn * 8); use(tat, tn * 8, "table of " + name)
            data = [x for x in q(table) if x & ~1]
            for x in data: use(x & 0xfffffffffffe00, c, "bits of " + name)
            p += (24 + ex + nl + 7) & ~7
    o += 8 + ((n + 7) & ~7)
for k in sorted(set(is_) | set(counts)): print(f"      cluster {k}: {', '.join(is_.get(k, ['NOBODY']))}, refcount {counts.get(k, 0)}, {'all zeros' if not any(at(k * c, c)) else hashlib.sha256(at(k * c, c)).hexdigest()[:12]}")
for k in range((size + c - 1) // c):
    b = at(k * c, c)
    if k in counts:
        # What says where something is differs with the place itself.
        places = is_.get(k, ["NOBODY"])[0]
        has = "" if places in ("header", "directory", "refblock") or places.startswith("table") else "zeros" if not any(b) else hashlib.sha256(b).hexdigest()[:12]
        print(k, ", ".join(is_.get(k, ["NOBODY"])), f"refcount {counts[k]}", has)
    else:
        print(k, "free")
