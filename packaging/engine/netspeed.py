#!/usr/bin/env python3
"""Measures the network of our engine beside that of another program, with a whole Debian 13 in each one, the same disk, the same tap and the same card.

    packaging/engine/netspeed.py ENGINE THEIRS IMG IMAGE OUT [--cards e1000e,virtio-net-pci] [--seconds 10] [--rounds 3]

What it measures of each one: how much goes each way with TCP (Gbit/s), how much processor the program takes for each GB, how many small packets a second go each way (UDP of 18 bytes, which is the smallest frame), and how long one takes to go and
come back, alone and one after the other without rest. The two programs take turns, round after round, so that what else this computer does falls on both; what is written is the middle one of the rounds, and in `speed.txt` they are all.

It runs as root in a Debian 13 with KVM and iperf3 (netspeed.sh), whose program goes to the guest by the net itself."""
import argparse, collections, json, os, re, socket, statistics, subprocess, sys, threading, time, traceback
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


class Speed(net.Try):
    def used(self):
        """Seconds of processor of the program, its guest too."""
        with open(f"/proc/{self.p.pid}/stat") as f:
            t = f.read().rsplit(")", 1)[1].split()
        return (int(t[11]) + int(t[12])) / os.sysconf("SC_CLK_TCK")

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
        self.ask("systemctl stop unattended-upgrades apt-daily.timer 2>/dev/null; bash /root/iperf -s -D; sleep 1")

    def flow(self, *more):
        """From here to the guest, or with -R the other way around."""
        before, began = self.used(), time.monotonic()
        got = json.loads(net.sh("iperf3", "-J", "-c", net.THERE, "-t", str(self.a.seconds), *more))
        used, took = self.used() - before, time.monotonic() - began
        assert "error" not in got, got.get("error")
        return got["end"], used, took

    def measure(self, note):
        for way, more in (("to the guest", []), ("from the guest", ["-R"])):
            for streams in (1, 4):
                end, used, _ = self.flow("-P", str(streams), *more)
                its = end["sum_received"]
                note(f"TCP {way}, {streams} at once, Gbit/s", its["bits_per_second"] / 1e9)
                note(f"TCP {way}, {streams} at once, s of processor for each GB", used / (its["bytes"] / 1e9))
            end, used, took = self.flow("-u", "-l", "18", "-b", "0", *more)
            its = end["sum"]
            arrived = its["packets"] - its["lost_packets"]
            note(f"small packets {way}, thousands a second", arrived / its["seconds"] / 1e3)
            note(f"small packets {way}, s of processor for each million", used / (arrived / 1e6))
        for what, more in (("one by one", ["-i", "0.01", "-c", "500"]), ("without rest", ["-f", "-c", "20000"])):
            got = net.sh("ping", "-q", *more, net.THERE)
            note(f"there and back, {what}, us", float(re.search(r"= [\d.]+/([\d.]+)/", got)[1]) * 1000)
            note(f"there and back, {what}, lost %", float(re.search(r"([\d.]+)% packet loss", got)[1]))


def main():
    a = argparse.ArgumentParser()
    for n in ("engine", "theirs", "img", "image", "out"):
        a.add_argument(n, type=os.path.abspath)
    a.add_argument("--cards", default="e1000e,virtio-net-pci")
    a.add_argument("--seconds", type=int, default=10)
    a.add_argument("--rounds", type=int, default=3)
    a = a.parse_args()
    a.size = 0
    ours, out, at = a.engine, a.out, "/var/tmp/net"
    os.makedirs(at, exist_ok=True)
    os.makedirs(out, exist_ok=True)
    start, _ = debian.direct(a.img, a.image, at)
    net.tap()
    dhcp = net.Dhcp()
    dhcp.start()
    give(program())
    t = type("Nothing", (), {"data": b""})()
    all_, failed = collections.defaultdict(list), []
    for n in range(a.rounds):
        for card in a.cards.split(","):
            for who, engine in (("ours", ours), ("theirs", a.theirs)) if n % 2 == 0 else (("theirs", a.theirs), ("ours", ours)):
                a.engine, a.out = engine, f"{out}/{who}-{n}"
                one = Speed(a, card, start, at, dhcp, t)
                try:
                    one.ready()
                    one.measure(lambda what, v: all_[card, what, who].append(v))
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
    lines = ["| Card | What | Ours | Theirs | Ours for each one of theirs |", "|---|---|---|---|---|"]
    for card, what in dict.fromkeys((c, w) for c, w, _ in all_):
        o, t = (all_.get((card, what, who)) for who in ("ours", "theirs"))
        middle = [statistics.median(v) if v else None for v in (o, t)]
        ratio = f"{middle[0] / middle[1]:.2f}" if None not in middle and middle[1] else "-"
        lines.append(f"| {card} | {what} | " + " | ".join("-" if v is None else f"{v:.2f}" for v in middle) + f" | {ratio} |")
    with open(f"{out}/speed.md", "w") as f:
        f.write("\n".join(lines) + "\n")
    with open(f"{out}/speed.txt", "w") as f:
        f.writelines(f"{k}: {[round(x, 3) for x in v]}\n" for k, v in all_.items())
    print("\n".join(lines))
    sys.exit(f"failed: {'; '.join(failed)}" if failed else 0)


if __name__ == "__main__":
    main()
