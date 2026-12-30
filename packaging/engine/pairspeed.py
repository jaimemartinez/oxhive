#!/usr/bin/env python3
"""Measures the net between two machines of the same computer: two whole Debian 13, each with a card of VirtIO on the same bridge.

    packaging/engine/pairspeed.py IMG IMAGE OUT [--forms vhost,vhost-2q,plain,vhost-rules] [--seconds 5] [--rounds 3] [--theirs PROGRAM] [--itself]

IMG is `qemu-img` or ours; IMAGE, debian-13-nocloud-amd64.qcow2. The forms take turns, round after round, each beginning with another one. What is written is the middle one of the rounds, with the least and the most.

    plain         QEMU by itself
    vhost         QEMU with vhost, on a bridge without rules
    vhost-2q      the same with two queues for each card
    vhost-rules   as vhost, on a bridge with rules of nftables like those that a network of Oxhive has: whose address it is, and who may call

Of each: TCP from the first to the second with 1 and with 4 streams, small datagrams (18 bytes), a ping one by one and one without rest. The processor is that of the WHOLE computer (/proc/stat), because part of the work is of nobody:
what the kernel does for the bridge falls on whoever is there. `--itself` measures too the net of one guest with itself, which is what its own system can do without any card.

Each machine has a second card, on a net of its own, for orders and answers only. It runs as root in a Debian 13 with KVM."""
import argparse, collections, json, os, re, socket, statistics, subprocess, sys, threading, time, traceback
import debian, netspeed

sh = netspeed.net.sh
BRIDGE, HOST = "oxpair", "198.18.7.254"


def rules():
    """What a card may say, and who may call: the second takes calls to iperf3 and pings of the first, and answers."""
    t = ["table bridge oxpair {"]
    for n in (1, 2):
        t += [f"chain out_{n} {{", f"ether saddr != 52:54:00:88:00:0{n} drop", f"ether type arp arp saddr ether != 52:54:00:88:00:0{n} drop", f"ether type arp arp saddr ip != {{ 0.0.0.0, 198.18.8.{n} }} drop", "ether type arp accept",
              f"ip saddr != 198.18.8.{n} drop", "goto deliver", "}"]
        t += [f"chain in_{n} {{", "ct state established,related accept", *(["ip protocol icmp accept", "tcp dport 5201 accept", "udp dport 5201 accept"] if n == 2 else []), "drop", "}"]
    t += ["chain deliver {", "oifname vmap { oxpair1 : goto in_1, oxpair2 : goto in_2 }", "drop", "}"]
    t += ["chain forward {", "type filter hook forward priority 0; policy drop;", "ether type != { ip, arp } drop", "iifname vmap { oxpair1 : goto out_1, oxpair2 : goto out_2 }", "}", "}"]
    # A chain has to be there before another goes to it.
    names = re.findall(r"chain (\w+)", "\n".join(t))
    return "table bridge oxpair {\n" + "\n".join(f"chain {n} {{ }}" for n in names if n != "forward") + "\n}\n" + "\n".join(t) + "\n"


class Answers(threading.Thread):
    """Takes what the guests send, each one by a connection: a line with its name and then all of it."""

    def __init__(self):
        super().__init__(daemon=True)
        self.s, self.got, self.bell = socket.create_server(("", 5005), backlog=8), {}, threading.Condition()

    def run(self):
        while True:
            c, _ = self.s.accept()
            with c:
                data = b""
                while more := c.recv(1 << 16):
                    data += more
            name, _, rest = data.decode(errors="replace").partition("\n")
            with self.bell:
                self.got[name] = rest
                self.bell.notify_all()

    def take(self, name, limit):
        with self.bell:
            assert self.bell.wait_for(lambda: name in self.got, limit), f"no answer to {name}"
            return self.got.pop(name)


def busy():
    """Seconds of processor that this computer has worked, its guests too."""
    with open("/proc/stat") as f:
        n = [int(x) for x in f.readline().split()[1:]]
    # user, nice, system, irq, softirq; the guests are in user already.
    return (n[0] + n[1] + n[2] + n[5] + n[6]) / os.sysconf("SC_CLK_TCK")


class Guest:
    def __init__(self, a, form, n, start, at, answers, out):
        self.n, self.at, self.answers, self.a, self.asked = n, f"{at}/{n}", answers, a, 0
        os.makedirs(self.at, exist_ok=True)
        disk = f"{self.at}/disk.qcow2"
        for f in (disk, f"{self.at}/serial"):
            if os.path.exists(f):
                os.remove(f)
        sh(a.img, "create", "-f", "qcow2", "-b", a.image, "-F", "qcow2", disk)
        args = [a.theirs, "-machine", "q35", "-accel", "kvm", "-cpu", "host", "-smp", "2", "-m", "1024", "-nodefaults", "-display", "none", *start()]
        args += ["-drive", f"file={disk},format=qcow2,if=none,id=disk0,cache=none", "-device", "virtio-blk-pci,drive=disk0", "-serial", f"unix:{self.at}/serial,server=on,wait=off"]
        args += ["-netdev", f"tap,id=orders,ifname=oxorder{n},script=no,downscript=no", "-device", f"virtio-net-pci,netdev=orders,mac=52:54:00:77:00:0{n}"]
        args += self.card(form)
        with open(f"{out}/order-{n}.txt", "w") as f:
            f.write(" ".join(args) + "\n")
        self.p = subprocess.Popen(args, stderr=open(f"{out}/engine-{n}.txt", "w"))
        self.serial = debian.Serial(f"{self.at}/serial", time.monotonic(), f"{out}/serial-{n}.txt")

    def card(self, form):
        queues = 2 if "-2q" in form else 1
        back = f"tap,id=net0,ifname=oxpair{self.n},script=no,downscript=no" + (f",queues={queues}" if queues > 1 else "") + (",vhost=on" if "vhost" in form else "")
        return ["-netdev", back, "-device", f"virtio-net-pci,netdev=net0,mac=52:54:00:88:00:0{self.n}" + (f",mq=on,vectors={2 * queues + 2}" if queues > 1 else "")]

    def ask(self, order, limit=60):
        return self.serial.ask(order, limit)

    def ready(self, form):
        self.serial.until(debian.LOGIN, 300)
        self.serial.s.sendall(b"root\n")
        self.serial.until(debian.PROMPT, 60)
        self.ask("stty -echo cols 200; bind 'set enable-bracketed-paste off'; dmesg -n 4; udevadm settle; systemctl stop systemd-networkd.socket systemd-networkd unattended-upgrades apt-daily.timer 2>/dev/null")
        for mac, address in ((f"52:54:00:77:00:0{self.n}", f"198.18.7.{self.n}"), (f"52:54:00:88:00:0{self.n}", f"198.18.8.{self.n}")):
            self.ask(f"D=$(basename $(dirname $(grep -l {mac} /sys/class/net/*/address))); ip link set $D up; ip addr flush dev $D; ip addr add {address}/24 dev $D")
        if "-2q" in form:
            self.ask("ethtool -L $D combined 2 2>&1; ls /sys/class/net/$D/queues")
        self.ask(f"mkdir /root/ip; cat </dev/tcp/{HOST}/{netspeed.FILES} | tar -xz -C /root/ip")
        self.ask(r'''L=$(dirname $(find /root/ip -name 'libiperf.so*' | head -1)); I=$(find /root/ip -name iperf3 | head -1); echo "LD_LIBRARY_PATH=$L $I \$*" >/root/iperf''')
        assert "iperf 3" in self.ask("bash /root/iperf --version"), "iperf3 does not run in the guest"
        self.ask("bash /root/iperf -s -D >/dev/null; sleep 1")

    def told(self, order, limit):
        """What an order writes, by the net of the orders."""
        self.asked += 1
        name = f"{self.n}-{self.asked}"
        self.serial.s.sendall(f"(echo {name}; {order}) >/root/said 2>&1; cat /root/said >/dev/tcp/{HOST}/5005\n".encode())
        got = self.answers.take(name, limit)
        self.serial.until(debian.PROMPT, 30)
        return got

    def end(self):
        self.serial.s.sendall(b"poweroff\n")
        try:
            self.p.wait(60)
        except subprocess.TimeoutExpired:
            self.p.kill()
            self.p.wait()


def memory(p):
    with open(f"/proc/{p.pid}/smaps_rollup") as f:
        return int(re.search(r"^Pss:\s+(\d+)", f.read(), re.M)[1]) / 1024


def flow(one, to, seconds, more):
    before, began = busy(), time.monotonic()
    got = json.loads(one.told(f"bash /root/iperf -J -c {to} -t {seconds} {more}", seconds + 60))
    used, took = busy() - before, time.monotonic() - began
    assert "error" not in got, got.get("error")
    return got["end"], used, took


def measure(a, one, two, note):
    to = "198.18.8.2"
    assert " 0% packet loss" in one.ask(f"ping -c 3 -i 0.2 {to}"), "they do not reach each other"
    for streams in (1, 4):
        end, used, took = flow(one, to, a.seconds, f"-P {streams}")
        its = end["sum_received"]
        note(f"TCP, {streams} at once, Gbit/s", its["bits_per_second"] / 1e9)
        note(f"TCP, {streams} at once, s of processor of the whole computer for each GB", used / (its["bytes"] / 1e9))
        note(f"TCP, {streams} at once, processors busy", used / took)
        note(f"TCP, {streams} at once, sent again", end["sum_sent"].get("retransmits", 0))
    end, used, took = flow(one, to, a.seconds, "-u -l 18 -b 0")
    its = end["sum"]
    arrived = its["packets"] - its["lost_packets"]
    note("small packets that arrive, thousands a second", arrived / its["seconds"] / 1e3)
    note("small packets that are sent, thousands a second", its["packets"] / its["seconds"] / 1e3)
    note("small packets, s of processor of the whole computer for each million", used / max(arrived / 1e6, 1e-9))
    all_ = sorted(float(x) * 1000 for x in re.findall(r"time=([\d.]+) ms", one.told(f"ping -i 0.01 -c 400 {to}", 60)))
    note("there and back at rest, half of them in, us", all_[len(all_) // 2])
    note("there and back at rest, nine of ten in, us", all_[int(len(all_) * 0.9)])
    note("there and back without rest, us", float(re.search(r"= [\d.]+/([\d.]+)/", one.told(f"ping -q -f -c 20000 {to}", 60))[1]) * 1000)
    note("memory of both programs, MiB", memory(one.p) + memory(two.p))


def itself(a, one, note):
    for streams in (1, 4):
        end, used, _ = flow(one, "127.0.0.1", a.seconds, f"-P {streams}")
        its = end["sum_received"]
        note(f"one guest with itself, TCP, {streams} at once, Gbit/s", its["bits_per_second"] / 1e9)
        note(f"one guest with itself, TCP, {streams} at once, s of processor for each GB", used / (its["bytes"] / 1e9))
    its = flow(one, "127.0.0.1", a.seconds, "-u -l 18 -b 0")[0]["sum"]
    note("one guest with itself, small packets, thousands a second", (its["packets"] - its["lost_packets"]) / its["seconds"] / 1e3)


def nets(form):
    """The bridge, its two taps, and the net of the orders; what an earlier turn left goes first."""
    for d in (BRIDGE, "oxpair1", "oxpair2", "oxorders", "oxorder1", "oxorder2"):
        subprocess.run(("ip", "link", "del", d), stderr=subprocess.DEVNULL)
    subprocess.run(("nft", "delete", "table", "bridge", "oxpair"), stderr=subprocess.DEVNULL)
    many = ["multi_queue"] if "-2q" in form else []
    for bridge, tap, more in ((BRIDGE, "oxpair", many), ("oxorders", "oxorder", [])):
        sh("ip", "link", "add", bridge, "type", "bridge", "stp_state", "0", "forward_delay", "0")
        sh("ip", "link", "set", bridge, "up")
        for n in (1, 2):
            sh("ip", "tuntap", "add", "dev", f"{tap}{n}", "mode", "tap", "vnet_hdr", *more)
            sh("ip", "link", "set", f"{tap}{n}", "master", bridge, "up")
    sh("ip", "addr", "add", f"{HOST}/24", "dev", "oxorders")
    if "rules" in form:
        subprocess.run(["nft", "-f", "-"], input=rules(), text=True, check=True)


def main():
    p = argparse.ArgumentParser()
    for n in ("img", "image", "out"):
        p.add_argument(n, type=os.path.abspath)
    p.add_argument("--forms", default="vhost,vhost-2q,plain,vhost-rules")
    p.add_argument("--theirs", default="/usr/bin/qemu-system-x86_64")
    p.add_argument("--seconds", type=int, default=5)
    p.add_argument("--rounds", type=int, default=3)
    p.add_argument("--itself", action="store_true")
    a = p.parse_args()
    at = "/var/tmp/pair"
    os.makedirs(at, exist_ok=True)
    os.makedirs(a.out, exist_ok=True)
    start, _ = debian.direct(a.img, a.image, at)
    data = netspeed.program()
    answers, server = Answers(), socket.create_server(("", netspeed.FILES), backlog=8)
    answers.start()

    def give():
        while True:
            with server.accept()[0] as c:
                c.sendall(data)

    threading.Thread(target=give, daemon=True).start()
    forms, all_, failed = a.forms.split(","), collections.defaultdict(list), []
    for r in range(a.rounds):
        for form in forms[r % len(forms) :] + forms[: r % len(forms)]:
            out = f"{a.out}/{form}-{r}"
            os.makedirs(out, exist_ok=True)
            both, began = [], time.monotonic()

            def note(what, v):
                all_[what, form].append(v)
                print(f"{form} {r}: {what}: {v:.3f}", flush=True)

            try:
                nets(form)
                for n in (1, 2):
                    both.append(Guest(a, form, n, start, at, answers, out))
                for g in both:
                    g.ready(form)
                measure(a, *both, note)
                if a.itself and form == forms[0]:
                    itself(a, both[0], note)
                for g in both:
                    g.end()
            except BaseException as e:
                if isinstance(e, KeyboardInterrupt):
                    raise
                failed.append(f"{form}, round {r}")
                traceback.print_exc(file=sys.stdout)
                for g in both:
                    if g.p.poll() is None:
                        g.p.kill()
                    g.p.wait()
                    with open(f"{out}/engine-{g.n}.txt") as f:
                        print(f"the program {g.n} said:", f.read()[-1500:])
            print(f"{form} {r}: {time.monotonic() - began:.0f} s", flush=True)
    lines = ["| What | " + " | ".join(forms) + " |", "|---" * (len(forms) + 1) + "|"]
    for what in dict.fromkeys(w for w, _ in all_):
        got = [all_.get((what, f)) for f in forms]
        lines.append(f"| {what} | " + " | ".join(f"{statistics.median(v):.2f} ({min(v):.2f}-{max(v):.2f})" if v else "-" for v in got) + " |")
    with open(f"{a.out}/pair.md", "w") as f:
        f.write("\n".join(lines) + "\n")
    print("\n".join(lines))
    sys.exit(f"failed: {'; '.join(failed)}" if failed else 0)


if __name__ == "__main__":
    main()
