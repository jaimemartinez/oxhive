#!/usr/bin/env python3
"""Runs inside the test machine at each start. What it finds goes to the serial port as lines of `TRIAL`."""
import glob, http.client, json, os, pwd, re, subprocess, time, urllib.parse

HERE, STATE = "/mnt/trial", "/var/lib/trial.json"
NEW, BAD, BAD_DATA, FALLS = "0.1.1", "0.1.2", "0.1.3", "0.1.4"


def say(*a):
    line = "TRIAL " + " ".join(str(x) for x in a)
    with open("/dev/ttyS0", "w") as f:
        f.write(line + "\n")


def sh(*a, **k):
    return subprocess.run(a, capture_output=True, text=True, **k)


class Api:
    def __init__(self):
        self.cookie = None
        for _ in range(120):
            try:
                found = re.search(r"Password: (\S+)", open("/var/lib/oxhive/logs/vm.log").read())
            except FileNotFoundError:
                found = None
            if found:
                self.password = found.group(1)
                return
            time.sleep(1)
        raise SystemExit("the first password does not appear: " + sh("tail", "-n", "3", "/var/lib/oxhive/logs/vm.log").stdout)

    def call(self, method, path, body=None, raw=None):
        c = http.client.HTTPConnection("127.0.0.1", 8080, timeout=200)
        head = {"x-oxhive": "1"}
        if self.cookie:
            head["cookie"] = self.cookie
        if body is not None:
            head["content-type"] = "application/json"
            raw = json.dumps(body)
        c.request(method, "/api" + path, raw, head)
        r = c.getresponse()
        text = r.read().decode()
        if r.getheader("set-cookie"):
            self.cookie = r.getheader("set-cookie").split(";")[0]
        return r.status, (json.loads(text) if text[:1] in "[{" and text else text)

    def login(self):
        for _ in range(120):
            try:
                s, v = self.call("POST", "/login", {"user": "admin", "password": self.password})
                if s < 300:
                    return self
                why = (s, v)
            except OSError as e:
                why = e
            time.sleep(1)
        raise SystemExit(f"cannot log in: {why}")


def status():
    return json.loads(sh("/usr/lib/oxhive/oxhive-update", "status").stdout)


def put(api, version, change=lambda b: b):
    f = f"{HERE}/oxhive_{version}_amd64.deb"
    data, sig = open(f, "rb").read(), open(f + ".minisig").read()
    q = urllib.parse.urlencode({"size": len(data), "signature": sig})
    return api.call("PUT", "/updates/package?" + q, raw=change(data))


def ended(limit=600, before=None):
    start = time.time()
    # What is there first can still be the one before.
    while before and status()["job"] == before and time.time() - start < 30:
        time.sleep(0.2)
    while time.time() - start < limit:
        j = status()["job"]
        if j["phase"] in ("done", "returned", "stuck", "idle"):
            return j
        time.sleep(0.5)
    raise SystemExit(f"it does not end: {j}")


def units():
    return {os.path.basename(p) for p in glob.glob("/usr/lib/systemd/system/oxhive*.service")}


def astray(stopped=(), limit=120):
    # The service of the updates changes itself a moment after the end.
    start = time.time()
    while (bad := astray_now(stopped)) and time.time() - start < limit:
        time.sleep(1)
    return bad


def undoes():
    """The unit that waits to undo a change of the keeper. It is of no package, and it has to be there only while that change waits."""
    try:
        return {f"oxhive-keeper-undo-{json.load(open('/var/lib/oxhive-keeper/journal.json'))['id']}.service"}
    except FileNotFoundError:
        return set()


def listens(port):
    """What the kernel says, without the tools that the keeper uses."""
    rows = [l.split() for f in ("tcp", "tcp6") for l in open(f"/proc/net/{f}").readlines()[1:]]
    return any(r[3] == "0A" and int(r[1].split(":")[1], 16) == port for r in rows)


def astray_now(stopped):
    """The units that do not run and should, and those that run or are remembered without being in this version."""
    here, bad = units(), []
    for l in sh("systemctl", "list-units", "--all", "--plain", "--no-legend", "oxhive*.service").stdout.splitlines():
        if l.split()[0] not in (here | undoes()) and l.split()[2] != "inactive":
            bad.append(l)
    for p in glob.glob("/var/lib/systemd/deb-systemd-helper-enabled/oxhive*.service.dsh-also") + glob.glob("/etc/systemd/system/*.wants/oxhive*.service"):
        if os.path.basename(p).removesuffix(".dsh-also") not in here:
            bad.append(p)
    for u in sorted(here):
        if sh("systemctl", "is-enabled", u).stdout.strip() == "enabled" and (sh("systemctl", "is-active", u).stdout.strip() == "active") == (u in stopped):
            bad.append(u + (" was started" if u in stopped else " does not run"))
    return bad


def whole(stopped=()):
    """The files are of one version and everything runs with them."""
    bad = [l for l in sh("dpkg", "--verify", "oxhive").stdout.splitlines() if " c " not in l]
    bad += sh("dpkg", "--audit").stdout.splitlines()
    for p in glob.glob("/proc/[0-9]*/exe"):
        try:
            exe = os.readlink(p)
        except OSError:
            continue
        try:
            watches = b"\0watch\0" in open(p.replace("/exe", "/cmdline"), "rb").read()
        except OSError:
            continue
        # The service of the updates changes itself a moment after the end. The one that undoes a change of the system
        # of the node goes on until its time.
        if exe.startswith("/usr/lib/oxhive/") and exe.endswith("(deleted)") and "oxhive-update" not in exe and not watches:
            bad.append(exe)
    m = json.loads(sh("/usr/lib/oxhive/oxhive", "status", "--json").stdout or '{"modules": []}')["modules"]
    if len(m) < 2 or any(x["state"] != "running" or x["healthy"] is False for x in m):
        bad.append(str(m))
    return bad + astray(stopped)


def check(name, good, *more):
    say("ok" if good else "FAIL", name, *more)


# In the place of smartctl, which is not in the image: it opens the drive as smartctl does, to read, and sends it
# the same commands (ATA pass-through).
READER = r"""#!/usr/bin/python3
import array, fcntl, json, os, struct, sys
def ask(fd, protocol, flags, feature, size):
    cdb = array.array("B", [0x85, protocol << 1, flags, 0, feature, 0, 1 if size else 0, 0, 0, 0, 0x4F, 0, 0xC2, 0, 0xB0, 0])
    data, sense = array.array("B", bytes(size or 1)), array.array("B", bytes(32))
    at = lambda a: a.buffer_info()[0]
    head = bytearray(struct.pack("iiBBHIQQQIIi4xQBBBBHHiII4x", 83, -3 if size else -1, 16, 32, 0, size, at(data), at(cdb), at(sense), 10000, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0))
    fcntl.ioctl(fd, 0x2285, head)
    return bytes(data), bytes(sense), struct.unpack_from("HH", head, 68)
def main(dev):
    fd = os.open(dev, os.O_RDONLY | os.O_NONBLOCK)
    data, _, went = ask(fd, 4, 0x0E, 0xD0, 512)
    if sum(data[:511]) % 256 != (256 - data[511]) % 256 or not any(data):
        raise OSError(f"no attributes: {went}")
    _, sense, went = ask(fd, 3, 0x20, 0xDA, 0)
    if (sense[17], sense[19]) not in ((0x4F, 0xC2), (0xF4, 0x2C)):
        raise OSError(f"no state: {went} {sense.hex()}")
    rows = [data[i:i + 12] for i in range(2, 362, 12) if data[i]]
    return {"smartctl": {"exit_status": 0}, "smart_support": {"available": True, "enabled": True}, "smart_status": {"passed": sense[17] == 0x4F},
        "ata_smart_attributes": {"table": [{"id": r[0], "raw": {"string": str(int.from_bytes(r[5:11], "little"))}} for r in rows]}}
try:
    print(json.dumps(main(sys.argv[-1])))
except Exception as e:
    print(json.dumps({"smartctl": {"exit_status": 2, "messages": [{"string": f"{type(e).__name__}: {e}"}]}}))
"""


def drives(api, name, what):
    v = {}
    for _ in range(100):
        v = {d["name"]: d for d in api.call("GET", "/drives")[1]["data"]["drives"]}
        if all(v.get(n) and good(v[n]) for n, good in what.items()):
            break
        time.sleep(5)
    check(name, all(v.get(n) and good(v[n]) for n, good in what.items()), json.dumps({n: [v.get(n, {}).get(k) for k in ("model", "kind", "health", "why", "read")] for n in what}))


def cards(when):
    r = sh("/usr/bin/python3", f"{HERE}/handed.py", "--throwaway", "TRIAL1")
    for l in r.stdout.splitlines():
        say(l.split()[0] if l[:1] != " " else "note", f"cards {when}:", l.split(None, 1)[1][:300] if l[:1] != " " else l.strip()[:300])
    check(f"cards {when}, all of it", r.returncode == 0, r.stderr[-600:].replace("\n", " "))


def offered(api):
    """What the page would let be chosen."""
    if not glob.glob("/sys/kernel/iommu_groups/*"):
        return say("UNPROVED the page offers the card: there is no IOMMU")
    d = {}
    for _ in range(20):
        s, v = api.call("GET", "/devices")
        d = next((d for d in (v.get("data") or [] if s == 200 else []) if d["what"] == "NVMe drive"), {})
        if d and not d["why"]:
            break
        time.sleep(1)
    check("the page offers the card", d and not d["why"], d or (s, v))


SSH, KSM = "/etc/ssh/sshd_config.d/00-oxhive.conf", "/etc/tmpfiles.d/oxhive-ksm.conf"


DROP = "/etc/systemd/system/oxhive-node.service.d"


def keeper():
    return "oxhive-keeper.service" in units()


def passwords():
    return "passwordauthentication yes" in sh("/usr/sbin/sshd", "-T").stdout


def setup_ready():
    """Somebody who can enter with a key, and passwords that should not be there."""
    os.makedirs("/etc/ssh/sshd_config.d", exist_ok=True)
    open("/etc/ssh/sshd_config.d/10-trial.conf", "w").write("PasswordAuthentication yes\nPermitRootLogin prohibit-password\n")
    sh("ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-f", "/root/trial-key")
    os.makedirs("/root/.ssh", mode=0o700, exist_ok=True)
    open("/root/.ssh/authorized_keys", "w").write(open("/root/trial-key.pub").read())
    os.chmod("/root/.ssh/authorized_keys", 0o600)
    sh("systemctl", "restart", "ssh.service")


def setup_make(api, point, seconds=60, **more):
    ask = {"thing": point.split(".")[0], "points": [point], **more}
    s, c = api.call("POST", "/setup/show", ask)
    if s == 200:
        s, c = api.call("POST", "/setup/make", {**ask, "sum": c["sum"], "seconds": seconds})
    check(f"{point} is repaired", s == 200, s, c)
    return c if s == 200 else None


def closed():
    return "trial-web tcp/8099" in sh("nft", "list", "ruleset").stdout


def pending(api):
    v = api.call("GET", "/setup")[1]
    return v.get("pending") if v["state"] == "ok" else v


def first():
    # Without it systemd skips the networks and says nothing: what is looked at here would prove nothing.
    r = sh("dpkg", "-i", *glob.glob(f"{HERE}/packages/*.deb"))
    if r.returncode or not os.access("/usr/sbin/nft", os.X_OK) or sh("/usr/sbin/nft", "list", "tables").returncode:
        raise SystemExit("this machine has no nftables that works, and without it the networks do not start: " + r.stderr[-500:])
    os.makedirs("/root/stubs", exist_ok=True)
    # There is no network to bring QEMU. Oxhive only looks at whether it is there: no machine is started here.
    for p, tool in (("qemu-system-x86", "qemu-system-x86_64"), ("qemu-utils", "qemu-img")):
        d, bin = f"/root/stubs/{p}/DEBIAN", f"/root/stubs/{p}/usr/bin"
        os.makedirs(d, exist_ok=True)
        os.makedirs(bin, exist_ok=True)
        open(f"{bin}/{tool}", "w").write("#!/bin/sh\necho QEMU emulator version 8.2.2\n")
        os.chmod(f"{bin}/{tool}", 0o755)
        open(d + "/control", "w").write(f"Package: {p}\nVersion: 1:99\nArchitecture: all\nMaintainer: x <x@example.com>\nDescription: only for this trial\n")
        sh("dpkg-deb", "--build", f"/root/stubs/{p}", f"/root/{p}.deb")
    r = sh("dpkg", "-i", "/root/qemu-system-x86.deb", "/root/qemu-utils.deb", f"{HERE}/oxhive_0.1.0_amd64.deb")
    check("the package is installed", r.returncode == 0, r.stderr[-300:].replace("\n", " "))
    api = Api().login()
    s, v = put(api, NEW)
    check("without a key nothing is taken", s == 409 and "no key" in str(v), s, v)
    os.makedirs("/etc/oxhive/update-keys", exist_ok=True)
    sh("cp", f"{HERE}/trial.pub", "/etc/oxhive/update-keys/")
    # What stands for a machine: a process with its name and its user.
    sh("cp", "/usr/bin/python3", "/opt/qemu-system-x86_64")
    machine = subprocess.Popen(["/opt/qemu-system-x86_64", "-c", "import time; time.sleep(1e6)", "-name", "guest=web,x"], user=pwd.getpwnam("oxhive").pw_uid, start_new_session=True)

    s, v = put(api, NEW, lambda b: b[:-1] + bytes([b[-1] ^ 1]))
    check("a changed package is refused", s == 409 and "changed" in str(v), s, v)
    s, v = put(api, NEW, lambda b: b[: len(b) // 2])
    check("half a package is refused", s == 409 and "whole" in str(v), s, v)
    s, v = put(api, "0.0.9")
    check("an older one is refused", s == 409 and "older" in str(v), s, v)

    def go(version, phase, installed, stopped=(), falls=None):
        """`falls`: a unit that is started again all the time, so it may be found running or not."""
        wrong = lambda: [b for b in whole(() if falls else stopped) if not falls or not b.startswith(falls)]
        s, v = put(api, version)
        check(f"{version} is taken", s == 200, s, v)
        start, last = time.time(), status()["job"]
        s, v = api.call("POST", "/updates/start", {"version": version})
        check(f"{version} begins", s == 204, s, v)
        j = ended(before=last)
        say("time", version, round(time.time() - start, 1), "s")
        now = status()["installed"]
        check(f"{version} ends {phase}", j["phase"] == phase and now["version"] == installed and not (bad := wrong()) and machine.poll() is None and not j["notes"], json.dumps(j), now, bad)
        api.login()
        return j

    # It brings one that is not enabled by anybody, and that has to leave with the version that has it.
    sh("systemctl", "enable", "--now", "oxhive-net.service")
    time.sleep(3)
    active = lambda u: sh("systemctl", "is-active", u).stdout.strip() == "active"
    check("the networks run", active("oxhive-net.service"), sh("journalctl", "--no-pager", "-n", "5", "-u", "oxhive-net.service").stdout.replace("\n", " | "))
    front = lambda: ("oxhive-front.service" in units()) == active("oxhive-front.service") == (sh("pgrep", "-x", "oxhive-front").returncode == 0)

    setup_ready()

    def back(waits=None):
        last = status()["job"]
        s, v = api.call("POST", "/updates/back", {"version": "0.1.0"})
        j = ended(before=last)
        check("goes back by hand", s == 204 and j["phase"] == "done" and status()["installed"]["version"] == "0.1.0" and not whole(), j, whole())
        check("and leaves with it if the one of before did not", front(), "oxhive-front.service" in units())
        api.login()
        if waits:
            check("going back confirms nothing", keeper() or sh("systemctl", "is-active", "oxhive-keeper").stdout.strip() != "active", sh("systemctl", "status", "oxhive-keeper").stdout[-300:])
            for _ in range(150):
                if not os.path.exists(SSH):
                    break
                time.sleep(1)
            time.sleep(3)
            check("what nobody confirmed is undone after going back", not os.path.exists(SSH) and passwords() and sh("pgrep", "-f", "oxhive-keeper watch").returncode != 0)
            check("what was done stays, with or without the keeper", os.path.exists(KSM) and open("/sys/kernel/mm/ksm/run").read().strip() == "1")
            if web and web["fix"]:
                check("the firewall closes only while there is a keeper", closed() == keeper(), sh("nft", "list", "ruleset").stdout[-300:])
            if keeper():
                v = api.call("GET", "/setup")[1]
                check("and it is told", v["pending"] is None and any(l["thing"] == "ssh" and l["how"] == "expired" for l in v["last"]), v.get("last"))
        check("the version before has that machine, with what it knows of it", limited() == (known if os.path.exists(f"{HERE}/other-before") else limits), limited())

    before = units()
    cards("before the update")
    # An update in the middle of a change that waits: it is neither confirmed nor forgotten.
    waits = setup_make(api, "ssh.password", 900) if keeper() else None
    # One that somebody stopped is not started by an update.
    sh("systemctl", "stop", "oxhive-node.service")
    go(NEW, "done", NEW, ["oxhive-node.service"])
    sh("systemctl", "start", "oxhive-node.service")
    say("new units:", *sorted(units() - before))
    check("what shares the connections runs if this version has it", front(), "oxhive-front.service" in units())
    networks = lambda: api.call("GET", "/networks")[1]
    v = networks()
    check("the page has the networks", v["state"] == "ok", str(v)[:300])
    # The node of somebody who did not install it.
    os.chmod("/usr/sbin/nft", 0o644)
    sh("systemctl", "restart", "oxhive-net.service")
    v = networks()
    check("without nftables the page says that it is missing", not active("oxhive-net.service") and v == {"state": "absent", "skipped": True}, v)
    os.chmod("/usr/sbin/nft", 0o755)
    sh("systemctl", "restart", "oxhive-net.service")
    time.sleep(3)
    v = networks()
    check("with it they are back", v["state"] == "ok" and front(), str(v)[:300])
    # Before the change that waits two minutes.
    cards("after the update")
    offered(api)
    # Everything that a machine can have of its node. A real version before knows the first two; one made of this same code, all of them.
    known = {"importance": "background", "cpu_limit": 100}
    limits = {**known, "disk_limit": 100, "network_limit": 50, "cpu_guaranteed": 10, "memory_guaranteed": 32}
    s, v = api.call("POST", "/vms", {"id": 9003, "settings": {"name": "limited", "cores": 1, "memory_mib": 64, "networks": [], "resources": limits}, "disks": []})
    time.sleep(3)

    def limited():
        s, v = api.call("GET", "/vms")
        return next(({k: x for k, x in (m["settings"].get("resources") or {}).items() if x is not None} for m in v if m["id"] == 9003), None) if s == 200 else (s, v)
    check("a machine with limits and guarantees", s == 202 and limited() == limits, s, v, limited())
    if waits:
        now = pending(api)
        check("a change still waits after an update", now and now["id"] == waits["id"] and not passwords(), now)
        s, v = api.call("POST", "/setup/drop", {"id": waits["id"]})
        check("and it can be undone", s == 204 and passwords() and not os.path.exists(SSH), s, v)
    if keeper():
        s, v = api.call("PUT", "/setup/definition", {"ntp": [], "dns": [], "ksm": True})
        check("a definition is saved", s == 204, s, v)
        setup_make(api, "kernel.ksm")
        setup_make(api, "time.zone", zone="Asia/Kolkata")
        # Only the hour of the node: what it kept has to be there after the updates that come.
        z = next((p for p in api.call("GET", "/setup")[1].get("points", []) if p["id"] == "time.zone"), {})
        check("the node has the time zone that was chosen", z.get("good") is True and sh("date", "+%z").stdout.strip() == "+0530", z)
        s, v = api.call("GET", "/audit?limit=50")
        check("and the audit says which", s == 200 and any("Asia/Kolkata" in json.dumps(l) for l in v["items"]), s, json.dumps(v)[:300])
        sh("systemd-run", "--unit=trial-web", "python3", "-m", "http.server", "8099", "-d", "/usr/share/doc")
        # It asks for the name of its own address before it listens, and here there is no network to answer.
        start = time.time()
        while not listens(8099) and time.time() - start < 90:
            time.sleep(0.2)
        check("the program of the trial listens", listens(8099), round(time.time() - start, 1), "s", sh("journalctl", "--no-pager", "-n", "5", "-u", "trial-web").stdout.replace("\n", " | "))
        # The node was looked at when the change before this ended, and that answer is good for ten seconds.
        start, web = time.time(), None
        while web is None and time.time() - start < 30:
            time.sleep(1)
            points = {p["id"]: p for p in api.call("GET", "/setup")[1].get("points", [])}
            web = points.get("firewall.trial-web")
        check("a program that answers to the network is seen", web is not None, round(time.time() - start, 1), "s", *([] if web else [[p for i, p in points.items() if i.startswith("firewall.")], sh("ss", "-H", "-lntue").stdout.replace("\n", " | ")]))
        if web and web["fix"]:
            c = setup_make(api, "firewall.trial-web")
            s, v = api.call("POST", "/setup/confirm", {"id": c and c["id"]})
            check("the firewall closes it", s == 204 and closed(), s, v)
        else:
            say("FAIL", "the firewall closes it:", web and web["unfixed"])
        # And going back in the middle of another.
        waits = setup_make(api, "ssh.password", 120)
    s, v = api.call("GET", "/updates")
    check("the version before is offered", v["data"]["previous"]["version"] == "0.1.0", v)
    back(waits)
    cards("after going back")
    go(NEW, "done", NEW)
    cards("after going forth again")
    offered(api)
    back()
    go(BAD, "returned", "0.1.0")
    # An updater from before this did not see them: it is the one that runs.
    if not os.path.exists(f"{HERE}/other-before"):
        # It runs long enough to pass for good the first time that it is looked at. Its program is that of oxhive-seal too, and either may be seen first.
        j = go(FALLS, "returned", "0.1.0")
        check("a service that falls all the time sends it back", any(u in (j["why"] or "") for u in ("oxhive-node", "oxhive-seal")), j["why"])
        # The same, but it was already so: it is not the fault of the new version.
        os.makedirs(DROP, exist_ok=True)
        open(f"{DROP}/trial.conf", "w").write("[Service]\nExecStart=\nExecStart=/bin/sh -c 'sleep 8; exit 1'\n")
        sh("systemctl", "daemon-reload")
        sh("systemctl", "restart", "oxhive-node.service")
        time.sleep(20)
        n = lambda: int(sh("systemctl", "show", "-p", "NRestarts", "--value", "oxhive-node.service").stdout or 0)
        check("it falls and is started again", n() > 0, n())
        j = go(NEW, "done", NEW, falls="oxhive-node.service")
        check("what already fell does not send it back", "oxhive-node" in j["broken"], j["broken"], j["why"])
        os.remove(f"{DROP}/trial.conf")
        sh("systemctl", "daemon-reload")
        sh("systemctl", "restart", "oxhive-node.service")
        last = status()["job"]
        s, v = api.call("POST", "/updates/back", {"version": "0.1.0"})
        j = ended(before=last)
        check("goes back after it", s == 204 and j["phase"] == "done" and status()["installed"]["version"] == "0.1.0" and not whole(), j, whole())
        api.login()
    s, v = put(api, BAD_DATA)
    s, v = api.call("POST", "/updates/start", {"version": BAD_DATA})
    check("another format has to be accepted", s == 409 and "no way back" in str(v), s, v)
    silent = lambda d: d["health"] == "unknown" and d["read"] is None and d["why"]
    drives(api, "NVMe is read by the confined service", {"nvme0n1": lambda d: d["read"] is not None})
    drives(api, "without smartctl a SATA drive is not known, and why", {"sda": lambda d: silent(d) and "not installed" in d["why"][0]})
    open("/usr/sbin/smartctl", "w").write(READER)
    os.chmod("/usr/sbin/smartctl", 0o755)
    drives(api, "a SATA drive answers to the confined service", {"sda": lambda d: d["read"] is not None})
    r = sh("/usr/bin/python3", f"{HERE}/drives.py", "--throwaway")
    for l in r.stdout.splitlines():
        if l.startswith(("ok", "FAIL")):
            say("drives:", l[:300])
    check("the drives, inside and outside the service", r.returncode == 0, r.stderr[-300:].replace("\n", " "))
    os.remove("/usr/sbin/smartctl")
    # Something for the activity. It can fail, because there is no real QEMU: that is told there too.
    s, v = api.call("POST", "/vms", {"id": 9002, "settings": {"name": "noted", "cores": 1, "memory_mib": 64}, "disks": []})
    check("a machine is asked for", s == 202, s, v)
    for _ in range(30):
        time.sleep(1)
        if s != 202 or api.call("GET", f"/tasks/{v['task']}")[1].get("state") != "running":
            break
    logs = api.call("GET", "/logs?limit=1000")
    seen = {l["source"] for l in logs[1]["lines"]}
    check("logs of all parts, without the password", {"vm", "oxhive", "oxhive-update", "activity"} <= seen and api.password not in json.dumps(logs[1]), sorted(seen), logs[1]["missing"])
    report = api.call("GET", "/logs/report")[1]
    check("report", api.password not in report["text"] and sh("hostname").stdout.strip() not in report["text"], len(report["text"]), report["hidden"])


def cut_begin(st):
    api = Api().login()
    if status()["installed"]["version"] != "0.1.0":
        last = status()["job"]
        s, v = api.call("POST", "/updates/back", {"version": "0.1.0"})
        ended(before=last)
        api.login()
    s, v = put(api, NEW)
    if s != 200:
        say("FAIL put before a cut", s, v)
    say("CUT-ME")
    s, v = api.call("POST", "/updates/start", {"version": NEW})
    # From here on, a cut is inside of this update and not before it.
    for _ in range(200):
        j = status()["job"]
        if (j.get("to") or {}).get("version") == NEW and j["phase"] not in ("done", "returned", "idle"):
            return say("RECORDED", j["phase"])
        time.sleep(0.05)
    say("FAIL it was not recorded", s, v)


def main():
    st = json.load(open(STATE)) if os.path.exists(STATE) else {"boot": 0}
    st["boot"] += 1
    json.dump(st, open(STATE, "w"))
    os.sync()
    if st["boot"] == 1:
        first()
        say("FIRST-ENDED")
    else:
        # `systemctl` waits for the recovery, which goes before.
        sh("systemctl", "is-active", "--wait", "oxhive.service")
        Api().login()
        j = ended()
        v = status()["installed"]
        time.sleep(3)
        bad = whole()
        good = not bad and v and (j["phase"], v["version"]) in (("returned", "0.1.0"), ("done", NEW), ("done", "0.1.0"), ("idle", "0.1.0"))
        check(f"after cut {st['boot'] - 1}", good, j["phase"], "to", (j.get("to") or {}).get("version"), v, [s["name"] + ":" + s["state"] for s in j["steps"]], bad, j["why"])
        cards(f"after cut {st['boot'] - 1}")
    cut_begin(st)


try:
    main()
except BaseException as e:
    import traceback
    say("FAIL", type(e).__name__, traceback.format_exc().replace("\n", " | "))
