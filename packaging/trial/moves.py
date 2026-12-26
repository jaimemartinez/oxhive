#!/usr/bin/env python3
"""Moves a machine with a real Linux, UEFI and a TPM between separate servers, and looks at it from outside.

    sudo packaging/trial/moves.py --deb FILE --server IMAGE [--other IMAGE] --guest IMAGE measure|cuts [--turns N] [--debug PROGRAM]

The servers are those of servers.py: each one with its kernel, disk and network, on this computer. IMAGE is a Debian or Ubuntu
for the cloud, --other the one of the second server, --guest the one that the machine has inside. The machine sends a packet every 5 ms.

measure  the pause without a limit and with 1 Gbit/s, idle and writing, with its disk on NFS and copied
cuts     the power of the source, of the target and of both, and the network between them, at each step of a move. --debug is the
         oxhive-vm built for tests, the only one that stops where it is told. In a cut, the drives of the servers lose half of
         what was not flushed. Also a disk that the target cannot open, with its power cut then
Without KVM inside the servers only `cuts` is done, and it is said: a pause would mean nothing.
It ends with 0 if in every case there was one machine, never two, with all that it had said to be safe; with 1 if Oxhive did
something else (FAIL), and with 2 if the trial could not look at it (BROKE), as with a cut in which no drive lost anything.
"""
import argparse, collections, json, os, re, shutil, socket, statistics, subprocess, sys, tempfile, threading, time

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
from servers import Servers

RUNNER, GUEST, PORT, VM = "10.213.78.1", "10.213.78.200", 7005, 100
BRIDGE = "br0"
DATA = "/var/lib/oxhive"

o = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
o.add_argument("what", choices=("measure", "cuts"))
o.add_argument("--deb", required=True)
o.add_argument("--server", required=True)
o.add_argument("--other")
o.add_argument("--guest", required=True)
o.add_argument("--turns", type=int, default=6)
o.add_argument("--debug")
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

    def alive(self, since=1.0):
        return len(self.all) > 0 and time.monotonic() - self.all[-1] < since

    def silence(self, since):
        t = [since] + [x for x in list(self.all) if x >= since]
        return max(b - a for a, b in zip(t, t[1:])) * 1000

    def clean(self, *what):
        wrong, self.wrong = self.wrong, []
        return check(not wrong, *what, *collections.Counter(wrong).most_common(5))


def image(source, folder, busy):
    """The guest: the image with our program inside and a fixed address."""
    out = f"{folder}/guest.raw"
    subprocess.run(["qemu-img", "convert", "-O", "raw", source, out], check=True)
    dev = subprocess.run(["losetup", "-fP", "--show", out], check=True, capture_output=True, text=True).stdout.strip()
    at = tempfile.mkdtemp(dir=folder)
    try:
        subprocess.run(["udevadm", "settle"])
        subprocess.run(["mount", f"{dev}p1", at], check=True)
        shutil.copy(f"{HERE}/beat.py", f"{at}/usr/local/sbin/beat.py")
        with open(f"{at}/etc/systemd/network/01-trial.network", "w") as f:
            f.write(f"[Match]\nName=e*\n[Network]\nAddress={GUEST}/24\n")
        with open(f"{at}/etc/systemd/system/beat.service", "w") as f:
            f.write(f"[Service]\nExecStart=/usr/bin/python3 /usr/local/sbin/beat.py {RUNNER} {PORT} {'busy' if busy else ''}\nRestart=on-failure\n[Install]\nWantedBy=multi-user.target\n")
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


def machine(s, disk, shared):
    """Made as a person does it, and then with the disk that we prepared."""
    settings = {"name": "moved", "cores": 2, "memory_mib": 1024, "firmware": "uefi", "tpm": True, "networks": [{"network": {"mode": "bridge", "bridge": BRIDGE}}]}
    do(s, "POST", "/vms", {"id": VM, "settings": settings, "disks": [{"size_gib": 4, **({"location": "nas"} if shared else {})}]})
    where = s.sh(f"find {DATA} -path '*{VM}*' -name '*.qcow2'").split()
    if len(where) != 1:
        raise RuntimeError(f"which one is its disk? {where}")
    s.put(disk, "/var/tmp/guest.qcow2")
    s.sh(f"qemu-img convert -O qcow2 /var/tmp/guest.qcow2 /var/tmp/full.qcow2 && qemu-img resize -q /var/tmp/full.qcow2 4G && cat /var/tmp/full.qcow2 > {where[0]} && sync && rm /var/tmp/*.qcow2", limit=600)
    do(s, "POST", f"/vms/{VM}/power/start")


def pressure(s):
    return re.search(r"some avg10=(\S+)", s.sh("cat /proc/pressure/cpu"))[1] + " load " + s.sh("cut -d' ' -f1 /proc/loadavg").strip()


def measure(s, a, b, heard, folder, turns):
    rows = []
    for busy in (False, True):
        disk = image(o.guest, folder, busy)
        for shared in (True, False):
            machine(a, disk, shared)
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
    for cut, blind in ((False, False), (True, False), (False, True)):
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


def cuts(s, a, b, heard, folder, turns):
    for x in (a, b):
        x.put(o.debug, "/usr/lib/oxhive/oxhive-vm.new")
        x.sh("chmod 755 /usr/lib/oxhive/oxhive-vm.new && mv /usr/lib/oxhive/oxhive-vm.new /usr/lib/oxhive/oxhive-vm && systemctl restart oxhive.service")
        until(f"the page of {x.name}", lambda: x.api("GET", "/modules")[0] == 200)
    disk = image(o.guest, folder, False)
    for shared in (True, False):
        machine(a, disk, shared)
        until("the machine is heard", heard.alive, 600)
        for x in (a, b):
            x.slow_wire(1000, 0)
        for point in POINTS:
            for how in ("source", "target", "both", "wire"):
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
                def settled():
                    return sum(bool(has(x)) for x in (a, b)) == 1 and all(must(x, "GET", "/nodes")["moves"] == [] for x in (a, b))
                until(f"{name} one of them has it", settled, 300)
                one = next(x for x in (a, b) if has(x))
                running = heard.alive()
                if not running:
                    do(one, "POST", f"/vms/{VM}/power/start")
                    until("the machine is heard", heard.alive, 300)
                until("its TPM answers", lambda: heard.starts is not None)
                again = len(heard.boots) - boots
                check(again == (0 if running else 1), name, f"it is in the {'source' if one is here else 'target'}, {'running' if running else 'off'}; it started {again} times")
                check(heard.starts == starts + again, name, f"its TPM counted {starts} and now {heard.starts}")
                heard.clean(name, "nothing safe was lost")
        if shared:
            lost_disk(s, a, b, heard, 300)
        one = next(x for x in (a, b) if has(x))
        do(one, "POST", f"/vms/{VM}/power/stop")
        do(one, "DELETE", f"/vms/{VM}")


def main():
    folder = tempfile.mkdtemp(prefix="oxmoves-", dir="/var/tmp")
    try:
        with Servers(["a", "b", "nas"], images={"a": o.server, "b": o.other or o.server, "nas": o.server}, memory=3072, cpus=2, root_forgets=0.5 if o.what == "cuts" else None) as s:
            a, b = s["a"], s["b"]
            for x in (a, b):
                bridge(x)
                if o.what == "cuts":
                    unsafe(x)
            s.install(o.deb, on=[a, b])
            for x in (a, b):
                if not x.kvm:
                    if o.what == "measure":
                        raise SystemExit(f"{x.name} has no KVM, and without it a pause means nothing")
                    say(f"NOTICE: {x.name} has no KVM: its machines are emulated. The cuts are tried all the same, and how long anything takes means nothing")
                say(x.name, x.sh(". /etc/os-release; echo $PRETTY_NAME; uname -r; qemu-system-x86_64 --version | head -1; swtpm --version && test -e /usr/share/OVMF/OVMF_CODE_4M.fd").replace("\n", "; "))
            s.nfs(s["nas"], on=[a, b], name="nas")
            s.pair(a, b)
            heard = Heard()
            {"measure": measure, "cuts": cuts}[o.what](s, a, b, heard, folder, o.turns)
    except (Exception, SystemExit) as e:
        # The rest is not tried: nobody knows how this one was left. Servers has already written where it was.
        (failed if isinstance(e, Wrong) and len(doing) > 1 else broke).append(f"{doing[-1]} -- {type(e).__name__}: {e}".replace("\n", " | "))
    finally:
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


o = o.parse_args()
if __name__ == "__main__":
    sys.exit(main())
