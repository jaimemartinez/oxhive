#!/usr/bin/env python3
"""Moves a machine with a real Linux, UEFI and a TPM between separate servers, and looks at it from outside.

    sudo packaging/trial/moves.py --deb FILE --server IMAGE [--other IMAGE] --guest IMAGE measure|cuts|apart [--turns N] [--rehearse] [--debug PROGRAM]

The servers are those of servers.py: each one with its kernel, disk and network, on this computer. IMAGE is a Debian or Ubuntu
for the cloud, --other the one of the second server, --guest the one that the machine has inside. The machine sends a packet every 5 ms.

measure  the pause without a limit and with 1 Gbit/s, idle and writing, with its disk on NFS and copied
cuts     the power of the source, of the target and of both, and the network between them, at each step of a move. --debug is the
         oxhive-vm built for tests, the only one that stops where it is told. In a cut, the drives of the servers lose half of
         what was not flushed. Also a disk that the target cannot open, with its power cut then
apart    the disks on a drive of their own, the only one that loses what was not flushed: with a single one, each note that Oxhive
         puts on disk also saves the disk, and hides that nobody waited for it. The power of the target, once it has everything,
         once the machine is its own and once the source has deleted its copy. Then the same with a target that does not
         wait: something has to be lost, or the good ones prove nothing
Without KVM inside the servers `measure` is not done, and it is said: a pause would mean nothing.
With --rehearse, one case of each kind in less than 20 minutes: it proves that the trial works, and little of Oxhive.
It ends with 0 if in every case there was one machine, never two, with all that it had said to be safe; with 1 if Oxhive did
something else (FAIL), and with 2 if the trial could not look at it (BROKE), as with a cut in which no drive lost anything.
"""
import argparse, collections, json, os, re, shutil, signal, socket, statistics, subprocess, sys, tempfile, threading, time

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
from servers import Disk, REHEARSE, Servers, pace

RUNNER, GUEST, PORT, VM = "10.213.78.1", "10.213.78.200", 7005, 100
BRIDGE = "br0"
DATA = "/var/lib/oxhive"
BIG = "/srv/big"

o = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
o.add_argument("what", choices=("measure", "cuts", "apart"))
o.add_argument("--deb", required=True)
o.add_argument("--server", required=True)
o.add_argument("--other")
o.add_argument("--guest", required=True)
o.add_argument("--turns", type=int, default=6)
o.add_argument("--debug")
o.add_argument("--rehearse", action="store_true")
BEGAN, failed, broke, doing = time.time(), [], [], ["raising the servers"]


class Wrong(Exception):
    """Oxhive did not do it, or not in time."""


def say(*a):
    print(f"[{time.time() - BEGAN:6.1f}]", *a, flush=True)


def check(good, *what):
    say("ok  " if good else "FAIL", *what)
    if not good:
        failed.append(f"{doing[-1]} -- " + " ".join(map(str, what)))
    return good


def until(what, f, limit=180):
    end, last = time.time() + limit, None
    while time.time() < end:
        try:
            if r := f():
                return r
        except Exception as e:
            last = e
        time.sleep(0.2)
    raise Wrong(f"never: {what} ({last})")


class Heard:
    """What the machine sends. Two copies of it at once, or one that goes back, are seen in its numbers."""

    def __init__(self):
        self.s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        self.s.setsockopt(socket.SOL_SOCKET, socket.SO_RCVBUF, 4 << 20)
        self.s.bind((RUNNER, PORT))
        self.all, self.wrong = collections.deque(maxlen=400_000), []
        self.boots, self.top, self.kept, self.starts = [], 0, 0, None
        threading.Thread(target=self.listen, daemon=True).start()

    def listen(self):
        while True:
            text = self.s.recv(500).decode()
            now = time.monotonic()
            boot, n, kept, tpm = text.split(" ", 3)
            n, kept = int(n), int(kept)
            if not self.boots or boot != self.boots[-1]:
                if boot in self.boots:
                    self.wrong.append(f"the start {boot} is heard again after a newer one")
                if kept < self.kept:
                    self.wrong.append(f"it had said that {self.kept} was safe on its disk, and starts with {kept}")
                self.boots.append(boot)
                self.top, self.starts = 0, None
            # A few can arrive in another order.
            if n <= self.top - 50:
                self.wrong.append(f"packet {n} after {self.top}: two at once, or it went back")
            self.top, self.kept = max(self.top, n), max(self.kept, kept)
            if "ERROR" in tpm or "CHANGED" in tpm:
                self.wrong.append(f"its TPM: {tpm}")
            elif ":" in tpm:
                self.starts = int(tpm.split(":")[1])
            self.all.append(now)

    def another(self):
        """The machine is a new one: what the one before had said does not count."""
        self.kept, self.wrong = 0, []

    def alive(self, since=1.0):
        return len(self.all) > 0 and time.monotonic() - self.all[-1] < since

    def silence(self, since):
        t = [since] + [x for x in list(self.all) if x >= since]
        return max(b - a for a, b in zip(t, t[1:])) * 1000

    def clean(self, *what):
        wrong, self.wrong = self.wrong, []
        return check(not wrong, *what, *collections.Counter(wrong).most_common(5))


def image(source, folder, busy, program="beat.py", port=PORT):
    """The guest: the image with our program inside and a fixed address. `busy` may also be the words that the program is told."""
    out = f"{folder}/guest.raw"
    subprocess.run(["qemu-img", "convert", "-O", "raw", source, out], check=True)
    dev = subprocess.run(["losetup", "-fP", "--show", out], check=True, capture_output=True, text=True).stdout.strip()
    at = tempfile.mkdtemp(dir=folder)
    try:
        subprocess.run(["udevadm", "settle"])
        subprocess.run(["mount", f"{dev}p1", at], check=True)
        shutil.copy(f"{HERE}/{program}", f"{at}/usr/local/sbin/{program}")
        with open(f"{at}/etc/systemd/network/01-trial.network", "w") as f:
            f.write(f"[Match]\nName=e*\n[Network]\nAddress={GUEST}/24\n")
        with open(f"{at}/etc/systemd/system/beat.service", "w") as f:
            f.write(f"[Service]\nExecStart=/usr/bin/python3 /usr/local/sbin/{program} {RUNNER} {port} {busy if isinstance(busy, str) else 'busy' if busy else ''}\nRestart=on-failure\n[Install]\nWantedBy=multi-user.target\n")
        os.symlink("/etc/systemd/system/beat.service", f"{at}/etc/systemd/system/multi-user.target.wants/beat.service")
        # There is nobody to configure it.
        open(f"{at}/etc/cloud/cloud-init.disabled", "w").close()
    finally:
        subprocess.run(["umount", at])
        subprocess.run(["losetup", "-d", dev])
    small = f"{folder}/guest{'-busy' if busy else ''}.qcow2"
    subprocess.run(["qemu-img", "convert", "-c", "-O", "qcow2", out, small], check=True)
    os.remove(out)
    return small


def must(s, method, path, body=None):
    code, v = s.api(method, path, body)
    if code >= 300:
        raise Wrong(f"{s.name}: {method} {path}: {code} {v}")
    return v


def task(s, v, limit=900):
    def ended():
        t = must(s, "GET", f"/tasks/{v['task']}")
        return t if t["state"] != "running" else None
    return until(f"the task of {s.name} ends", ended, limit)


def do(s, method, path, body=None):
    t = task(s, must(s, method, path, body))
    if t["state"] != "ok":
        raise Wrong(f"{s.name}: {method} {path}: {t}")
    return t


def has(s):
    code, v = s.api("GET", f"/vms/{VM}")
    return v if code == 200 else None


def fingerprint(s):
    return must(s, "GET", "/nodes")["fingerprint"]


def bridge(s):
    """The machine has its own address in the network of the servers. It has to be there again after a cut."""
    files = {"05-br0.netdev": f"[NetDev]\nName={BRIDGE}\nKind=bridge\n", "05-ox0.network": f"[Match]\nName=ox0\n[Network]\nBridge={BRIDGE}\n",
             "05-br0.network": f"[Match]\nName={BRIDGE}\n[Network]\nAddress={s.ip}/24\nIPv6AcceptRA=no\n[Link]\nRequiredForOnline=no\n"}
    for name, text in files.items():
        s.sh(f"cat > /etc/systemd/network/{name}", input=text)
    s.sh("networkctl reload; networkctl reconfigure ox0")
    until(f"the bridge of {s.name}", lambda: s.run(f"ip -4 addr show {BRIDGE} | grep -q {s.ip} && ping -c1 -W1 {RUNNER}")[0] == 0, 60)


def file_of(s):
    """Of its disk, where that server has it."""
    (disk,) = must(s, "GET", f"/vms/{VM}")["disks"]
    place = disk.get("place")
    if not place:
        return f"{DATA}/vms/{VM}/disk-0.qcow2"
    return f"{BIG if place['location'] == 'big' else '/var/lib/oxhive-shares/at/' + place['location']}/oxhive-disks/{place['file']}"


def machine(s, disk, where=None, tpm=True):
    """Made as a person does it, and then with the disk that we prepared. One with a TPM never leaves its disks where they are: they are copied."""
    settings = {"name": "moved", "cores": 2, "memory_mib": 1024, "firmware": "uefi", "tpm": tpm, "networks": [{"mode": "bridge", "bridge": BRIDGE}]}
    do(s, "POST", "/vms", {"id": VM, "settings": settings, "disks": [{"size_gib": 4, **({"location": where} if where else {})}]})
    s.put(disk, "/var/tmp/guest.qcow2")
    s.sh("qemu-img convert -O qcow2 /var/tmp/guest.qcow2 /var/tmp/full.qcow2 && qemu-img resize -q /var/tmp/full.qcow2 4G && chmod 644 /var/tmp/full.qcow2", limit=600)
    # That of a network is only for oxhive: the server of NFS takes the root of another one for nobody.
    s.sh(f"cd / && runuser -u oxhive -- sh -c 'cat /var/tmp/full.qcow2 >{file_of(s)}' && sync && rm /var/tmp/*.qcow2", limit=600)
    do(s, "POST", f"/vms/{VM}/power/start")


def looks(s):
    """What its page says of the move, on the machine and in the list of moves."""
    v, all = has(s) or {}, must(s, "GET", "/nodes")["moves"]
    if len(all) > 1:
        raise RuntimeError(f"more than one move in {s.name}: {all}")
    return v.get("migration"), all[0] if all else None


def settled(a, b):
    return sum(bool(has(x)) for x in (a, b)) == 1 and all(must(x, "GET", "/nodes")["moves"] == [] for x in (a, b))


ARRIVED_OFF, ELSEWHERE_OFF, NOBODY_KNOWS = "The machine arrived, but it is not running", "The machine is on the other node, but it is not running there", "Both nodes went down just when the machine changed places"


def ends(here, there, heard, equal=False, back=False):
    """Waits until one of them has it. When the disks were copied and the target went down between being told and running it, or both when
    neither knows, that is up to a person (docs/MIGRATION.md): then this looks at what the person would see, and decides as they can.
    With `back` the source gets it again. With `equal`, the machine cannot have run at the target, so both copies have to be the same.
    What was done, or None if nobody had to, and what was wrong."""
    began, wrong = time.time(), []

    def left():
        if settled(here, there):
            return "settled"
        (_, ours), (_, theirs) = looks(here), looks(there)
        if ours and theirs and ours["decide"] and theirs["decide"] and not ours["stays"]:
            if (theirs["note"] or "").startswith(ARRIVED_OFF) and (ours["note"] or "").startswith(ELSEWHERE_OFF):
                return "off"
            if (ours["note"] or "").startswith(NOBODY_KNOWS):
                return "unknown"
        return None
    try:
        what = until("one of them has it, or both say that a person decides", left, 300)
    except Wrong as e:
        raise Wrong(f"{e}; {here.name}: {looks(here)}; {there.name}: {looks(there)}")
    say(f"   {what}, {time.time() - began:.1f} s after the pages answered")
    if what == "settled":
        return None, wrong
    move = looks(there)[1]["id"]
    for x in (here, there):
        on_machine, in_list = looks(x)
        say(f"   {x.name} says: {in_list['note']}")
        if what == "off" and not on_machine or on_machine and on_machine["note"] != in_list["note"]:
            wrong.append(f"the page of the machine in {x.name} does not say it: {on_machine}")
    if heard.alive():
        wrong.append("it runs, and both say that it does not")
    if (has(here) or {}).get("id") != VM:
        wrong.append("the source does not show it any more, and nothing is settled")
    if what == "off":
        copies = [content(x) for x in (here, there)]
        say(f"   the copies: {copies}")
        if any(len(c.split()[0]) != 64 for c in copies) or equal and copies[0] != copies[1]:
            wrong.append(f"the two copies are not whole or not the same: {copies}")
    try:
        do(here, "POST", f"/vms/{VM}/power/start")
        wrong.append("the source lets it start there too")
    except Wrong as e:
        say(f"   to start it at the source: {str(e)[-200:]}")
    decide = lambda x, stays: do(x, "POST", f"/moves/{move}/decide", {"here": stays})
    if what == "unknown":
        decide(here, True)
        done = "kept at the source"
    elif back:
        decide(there, False)
        done = "given back"
    else:
        done = "started at the target"
        try:
            do(there, "POST", f"/vms/{VM}/power/start")
        except Wrong as e:
            wrong.append(str(e))
            decide(there, False)
            done = "given back"
    began = time.time()
    until(f"it is {done} and one of them has it", lambda: settled(here, there), 300)
    say(f"   {done}: settled in {time.time() - began:.1f} s")
    if bool(has(there)) != (done == "started at the target"):
        wrong.append(f"{done}, and it is in the other server")
    return done, wrong


def pressure(s):
    return re.search(r"some avg10=(\S+)", s.sh("cat /proc/pressure/cpu"))[1] + " load " + s.sh("cut -d' ' -f1 /proc/loadavg").strip()


def measure(s, a, b, heard, folder, turns):
    rows = []
    turns = pace(turns, 1)
    for busy in pace((False, True), (False,)):
        disk = image(o.guest, folder, busy)
        for shared in (True, False):
            heard.another()
            machine(a, disk, "nas" if shared else None, tpm=not shared)
            until("the machine is heard", heard.alive, 600)
            time.sleep(20)
            heard.wrong.clear()
            here, there = a, b
            for mbit in (0, 1000):
                got = []
                for x in (a, b):
                    x.slow_wire(mbit, 0)
                for turn in range(turns):
                    doing.append(f"{mbit or 'no'} Mbit/s, {'writing' if busy else 'idle'}, {'NFS' if shared else 'copied'}, move {turn + 1}")
                    before = f"{here.name} {pressure(here)}, {there.name} {pressure(there)}"
                    began = time.monotonic()
                    t = task(here, must(here, "POST", f"/vms/{VM}/migrate", {"node": fingerprint(there)}))
                    took = time.monotonic() - began
                    time.sleep(3)
                    quiet = heard.silence(began)
                    say(f"  {t['state']} in {took:.1f} s, silence {quiet:.0f} ms; {before}; {t.get('message')}")
                    if check(t["state"] == "ok" and has(there) and not has(here) and heard.alive(), "it moved and goes on"):
                        got.append(quiet)
                        here, there = there, here
                        stayed = "/at/nas/" in file_of(here)
                        check(stayed == shared, f"its disks {'stay' if stayed else 'were copied'}")
                    heard.clean("nothing went back, and its TPM is the same")
                    expected = there.run(f"grep -h 'is expected to stop for\\|was stopped for' {DATA}/logs/vm.log | tail -n 2")[1]
                    say("   ", expected.strip().replace("\n", " | "))
                if got:
                    rows.append((f"{mbit or 'no'} Mbit/s", "writing" if busy else "idle", "NFS" if shared else "copied", len(got), round(statistics.median(got)), round(max(got))))
                    say(*rows[-1])
            do(here, "POST", f"/vms/{VM}/power/stop")
            do(here, "DELETE", f"/vms/{VM}")
    say("limit, machine, disk, moves, silence from outside in ms: median and worst")
    for r in rows:
        say("  ", *r)


POINTS = ("source copying", "source ready", "source handed", "target arriving", "target armed", "target received", "target owned", "target resumed")


UNSAFE = """[Service]
ExecStart=/bin/sh -c 'while :; do dd if=/dev/urandom of=/var/tmp/unsafe bs=64k count=64 oflag=direct conv=notrunc status=none; sleep 0.02; done'
Restart=always
[Install]
WantedBy=multi-user.target
"""


def unsafe(s):
    """Something is always being written without asking for it to be kept, also after a cut."""
    s.sh("cat > /etc/systemd/system/unsafe.service && systemctl daemon-reload && systemctl enable -q --now unsafe", 60, input=UNSAFE)


def was_lost(name, *those):
    """After switching them on again: a cut proves something only if something was lost."""
    for x in those:
        cuts = re.findall(r"^power cut: (\d+) blocks lost of (\d+)", x.root.says(), re.M)
        if not cuts or cuts[-1][0] == "0":
            broke.append(f"{name} -- the drive of {x.name} lost nothing: {cuts[-1:]}")
            say("BROKE", broke[-1])


def held(s, point):
    """Makes a server stop at a point of a move, and waits for it."""
    s.sh(f"echo -n '{point}' > {DATA}/stop-at; chown oxhive {DATA}/stop-at; rm -f {DATA}/stopped-at")
    return lambda: until(point, lambda: s.run(f"test -e {DATA}/stopped-at")[0] == 0, 600)


def lost_disk(s, a, b, heard, wait):
    """The target cannot open the disk, says so, and loses its power just then: the machine goes on at the source, the same one.
    And if the source cannot read it either, it waits stopped, with its memory, until it can."""
    nas = s["nas"]
    for cut, blind in pace(((False, False), (True, False), (False, True)), ((True, False),)):
        here = next(x for x in (a, b) if has(x))
        there = b if here is a else a
        doing.append(name := f"a disk that the target cannot open, {'its power cut then' if cut else 'the source cannot either' if blind else 'nothing else'}:")
        say("--", name)
        disk = nas.sh("find / -xdev -path '*oxhive-disks*' -name '*.qcow2'").split()
        if len(disk) != 1:
            raise RuntimeError(f"which one is its disk? {disk}")
        head = lambda what: nas.sh(f"printf '{what}' | dd of={disk[0]} bs=1 conv=notrunc,fsync status=none")
        boots = len(heard.boots)
        arrived = held(there, "target owned")
        t = must(here, "POST", f"/vms/{VM}/migrate", {"node": fingerprint(there)})
        arrived()
        # The servers would go on seeing for some seconds what they had read.
        head("XXXX")
        for x in (here, there):
            x.sh("sync; echo 3 > /proc/sys/vm/drop_caches")
        refused = held(there, "target refused")
        # It was waiting for the file of before, which now names another point: it goes on once it is gone for a moment.
        there.sh(f"mv {DATA}/stop-at {DATA}/next && sleep 0.05 && mv {DATA}/next {DATA}/stop-at")
        refused()
        if not blind:
            head("QFI\\373")
        if cut:
            there.cut_power()
            there.start()
            was_lost(name, there)
            until(f"the page of {there.name}", lambda: there.api("GET", "/modules")[0] == 200)
        there.run(f"rm -f {DATA}/stop-at {DATA}/stopped-at")
        if blind:
            told = until("the source says that it waits", lambda: next((m["note"] for m in must(here, "GET", "/nodes")["moves"] if m["stage"] == "kept" and m["decide"]), None))
            check("cannot be read" in told and not heard.alive(), name, told)
            time.sleep(30)
            check(not heard.alive() and has(here), name, "it goes on waiting")
            head("QFI\\373")
        until(f"{name} it goes on at the source", heard.alive, wait)
        check(len(heard.boots) == boots and has(here) and not has(there), name, "it is the same one, with its memory", task(here, t).get("message"))
        until("both agree", lambda: all(must(x, "GET", "/nodes")["moves"] == [] for x in (a, b)), 300)
        heard.clean(name, "nothing went back, and its TPM is the same")


def debug(*those):
    for x in those:
        x.put(o.debug, "/usr/lib/oxhive/oxhive-vm.new")
        x.sh("chmod 755 /usr/lib/oxhive/oxhive-vm.new && mv /usr/lib/oxhive/oxhive-vm.new /usr/lib/oxhive/oxhive-vm && systemctl restart oxhive.service")
        until(f"the page of {x.name}", lambda: x.api("GET", "/modules")[0] == 200)


def cuts(s, a, b, heard, folder, turns):
    debug(a, b)
    disk = image(o.guest, folder, False)
    for shared in (True, False):
        heard.another()
        machine(a, disk, "nas" if shared else None, tpm=not shared)
        until("the machine is heard", heard.alive, 600)
        if not shared:
            until("its TPM answers", lambda: heard.starts is not None)
        for x in (a, b):
            x.slow_wire(1000, 0)
        for point in pace(POINTS, ("target owned",) if shared else ("source copying", "target received", "target owned")):
            for how in pace(("source", "target", "both", "wire"), ("both",) if point == "target owned" else ("source",) if point == "source copying" else ("wire",)):
                here = next(x for x in (a, b) if has(x))
                there = b if here is a else a
                lost = {"source": f"{here.name} (the source) without power", "target": f"{there.name} (the target) without power", "both": "both without power", "wire": "no network between them"}[how]
                name = f"{'NFS' if shared else 'copied'}, at '{point}', {lost}:"
                doing.append(name)
                say("--", name)
                stops = here if point.startswith("source") else there
                stops.sh(f"echo -n '{point}' > {DATA}/stop-at; chown oxhive {DATA}/stop-at; rm -f {DATA}/stopped-at")
                boots, starts = len(heard.boots), heard.starts
                must(here, "POST", f"/vms/{VM}/migrate", {"node": fingerprint(there)})
                until(point, lambda: stops.run(f"test -e {DATA}/stopped-at")[0] == 0, 600)
                stays = [m["stays"] for m in must(stops, "GET", "/nodes")["moves"]]
                check(stays == [shared], name, "its disks stay" if shared else "its disks are copied", stays)
                off = {"source": [here], "target": [there], "both": [here, there], "wire": []}[how]
                if off:
                    s.cut_power(*off)
                else:
                    s.cut_between(here, there)
                    stops.sh(f"rm -f {DATA}/stop-at {DATA}/stopped-at")
                # Enough for whoever is left to do something wrong.
                time.sleep(40)
                heard.clean(name, "one at most while it was cut")
                if off:
                    s.start(*off)
                    was_lost(name, *off)
                for x in off:
                    until(f"the page of {x.name}", lambda: x.api("GET", "/modules")[0] == 200)
                    x.run(f"rm -f {DATA}/stop-at {DATA}/stopped-at")
                if stops not in off:
                    stops.run(f"rm -f {DATA}/stop-at {DATA}/stopped-at")
                if not off:
                    s.mend_between(here, there)
                done, wrong = ends(here, there, heard, equal=point == "target owned")
                check(not wrong, name, done or "nobody had to decide", *wrong)
                one = next(x for x in (a, b) if has(x))
                started = done == "started at the target"
                running = heard.alive() and not started
                if not running:
                    if not started:
                        do(one, "POST", f"/vms/{VM}/power/start")
                    until("the machine is heard", heard.alive, 300)
                if not shared:
                    until("its TPM answers", lambda: heard.starts is not None)
                again = len(heard.boots) - boots
                check(again == (0 if running else 1), name, f"it is in the {'source' if one is here else 'target'}, {'running' if running else 'off'}; it started {again} times")
                if not shared:
                    check(heard.starts == starts + again, name, f"its TPM counted {starts} and now {heard.starts}")
                heard.clean(name, "nothing safe was lost")
        if shared:
            lost_disk(s, a, b, heard, 300)
        one = next(x for x in (a, b) if has(x))
        do(one, "POST", f"/vms/{VM}/power/stop")
        do(one, "DELETE", f"/vms/{VM}")


def big(s):
    """A location on the drive that forgets. Its own notes wait as long as they can, because each one would save the disk too."""
    s.sh(f"mkfs.ext4 -q /dev/disk/by-id/virtio-big && mkdir -p {BIG} /etc/systemd/system/oxhive.service.d && "
         f"echo '/dev/disk/by-id/virtio-big {BIG} ext4 noatime,lazytime,commit=300 0 0' >>/etc/fstab && systemctl daemon-reload && mount {BIG} && chown oxhive: {BIG}", 120)
    s.sh("cat > /etc/systemd/system/oxhive.service.d/trial.conf && systemctl daemon-reload && systemctl restart oxhive.service",
         input=f"[Unit]\nRequiresMountsFor={BIG}\n[Service]\nReadWritePaths={BIG}\n")
    until(f"the page of {s.name}", lambda: s.api("GET", "/modules")[0] == 200)
    do(s, "POST", "/storage", {"name": "big", "path": BIG})


def content(s):
    """What the disk of the machine has, or what is wrong with it."""
    disk = file_of(s)
    # The source may still have it open, with the machine stopped and everything written. A 3 is only space that nobody uses.
    code, said = s.run(f"{{ qemu-img check -U -q {disk} 2>&1 || test $? = 3; }} && qemu-img convert -U -f qcow2 -O raw {disk} /var/tmp/content.raw 2>&1 && sha256sum </var/tmp/content.raw; r=$?; rm -f /var/tmp/content.raw; exit $r", 600)[:2]
    return said.strip()[-600:] if code == 0 else f"it does not open: {said.strip()[-600:]}"


def cut_apart(s, a, b, heard, name, point, after, live, back=False):
    """Nothing if the machine has everything, or what is wrong. Whether it is the target that has it goes to the log."""
    here = next(x for x in (a, b) if has(x))
    there = b if here is a else a
    before = None if live else content(here)
    if before and len(before.split()[0]) != 64:
        raise RuntimeError(f"it was already wrong before: {before}")
    boots = len(heard.boots)
    stops = here if point == "source gone" else there
    arrived = held(stops, point)
    must(here, "POST", f"/vms/{VM}/migrate", {"node": fingerprint(there), "location": "big"})
    arrived()
    if point == "source gone":
        # It is about to delete its copy: it is cut when there is no other one.
        here.sh(f"rm -f {DATA}/stop-at {DATA}/stopped-at; while find {BIG} -name '*.qcow2' | grep -q .; do sleep 0.01; done", 100)
    time.sleep(after)
    s.cut_power(there)
    here.run(f"rm -f {DATA}/stop-at {DATA}/stopped-at")
    time.sleep(3)
    s.start(there)
    drive = next(d for d in there.disks if d.name == "big")
    cut = re.findall(r"^power cut: .*$", drive.says(), re.M)[-1:]
    until(f"the page of {there.name}", lambda: there.api("GET", "/modules")[0] == 200)
    there.run(f"rm -f {DATA}/stop-at {DATA}/stopped-at")
    done, wrong = ends(here, there, heard, equal=point == "target owned", back=back)
    one = next(x for x in (a, b) if has(x))
    say(f"   it is in the {'source' if one is here else 'target'}; the drive of the disks, {cut}")
    if point == "target received" and one is not here or point == "source gone" and one is not there:
        return "; ".join([*wrong, "it is in the wrong server"])
    if not live:
        now = content(one)
        return None if now == before else f"the disk is not the same: {now}"
    started = done == "started at the target"
    if done == "given back":
        # The source kept its power and all the memory: it goes on where it was, without starting.
        until("it goes on at the source", heard.alive, 60)
    running = heard.alive() and not started
    if not running:
        try:
            if not started:
                do(one, "POST", f"/vms/{VM}/power/start")
            until("the machine is heard", heard.alive, 200)
        except Wrong as e:
            return "; ".join([*wrong, str(e)])
    said, heard.wrong = heard.wrong, []
    wrong += said
    if len(heard.boots) - boots != (0 if running else 1):
        wrong.append(f"it started {len(heard.boots) - boots} times")
    return "; ".join(dict.fromkeys(wrong)) or None


def apart(s, a, b, heard, folder, turns):
    debug(a, b)
    for x in (a, b):
        big(x)
    disk = image(o.guest, folder, False)

    def new(live):
        for x in (a, b):
            if has(x):
                x.task("POST", f"/vms/{VM}/power/stop")
                do(x, "DELETE", f"/vms/{VM}")
        heard.another()
        machine(a, disk, "big")
        until("the machine is heard", heard.alive, 600)
        if not live:
            time.sleep(5)
            do(a, "POST", f"/vms/{VM}/power/stop")
            until("it is off", lambda: has(a)["status"] == "stopped")

    LATER = pace((0, 0.3, 1), (0,))
    # Running last: what the machine itself asks to be kept hides more.
    for live in (False, True):
        how = "running" if live else "off"
        new(live)
        many = pace({"target received": 1, "target owned": 2 if live else 1, "source gone": max(1, turns // 2)}, {"target received": 1, "target owned": 2} if live else {"source gone": 1})
        for point, times in many.items():
            for turn in range(times):
                for after in LATER:
                    doing.append(name := f"apart, {how}, {after} s after '{point}', {turn + 1}:")
                    say("--", name)
                    # When a person has to decide: once it is started at the target, and once given back.
                    wrong = cut_apart(s, a, b, heard, name, point, after, live, back=turn % 2 == 1)
                    if not check(not wrong, name, wrong or "everything is there"):
                        new(live)
        if REHEARSE and live:
            break
        for x in (a, b):
            x.sh(f"touch {DATA}/unwaited")
        for point in pace(("target owned", "source gone"), ("source gone",)):
            lost = []
            for after in LATER:
                doing.append(name := f"without waiting, {how}, {after} s after '{point}':")
                say("--", name)
                try:
                    wrong = cut_apart(s, a, b, heard, name, point, after, live)
                except Wrong as e:
                    wrong = str(e)
                say("  ", wrong or "nothing was lost")
                lost.append(bool(wrong))
                if wrong and not REHEARSE:
                    new(live)
            say(f"without waiting, {how}, after '{point}': lost {sum(lost)} of {len(lost)}")
            if not any(lost):
                broke.append(f"{doing[-1]} -- nothing was lost although nobody waited: the good ones of '{point}' with the machine {how} prove nothing")
        for x in (a, b):
            x.sh(f"rm {DATA}/unwaited")


def too_long(*_):
    raise SystemExit("a rehearsal of more than 20 minutes")


def main():
    if REHEARSE:
        signal.signal(signal.SIGALRM, too_long)
        signal.alarm(20 * 60)
    folder = tempfile.mkdtemp(prefix="oxmoves-", dir="/var/tmp")
    try:
        alone = o.what == "apart"
        more = {"disks": {n: [Disk("10G", name="big", forgets=0.5)] for n in ("a", "b")}} if alone else {}
        with Servers(["a", "b"] if alone else ["a", "b", "nas"], **more, images={"a": o.server, "b": o.other or o.server, "nas": o.server}, memory=3072, cpus=2, root_forgets=0.5 if o.what == "cuts" else None) as s:
            a, b = s["a"], s["b"]
            for x in (a, b):
                bridge(x)
                if o.what == "cuts":
                    unsafe(x)
            s.install(o.deb, on=[a, b])
            for x in (a, b):
                # Who makes the card of a machine on a bridge of the node: the package leaves it off.
                x.packages("nftables")
                x.sh("systemctl enable --now oxhive-net.service", 60)
                until(f"the networks of {x.name}", lambda: must(x, "GET", "/networks")["state"] == "ok", 60)
            for x in (a, b):
                if not x.kvm:
                    if o.what == "measure":
                        raise SystemExit(f"{x.name} has no KVM, and without it a pause means nothing")
                    say(f"NOTICE: {x.name} has no KVM: its machines are emulated. The cuts are tried all the same, and how long anything takes means nothing")
                say(x.name, x.sh(". /etc/os-release; echo $PRETTY_NAME; uname -r; qemu-system-x86_64 --version | head -1; swtpm --version && test -e /usr/share/OVMF/OVMF_CODE_4M.fd").replace("\n", "; "))
            if not alone:
                s.nfs(s["nas"], on=[a, b], name="nas")
            s.pair(a, b)
            heard = Heard()
            {"measure": measure, "cuts": cuts, "apart": apart}[o.what](s, a, b, heard, folder, o.turns)
    except (Exception, SystemExit) as e:
        # The rest is not tried: nobody knows how this one was left. Servers has already written where it was.
        (failed if isinstance(e, Wrong) and len(doing) > 1 else broke).append(f"{doing[-1]} -- {type(e).__name__}: {e}".replace("\n", " | "))
    finally:
        if REHEARSE:
            signal.alarm(0)
        shutil.rmtree(folder)
    said = []
    for kind, all in (("FAIL", failed), ("BROKE", broke)):
        for f in all:
            say(kind, f)
        if cases := list(dict.fromkeys(f.split(" -- ")[0] for f in all)):
            said.append(f"{kind} in {len(cases)}: " + " / ".join(cases))
    # The last line says where, for whoever reads only that one.
    say("; ".join(said) or "all well")
    return 1 if failed else 2 if broke else 0


if __name__ == "__main__":
    o = o.parse_args()
    sys.exit(main())
