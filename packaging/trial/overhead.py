#!/usr/bin/env python3
"""How much memory of the node a machine takes besides the one that its system has: its QEMU and what the kernel keeps for it.

    sudo packaging/trial/overhead.py --throwaway SMALL_GUEST.iso [SIZE_IN_MIB...]

The package is installed already, and the machines have a group of their own. Only for a computer that is thrown away after. What is
counted is what cannot be taken from the group: neither the files that it read nor what the kernel can let go of. Of that, the memory of the guest is
the part of its mapping that is in memory. Nothing is right or wrong here, except not being able to look (it ends with 2)."""
import base64, http.client, json, os, re, socket, struct, subprocess, sys, threading, time, traceback

from installed import Api, password, sh, wait

GROUPS, PORT = "/sys/fs/cgroup/system.slice/oxhive.service", 7200
api, found, broke = Api(), [], []


def say(*a):
    print(f"[{time.monotonic():7.1f}]", *a, flush=True)


def do(method, path, body=None):
    status, v = api.task(method, path, body)
    if status != 202 or not v or v["state"] != "ok":
        raise RuntimeError(f"{method} {path}: {status} {v}")


def shell(line, secs=60):
    with socket.create_connection(("127.0.0.1", PORT), timeout=secs) as s:
        s.sendall(f"{line}; echo done-$?-\n".encode())
        got = b""
        while not re.search(rb"done-\d+-", got):
            if not (piece := s.recv(65536)):
                raise OSError("the guest hung up")
            got += piece
    if b"done-0-" not in got:
        raise RuntimeError(f"in the guest, {line}: {got[-300:]}")


def there(line="true"):
    try:
        shell(line, 5)
        return True
    except (OSError, RuntimeError):
        return False


class Screen(threading.Thread):
    """Somebody who looks at the machine, as the page does it."""
    def __init__(self, id):
        super().__init__(daemon=True)
        self.pictures, self.over = 0, False
        self.s = socket.create_connection(("127.0.0.1", 8080), timeout=30)
        key = base64.b64encode(os.urandom(16)).decode()
        self.s.sendall((f"GET /api/vms/{id}/console HTTP/1.1\r\nHost: 127.0.0.1:8080\r\nOrigin: http://127.0.0.1:8080\r\nCookie: {api.cookie}\r\nX-Oxhive: 1\r\n"
                        f"Connection: Upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Key: {key}\r\n\r\n").encode())
        self.f = self.s.makefile("rb")
        if b" 101 " not in (first := self.f.readline()):
            raise RuntimeError(f"the screen: {first}")
        while self.f.readline().strip():
            pass

    def send(self, kind, data):
        mask = os.urandom(4)
        self.s.sendall(bytes([0x80 | kind, 0x80 | len(data)]) + mask + bytes(b ^ mask[i % 4] for i, b in enumerate(data)))

    def run(self):
        try:
            self.send(1, b'{"t":"show","on":true}')
            while True:
                kind, n = self.f.read(2)
                n &= 0x7f
                n = struct.unpack(">H", self.f.read(2))[0] if n == 126 else struct.unpack(">Q", self.f.read(8))[0] if n == 127 else n
                data = self.f.read(n)
                if kind & 15 == 9:
                    self.send(10, data[:125])
                elif kind & 15 == 2 and data[:1] == b"\x01":
                    self.pictures += 1
                    # Its number goes just after the first letter: see screen/encode.rs.
                    self.send(2, b"\x04" + data[1:5])
        except (OSError, ValueError):
            pass

    def close(self):
        self.s.shutdown(socket.SHUT_RDWR)
        self.join(10)


def held(group):
    s = {k: int(v) for k, v in (l.split() for l in open(f"{group}/memory.stat"))}
    return s, s["anon"] + s["shmem"] + s["kernel"] - s["slab_reclaimable"]


def look(what, id, mib, people=0):
    """In MiB, with one decimal."""
    time.sleep(4)
    pid = json.load(open(f"/var/lib/oxhive/vms/{id}/runtime.json"))["pid"]
    group = f"{GROUPS}/machine-{id}"
    if str(pid) not in open(f"{group}/cgroup.procs").read().split():
        raise RuntimeError(f"the machine is not in {group}")
    s, whole = held(group)
    maps = re.findall(r"^([0-9a-f]+)-([0-9a-f]+) .*\n((?:[A-Z]\w+: .*\n)+)", open(f"/proc/{pid}/smaps").read(), re.M)
    # What can be added while it runs has another one of its own.
    ram = [m for m in maps if int(m[1], 16) - int(m[0], 16) >= mib << 20]
    if not ram:
        raise RuntimeError("no mapping looks like the memory of the guest")
    guest, huge = (sum(int(n) << 10 for m in ram for n in re.findall(rf"^{k}: +(\d+)", m[2], re.M)) for k in ("Rss", "AnonHugePages"))
    row = {"what": what, "MiB": mib, "people": people, "guest": guest, "besides": whole - guest, "Oxhive": held(f"{GROUPS}/manager")[1], "anon": s["anon"] - guest, "kernel": s["kernel"] - s["slab_reclaimable"], "tables": s["pagetables"] + s.get("sec_pagetables", 0),
           "in large pages": huge, "processes": len(open(f"{group}/cgroup.procs").read().split()), "whole size": mib << 20 <= guest * 3 // 2}
    row = {k: round(v / 2**20, 1) if type(v) is int and k not in ("MiB", "people", "processes") else v for k, v in row.items()}
    say("MEASURE", json.dumps(row))
    found.append(row)


def one(id, mib, name, fill, disks=(2,), **more):
    settings = {"name": f"m{id}", "cores": 2, "memory_mib": mib, "iso": "guest.iso", "boot": "cdrom", "networks": [{"mode": "user", "forwards": [{"host": PORT, "guest": 7000}]}]} | more
    do("POST", "/vms", {"id": id, "settings": settings, "disks": [{"size_gib": n} for n in disks]})
    do("POST", f"/vms/{id}/power/start")
    try:
        boots = settings.get("firmware", "bios") == "bios"
        if not boots:
            # The disc only starts with BIOS: this is its firmware, at rest.
            time.sleep(30)
        elif not wait(there, 180):
            raise RuntimeError("the guest does not answer")
        look(f"{name}, started", id, mib)
        if boots and fill:
            shell(f"mkdir -p /mnt/x && mount -t tmpfs -o size={fill + 50}m x /mnt/x && dd if=/dev/urandom of=/mnt/x/a bs=1M count={fill} 2>/dev/null", 900)
            look(f"{name}, {fill} MiB written", id, mib)
            shell("for i in 1 2 3 4 5 6 7 8; do dd if=/dev/zero of=/dev/vda bs=1M count=200 seek=$((i * 200)) 2>/dev/null & done; wait; sync", 600)
            look(f"{name}, its disk was written", id, mib)
        if boots and disks[0] > 2:
            # A little everywhere: QEMU keeps in memory where each piece of the disk is, up to 32 MiB for each one.
            for letter, size in zip("abcd", disks):
                shell(f"i=0; while [ $i -lt {size * 2} ]; do dd if=/dev/zero of=/dev/vd{letter} bs=4k count=1 seek=$((i * 131072)) 2>/dev/null || exit 1; i=$((i + 1)); done; sync", 900)
            look(f"{name}, written everywhere", id, mib)
        if boots:
            shell("(while :; do ls -l /proc; done >/dev/tty0 2>/dev/null) >/dev/null 2>&1 & echo $! >/writes")
        eyes = []
        for people in (1, 2, 4):
            more = [Screen(id) for _ in range(people - len(eyes))]
            eyes += more
            for e in more:
                e.start()
            time.sleep(20)
            if not all(e.pictures for e in eyes):
                raise RuntimeError("somebody has seen no picture")
            look(f"{name}, {people} at its screen ({eyes[0].pictures} pictures)", id, mib, people)
        for e in eyes:
            e.close()
        look(f"{name}, they have gone", id, mib)
    finally:
        do("POST", f"/vms/{id}/power/stop")
        do("DELETE", f"/vms/{id}")


def tried(id, mib, name, fill, **more):
    try:
        one(id, mib, name, fill, **more)
    except Exception as e:
        traceback.print_exc()
        broke.append(f"{name}: {e!r}"[:300])


def main():
    say(sh("sh", "-c", "uname -r; qemu-system-x86_64 --version | head -1; echo page size $(getconf PAGESIZE); free -m; nproc; cat /sys/kernel/mm/transparent_hugepage/enabled"))
    first = wait(password, 120)
    if not first or not wait(lambda: api.call("POST", "/login", {"user": "admin", "password": first})[0] == 200, 60):
        raise RuntimeError("nobody can log in")
    # So that one with more memory than there is can start.
    subprocess.run(["sysctl", "-q", "vm.overcommit_memory=1"], check=True)
    with open(sys.argv[2], "rb") as f:
        c = http.client.HTTPConnection("127.0.0.1", 8080, timeout=120)
        c.request("PUT", "/api/isos/guest.iso", f.read(), {"x-oxhive": "1", "cookie": api.cookie, "content-type": "application/octet-stream"})
        if (r := c.getresponse()).status >= 300:
            raise RuntimeError(f"the disc: {r.status} {r.read()}")
    sizes = [int(n) for n in sys.argv[3:]] or [512, 2048, 8192, 32768]
    free = int(re.search(r"^MemAvailable: +(\d+)", open("/proc/meminfo").read(), re.M)[1]) >> 10
    for n, mib in enumerate(sizes):
        # Nearly all of it, unless there is not so much.
        tried(200 + n, mib, f"{mib} MiB", min(mib * 3 // 4 if mib > 1024 else mib // 2, free - 3000))
    tried(220, 2048, "2048 MiB and 8 cores", 1536, cores=8)
    tried(223, 2048, "2048 MiB with a disk of 300 GiB", 0, disks=(300,))
    tried(224, 2048, "2048 MiB with 4 disks of 300 GiB", 0, disks=(300,) * 4)
    tried(221, 2048, "2048 MiB with UEFI", 0, firmware="uefi")
    tried(222, 2048, "2048 MiB with UEFI and TPM", 0, firmware="uefi", tpm=True)
    summary()


def summary():
    """As it would be counted: so much for each machine, a part of its memory, and so much for each person at its screen. The worst of each."""
    say("Largest of each size, in MiB besides its own memory:")
    for mib in sorted({r["MiB"] for r in found}):
        top = max((r for r in found if r["MiB"] == mib), key=lambda r: r["besides"])
        say(f"MEASURE {mib}: {top['besides']} ({top['what']}), with {top['guest']} of the guest in memory")
    # What nearly all of its memory was written in, or the part would look smaller than it is.
    alone = {}
    for r in found:
        if not r["people"] and r["whole size"] and "gone" not in r["what"]:
            alone[r["MiB"]] = max(alone.get(r["MiB"], 0), r["besides"])
    sizes = sorted(alone)
    part = max([0] + [(alone[b] - alone[a]) / (b - a) for a in sizes for b in sizes if a < b])
    # Those that nobody could write whole count here without their part.
    fixed = max(r["besides"] - (part * r["MiB"] if r["whole size"] else 0) for r in found if not r["people"] and "gone" not in r["what"] and "300 GiB" not in r["what"])
    # A screen also takes from Oxhive itself, which prepares the pictures.
    person, before = 0, None
    for r in found:
        if r["people"]:
            person = max(person, (r["besides"] + r["Oxhive"] - before) / r["people"])
        else:
            before = r["besides"] + r["Oxhive"]
    # Each large disk, once something was written everywhere in it.
    disks = [r for r in found if "300 GiB" in r["what"] and not r["people"] and "gone" not in r["what"]]
    for before, after in zip(disks[::2], disks[1::2]):
        n = 4 if "4 disks" in after["what"] else 1
        say(f"MEASURE maps {(after['besides'] - before['besides']) / n:.1f} MiB for each of {n} disks of 300 GiB")
    say(f"MEASURE fixed {fixed:.1f} MiB + {part * 1024:.2f} MiB for each GiB of its memory + {person:.1f} MiB for each person at its screen")


if len(sys.argv) < 3 or sys.argv[1] != "--throwaway" or os.geteuid() != 0:
    sys.exit(__doc__)
try:
    main()
except BaseException as e:
    traceback.print_exc()
    broke.append(repr(e)[:300])
for x in broke:
    print("BROKE", " ".join(x.split()))
print(f"measured: {len(found)} rows, {len(broke)} BROKE", flush=True)
sys.exit(2 if broke else 0)
