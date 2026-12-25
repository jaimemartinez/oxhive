#!/usr/bin/env python3
"""Trial of the two cards for the way to the node, in a test machine with real cables to cut and real power cuts.

    sudo packaging/trial/way.py --system iso --image oxhive.iso --hash-with target/release/oxhive-vm --work DIR [--dhcp] PART...
    sudo packaging/trial/way.py --system cloud --image ubuntu.img --deb oxhive.deb --work DIR [--dhcp] PART...

With `iso` the node is the one that our image installs, with the network that the installer wrote. With `cloud` it is an
image of Ubuntu with systemd, where the package and the same network are put.

    whole     two cards, each cable cut, a restart, and one card again
    nobody    the new card leads nowhere, so nobody can say yes, also without the service
    dark      the new card has no cable
    make drop the power goes while it is done, and while it is undone
    nowhere   the power goes and the new card leads nowhere
    forget    that these cuts lose what the drive was not told to keep (forgetful.py)

Needs KVM, qemu-system-x86, qemu-utils and xorriso. Only for a computer that is thrown away after: it is never tried on a card of its own."""
import argparse, base64, http.client, json, os, re, shutil, socket, ssl, subprocess, sys, threading, time, traceback

sys.dont_write_bytecode = True
sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "../iso"))
import trial as t
from trial import check, sh, wait

LOST = (OSError, http.client.HTTPException)
# Of the four cards, three are of the network of the node, and the last one is of whoever tries it.
MAC = {n: f"02:00:00:00:00:0{n}" for n in (1, 2, 3, 9)}
NET, TEST = "/etc/systemd/network", "198.51.100.10"
HAND = f"""import http.server as h, subprocess as s
class H(h.BaseHTTPRequestHandler):
    def do_POST(q):
        r = s.run(["sh", "-c", q.rfile.read(int(q.headers["content-length"])).decode()], stdout=s.PIPE, stderr=s.STDOUT)
        q.send_response(200); q.send_header("content-length", str(len(r.stdout))); q.end_headers(); q.wfile.write(r.stdout)
    def log_message(*a): pass
h.ThreadingHTTPServer(("{TEST}", 99), H).serve_forever()
"""
UNIT = "[Unit]\nStartLimitIntervalSec=0\n[Service]\nExecStart=/usr/bin/python3 /opt/hand.py\nRestart=always\nRestartSec=1\n[Install]\nWantedBy=multi-user.target\n"
# How the trial gives orders to the machine, through a card that has nothing to do with the way to the node.
FILES = {"/opt/hand.py": HAND, "/etc/systemd/system/hand.service": UNIT, f"{NET}/20-test.network": f"[Match]\nPermanentMACAddress={MAC[9]}\n\n[Network]\nAddress={TEST}/24\n"}


def writes(files):
    return "".join(f"mkdir -p {os.path.dirname(p)}\nbase64 -d >{p} <<'E'\n{base64.encodebytes(x.encode()).decode()}E\n" for p, x in files.items())


class Machine:
    """`apart` are the cards that lead nowhere, though they have a cable. `without` are those without a cable."""

    def __init__(self, disk, apart=(), without=(3,), more=()):
        self.ports = [t.free_port() for _ in range(3)]
        page, hand, other = self.ports
        path = f"{A.work}/way-qmp"
        if os.path.exists(path):
            os.remove(path)
        a = ["qemu-system-x86_64", "-accel", "kvm", "-cpu", "host", "-smp", "2", "-m", "3072", "-machine", "q35", "-display", "none", "-no-reboot", "-S", "-qmp", f"unix:{path},server=on,wait=off", "-serial", f"file:{A.work}/way.log"]
        a += ["-drive", f"file={disk},format={'raw' if disk.startswith('nbd:') else 'qcow2'},if=none,id=d,cache=writeback", "-device", "ide-hd,bus=ide.0,drive=d,serial=DISK1,bootindex=1", *more]
        a += ["-netdev", f"user,id=w,net=192.0.2.0/24,host=192.0.2.1,dhcpstart=192.0.2.15,hostfwd=tcp:127.0.0.1:{page}-{IP}:8443", "-netdev", "hubport,id=h0,hubid=0,netdev=w"]
        for n in (1, 2, 3):
            a += ["-netdev", f"hubport,id=h{n},hubid={int(n in apart)}", "-device", f"virtio-net-pci,netdev=h{n},id=n{n},mac={MAC[n]}"]
        a += ["-netdev", f"user,id=m,ipv6=off,net=198.51.100.0/24,host=198.51.100.1,hostfwd=tcp:127.0.0.1:{hand}-{TEST}:99,hostfwd=tcp:127.0.0.1:{other}-{TEST}:8443", "-device", f"virtio-net-pci,netdev=m,mac={MAC[9]}"]
        self.p = subprocess.Popen(a)
        s = socket.socket(socket.AF_UNIX)
        if not wait(lambda: self.p.poll() is not None or s.connect_ex(path) == 0, 20, 0.1) or self.p.poll() is not None:
            raise SystemExit("QEMU does not start")
        self.f = s.makefile("rw")
        self.f.readline()
        self.qmp("qmp_capabilities")
        for n in without:
            self.cable(n, False)
        self.qmp("cont")

    qmp = t.Machine.qmp

    def cable(self, n, on):
        self.qmp("set_link", name=f"n{n}", up=on)

    def cut(self):
        self.p.kill()
        self.p.wait()


def text(*said):
    return [str(x)[:900] for x in said]


def ok(name, good, *said):
    return check(good, f"{time.time() - BEGAN:6.0f} s", name, *text(*said))


def hand(command, seconds=60):
    c = http.client.HTTPConnection("127.0.0.1", M.ports[1], timeout=seconds)
    c.request("POST", "/", command)
    return c.getresponse().read().decode()


def quietly(command):
    try:
        return hand(command, 5)
    except LOST:
        return None


def page(way=0):
    """The page, through the way to the node, or through the other card with 2."""
    def first():
        return next(iter(re.findall(r"Password: (\S+)", quietly("cat /var/lib/oxhive/logs/vm.log") or "")), None)
    if not wait(lambda: quietly("echo here") == "here\n", 300):
        raise SystemExit("the machine does not start, or does not take orders")
    p = t.Page("127.0.0.1", M.ports[way], t.PASSWORD if A.system == "iso" else wait(first, 120))
    if not p.login(120):
        raise SystemExit("the page does not let in: " + str(p.api("GET", "/me")))
    return p


def answers():
    c = http.client.HTTPSConnection("127.0.0.1", M.ports[0], timeout=0.7, context=ssl._create_unverified_context())
    try:
        c.request("GET", "/")
        return c.getresponse().status == 200
    except LOST:
        return False
    finally:
        c.close()


class Watch:
    """The longest silence for somebody who opens the page again and again."""

    def __enter__(self):
        self.end, self.good = False, [time.time()]
        self.thread = threading.Thread(target=self.look)
        self.thread.start()
        return self

    def look(self):
        while not self.end:
            if answers():
                self.good.append(time.time())
            time.sleep(0.05)

    def __exit__(self, *_):
        self.end = True
        self.thread.join()
        self.good.append(time.time())
        self.said = f"the longest silence {max(b - a for a, b in zip(self.good, self.good[1:])):.1f} s"


def start(keeps=0.5, **k):
    """Always the same node, as it was before the first time, on a drive that loses what it was not told to keep."""
    global M, DRIVE, TURN
    if M:
        M.cut()
    if DRIVE:
        DRIVE.kill()
        DRIVE.wait()
    d, first, TURN = f"{A.work}/way.raw", f"{A.work}/first.raw", TURN + 1
    if not os.path.exists(first):
        sh("qemu-img", "convert", "-O", "raw", f"{A.work}/first.qcow2", first)
    sh("cp", "--sparse=always", first, d)
    for old in (DOOR, DOOR + ".said"):
        if os.path.exists(old):
            os.remove(old)
    with open(DOOR + ".said", "w") as f:
        DRIVE = subprocess.Popen([sys.executable, os.path.join(os.path.dirname(os.path.abspath(__file__)), "forgetful.py"), "--file", d, "--socket", DOOR, "--keeps", str(keeps), "--seed", str(TURN), "--witness"], stdout=f, stderr=f)
    if not wait(lambda: "ready" in lost(), 20, 0.1):
        raise SystemExit("the drive does not begin: " + lost())
    M = Machine(f"nbd:unix:{DOOR}", **k)


def lost():
    with open(DOOR + ".said") as f:
        return f.read()


def told():
    """What the drive says of each cut: lost, of how many not kept, lost although flushed, and flushes answered."""
    return re.findall(r"^power cut: (\d+) blocks lost of (\d+).*\nwitness: (\d+) blocks lost.*; (\d+) flushes.*\n", lost(), re.M)


def power(**k):
    """It goes, and what the drive was not told to keep goes with it. Then it comes back."""
    global M, CUTS
    before = len(told())
    M.cut()
    if not wait(lambda: len(told()) > before, 120, 0.05):
        raise SystemExit("the drive did not say what it lost: " + lost())
    gone, had, wrong, flushes = map(int, told()[-1])
    print(f"     {gone} blocks lost of {had} not kept, after {flushes} flushes", flush=True)
    if wrong:
        raise SystemExit("the drive of the trial lost what had been flushed, so this is no trial of the node: " + lost())
    if not flushes:
        raise SystemExit("no flush gets to the drive, so its cuts prove nothing: " + lost())
    CUTS += gone > 0
    M = Machine(f"nbd:unix:{DOOR}", **k)
    return time.time()


def ask():
    return {"thing": "way", "points": ["way.cards"], "cards": {"card": CARD[1], "with": CARD[2]}}


def make(p, seconds=60):
    s, c = p.api("POST", "/setup/show", ask())
    return (s, c) if s != 200 else p.api("POST", "/setup/make", ask() | {"sum": c["sum"], "seconds": seconds}, seconds=130)


def point(p):
    return next(x for x in p.api("GET", "/setup")[1]["points"] if x["id"] == "way.cards")


def one(name, seconds=3):
    """One card with its address, nothing of ours left, and whoever is outside gets there."""
    seen = []

    def look():
        files, kept, card = quietly(f"ls {NET}"), quietly("ls /var/lib/oxhive-keeper"), quietly(f"ip -br addr show {CARD[1]}")
        seen[:] = [files, kept, card, answers()]
        return seen[3] and files == BASE and kept is not None and "journal.json" not in kept and f"{IP}/24" in (card or "")
    return ok(name, wait(look, seconds, 0.5), *([] if seen[3] and seen[0] == BASE else seen))


def how():
    return hand(f"ip -4 -br addr show {CARD[1]}; ip -4 route; ip -6 -br addr show {CARD[1]}; ip -6 route show default | sed 's/ expires.*//'; ip -br link show {CARD[2]}")


# ---- The parts ----


def whole():
    start()
    p = page()
    r = p.api("GET", "/setup")[1].get("way") or {}
    ok("it is offered over the network that is there", r.get("card") == CARD[1] and {x["name"]: bool(x["why_not"]) for x in r["others"]} == {CARD[2]: False, CARD[3]: False, CARD[9]: True}, json.dumps(r))
    before = how()
    with Watch() as w:
        s, v = make(p)
    if not ok("two cards", s == 200 and v and v["through"] == [IP], s, v, w.said):
        return
    id = {"id": v["id"]}
    s, v = page(2).api("POST", "/setup/confirm", id)
    ok("through another card it is not confirmed", s == 409, s, v)
    s, v = p.api("POST", "/setup/confirm", id)
    ok("through the new one it is", s == 204, s, v)
    ok("it is told", point(p)["good"], point(p)["is"])
    for n in (2, 1):
        with Watch() as w:
            M.cable(n, False)
            time.sleep(4)
        ok(f"without the cable of {CARD[n]} it answers", answers(), w.said)
        ok("and it is told", wait(lambda: point(p)["good"] is False, 15), point(p)["is"])
        M.cable(n, True)
        time.sleep(2)
    power()
    p = page()
    ok("after a power cut there are two", wait(lambda: point(p)["good"], 15), point(p)["is"])
    hand("ip link add link oxnode0 name trialv type vlan id 5")
    s, c = p.api("POST", "/setup/back/show", {"thing": "way"})
    ok("it is not undone with something on top", s == 409, c)
    hand("ip link del trialv")
    s, c = p.api("POST", "/setup/back/show", {"thing": "way"})
    if not ok("undoing it is shown", s == 200, *([] if s == 200 else [s, c])):
        return
    with Watch() as w:
        s, v = p.api("POST", "/setup/back", {"thing": "way", "sum": c["sum"], "seconds": 60}, seconds=130)
    if not ok("undone, and it waits", s == 200 and v, s, v, w.said):
        return
    ok("the group is gone at once", "oxnode0" not in hand("ip link"), hand("ip -br link"))
    s, v = p.api("POST", "/setup/confirm", {"id": v["id"]})
    ok("and it is confirmed", s == 204, s, v)
    one("one card again", 15)
    # IPv6 asks again who gives the way out, and it is not known when.
    since = time.time()
    ok("all is as before", wait(lambda: how() == before, 120, 2), f"after {time.time() - since:.0f} s", *([] if how() == before else [before, how()]))
    s, v = make(p)
    if ok("and it can be made again", s == 200, s, v):
        p.api("POST", "/setup/drop", {"id": v["id"]}, seconds=130)
        one("and left", 15)


def nobody():
    start(apart=(2,))
    p = page(2)
    if A.dhcp:
        # There nobody gives the address of the node, so it is not even left to be confirmed.
        s, v = make(p, 30)
        ok("without its address it is not left in", s == 409 and "does not have the address" in str(v), s, v)
        return one("all is as it was", 30)
    s, v = make(p, 30)
    began = time.time()
    if not ok("made", s == 200, s, v):
        return
    ok("the only way is cut", wait(lambda: not answers(), 5, 0.2))
    if one("nobody confirms, and it undoes itself", 60):
        print(f"     after {time.time() - began:.1f} s, with 30 to confirm", flush=True)
    time.sleep(2)
    last = p.api("GET", "/setup")[1]["last"]
    ok("and it is told", last and last[-1]["how"] == "expired", last)
    s, v = make(p, 30)
    if ok("made again", s == 200, s, v):
        hand("systemctl kill -s KILL oxhive-keeper; systemctl stop oxhive-keeper")
        ok("the service is stopped and the only way is cut", quietly("systemctl is-active oxhive-keeper") != "active\n" and not answers())
        one("without the service too", 60)


def dark():
    start(without=(2, 3))
    p = page()
    with Watch() as w:
        s, v = make(p)
    ok("a card without a cable is not left in", s == 409, s, v, w.said)
    one("all is as it was", 10)


def cuts(what, moments, **k):
    before = CUTS
    for after in moments:
        start(**k)
        p = page(2)
        if what == "drop":
            s, v = make(p, 120)
            go = "/setup/drop", {"id": s == 200 and v["id"]}
        else:
            s, c = p.api("POST", "/setup/show", ask())
            go = "/setup/make", ask() | {"sum": s == 200 and c["sum"], "seconds": 120}
        if not ok(f"ready to {what} it", s == 200, *([] if s == 200 else [s, v if what == "drop" else c])):
            continue
        threading.Thread(target=lambda: p.api("POST", *go, seconds=130), daemon=True).start()
        time.sleep(after)
        back = power(**k)
        if one(f"power cut {after} s after: {what}{', and nowhere to go' if k else ''}", 240):
            print(f"     answers {time.time() - back:.0f} s after the power is back", flush=True)
    ok(f"some of these {len(moments)} cuts did lose something", CUTS > before, CUTS - before)


def forget():
    """That these cuts are cuts: what was only written is gone, and what was also flushed is there."""
    start(keeps=0)
    page()
    put = lambda name, letter, more: f"head -c 1048576 /dev/zero | tr '\\0' {letter} | dd of=/opt/{name} bs=1M iflag=fullblock oflag=direct conv=notrunc{more} status=none"
    # Another program can ask the drive to keep all, just between the write and the cut.
    for _ in range(3):
        hand("; ".join(put(n, "a", ",fsync") for n in ("told", "untold")) + "; sync")
        hand(f"{put('told', 'b', ',fsync')}; {put('untold', 'b', '')}")
        power()
        page()
        seen = hand("head -c 3 /opt/told; head -c 3 /opt/untold")
        if seen != "bbbbbb":
            break
    ok("the drive loses what it was not told to keep, and nothing else", seen == "bbbaaa", seen)


MOMENTS = [0, 0.1, 0.2, 0.3, 0.4, 0.5, 0.7, 1, 1.5, 2, 3, 4]


def nowhere():
    cuts("make", [0.2, 0.4, 0.7, 1, 2, 4], apart=(2,))
    if A.dhcp:
        # While it waits for an address that nobody is going to give.
        return cuts("make", [15, 40], apart=(2,))
    start(apart=(2,))
    s, v = make(page(2), 900)
    if ok("made", s == 200, s, v) and ok("the only way is cut", wait(lambda: not answers(), 5, 0.2)):
        back = power(apart=(2,))
        if one("back by itself after a power cut while it waits", 240):
            print(f"     answers {time.time() - back:.0f} s after the power is back, with 900 to confirm", flush=True)


PARTS = {"forget": forget, "whole": whole, "nobody": nobody, "dark": dark, "make": lambda: cuts("make", MOMENTS), "drop": lambda: cuts("drop", MOMENTS), "nowhere": nowhere}


# ---- The node ----


def iso():
    """What our image installs. By its console it only gets the way to give it orders."""
    t.prepare(A.image, A.hash_with, A.work)
    disks = [(t.disk("node"), "DISK1")]
    if not t.installs("node", disks, more=t.as_root(), net='address = "dhcp"' if A.dhcp else f'address = "{IP}/24"\ngateway = "192.0.2.1"\ndns = ["192.0.2.1"]'):
        raise SystemExit("it does not install")
    m = t.Machine("node-first", disks)
    try:
        m.until(["login: "], 300)
        if not check(m.root(), "root comes in by the console"):
            t.tail(m)
            raise SystemExit("no console")
        e, said = m.run(writes(FILES) + f"systemctl enable hand.service && cat {NET}/10-oxhive.network && systemctl is-enabled systemd-networkd oxhive-keeper && networkctl --version | head -1 && sync")
        check(e == 0, "the node of the installer, ready", said)
        m.qmp("system_powerdown")
        check(m.ended(240), "it turns off in order")
    finally:
        m.cut()
    sh("qemu-img", "create", "-q", "-f", "qcow2", "-b", disks[0][0], "-F", "raw", f"{A.work}/first.qcow2")


def cloud():
    """The package has to find QEMU, and the machine has no network: something with its name, since no machine is started."""
    at, first = f"{A.work}/seed", f"{A.work}/first.qcow2"
    shutil.rmtree(at, ignore_errors=True)
    os.makedirs(at)
    shutil.copy(A.deb, f"{at}/oxhive.deb")
    net = f"[Match]\nPermanentMACAddress={MAC[1]}\nType=ether\n\n[Network]\n" + ("DHCP=yes\n\n[DHCPv4]\nClientIdentifier=mac\n" if A.dhcp else f"Address={IP}/24\nGateway=192.0.2.1\nDNS=192.0.2.1\n")
    https = "[Service]\nEnvironment=OXHIVE_HTTPS=[::]:8443\n"
    with open(f"{at}/node.sh", "w") as f:
        f.write(f"""set -ex
for p in qemu-system-x86/qemu-system-x86_64 qemu-utils/qemu-img; do
    d=/root/${{p%/*}}; mkdir -p $d/DEBIAN $d/usr/bin
    printf '#!/bin/sh\\necho QEMU emulator version 8.2.2\\n' >$d/usr/bin/${{p#*/}}; chmod 755 $d/usr/bin/${{p#*/}}
    printf 'Package: %s\\nVersion: 99\\nArchitecture: all\\nMaintainer: x <x@example.com>\\nDescription: only for this trial\\n' ${{p%/*}} >$d/DEBIAN/control
    dpkg-deb --build $d $d.deb
done
dpkg -i /root/*.deb "$1/oxhive.deb"
rm -rf /etc/netplan; touch /etc/cloud/cloud-init.disabled
{writes(FILES | {f"{NET}/10-oxhive.network": net, "/etc/systemd/system/oxhive.service.d/https.conf": https})}systemctl enable systemd-networkd systemd-resolved hand.service oxhive-keeper
systemctl disable systemd-networkd-wait-online || true
networkctl --version | head -1
sync
""")
    # To a file first: whoever asks for a name at the serial port, when it starts, cuts off all that was writing there.
    with open(f"{at}/user-data", "w") as f:
        f.write("#cloud-config\nruncmd:\n  - mkdir -p /run/seed && mount -o ro /dev/disk/by-label/cidata /run/seed\n  - (sh /run/seed/node.sh /run/seed && echo WAY-READY || echo WAY-FAILED) >/root/way.log 2>&1\n  - (echo WAY-BEGIN; tail -n 80 /root/way.log) >/dev/ttyS0 || (sleep 2; tail -n 80 /root/way.log >/dev/ttyS0)\n  - poweroff\n")
    with open(f"{at}/meta-data", "w") as f:
        f.write("instance-id: way\nlocal-hostname: way-node\n")
    sh("xorriso", "-as", "mkisofs", "-quiet", "-V", "cidata", "-J", "-r", "-o", f"{at}.iso", at, stderr=subprocess.DEVNULL)
    kind = json.loads(sh("qemu-img", "info", "--output=json", A.image))["format"]
    if os.path.exists(first):
        os.remove(first)
    sh("qemu-img", "create", "-q", "-f", "qcow2", "-b", os.path.realpath(A.image), "-F", kind, first, "8G")
    m = Machine(first, more=["-drive", f"file={at}.iso,format=raw,media=cdrom,readonly=on,if=none,id=s", "-device", "ide-cd,bus=ide.1,drive=s"])
    ended = wait(lambda: m.p.poll() is not None, 900)
    m.cut()
    with open(f"{A.work}/way.log", errors="replace") as f:
        said = f.read()
    if not check(ended and "WAY-READY" in said, "the node with the package, ready"):
        print(said[said.rfind("WAY-BEGIN"):][:9000] if "WAY-BEGIN" in said else said[-9000:])
        raise SystemExit("the node was not made")


def names():
    """The card of each address, and what there is before anything is tried."""
    global CARD, BASE
    start()
    page()
    got = dict(reversed(l.split()) for l in hand('for i in /sys/class/net/*; do echo "${i##*/} $(cat $i/address)"; done').splitlines() if len(l.split()) == 2)
    CARD, BASE = {n: got[m] for n, m in MAC.items()}, hand(f"ls {NET}")
    print("     the cards:", CARD, "| the files:", BASE.split(), "|", hand("networkctl --version | head -1; . /etc/os-release; echo $PRETTY_NAME; uname -r").split("\n"), flush=True)


if __name__ == "__main__":
    x = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    x.add_argument("--system", required=True, choices=("iso", "cloud"))
    for o in ("--image", "--work"):
        x.add_argument(o, required=True)
    x.add_argument("--hash-with")
    x.add_argument("--deb")
    x.add_argument("--dhcp", action="store_true")
    x.add_argument("parts", nargs="+", choices=PARTS)
    A = x.parse_args()
    if A.system == "iso" and not A.hash_with or A.system == "cloud" and not A.deb:
        x.error("--hash-with is needed with iso, and --deb with cloud")
    BEGAN, M, CARD, BASE, DRIVE, TURN, CUTS = time.time(), None, {}, "", None, 0, 0
    IP = "192.0.2.15" if A.dhcp else "192.0.2.10"
    os.makedirs(A.work, exist_ok=True)
    A.work = os.path.realpath(A.work)
    DOOR = f"{A.work}/way.sock"
    try:
        iso() if A.system == "iso" else cloud()
        names()
        for part in A.parts:
            print(f"==== {part}", flush=True)
            before = len(t.failed)
            try:
                PARTS[part]()
            except (Exception, SystemExit) as e:
                traceback.print_exc()
                ok(part, False, "it broke", repr(e))
            if len(t.failed) > before:
                print(quietly(f"ls {NET} /var/lib/oxhive-keeper; ip -br addr; cat /proc/net/bonding/oxnode0; journalctl -b --no-pager -o short-monotonic -u oxhive-keeper -u 'oxhive-keeper-undo-*' -u systemd-networkd | tail -60"), flush=True)
    finally:
        if M:
            M.cut()
        if DRIVE:
            DRIVE.kill()
    print("failed:", len(t.failed), *(" ".join(map(str, f)) for f in t.failed), sep="\n     ")
    sys.exit(bool(t.failed))
