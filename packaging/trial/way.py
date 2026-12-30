#!/usr/bin/env python3
"""Trial of the two cards for the way to the node, in a test machine with real cables to cut and real power cuts.

    sudo packaging/trial/way.py --system iso --image oxhive.iso --hash-with target/release/oxhive-vm --work DIR [--dhcp] PART... [--moments 0.2 0.2]
    sudo packaging/trial/way.py --system cloud --image ubuntu.img --deb oxhive.deb --work DIR [--dhcp] PART...
    sudo packaging/trial/way.py --system made --image node.qcow2 --password WORD [--kernel vmlinuz] --work DIR [--dhcp] PART...

With `iso` the node is the one that our image installs, with the network that the installer wrote. With `cloud` it is an
image of Ubuntu with systemd, where the package and the same network are put. `made` is a disk where that was done already,
and `--kernel` is for one that does not start by itself.

    whole     two cards, each cable cut, a restart, and one card again
    nobody    the new card leads nowhere, so nobody can say yes, also without the service
    dark      the new card has no cable
    make drop the power goes while it is done, and while it is undone
    nowhere   the power goes and the new card leads nowhere
    forget    that these cuts lose what the drive was not told to keep (forgetful.py)
    joined    both cards at once: the other end is a group of LACP of Linux, and each cable is cut. Then back, in its two steps
    slow      the same with a switch that asks slowly: nobody confirms it, the power goes meanwhile and with one card in the group
    unjoined  the same with a switch that does not speak it, that speaks it at one card only, and with two switches
    older     the version of before (--older, only with cloud) is installed with a group half made, half undone and of one card, and the power goes
    broken    each file system of /etc/fstab but the one of the system is spoilt in its turn, and whether the node comes back with its network

Needs KVM, qemu-system-x86, qemu-utils and xorriso. Only for a computer that is thrown away after: it is never tried on a card of its own."""
import argparse, base64, http.client, json, os, re, shutil, socket, ssl, subprocess, sys, threading, time, traceback

sys.dont_write_bytecode = True
sys.path[:0] = [os.path.dirname(os.path.abspath(__file__)), os.path.join(os.path.dirname(os.path.abspath(__file__)), "../iso")]
import lacp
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

    def __init__(self, disk, apart=(), without=(3,), more=(), switch=None):
        self.ports = [t.free_port() for _ in range(3)]
        page, hand, other = self.ports
        path = f"{A.work}/way-qmp"
        if os.path.exists(path):
            os.remove(path)
        a = ["qemu-system-x86_64", "-accel", "kvm", "-cpu", "host", "-smp", "2", "-m", "3072", "-machine", "q35", "-display", "none", "-no-reboot", "-S", "-qmp", f"unix:{path},server=on,wait=off", "-serial", f"file:{A.work}/way.log"]
        a += ["-drive", f"file={disk},format={'raw' if disk.startswith('nbd:') else 'qcow2'},if=none,id=d,cache=writeback", *more]
        if A.kernel:
            a += ["-device", "virtio-blk-pci,drive=d", "-kernel", A.kernel, "-append", "root=/dev/vda rw console=ttyS0 net.ifnames=0 quiet"]
        else:
            a += ["-device", "ide-hd,bus=ide.0,drive=d,serial=DISK1,bootindex=1"]
        a += ["-netdev", f"user,id=w,net=192.0.2.0/24,host=192.0.2.1,dhcpstart=192.0.2.15,hostfwd=tcp:127.0.0.1:{page}-{IP}:8443", "-netdev", "hubport,id=h0,hubid=0,netdev=w"]
        for n in (1, 2, 3):
            a += ["-netdev", f"tap,id=h{n},ifname=waycard{n},script=no,downscript=no" if switch and n < 3 else f"hubport,id=h{n},hubid={int(n in apart)}"]
            # Without a speed there is no LACP, and this kind of card has none unless it is told.
            a += ["-device", f"virtio-net-pci,netdev=h{n},id=n{n},mac={MAC[n]},speed=1000,duplex=full"]
        if switch:
            a += ["-netdev", "tap,id=u,ifname=wayup,script=no,downscript=no", "-netdev", "hubport,id=h9,hubid=0,netdev=u"]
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


class Switch(lacp.Switch):
    """The other end of the first two cards, on a bridge of its own."""

    def __init__(self, kind, slow=False):
        self.links = ["waycard1", "waycard2", "wayup"]
        for n in self.links:
            sh("ip", "tuntap", "add", n, "mode", "tap")
        sh("ip", "link", "add", "waybridge", "type", "bridge")
        self.links.append("waybridge")
        sh("ip", "link", "set", "wayup", "master", "waybridge")
        for l in ("waybridge", "wayup"):
            sh("ip", "link", "set", l, "up")
        super().__init__(kind, self.links[:2], "waybridge", MAC[1], self.inside, lambda n, on: M.cable(n, on), slow)

    @staticmethod
    def inside():
        try:
            said = hand("; ".join(f"cat /sys/class/net/{CARD[n]}/flags" for n in (1, 2)), 3).split()
            return [bool(int(flags, 16) & 1) for flags in said]
        except (*LOST, AttributeError) as e:
            raise OSError(e)

    def close(self):
        super().close()
        for l in reversed(self.links):
            subprocess.run(["ip", "link", "del", l])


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
    p = t.Page("127.0.0.1", M.ports[way], A.password or (t.PASSWORD if A.system == "iso" else wait(first, 120)))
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
        self.most = max(b - a for a, b in zip(self.good, self.good[1:]))
        self.said = f"the longest silence {self.most:.1f} s"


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


def busy():
    """What makes a cut find something to lose: a node that is still, or whose system keeps the last seconds in its own memory, has
    nothing in the drive that it was not told to keep. Something writes without end and never asks for it, and the system hands over at
    once what is written, so a file that nobody flushed gets to the drive too, and can be lost there in any order."""
    said = hand("mkdir -p /opt; head -c 4194304 /dev/zero >/opt/noise; sync; cd /proc/sys/vm; echo 5 >dirty_writeback_centisecs; echo 5 >dirty_expire_centisecs; "
                "nohup sh -c 'while :; do dd if=/dev/urandom of=/opt/noise bs=16k count=256 oflag=direct conv=notrunc; done' >/dev/null 2>&1 &")
    if said:
        raise SystemExit("the node cannot be kept busy: " + said)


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


def ask(**mode):
    return {"thing": "way", "points": ["way.cards"], "cards": {"card": CARD[1], "with": CARD[2], **mode}}


def make(p, seconds=60, **mode):
    s, c = p.api("POST", "/setup/show", ask(**mode))
    return (s, c) if s != 200 else p.api("POST", "/setup/make", ask(**mode) | {"sum": c["sum"], "seconds": seconds}, seconds=130)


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


def alone(name, w, seconds=15):
    """The card of before in the group, speaking LACP with the switch, with the address of the node, and nothing waits."""
    seen = []

    def look():
        files, kept, bond, address = quietly(f"ls {NET}") or "", quietly("ls /var/lib/oxhive-keeper"), quietly("cat /proc/net/bonding/oxnode0") or "", quietly("ip -br addr show oxnode0") or ""
        inside = re.findall(r"Slave Interface: (\S+)", bond)
        seen[:] = [files.split(), kept, inside, address, w.ports(), answers()]
        whole = sorted(seen[0]) == sorted(BASE.split() + ["04-oxhive-node-1.network", "05-oxhive-node.netdev", "05-oxhive-node.network"])
        return seen[5] and seen[4] == 1 and whole and inside == [CARD[1]] and f"{IP}/24" in address and kept is not None and "journal.json" not in kept
    return ok(name, wait(look, seconds, 0.5), *seen)


def back(p, name):
    """Whether it is done and confirmed, and the longest silence."""
    s, c = p.api("POST", "/setup/back/show", {"thing": "way"})
    if not ok(f"{name}: it is shown", s == 200, *([] if s == 200 else [s, c])):
        return False
    with Watch() as seen:
        s, v = p.api("POST", "/setup/back", {"thing": "way", "sum": c["sum"], "seconds": 60}, seconds=130)
        time.sleep(3)
    if not ok(f"{name}: done, and it waits", s == 200 and v, s, v, seen.said):
        return False
    s, v = wait(answers, 30) and p.api("POST", "/setup/confirm", {"id": v["id"]}) or (0, "it does not answer")
    # As the switch waits a minute and a half at most, more than some seconds is that the node stopped speaking to it.
    return ok(f"{name}: confirmed, with no more than 5 s of silence", s == 204 and seen.most < 5, s, v, seen.said)


def leave(p, w):
    """The group with one card goes, after somebody takes its port out of the group in the switch."""
    if p.api("GET", "/setup")[1]["way"]["one"]["heard"]:
        s, c = p.api("POST", "/setup/back/show", {"thing": "way"})
        ok("the group is not taken away while the switch speaks LACP", s == 409 and "still speaks LACP" in str(c), s, c)
        with Watch() as seen:
            w.apart(1)
            time.sleep(15)
        ok("its port out of the group in the switch: the node answers again before 17 s", answers() and seen.most < 14, seen.said)
    ok("the node sees that nobody speaks it", wait(lambda: p.api("POST", "/setup/back/show", {"thing": "way"})[0] == 200, 30, 1))
    back(p, "the group goes")
    one("one card again", 15)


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
    busy()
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
    ok("all is as before", wait(lambda: how() == before, 120, 2), f"after {time.time() - since:.0f} s", *([] if how() == before else [before, how(), hand("ip -6 addr")]))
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


def autopsy():
    """A node that is not reached any way says nothing of itself: whether it runs, what it wrote on its screen, and what is on its drive."""
    print("     QEMU", "goes on" if M.p.poll() is None else f"ended by itself with {M.p.returncode}", flush=True)
    print("     " + str(M.qmp("query-status").get("return")) if M.p.poll() is None else "", flush=True)
    M.cut()
    # The one that serves the drive keeps nothing when it is cut, so the drive is as the node would find it.
    wait(lambda: False, 2)
    d = f"{A.work}/way.raw"
    sh("cp", "--sparse=always", d, f"{A.work}/failed-{TURN}.raw")
    shutil.copy(f"{A.work}/way.log", f"{A.work}/failed-{TURN}.log")
    with open(f"{A.work}/way.log", errors="replace") as f:
        print(f.read()[-7000:], flush=True)
    # The partition of the system is the largest one.
    parts = json.loads(subprocess.run(["sfdisk", "--json", d], stdout=subprocess.PIPE, text=True).stdout)["partitiontable"]["partitions"]
    root = f"{d}?offset={max(parts, key=lambda p: p['size'])['start'] * 512}"
    for ask in (f"ls -l {NET}", "ls -l /var/lib/oxhive-keeper", *(f"cat {NET}/{n}" for n in ("10-oxhive.network", "20-test.network", "05-oxhive-node.netdev", "05-oxhive-node.network", "04-oxhive-node-1.network", "04-oxhive-node-2.network")), "cat /var/lib/oxhive-keeper/journal.json"):
        print(f"     {ask}:", subprocess.run(["debugfs", "-R", ask, root], stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, errors="replace").stdout, flush=True)


def cuts(what, moments, **k):
    before, moments = CUTS, A.moments or moments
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
        busy()
        threading.Thread(target=lambda: p.api("POST", *go, seconds=130), daemon=True).start()
        time.sleep(after)
        back = power(**k)
        if one(f"power cut {after} s after: {what}{', and nowhere to go' if k else ''}", 240):
            print(f"     answers {time.time() - back:.0f} s after the power is back", flush=True)
        elif quietly("echo here") is None:
            autopsy()
    # One that comes just after a flush loses nothing, and there cannot be many of those.
    ok(f"at least half of these {len(moments)} cuts did lose something", (CUTS - before) * 2 >= len(moments), CUTS - before)


def forget():
    """That these cuts are cuts: what was only written is gone, and what was also flushed is there."""
    start(keeps=0)
    page()
    put = lambda name, letter, more: f"head -c 1048576 /dev/zero | tr '\\0' {letter} | dd of=/opt/{name} bs=1M iflag=fullblock oflag=direct conv=notrunc{more} status=none"
    # Another program can ask the drive to keep all, just between the write and the cut.
    for _ in range(3):
        said = hand("mkdir -p /opt; " + "; ".join(put(n, "a", ",fsync") for n in ("told", "untold")) + "; sync")
        said += hand(f"{put('told', 'b', ',fsync')}; {put('untold', 'b', '')}")
        if said:
            raise SystemExit("it could not be written: " + said)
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
        busy()
        back = power(apart=(2,))
        if one("back by itself after a power cut while it waits", 240):
            print(f"     answers {time.time() - back:.0f} s after the power is back, with 900 to confirm", flush=True)


def with_switch(kind, part, slow=False):
    # The one before does not go on while the switch changes.
    if M:
        M.cut()
    w = Switch(kind, slow)
    try:
        start(switch=kind)
        part(w)
    finally:
        M.cut()
        w.close()


def joined():
    def part(w):
        p = page()
        with Watch() as seen:
            s, v = make(p, mode="lacp")
        if not ok("both cards at once", s == 200 and v and v["through"] == [IP], s, v, seen.said):
            return
        ok("the switch sees the two as one", w.ports() == 2, w.ports())
        s, v = p.api("POST", "/setup/confirm", {"id": v["id"]})
        ok("and it is confirmed through them", s == 204, s, v)
        ok("it is told", point(p)["good"], point(p)["is"])
        for n in (2, 1):
            with Watch() as seen:
                w.cable(n, False)
                time.sleep(5)
            ok(f"without the cable of {CARD[n]} it answers", answers(), seen.said)
            ok("the switch works with the other one", w.ports() == 1, w.ports())
            ok("and it is told", wait(lambda: point(p)["good"] is False, 15), point(p)["is"])
            w.cable(n, True)
            ok("with it again, both work at the two ends", wait(lambda: point(p)["good"] and w.ports() == 2, 30), point(p)["is"], w.ports())
        busy()
        power(switch=True)
        p = page()
        ok("after a power cut both work", wait(lambda: point(p)["good"] and w.ports() == 2, 30), point(p)["is"], w.ports())
        if back(p, "back to one card") and alone("one card, which goes on speaking LACP", w):
            leave(p, w)
    with_switch("lacp", part)


def slow():
    """A card that stops speaking LACP is not reached for a minute and a half here."""
    def made(p, seconds=60):
        with Watch() as seen:
            s, v = make(p, seconds, mode="lacp")
        return ok("both cards at once", s == 200 and v, s, v, seen.said) and v["id"]

    def part(w):
        p = page()
        if not made(p, 30):
            return
        with Watch() as seen:
            time.sleep(140)
        ok("nobody confirms it, and the node goes on answering", seen.most < 5, seen.said)
        alone("the card of before stays in the group", w)
        last = p.api("GET", "/setup")[1]["last"]
        ok("and it is told", last and last[-1]["how"] == "expired" and "speaking LACP" in (last[-1].get("stays") or ""), last)
        id = made(p)
        if not id:
            return
        s, v = p.api("POST", "/setup/confirm", {"id": id})
        ok("the second card comes in again", s == 204 and w.ports() == 2 and point(p)["good"], s, v, w.ports())
        back(p, "back to one card")
        alone("one card, which goes on speaking LACP", w)
        busy()
        power(switch=True)
        p = page()
        alone("after a power cut the same card speaks it", w, 60)
        if made(p, 900):
            busy()
            power(switch=True)
            p = page()
            alone("a power cut while the second one waits to be confirmed", w, 60)
        leave(p, w)
        # And from the beginning: what was there before was one card without a group.
        w.together(1)
        if made(p, 900):
            busy()
            power(switch=True)
            p = page()
            alone("a power cut while the group waits to be confirmed", w, 60)
    with_switch("lacp", part, slow=True)


def unjoined():
    for kind, what in (("none", "the switch does not speak LACP"), ("one", "it speaks it only at the first card"), ("two", "each card goes to another switch")):
        def part(w):
            p, began = page(), time.time()
            with Watch() as seen:
                s, v = make(p, mode="lacp")
            ok(f"{what}: it is not left in", s == 409 and "the switch does not work with" in str(v), s, v, f"told after {time.time() - began:.1f} s,", seen.said)
            if kind == "none":
                return one("all is as it was", 30)
            # It answered at the card of before, so that one goes on speaking to it.
            if alone(f"{what}: the card of before stays in the group", w, 30):
                leave(p, w)
        with_switch(kind, part)


def version(which):
    """The machine that serves the page starts again with it, so whoever was in asks again."""
    said = hand(f"dpkg -i --force-downgrade /opt/{which}.deb >/tmp/dpkg 2>&1; echo $?; tail -n 5 /tmp/dpkg", 300)
    if not ok(f"the {which} version is installed", said.startswith("0\n"), said):
        raise SystemExit("without it there is nothing to look at")
    return page(2)


def older():
    if not A.older:
        raise SystemExit("--older is needed")
    kept = lambda: hand("ls /var/lib/oxhive-keeper").split()

    def step(p, seconds):
        s, c = p.api("POST", "/setup/back/show", {"thing": "way"})
        return p.api("POST", "/setup/back", {"thing": "way", "sum": c["sum"], "seconds": seconds}, seconds=130) if s == 200 else (s, c)

    def pair(p, w, name):
        return ok(name, wait(lambda: point(p)["good"] and w.ports() == 2 and answers(), 60), point(p)["is"], w.ports(), kept())

    def part(w):
        p = page(2)
        s, v = make(p, 900, mode="lacp")
        if not ok("both cards at once, and nobody confirms it", s == 200 and v, s, v):
            return
        version("older")
        busy()
        since = power(switch=True)
        if one("a group half made: that version puts back the card of before", 240):
            print(f"     answers {time.time() - since:.0f} s after the power is back", flush=True)

        p = version("newer")
        s, v = make(p, 900, mode="lacp")
        if not ok("both cards again", s == 200 and v, s, v):
            return
        s, v = p.api("POST", "/setup/confirm", {"id": v["id"]})
        ok("and confirmed", s == 204, s, v)
        s, v = step(p, 900)
        if not (ok("the first step back, and nobody confirms it", s == 200 and v, s, v) and alone_waits(w)):
            return
        version("older")
        busy()
        power(switch=True)
        pair(page(2), w, "a step half made: that version puts the second card back")

        p = version("newer")
        if not back(p, "the first step back"):
            return
        p = version("older")
        busy()
        power(switch=True)
        p = page(2)
        alone("a group of one card goes on with that version", w, 60)
        s, v = step(p, 30)
        ok("it takes it away, though the switch still speaks LACP", s == 200 and v, s, v)
        alone("nobody confirms it, and the group is there again", w, 240)

        p = version("newer")
        s, v = make(p, 900, mode="lacp")
        if not ok("the second card comes in again", s == 200 and v, s, v):
            return
        s, v = p.api("POST", "/setup/confirm", {"id": v["id"]})
        ok("and it is confirmed", s == 204, s, v)
        s, v = step(p, 900)
        if not ok("the first step back once more", s == 200 and v, s, v):
            return
        id = {"id": v["id"]}
        p = version("older")
        s, v = p.api("POST", "/setup/confirm", id)
        ok("it is confirmed in that version, which forgets it", s == 204 and "done-way.json" not in kept(), s, v, kept())
        alone("and the node goes on with one card", w)
        s, v = p.api("POST", "/setup/back/show", {"thing": "way"})
        ok("there it cannot be taken away", s == 409, s, v)
        p = version("newer")
        ok("the newer one offers it again", "way" in p.api("GET", "/setup")[1]["undo"], p.api("GET", "/setup")[1]["undo"])
        leave(p, w)
    with_switch("lacp", part, slow=True)


def alone_waits(w):
    return ok("one card in the group", wait(lambda: w.ports() == 1 and answers(), 15), w.ports())


DATA = "/var/lib/oxhive"
# Its root is not a folder any more, which no check mends by itself. At rest first, so that its journal does not put it back.
SPOIL = f"""d=$(findmnt -no SOURCE {DATA}); sync; fsfreeze -f {DATA}; debugfs -w -R 'set_inode_field <2> mode 0100700' $d 2>&1; sync -d $d; debugfs -R 'stat <2>' $d 2>/dev/null | grep Type:"""
MEND = f"""d=$(findmnt -sno SOURCE {DATA} | sed 's/^UUID=//'); d=$(blkid -U $d); debugfs -w -R 'set_inode_field <2> mode 0040700' $d 2>&1; sync -d $d; debugfs -R 'stat <2>' $d 2>/dev/null | grep Type:"""
MOUNT = f"s#^UUID=[^ ]*\\( {DATA} \\)#UUID=01234567-89ab-cdef-0123-456789abcdef\\1#"


def volume():
    """The one with the machines, in our image: the node has to come back without it, say so, and write nothing in its place."""
    def those(p):
        return [x["name"] for x in p.api("GET", "/users")[1]], [(x["id"], x["settings"]["name"]) for x in p.api("GET", "/vms")[1]], p.fingerprint()

    for kind, spoil, mend in (("damaged", SPOIL, MEND), ("missing", f"cp /etc/fstab /root/fstab; sed -i '{MOUNT}' /etc/fstab; sync; grep {DATA} /etc/fstab", "cat /root/fstab >/etc/fstab; sync; cat /etc/fstab")):
        start()
        p = page(2)
        s, v = p.api("POST", "/vms", {"id": 100, "settings": {"name": "kept", "cores": 1, "memory_mib": 64, "networks": []}, "disks": []})
        ok("a machine is made", s in (200, 201, 202) and wait(lambda: any(x["id"] == 100 for x in p.api("GET", "/vms")[1]), 60), s, v)
        before = those(p)
        hand("sync")
        said = hand(spoil)
        if not ok(f"the volume is {kind}", "Type: regular" in said if kind == "damaged" else "01234567-89ab" in said, said):
            continue
        back = power()
        if not ok(f"with it {kind}, the node has its network", wait(lambda: quietly("echo here") == "here\n", 300)):
            autopsy()
            continue
        print(f"     answers {time.time() - back:.0f} s after the power is back", flush=True)
        wait(lambda: "activating" not in (quietly(f"systemctl is-active {DATA[1:].replace('/', '-')}.mount") or "activating"), 150, 2)
        # What waits for the volume gives up later than the network comes.
        state = wait(lambda: (lambda x: x if x and x != "starting" else None)((quietly("systemctl is-system-running") or "").strip()), 150, 2) or hand("systemctl is-system-running; systemctl list-jobs --no-pager")
        ok("it is not in maintenance", state in ("degraded", "running"), state)
        ok("the volume is not mounted", hand(f"findmnt -kn {DATA}") == "", hand(f"findmnt -kn {DATA}"))
        said = hand("systemctl start oxhive oxhive-machines; systemctl is-active oxhive oxhive-machines", 240)
        ok("Oxhive does not run, nor when it is started by hand", said.split()[-2:] in (["inactive"] * 2, ["failed"] * 2, ["inactive", "failed"], ["failed", "inactive"]), said)
        said = hand(f"touch {DATA}/x; ls -A {DATA} | wc -l")
        ok("root cannot write in its place, which is empty", "not permitted" in said and said.split()[-1] == "0", said)
        ok("the console says it", wait(lambda: "is not mounted" in (quietly("cat /dev/vcs1") or ""), 30, 2), hand("cat /dev/vcs1; cat /run/oxhive-screen/issue"))
        ok("and so does SSH", "is not mounted" in hand("cat /run/motd.d/oxhive"), hand("cat /run/motd.d/oxhive"))
        said = hand(mend)
        ok("the volume is mended", "Type: directory" in said if kind == "damaged" else "01234567-89ab" not in said, said)
        power()
        after = those(page(2))
        ok("the users, the machines and the certificate are as before", after == before, before, after)
        ok("and nothing says that it is not mounted", wait(lambda: quietly("ls /run/motd.d/oxhive 2>/dev/null; echo done") == "done\n", 30, 2))


def broken():
    """As a drive that loses the beginning of one. What counts is the network: without it nobody can mend the node from afar."""
    start()
    page()
    those = [l.split() for l in hand("grep -v '^#' /etc/fstab").splitlines()]
    those = [l for l in those if len(l) > 3 and l[1].startswith("/") and l[1] != "/"]
    ok("there are file systems to spoil", those, those)
    for _, where, _, options, *_ in those:
        if where == DATA:
            volume()
            continue
        start()
        page()
        said = hand(f"d=$(findmnt -no SOURCE {where}) && dd if=/dev/zero of=$d bs=1M count=4 oflag=direct conv=fsync,notrunc status=none && echo spoilt")
        if not ok(f"{where} ({options}) is spoilt", said == "spoilt\n", said):
            continue
        back = power()
        came = wait(lambda: quietly("echo here") == "here\n", 240)
        name = f"without {where} the node {'has its network' if came else 'has no network at any card'}, {time.time() - back:.0f} s after the power is back"
        # The image of Ubuntu is not ours: there it is only looked at.
        if A.system == "iso":
            ok(name, came)
        else:
            print("    ", name, flush=True)
        if came:
            print(hand("systemctl is-system-running; systemctl --failed --no-legend --plain; networkctl --no-legend"), flush=True)
        else:
            print("     QEMU", "goes on" if M.p.poll() is None else f"ended by itself with {M.p.returncode}", flush=True)
            with open(f"{A.work}/way.log", errors="replace") as f:
                print(f.read()[-3000:], flush=True)


PARTS = {"older": older, "broken": broken, "joined": joined, "slow": slow, "unjoined": unjoined, "forget": forget, "whole": whole, "nobody": nobody, "dark": dark, "make": lambda: cuts("make", MOMENTS), "drop": lambda: cuts("drop", MOMENTS), "nowhere": nowhere}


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
    if A.older:
        shutil.copy(A.older, f"{at}/older.deb")
    net = f"[Match]\nPermanentMACAddress={MAC[1]}\nType=ether\n\n[Network]\n" + ("DHCP=yes\n\n[DHCPv4]\nClientIdentifier=mac\n" if A.dhcp else f"Address={IP}/24\nGateway=192.0.2.1\nDNS=192.0.2.1\n")
    https = "[Service]\nEnvironment=OXHIVE_HTTPS=[::]:8443\n"
    with open(f"{at}/node.sh", "w") as f:
        f.write(f"""set -ex
for p in qemu-system-x86/qemu-system-x86_64 qemu-utils/qemu-img; do
    d=/root/${{p%/*}}; mkdir -p $d/DEBIAN $d/usr/bin
    printf '#!/bin/sh\\necho QEMU emulator version 8.2.2\\n' >$d/usr/bin/${{p#*/}}; chmod 755 $d/usr/bin/${{p#*/}}
    printf 'Package: %s\\nVersion: 1:99\\nArchitecture: all\\nMaintainer: x <x@example.com>\\nDescription: only for this trial\\n' ${{p%/*}} >$d/DEBIAN/control
    dpkg-deb --build $d $d.deb
done
dpkg -i /root/*.deb "$1/oxhive.deb"
if [ -e "$1/older.deb" ]; then cp "$1/older.deb" /opt/older.deb; cp "$1/oxhive.deb" /opt/newer.deb; fi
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


def made():
    sh("qemu-img", "convert", "-O", "raw", A.image, f"{A.work}/first.raw")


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
    x.add_argument("--system", required=True, choices=("iso", "cloud", "made"))
    for o in ("--image", "--work"):
        x.add_argument(o, required=True)
    x.add_argument("--password")
    x.add_argument("--kernel")
    x.add_argument("--hash-with")
    x.add_argument("--deb")
    x.add_argument("--older", help="the package of the version before, for the part with that name")
    x.add_argument("--dhcp", action="store_true")
    x.add_argument("--moments", type=float, nargs="+", help="when the power goes, in seconds after the change, in the place of the usual ones")
    x.add_argument("parts", nargs="+", choices=PARTS)
    A = x.parse_args()
    if A.system == "iso" and not A.hash_with or A.system == "cloud" and not A.deb:
        x.error("--hash-with is needed with iso, and --deb with cloud")
    if A.system == "made" and not A.password:
        x.error("--password is needed with made")
    BEGAN, M, CARD, BASE, DRIVE, TURN, CUTS = time.time(), None, {}, "", None, 0, 0
    IP = "192.0.2.15" if A.dhcp else "192.0.2.10"
    if {"joined", "slow", "unjoined", "older"} & set(A.parts):
        # The switch is of this trial only: a network apart, without the cards nor the rules of this computer.
        os.unshare(os.CLONE_NEWNET)
        sh("ip", "link", "set", "lo", "up")
    os.makedirs(A.work, exist_ok=True)
    A.work = os.path.realpath(A.work)
    DOOR = f"{A.work}/way.sock"
    try:
        {"iso": iso, "cloud": cloud, "made": made}[A.system]()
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
