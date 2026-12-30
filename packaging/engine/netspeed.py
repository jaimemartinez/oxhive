#!/usr/bin/env python3
"""Measures the network of our engine beside that of another program, with a whole Debian 13 in each one, the same disk, the same tap and the same card.

    packaging/engine/netspeed.py ENGINE THEIRS IMG IMAGE OUT [--cards e1000e,virtio-net-pci] [--seconds 10] [--rounds 3] [--also NAME=ENGINE ...] [--look] [--short] [--form CARD/NETDEV ...]

What it measures of each one: how much goes each way with TCP (Gbit/s), how much processor the program takes for each GB, how many small packets a second go each way (UDP of 18 bytes, which is the smallest frame), and how long one takes to go and
come back, alone and one after the other without rest. The two programs take turns, round after round, so that what else this computer does falls on both; what is written is the middle one of the rounds, and in `speed.txt` they are all.

With each flow go its counts: how many times the processors of the guest come out to KVM, and to the program, how many writes the program makes, and how many packets and bytes of each the tap sees. `agreed.txt` has what each guest agreed with its card.
The other program is measured too with vhost, where this computer has it, for the cards of VirtIO. `--also` takes other builds of ours.
With `--look`, after having measured it looks at each program with perf, apart because that takes time from it: how many of each call to the kernel and of each thing of KVM there are in a second (`calls-*.txt`), and where the processor's time goes (`time-*.txt`); and what happens in this computer while some packets go and come back at rest, one thing after the other (`rest.txt`). It also has the guest give 200 MB
by one connection of bash, as debian.py does, to somebody who only takes them and to somebody who sums them, which says how much of a figure is of who takes.

With `--ceiling PROGRAM` (the example `ceiling` of oxhive-engine-net) it also says what there is without a card: a copy of memory, the tap by itself, the net of this computer by two cables with no machine (`ceiling.txt`), and the net of the guest with itself.

It runs as root in a Debian 13 with KVM and iperf3 (netspeed.sh), whose program goes to the guest by the net itself."""
import argparse, collections, glob, hashlib, json, os, re, socket, statistics, subprocess, sys, threading, time, traceback
import debian, net

FILES = 5003


def program():
    """iperf3 with its libraries, as one file."""
    exe = net.sh("which", "iperf3").strip()
    libs = re.findall(r"=> (/\S+)", net.sh("ldd", exe))
    return subprocess.run(["tar", "-chzf", "-", exe, *libs], check=True, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL).stdout


def give(data):
    s = socket.create_server((net.HERE, FILES), backlog=8)

    def run():
        while True:
            c, _ = s.accept()
            with c:
                c.sendall(data)

    threading.Thread(target=run, daemon=True).start()


# With --fixed: the processors of the guest, that of all the rest of the program, and that of whoever is at the other end.
GUEST, PROGRAM, OTHER = (0, 1), 2, 3


def fix(p, qmp):
    """Each thread of a program where it stays, so that two turns of the same are the same."""
    guest = [c["thread-id"] for c in qmp("query-cpus-fast")]
    rest = {int(t) for t in os.listdir(f"/proc/{p.pid}/task")} - set(guest)
    for n in os.listdir("/proc"):
        if n.isdigit():
            try:
                with open(f"/proc/{n}/comm") as f:
                    rest |= {int(n)} if f.read().strip() == f"vhost-{p.pid}" else set()
            except OSError:
                pass
    for at, t in zip(GUEST, guest, strict=True):
        os.sched_setaffinity(t, {at})
    for t in rest:
        os.sched_setaffinity(t, {PROGRAM})
    return len(rest)


TAKERS, TAKEN = ((5011, "only takes them"), (5012, "sums them")), []


def takers():
    def run(s, sums):
        while True:
            c, _ = s.accept()
            with c:
                h, began = hashlib.sha256(), time.monotonic()
                while got := c.recv(1 << 18):
                    if sums:
                        h.update(got)
                TAKEN.append(time.monotonic() - began)

    for port, who in TAKERS:
        threading.Thread(target=run, args=(socket.create_server((net.HERE, port), backlog=8), who == "sums them"), daemon=True).start()


class Speed(net.Try):
    def used(self):
        """Seconds of processor of the program, its guest too."""
        with open(f"/proc/{self.p.pid}/stat") as f:
            t = f.read().rsplit(")", 1)[1].split()
        ticks = int(t[11]) + int(t[12])
        # An older kernel has the thread of vhost apart from the program.
        for n in os.listdir("/proc"):
            if n.isdigit() and int(n) != self.p.pid:
                try:
                    with open(f"/proc/{n}/stat") as f:
                        name, t = f.read().split("(", 1)[1].rsplit(")", 1)
                except OSError:
                    continue
                if name == f"vhost-{self.p.pid}":
                    ticks += int(t.split()[11]) + int(t.split()[12])
        return ticks / os.sysconf("SC_CLK_TCK")

    def counts(self):
        """What has been counted since the beginning, of what this computer lets see."""
        got = {}
        for at in glob.glob(f"/sys/kernel/debug/kvm/{self.p.pid}-*/"):
            for name, file in (("exits to KVM", "exits"), ("exits by a register", "mmio_exits"), ("exits by a port", "io_exits"), ("interruptions", "irq_injections")):
                if os.path.exists(at + file):
                    with open(at + file) as f:
                        got[name] = int(f.read())
        with open(f"/proc/{self.p.pid}/io") as f:
            got["writes of the program"] = int(re.search(r"syscw: (\d+)", f.read())[1])
        for name, file in (("packets of the guest", "rx_packets"), ("bytes of the guest", "rx_bytes"), ("packets to the guest", "tx_packets"), ("bytes to the guest", "tx_bytes"), ("lost by the tap", "tx_dropped")):
            with open(f"/sys/class/net/{net.TAP}/statistics/{file}") as f:
                got[name] = int(f.read())
        return got

    def ready(self):
        disk = f"{self.at}/disk.qcow2"
        if os.path.exists(disk):
            os.remove(disk)
        net.sh(self.a.img, "create", "-f", "qcow2", "-b", self.a.image, "-F", "qcow2", disk)
        self.begin()
        self.enter()
        assert self.address(), "no card"
        self.ask(f"mkdir /root/ip; cat </dev/tcp/{net.HERE}/{FILES} | tar -xz -C /root/ip")
        self.ask(r'''L=$(dirname $(find /root/ip -name 'libiperf.so*' | head -1)); I=$(find /root/ip -name iperf3 | head -1); echo "LD_LIBRARY_PATH=$L $I \$*" >/root/iperf''')
        assert "iperf 3" in self.ask("bash /root/iperf --version"), "iperf3 does not run in the guest"
        with open(f"{self.out}/agreed.txt", "w") as f:
            f.write(self.ask("for n in /sys/class/net/e*; do cat $n/device/features; ls $n/queues; ethtool -k ${n##*/}; done 2>&1; uname -r") + "\n")
        self.ask("systemctl stop unattended-upgrades apt-daily.timer 2>/dev/null; bash /root/iperf -s -D; sleep 1")
        if self.a.fixed:
            print(f"fixed: 2 of the guest and {fix(self.p, self.qmp)} more", flush=True)

    def flow(self, *more):
        """From here to the guest, or with -R the other way around."""
        counted, before, began = self.counts(), self.used(), time.monotonic()
        got = json.loads(net.sh("iperf3", "-J", "-c", net.THERE, "-t", str(self.a.seconds), *more))
        used, took = self.used() - before, time.monotonic() - began
        assert "error" not in got, got.get("error")
        self.counted = {k: v - counted[k] for k, v in self.counts().items() if k in counted}
        return got["end"], used, took

    def pings(self, note):
        """Each one by itself, with time to sleep between them, and not only their mean."""
        got = net.sh("ping", "-i", "0.01", "-c", "600", net.THERE)
        all_ = sorted(float(x) * 1000 for x in re.findall(r"time=([\d.]+) ms", got))
        assert len(all_) > 500, got[-300:]
        for what, at in (("half of them in", 0.5), ("nine of ten in", 0.9), ("99 of 100 in", 0.99)):
            note(f"there and back at rest, {what}, us", all_[int(at * (len(all_) - 1))])

    def short(self, note):
        self.pings(note)
        for way, more in (("to the guest", []), ("from the guest", ["-R"])):
            for streams in (1, 4):
                end, used, _ = self.flow("-P", str(streams), *more)
                its, c = end["sum_received"], self.counted
                note(f"TCP {way}, {streams} at once, Gbit/s", its["bits_per_second"] / 1e9)
                note(f"TCP {way}, {streams} at once, s of processor for each GB", used / (its["bytes"] / 1e9))
                for k in ("exits to KVM", "interruptions"):
                    note(f"TCP {way}, {streams} at once, {k} for each GB", c.get(k, 0) / (its["bytes"] / 1e9))

    def gives(self, note):
        """Only what the guest gives by TCP, for a form of the other program."""
        for streams in (1, 4):
            end, used, took = self.flow("-P", str(streams), "-R")
            its, c = end["sum_received"], self.counted
            note(f"{streams} at once, Gbit/s", its["bits_per_second"] / 1e9)
            note(f"{streams} at once, s of processor for each GB", used / (its["bytes"] / 1e9))
            note(f"{streams} at once, bytes for each packet", c["bytes of the guest"] / max(c["packets of the guest"], 1))
            for k in ("exits to KVM", "exits by a register", "interruptions", "writes of the program", "packets of the guest"):
                note(f"{streams} at once, {k} a second", c.get(k, 0) / took)

    def look_at_rest(self, known):
        """What happens, one thing after the other in the whole computer, while some packets go and come back at rest."""
        wanted = ["sched:sched_waking", "sched:sched_switch", "net:netif_rx", "net:net_dev_start_xmit", "irq:softirq_entry"]
        wanted += [f"kvm:kvm_{n}" for n in ("exit", "entry", "msi_set_irq", "apic_accept_irq", "fast_mmio", "mmio", "vcpu_wakeup", "eoi")]
        wanted += [f"syscalls:sys_{side}_{n}" for side in ("enter", "exit") for n in ("readv", "writev", "read", "write", "ioctl", "ppoll", "epoll_wait", "epoll_pwait")]
        data = f"{self.at}/perf.data"
        ping = subprocess.Popen(["ping", "-q", "-i", "0.01", "-c", "400", net.THERE], stdout=subprocess.DEVNULL)
        time.sleep(1.5)
        subprocess.run(["perf", "record", "-q", "-a", "-e", ",".join(e for e in wanted if e in known), "-o", data, "--", "sleep", "0.2"], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        with open(f"{self.out}/rest.txt", "w") as f:
            subprocess.run(["perf", "script", "-i", data, "-F", "comm,tid,cpu,time,event,trace"], stdout=f, stderr=subprocess.DEVNULL)
        ping.wait()

    def look(self, note):
        events = [f"syscalls:sys_enter_{n}" for n in ("writev", "write", "sendmsg", "readv", "read", "ioctl", "futex", "ppoll", "epoll_wait", "epoll_pwait")]
        events += [f"kvm:{n}" for n in ("kvm_exit", "kvm_mmio", "kvm_fast_mmio", "kvm_pio", "kvm_msi_set_irq", "kvm_set_irq", "kvm_halt_poll_ns")]
        known = subprocess.run(["perf", "list", "--raw-dump", "tracepoint"], stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True).stdout.split()
        events = [e for e in events if e in known] or ["cpu-clock"]
        pid = str(self.p.pid)
        self.look_at_rest(known)
        for way, more in (("to", []), ("from", ["-R"])):
            for streams in (1, 4):
                name = f"{way}-{streams}"
                flow = subprocess.Popen(["iperf3", "-c", net.THERE, "-t", "12", "-P", str(streams), *more], stdout=subprocess.DEVNULL)
                time.sleep(1.5)
                before, began = self.counts(), time.monotonic()
                got = subprocess.run(["perf", "stat", "-x", ";", "-e", ",".join(events), "-p", pid, "--", "sleep", "3"], stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True).stdout
                took = time.monotonic() - began
                with open(f"{self.out}/calls-{name}.txt", "w") as f:
                    f.write(got + "\n" + "".join(f"{k}: {(v - before.get(k, 0)) / took:.0f} a second\n" for k, v in self.counts().items()))
                data = f"{self.at}/perf.data"
                subprocess.run(["perf", "record", "-q", "-e", "cpu-clock", "-F", "2000", "-g", "-o", data, "-p", pid, "--", "sleep", "3"], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
                with open(f"{self.out}/time-{name}.txt", "w") as f:
                    for what in (["--sort", "comm"], ["--sort", "comm,dso"], ["--sort", "comm,sym"], ["--children", "--sort", "sym"]):
                        said = subprocess.run(["perf", "report", "-i", data, "--stdio", "-g", "none", *([] if "--children" in what else ["--no-children"]), "--percent-limit", "0.1", *what], stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True).stdout
                        f.write(said + "\n")
                flow.wait()
        self.ask("head -c 200000000 /dev/urandom >/dev/shm/up", 100)
        for port, who in (TAKERS):
            for _ in range(3):
                before = len(TAKEN)
                self.ask(f"cat /dev/shm/up >/dev/tcp/{net.HERE}/{port}", 100)
                self.wait(lambda: len(TAKEN) > before, 20)
                note(f"200 MB from the guest, to who {who}, Gbit/s", 200e6 * 8 / TAKEN[-1] / 1e9)
        self.ask("rm /dev/shm/up")

    def itself(self, note):
        """The net of the guest with itself: nothing of it goes by the card."""
        for what, more in (("TCP, 1 at once", ""), ("TCP, 4 at once", "-P 4"), ("small packets", "-u -l 18 -b 0")):
            got = self.ask(f"bash /root/iperf -c 127.0.0.1 -f m -t {self.a.seconds} {more} | grep -E 'receiver' | tail -1", self.a.seconds + 60)
            rate = re.search(r"([\d.]+) Mbits/sec", got)
            lost = re.search(r"(\d+)/(\d+) \(", got)
            if what == "small packets":
                note(f"the guest with itself, {what}, thousands a second", (int(lost[2]) - int(lost[1])) / self.a.seconds / 1e3)
            else:
                note(f"the guest with itself, {what}, Gbit/s", float(rate[1]) / 1e3)

    def memory(self, note):
        """What the program has in memory without its guest, which is by far its largest piece."""
        with open(f"/proc/{self.p.pid}/smaps") as f:
            pieces = re.split(r"\n(?=[0-9a-f]+-[0-9a-f]+ )", f.read())
        there = [(int(re.search(r"\nSize: +(\d+)", p)[1]), int(re.search(r"\nPss: +(\d+)", p)[1])) for p in pieces]
        note("memory of the program without its guest, MiB", (sum(p for _, p in there) - max(there)[1]) / 1024)

    def measure(self, note):
        def counted(what):
            c = self.counted
            packets = c["packets of the guest"] + c["packets to the guest"]
            for k, v in c.items():
                note(f"{what}: {k}", v)
            note(f"{what}: bytes for each packet", (c["bytes of the guest"] + c["bytes to the guest"]) / max(packets, 1))

        for way, more in (("to the guest", []), ("from the guest", ["-R"])):
            for streams in (1, 4):
                end, used, _ = self.flow("-P", str(streams), *more)
                its = end["sum_received"]
                note(f"TCP {way}, {streams} at once, Gbit/s", its["bits_per_second"] / 1e9)
                note(f"TCP {way}, {streams} at once, s of processor for each GB", used / (its["bytes"] / 1e9))
                counted(f"TCP {way}, {streams} at once")
            end, used, took = self.flow("-u", "-l", "18", "-b", "0", *more)
            its = end["sum"]
            arrived = its["packets"] - its["lost_packets"]
            note(f"small packets {way}, thousands a second", arrived / its["seconds"] / 1e3)
            note(f"small packets {way}, s of processor for each million", used / (arrived / 1e6))
            counted(f"small packets {way}")
        for what, more in (("one by one", ["-i", "0.01", "-c", "500"]), ("without rest", ["-f", "-c", "20000"])):
            got = net.sh("ping", "-q", *more, net.THERE)
            note(f"there and back, {what}, us", float(re.search(r"= [\d.]+/([\d.]+)/", got)[1]) * 1000)
            note(f"there and back, {what}, lost %", float(re.search(r"([\d.]+)% packet loss", got)[1]))


def ceiling(program, seconds):
    """What this computer gives with no machine. Without a program, only by two cables, and with each end where it is with --fixed."""
    lines = net.sh(program, "oxceil0", str(seconds)).splitlines() if program else ["with fixed processors:"]
    # The first ones may still be going away.
    one, two, space = ("oxceil1", "oxceil2", "oxceil") if program else ("oxfixed1", "oxfixed2", "oxfixed")
    here, there = "198.18.9.1", "198.18.9.2"
    net.sh("ip", "netns", "add", space)
    server = None
    try:
        net.sh("ip", "link", "add", one, "type", "veth", "peer", "name", two, "netns", space)
        for n, at, of in (((), here, one), (("-n", space), there, two)):
            net.sh("ip", *n, "addr", "add", f"{at}/24", "dev", of)
            net.sh("ip", *n, "link", "set", of, "up")
        server = subprocess.Popen(["ip", "netns", "exec", space, "iperf3", "-s"], stdout=subprocess.DEVNULL, preexec_fn=None if program else lambda: os.sched_setaffinity(0, set(GUEST)))
        time.sleep(1)
        for streams in (1, 4):
            got = json.loads(net.sh("iperf3", "-J", "-c", there, "-t", str(seconds), "-P", str(streams)))["end"]["sum_received"]
            lines.append(f"TCP by two cables with no machine, {streams} at once, Gbit/s: {got['bits_per_second'] / 1e9:.1f}")
        got = json.loads(net.sh("iperf3", "-J", "-c", there, "-t", str(seconds), "-u", "-l", "18", "-b", "0"))["end"]["sum"]
        lines.append(f"small packets by two cables, thousands a second: {(got['packets'] - got['lost_packets']) / got['seconds'] / 1e3:.1f}")
        got = sorted(float(x) * 1000 for x in re.findall(r"time=([\d.]+) ms", net.sh("ping", "-i", "0.01", "-c", "500", there)))
        lines.append(f"there and back at rest by two cables, half of them in, us: {got[len(got) // 2]:.0f}")
    finally:
        if server:
            server.terminate()
            server.wait()
        net.sh("ip", "netns", "del", space)
    return lines


def main():
    a = argparse.ArgumentParser()
    for n in ("engine", "theirs", "img", "image", "out"):
        a.add_argument(n, type=os.path.abspath)
    a.add_argument("--cards", default="e1000e,virtio-net-pci")
    a.add_argument("--seconds", type=int, default=10)
    a.add_argument("--rounds", type=int, default=3)
    a.add_argument("--form", action="append", default=[], help="options of the card and of its -netdev for the other program, as `event_idx=off/` or `/sndbuf=212992`")
    a.add_argument("--short", action="store_true", help="only the ping at rest and TCP each way")
    a.add_argument("--look", action="store_true")
    a.add_argument("--fixed", action="store_true", help="the guest in the processors 0 and 1, the rest of the program in 2, and all else in 3")
    a.add_argument("--also", action="append", default=[], help="another build of ours, NAME=PATH, and options of its card if they are given: NAME=PATH=rx_queue_size=1024")
    a.add_argument("--theirs-with", action="append", default=[], help="the other program with vhost and these options of its card too, in every round")
    a.add_argument("--ceiling", type=os.path.abspath)
    a = a.parse_args()
    a.size = 0
    ours, out, at = a.engine, a.out, "/var/tmp/net"
    os.makedirs(at, exist_ok=True)
    os.makedirs(out, exist_ok=True)
    start, _ = debian.direct(a.img, a.image, at)
    if a.ceiling:
        with open(f"{out}/ceiling.txt", "w") as f:
            f.write("\n".join(ceiling(a.ceiling, a.seconds)) + "\n")
    if a.fixed:
        # Whatever this one starts from here on begins there too.
        os.sched_setaffinity(0, {OTHER})
        if a.ceiling:
            with open(f"{out}/ceiling.txt", "a") as f:
                f.write("\n".join(ceiling(None, a.seconds)) + "\n")
    net.tap()
    dhcp = net.Dhcp()
    dhcp.start()
    give(program())
    takers()
    t = type("Nothing", (), {"data": b""})()
    all_, failed = collections.defaultdict(list), []
    all_of = [("ours", ours, "", ""), ("theirs", a.theirs, "", "")]
    for x in a.also:
        name, path, *more = x.split("=", 2)
        all_of.append((name, os.path.abspath(path), "", f",{more[0]}" if more else ""))
    if os.path.exists("/dev/vhost-net"):
        all_of.append(("theirs with vhost", a.theirs, ",vhost=on", ""))
        all_of += [(f"theirs with vhost {x}", a.theirs, ",vhost=on", f",{x}") for x in a.theirs_with]
    for n in range(a.rounds):
        for card in a.cards.split(","):
            # Each round begins with another one.
            for who, a.engine, a.outside, a.more in all_of[n % len(all_of) :] + all_of[: n % len(all_of)]:
                if (a.outside or a.more) and not card.startswith("virtio"):
                    continue
                a.out = f"{out}/{who.replace(' ', '-')}-{n}"
                one = Speed(a, card, start, at, dhcp, t)
                try:
                    one.ready()
                    (one.short if a.short else one.measure)(lambda what, v: all_[card, what, who].append(v))
                    one.memory(lambda what, v: all_[card, what, who].append(v))
                    if a.ceiling:
                        one.itself(lambda what, v: all_[card, what, who].append(v))
                    if a.look and n == 0:
                        one.look(lambda what, v: all_[card, what, who].append(v))
                    one.end()
                except BaseException as e:
                    # A guest that says nothing more ends as if the program did.
                    if isinstance(e, KeyboardInterrupt):
                        raise
                    failed.append(f"{who}, {card}, round {n}")
                    traceback.print_exc(file=sys.stdout)
                    if getattr(one, "p", None) and one.p.poll() is None:
                        one.p.kill()
                        one.p.wait()
    names = [who for who, *_ in all_of]
    lines = ["| Card | What | " + " | ".join(names) + " | Ours for each one of theirs |", "|---" * (len(names) + 3) + "|"]
    for card, what in dict.fromkeys((c, w) for c, w, _ in all_):
        middle = [statistics.median(v) if v else None for v in (all_.get((card, what, who)) for who in names)]
        ratio = f"{middle[0] / middle[1]:.2f}" if None not in middle[:2] and middle[1] else "-"
        lines.append(f"| {card} | {what} | " + " | ".join("-" if v is None else f"{v:.2f}" for v in middle) + f" | {ratio} |")
    # What each thing that the other program does is worth to it.
    forms = collections.defaultdict(dict)
    for n, form in enumerate(["/", *a.form, "/"] if a.form else []):
        card, outside = form.split("/")
        a.engine, a.more, a.outside, a.out = a.theirs, card and f",{card}", outside and f",{outside}", f"{out}/form-{n}"
        one = Speed(a, "virtio-net-pci", start, at, dhcp, t)
        try:
            one.ready()
            (one.short if a.short else one.gives)(lambda what, v: forms[what].__setitem__(n, v))
            one.end()
        except Exception:
            failed.append(f"theirs with {form}")
            traceback.print_exc(file=sys.stdout)
            if getattr(one, "p", None) and one.p.poll() is None:
                one.p.kill()
                one.p.wait()
    if forms:
        whole = ["/", *a.form, "/"]
        lines += ["", "Theirs in other forms, one turn of each. The first and the last are as it comes.", "", "| Form | " + " | ".join(forms) + " |", "|---" * (len(forms) + 1) + "|"]
        lines += [f"| {form} | " + " | ".join(f"{v[n]:.2f}" if n in v else "-" for v in forms.values()) + " |" for n, form in enumerate(whole)]
    with open(f"{out}/speed.md", "w") as f:
        f.write("\n".join(lines) + "\n")
    with open(f"{out}/speed.txt", "w") as f:
        f.writelines(f"{k}: {[round(x, 3) for x in v]}\n" for k, v in all_.items())
    print("\n".join(lines))
    sys.exit(f"failed: {'; '.join(failed)}" if failed else 0)


if __name__ == "__main__":
    main()
