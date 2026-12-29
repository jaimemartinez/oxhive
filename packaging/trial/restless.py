"""Two nodes on this computer with a machine that changes 48 MiB of its memory without rest, and a look at whether any of it was lost."""
import json, os, signal, struct, subprocess, sys, time
from failing import ROOT, run, say
from server import Oxhive

# The first sector of its disk: it fills 64 MiB with what cannot be made smaller, and then changes a page after another of the first 48. It is
# `restless` in crates/oxhive-vm/src/manager/migrate/tests.rs.
CODE = bytes.fromhex(
    "fa31c08ed8e4920c02e6920f0116677c0f20c00c010f22c0ea1d7c0800"
    "66b810008ed88ec0bf00000001b900000001b801000000"
    "89c2c1e20d31d089c2c1ea1131d089c2c1e20531d0abe2e8"
    "eb1f90"
    "0000000000000000ffff0000009acf00ffff00000092cf0017004f7c0000"
    "bf00000001ff0781c70010000081ff0000000472f0ebe9")
FROM, PAGES, PAGE = 16 << 20, 48 << 8, 4096


def two_nodes(bin):
    """Both, paired, and the disk that the machines begin with."""
    nodes = [Oxhive(os.path.abspath(bin), port, f"{ROOT}/{name}", backups=f"{ROOT}/{name}-backups", more=("--node-listen", f"127.0.0.1:{port + 1}"), accel="kvm") for name, port in (("north", 8201), ("south", 8211))]
    for o, name, other in ((nodes[0], "south", nodes[1]), (nodes[1], "north", nodes[0])):
        o.do("POST", "/nodes", {"name": name, "address": f"127.0.0.1:{other.port + 1}", "fingerprint": print_of(other)})
    with open(f"{ROOT}/restless.raw", "wb") as f:
        f.write(CODE.ljust(510, b"\0") + b"\x55\xaa")
        f.truncate(1 << 30)
    return nodes


def print_of(o):
    return o.do("GET", "/nodes")["fingerprint"]


def begin(o, id, name, shots):
    """Until its own code runs there is nothing that does not fit: the BIOS changes little, and leaves the processor alone."""
    # The image is taken away when it is imported.
    with open(f"{ROOT}/restless.raw", "rb") as f:
        o.do("PUT", "/imports/restless.raw", f)
    o.do("POST", "/imports/restless.raw", {"id": id, "name": name, "memory_mib": 256, "cores": 1, "bus": "virtio"})
    o.do("POST", f"/vms/{id}/power/start")
    busy, end = 0, time.time() + 90
    while busy < 5 and time.time() < end:
        time.sleep(1)
        v = o.vm(id)
        busy = busy + 1 if (v.get("cpu_percent") or 0) > 60 else 0
    say("the machine:", v["status"], v.get("cpu_percent"), v.get("memory_used"))
    run("curl", "-sf", "-o", f"{shots}/screen-{id}.png", "-H", f"cookie: {o.cookie}", f"http://127.0.0.1:{o.port}/api/vms/{id}/screen")
    if not busy:
        raise SystemExit(f"the machine never got to work: its screen is in screen-{id}.png")


def noise():
    """What each of those pages began with: its first number, which the machine adds to, and the second, which stays."""
    x, out = 1, []
    for n in range(PAGES * 1024):
        x ^= x << 13 & 0xffffffff
        x ^= x >> 17
        x ^= x << 5 & 0xffffffff
        if n % 1024 < 2:
            out.append(x)
    return list(zip(out[::2], out[1::2]))


def qemu_of(o, id):
    """The process of that machine in that node."""
    found, all = [], []
    for p in filter(str.isdigit, os.listdir("/proc")):
        try:
            args = open(f"/proc/{p}/cmdline", "rb").read().split(b"\0")
        except OSError:
            continue
        if b"qemu-system" not in args[0]:
            continue
        all.append(b" ".join(args).decode(errors="replace")[:1500])
        if any(o.data.encode() + b"/" in a for a in args) and any(f"/{id}/".encode() in a for a in args):
            found.append(int(p))
    if len(found) != 1:
        raise SystemExit(f"processes of machine {id} in {o.data}: {found}, of {all}")
    return found[0]


def look(pid, began):
    """With the machine still, how many times each page was changed. It goes from one to the next, so there are only two numbers, one more than the
    other: a page that arrived as it was before stays behind for ever."""
    first = struct.pack("<I", began[0][1])
    os.kill(pid, signal.SIGSTOP)
    try:
        time.sleep(0.2)
        with open(f"/proc/{pid}/mem", "rb", 0) as mem:
            for line in open(f"/proc/{pid}/maps"):
                a, b = (int(x, 16) for x in line.split()[0].split("-"))
                if line.split()[1][:2] != "rw" or b - a < 128 << 20:
                    continue
                for base in range(-(-a >> 21) << 21, b - FROM - PAGES * PAGE, 2 << 20):
                    try:
                        if os.pread(mem.fileno(), 4, base + FROM + 4) != first:
                            continue
                        got = [struct.unpack("<II", os.pread(mem.fileno(), 8, base + FROM + n * PAGE)) for n in range(PAGES)]
                    except OSError:
                        continue
                    if [g[1] for g in got] == [n[1] for n in began]:
                        return base, [(g[0] - n[0]) & 0xffffffff for g, n in zip(got, began)]
        raise SystemExit("the memory of the machine was not found")
    finally:
        os.kill(pid, signal.SIGCONT)


def wrong(counts):
    """The pages that are not where they should be, and how far behind: first those of this round, and after them those of the one before."""
    most = max(counts)
    whole = [(n, c) for n, c in enumerate(counts) if c >= most - 1]
    last = max(n for n, c in whole if c == most)
    return [(n, most - c) for n, c in enumerate(counts) if c < most - 1 or c == most - 1 and n < last]


if __name__ == "__main__":
    # As root, which can look at the memory of any process: prints what `look` found. With a page to spoil, it goes back 10 first.
    pid, spoil = int(sys.argv[1]), sys.argv[2:]
    began = noise()
    base, counts = look(pid, began)
    if spoil:
        os.kill(pid, signal.SIGSTOP)
        with open(f"/proc/{pid}/mem", "r+b", 0) as mem:
            at = base + FROM + int(spoil[0]) * PAGE
            was = struct.unpack("<I", os.pread(mem.fileno(), 4, at))[0]
            os.pwrite(mem.fileno(), struct.pack("<I", (was - 10) & 0xffffffff), at)
        os.kill(pid, signal.SIGCONT)
        counts = look(pid, began)[1]
    bad = wrong(counts)
    print(json.dumps({"most": max(counts), "wrong": len(bad), "some": bad[:12]}))


def memory(o, id, *spoil):
    p = subprocess.run(["sudo", "CI=true", sys.executable, os.path.abspath(__file__), str(qemu_of(o, id)), *map(str, spoil)], capture_output=True, text=True, timeout=120)
    if p.returncode:
        raise SystemExit(f"nobody could look at the memory: {p.stderr[-600:]}")
    return json.loads(p.stdout)
