#!/usr/bin/env python3
"""How fast two QEMU are, taking turns in the same computer: the same machine, with what Oxhive gives it, and the same work.

    sudo packaging/trial/two_speeds.py IMAGE TURNS NAME=FOLDER NAME=FOLDER

FOLDER has the files of the packages of one, as `dpkg-deb -x` leaves them, and the libraries are those of this system. IMAGE is a Debian for the cloud.
With the same FOLDER twice it says how much of a difference means nothing here. Needs KVM, root, qemu-utils and dnsmasq-base; only for a computer that
is thrown away after."""
import http.client, json, os, random, socket, statistics, subprocess, sys, threading, time

sys.dont_write_bytecode = True
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from load import must, prepare

NET, SECONDS = "10.213.80", 6
# Name, what is done at once, and what is counted of it.
WORKS = [
    ("processor, blocks of 4 KiB with SHA-256 per s", [{"of": "cpu"}], "work"),
    ("disk, reads of 4 KiB, one at a time, per s", [{"of": "disk", "block": 4096, "read": True, "spread": True}], "ops"),
    ("disk, reads of 4 KiB, eight at once, per s", [{"of": "disk", "block": 4096, "read": True, "spread": True}] * 8, "ops"),
    ("disk, writes of 4 KiB, one at a time, per s", [{"of": "disk", "block": 4096, "spread": True}], "ops"),
    ("disk, writes of 4 KiB, eight at once, per s", [{"of": "disk", "block": 4096, "spread": True}] * 8, "ops"),
    ("disk, reads of 1 MiB, MB per s", [{"of": "disk", "read": True}] * 2, "bytes"),
    ("disk, writes of 1 MiB, MB per s", [{"of": "disk"}] * 2, "bytes"),
    ("network, out of the machine, MB per s", [{"of": "send", "to": f"{NET}.1"}], "bytes"),
]


def ask(method, path, body=None, limit=120):
    c = http.client.HTTPConnection(f"{NET}.2", 8000, timeout=limit)
    c.request(method, path, json.dumps(body) if body is not None else None)
    v = json.loads(c.getresponse().read())
    c.close()
    return v


def sink():
    s = socket.create_server((f"{NET}.1", 9000))

    def one(c):
        try:
            while c.recv(1 << 18):
                pass
        except OSError:
            pass
    while True:
        threading.Thread(target=one, args=(s.accept()[0],), daemon=True).start()


def into(seconds):
    """What this computer sends to the machine."""
    s, data, n, end = socket.create_connection((f"{NET}.2", 9000)), b"x" * 65536, 0, time.monotonic() + seconds
    began = time.monotonic()
    while time.monotonic() < end:
        n += s.send(data)
    s.close()
    return n / (time.monotonic() - began)


def used(pid):
    """Seconds of processor of its QEMU, with those of its guest."""
    v = open(f"/proc/{pid}/stat").read().rsplit(")", 1)[1].split()
    return (int(v[11]) + int(v[12])) / os.sysconf("SC_CLK_TCK")


def one(folder, image, work):
    """Every work once, in a machine that is started for it."""
    disks = []
    for name, of in (("system", ["-b", image, "-F", "qcow2"]), ("data", [])):
        f = f"{work}/{name}.qcow2"
        must(f"{folder}/usr/bin/qemu-img", "create", "-q", "-f", "qcow2", *of, f, "4G")
        disks += ["-drive", f"if=none,id={name},format=qcow2,file.auto-read-only=off,discard=unmap,cache.direct=on,cache.no-flush=off,werror=stop,rerror=stop,file={f}",
                  "-device", f"virtio-blk-pci,drive={name}"]
    began = time.monotonic()
    p = subprocess.Popen([f"{folder}/usr/bin/qemu-system-x86_64", "-L", f"{folder}/usr/share/qemu", "-L", "/usr/share/qemu", "-L", "/usr/share/seabios", "-machine", "q35", "-accel", "kvm", "-cpu", "host", "-smp", "2", "-m", "1536",
                          "-nodefaults", "-display", "none", "-vga", "std", *disks, "-netdev", "tap,id=n,ifname=oxspeed,script=no,downscript=no,vhost=off",
                          "-device", "virtio-net-pci,netdev=n,mac=52:54:00:80:00:02", "-device", "virtio-rng-pci", "-serial", f"file:{work}/serial"],
                         env={**os.environ, "QEMU_MODULE_DIR": f"{folder}/usr/lib/x86_64-linux-gnu/qemu"})
    out = {}
    try:
        while True:
            try:
                ask("GET", "/", limit=2)
                break
            except (OSError, ValueError, http.client.HTTPException):
                if p.poll() is not None or time.monotonic() - began > 300:
                    raise SystemExit(f"it does not start: {p.poll()} {open(work + '/serial', errors='replace').read()[-2000:]}")
                time.sleep(0.1)
        out["start of the system, s, less is better"] = time.monotonic() - began
        (dev, _), = ask("POST", "/disks", {})
        # What is read has to be there, and not be a hole.
        r = ask("POST", "/sh", f"dd if=/dev/urandom of={dev} bs=1M count=1024 oflag=direct status=none; sync")
        if r[0]:
            raise SystemExit(f"the disk could not be filled: {r}")
        time.sleep(2)
        for name, jobs, counts in WORKS:
            jobs = [{**j, "name": f"j{i}", **({"dev": dev, "span": 1024} if j["of"] == "disk" else {})} for i, j in enumerate(jobs)]
            ask("POST", "/run", jobs)
            time.sleep(1)
            a, before = ask("GET", "/"), used(p.pid)
            time.sleep(SECONDS)
            b, after = ask("GET", "/"), used(p.pid)
            ask("POST", "/stop", [])
            if any(j["error"] for j in b["jobs"].values()):
                raise SystemExit(f"{name}: {b['jobs']}")
            of = lambda v: sum(j[counts] for j in v["jobs"].values())
            took = b["at"] - a["at"]
            out[name] = (of(b) - of(a)) / took / (1e6 if counts == "bytes" else 1)
            out[f"processors taken by: {name.split(',')[0]}, {name.split(', ', 1)[-1]}"] = (after - before) / took
        out["network, into the machine, MB per s"] = into(SECONDS) / 1e6
        kb = next(int(l.split()[1]) for l in open(f"/proc/{p.pid}/status") if l.startswith("RssAnon"))
        out["memory of its own, MB"] = kb / 1000
    finally:
        p.kill()
        p.wait()
        for name in ("system", "data"):
            os.remove(f"{work}/{name}.qcow2")
    return out


def main(image, turns, *those):
    folders = dict(t.split("=", 1) for t in those)
    work = "/var/tmp/two-speeds"
    os.makedirs(work, exist_ok=True)
    for name, f in folders.items():
        print(name, must(f"{f}/usr/bin/qemu-system-x86_64", "--version").split("\n")[0], flush=True)
    print(next(l for l in open("/proc/cpuinfo") if l.startswith("model name")).strip(), flush=True)
    ready = prepare(image, work)
    must("ip", "tuntap", "add", "oxspeed", "mode", "tap")
    must("ip", "addr", "add", f"{NET}.1/24", "dev", "oxspeed")
    must("ip", "link", "set", "oxspeed", "up")
    # Whoever gives the machine its address. Nothing else is there to ask.
    subprocess.Popen(["dnsmasq", "-k", "-p", "0", "-i", "oxspeed", "--bind-interfaces", f"--dhcp-range={NET}.2,{NET}.2,12h", "--leasefile-ro"], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    threading.Thread(target=sink, daemon=True).start()
    all_ = {}
    for turn in range(int(turns)):
        order = list(folders)
        random.shuffle(order)
        for name in order:
            for what, v in one(folders[name], ready, work).items():
                all_.setdefault(what, {}).setdefault(name, []).append(v)
        print(f"turn {turn + 1} is over", flush=True)
    first = next(iter(folders))
    print(f"\nthe middle of {turns}, from the least to the most, and how much of `{first}`")
    for what, by in all_.items():
        base = statistics.median(by[first])
        print(f"{what}: " + "; ".join(f"{n} {statistics.median(v):.4g} ({min(v):.4g} to {max(v):.4g}){'' if n == first else f' = {statistics.median(v) / base * 100:.1f} %'}" for n, v in by.items()))


if __name__ == "__main__":
    main(*sys.argv[1:])
