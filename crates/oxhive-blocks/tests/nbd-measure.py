#!/usr/bin/env python3
"""The servers and the clients of NBD, ours and those of the system, by turns in the same machine: time, processor and memory.

nbd-measure.py OURS OTHERS WORK [ROUNDS [server|client|copy|many]]: OURS and OTHERS are folders with qemu-img and qemu-nbd, and WORK is better in memory.
Of each thing: the median, and between brackets the least and the most. The last column is ours divided by theirs."""
import os, statistics, subprocess, sys, time

ours, others, work = sys.argv[1:4]
rounds = int(sys.argv[4]) if len(sys.argv) > 4 else 7
who = {"ours": ours, "theirs": others}
SIZE = 512 << 20
TICK = os.sysconf("SC_CLK_TCK")
sock = f"{work}/s"
# name, size, how many under way in each connection, how many in all
KINDS = [("4 KiB, 1 at a time", 4096, 1, 60000), ("4 KiB, 32 at a time", 4096, 32, 240000), ("1 MiB, 1 at a time", 1 << 20, 1, 3000), ("1 MiB, 8 at a time", 1 << 20, 8, 6000)]


def image(kind):
    path = f"{work}/disk.{kind}"
    if not os.path.exists(path):
        raw = f"{work}/disk.raw"
        with open(raw, "wb") as f:
            for _ in range(SIZE >> 20):
                f.write(os.urandom(1 << 20))
        subprocess.run([f"{others}/qemu-img", "convert", "-f", "raw", "-O", "qcow2", raw, f"{work}/disk.qcow2"], check=True)
    return path


def spent(pid):
    fields = open(f"/proc/{pid}/stat").read().rsplit(")", 1)[1].split()
    return (int(fields[11]) + int(fields[12])) / TICK


def memory(pid, which):
    return next(int(line.split()[1]) for line in open(f"/proc/{pid}/status") if line.startswith(which)) / 1024


def peak(pid):
    return memory(pid, "VmHWM")


def resident(pid):
    return memory(pid, "VmRSS")


def once(server, client, disk, write, size, depth, count, links):
    if os.path.exists(sock):
        os.remove(sock)
    s = subprocess.Popen([f"{who[server]}/qemu-nbd", "-t", "-e", str(links + 1), "-k", sock, "-x", "n", "-f", disk, image(disk)])
    while not os.path.exists(sock):
        time.sleep(0.01)
    each = count // links
    words = [f"{who[client]}/qemu-img", "bench", "-q", "-f", "raw", "-c", str(each), "-d", str(depth), "-s", str(size)] + (["-w"] if write else [])
    # The server has read its image and is still when it begins.
    time.sleep(0.1)
    before, began = spent(s.pid), time.monotonic()
    # Asked to a small program: the kernel counts in the peak of a process what the one that started it had.
    many = [subprocess.Popen(["/usr/bin/time", "-f", "%M", "-o", f"{work}/top.{i}"] + words + ["-o", str(i * (SIZE // links)), f"nbd+unix:///n?socket={sock}"], stdout=subprocess.DEVNULL) for i in range(links)]
    client_cpu = client_top = 0
    for i, p in enumerate(many):
        _, status, used = os.wait4(p.pid, 0)
        p.returncode = status
        assert status == 0, (server, client, words)
        client_cpu += used.ru_utime + used.ru_stime
        client_top = max(client_top, int(open(f"{work}/top.{i}").read().split()[-1]) / 1024)
    took = time.monotonic() - began
    server_cpu, server_top = spent(s.pid) - before, peak(s.pid)
    # What it keeps when nobody is there.
    time.sleep(0.3)
    rest = resident(s.pid)
    s.terminate()
    assert s.wait() == 0
    return {"MiB/s": each * links * size / took / (1 << 20), "server s": server_cpu, "server MiB": server_top, "server MiB after": rest, "client s": client_cpu, "client MiB": client_top}


def tell(line, what, got):
    a, b = ([g[what] for g in got[x]] for x in ("ours", "theirs"))
    ma, mb = statistics.median(a), statistics.median(b)
    # Without touching each other, or it says little.
    sure = "" if max(a) < min(b) or max(b) < min(a) else " ~"
    text = lambda v, m: f"{m:.4g} [{min(v):.4g}, {max(v):.4g}]"
    print(f"{line} | {what} | {text(a, ma)} | {text(b, mb)} | {ma / mb if mb else 0:.2f}{sure}", flush=True)


def compare(title, side, disk, write, kind, links, show):
    name, size, depth, count = kind
    got = {"ours": [], "theirs": []}
    for r in range(rounds):
        # Who goes first changes each time.
        for one in ("ours", "theirs") if r % 2 else ("theirs", "ours"):
            pair = {"server": "theirs", "client": "theirs", side: one}
            got[one].append(once(pair["server"], pair["client"], disk, write, size, depth, count, links))
    line = f"{title} | {disk} | {'write' if write else 'read'} | {name} | {links}"
    for what in show:
        tell(line, what, got)


def copy(client, delay, links=1):
    """A whole disk copied from a server of the others, over TCP, where each way of the net takes `delay` milliseconds. `links`: the connections of ours."""
    s = subprocess.Popen([f"{others}/qemu-nbd", "-t", "-e", "8", "-b", "127.0.0.1", "-p", "10899", "-x", "n", "-f", "raw", image("raw")])
    time.sleep(0.3)
    if delay:
        subprocess.run(["tc", "qdisc", "add", "dev", "lo", "root", "netem", "delay", f"{delay}ms", "limit", "100000"], check=True)
    try:
        out = f"{work}/copy.raw"
        if os.path.exists(out):
            os.remove(out)
        asked = ["-f", "raw", "nbd://127.0.0.1:10899/n"]
        if links > 1 and client == "ours":
            asked = ["--image-opts", f"driver=raw,file.driver=nbd,file.host=127.0.0.1,file.port=10899,file.export=n,file.connections={links}"]
        began = time.monotonic()
        run = subprocess.run(["/usr/bin/time", "-f", "%M %U %S", "-o", f"{work}/top.c", f"{who[client]}/qemu-img", "convert", "-O", "raw"] + asked + [out])
        took = time.monotonic() - began
        assert run.returncode == 0
    finally:
        if delay:
            subprocess.run(["tc", "qdisc", "del", "dev", "lo", "root"], check=True)
        s.terminate()
        s.wait()
    top, user, system = open(f"{work}/top.c").read().split()[-3:]
    return {"MiB/s": SIZE / took / (1 << 20), "client s": float(user) + float(system), "client MiB": int(top) / 1024}


print("who | disk | what | size | connections | measure | ours | theirs | ours/theirs (~: they overlap)")
only = sys.argv[5] if len(sys.argv) > 5 else ""
for disk in ("raw", "qcow2") if only in ("", "server") else ():
    for write in (False, True):
        for kind in KINDS:
            for links in (1, 8):
                compare("server", "server", disk, write, kind, links, ("MiB/s", "server s", "server MiB", "server MiB after"))
for write in (False, True) if only in ("", "client") else ():
    for kind in KINDS:
        compare("client", "client", "raw", write, kind, 1, ("MiB/s", "client s", "client MiB"))
for delay, links in [(d, 1) for d in (0, 1, 5) if only in ("", "copy")] + [(d, n) for d in (0, 5) for n in (1, 4) if only in ("", "many")]:
    got = {"ours": [], "theirs": []}
    for r in range(rounds):
        for one in ("ours", "theirs") if r % 2 else ("theirs", "ours"):
            got[one].append(copy(one, delay, links))
    for what in ("MiB/s", "client s", "client MiB"):
        tell(f"copy | raw | read | whole, {delay} ms each way | {links} of ours and 1 of theirs", what, got)
