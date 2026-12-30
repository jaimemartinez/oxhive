#!/usr/bin/env python3
"""Machines for ARM with Oxhive itself, on a node with an Intel or AMD processor.

    python3 trial.py prepare DIR iso                     downloads the disc
    python3 product.py OXHIVE_VM DIR/alpine.iso PART     install, button, keep, move or missing

Everything goes through the API of `oxhive-vm serve`, with its confinement required, as somebody
would do it from the page. "install" installs a system from the disc on a disk, and for that the
machine downloads packages by itself: the disc does not bring those that a start with UEFI needs.
"keep" and "move" do not wait for that: they import the disc as if it were a disk. It needs the
packages qemu-system-arm, qemu-efi-aarch64 (qemu-efi-arm for the disc of 32 bits), qemu-system-x86
and qemu-utils, except "missing", which has to run without the first two. "button" asks the live system of the disc to shut down, without
and with the service that listens to the power button; it takes the disc for Intel and AMD too, to
tell what is of ARM from what is of the system. The pictures of the screens stay in the folder where it is run.
"""
import base64, http.client, json, os, re, shutil, signal, socket, struct, subprocess, sys, tempfile, time

ROOT = tempfile.mkdtemp(prefix="oxhive-arm-")
BEGAN = time.time()
# The disc for ARM of 32 bits makes all of it with a machine of 32 bits.
SMALL = any(a.endswith("alpine-arm.iso") for a in sys.argv)
NAME, ARCH, SAYS = ("alpine-armv7.iso", "arm", "armv7l") if SMALL else ("alpine-aarch64.iso", "aarch64", "aarch64")
PACKAGES = "http://dl-cdn.alpinelinux.org/alpine/v3.25/main"


def say(*a):
    print(f"[{time.time() - BEGAN:6.1f}]", *a, flush=True)
    if out := os.environ.get("GITHUB_STEP_SUMMARY"):
        with open(out, "a") as f:
            print("-", *a, file=f)


def port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def until(what, f, limit=300):
    end, last = time.time() + limit, None
    while time.time() < end:
        try:
            if r := f():
                return r
        except (OSError, http.client.HTTPException) as e:
            last = e
        time.sleep(0.3)
    raise SystemExit(f"FAILED, never: {what} ({last})")


class Node:
    def __init__(self, name):
        self.name, self.dir, self.port, self.peers = name, f"{ROOT}/{name}", port(), port()
        os.makedirs(self.dir)
        self.password = self.cookie = None
        self.start()

    def start(self):
        self.log = open(f"{self.dir}/server.log", "ab")
        env = {k: v for k, v in os.environ.items() if not k.startswith("OXHIVE")}
        self.server = subprocess.Popen([PROGRAM, "--data", self.dir, "serve", "--listen", f"127.0.0.1:{self.port}", "--node-listen", f"127.0.0.1:{self.peers}",
                                        "--confinement", "required"], env=env, stdin=subprocess.DEVNULL, stdout=self.log, stderr=self.log, start_new_session=True)
        until(f"{self.name} answers", lambda: self.raw("GET", "/healthz")[0] == 200, 60)
        self.password = self.password or re.search(r"Password: (\S+)", open(f"{self.dir}/server.log").read()).group(1)
        code, _, headers = self.raw("POST", "/api/login", {"user": "admin", "password": self.password})
        assert code == 200, code
        self.cookie = headers["set-cookie"].split(";")[0]

    def stop(self):
        self.server.send_signal(signal.SIGTERM)
        self.server.wait(60)

    def raw(self, method, path, body=None):
        c = http.client.HTTPConnection("127.0.0.1", self.port, timeout=600)
        kind = "application/json"
        if hasattr(body, "read"):
            kind = "application/octet-stream"
        elif body is not None:
            body = json.dumps(body)
        c.request(method, path, body, {"content-type": kind, "x-oxhive": "1", "cookie": self.cookie or ""})
        r = c.getresponse()
        return r.status, r.read(), {k.lower(): v for k, v in reversed(r.getheaders())}

    def get(self, path):
        code, body, _ = self.raw("GET", f"/api{path}")
        assert code == 200, (path, code, body[:300])
        return json.loads(body)

    def do(self, method, path, body=None, limit=1200):
        """Whether it went well, and what it says."""
        code, text, _ = self.raw(method, f"/api{path}", body)
        if code != 202:
            return code < 300, text.decode(errors="replace")
        task = json.loads(text)["task"]
        t = until(path, lambda: (lambda t: t["state"] not in ("running", "waiting") and t)(self.get(f"/tasks/{task}")), limit)
        return t["state"] == "ok", t.get("message") or ""

    def must(self, *a, **k):
        ok, said = self.do(*a, **k)
        assert ok, (a, said)
        return said

    def refuses(self, words, *a):
        ok, said = self.do(*a)
        assert not ok and words.lower() in said.lower(), (a, words, ok, said)
        say(f"refused: {json.loads(said)['error'] if said.startswith('{') else said}")

    def picture(self, vm, name):
        code, body, _ = self.raw("GET", f"/api/vms/{vm}/screen")
        assert code == 200 and body.startswith(b"\x89PNG"), (code, body[:200])
        with open(name, "wb") as f:
            f.write(body)
        return struct.unpack(">II", body[16:24]), len(body)

    def off(self, vm):
        until(f"machine {vm} is off", lambda: self.get(f"/vms/{vm}")["status"] == "stopped", 600)

    def sign_in(self, vm, limit=600):
        t = Text(self, vm)
        t.expect(rb"login: ", limit)
        t.send("root")
        t.expect(rb"# $", 120)
        # Or it breaks what is typed in lines, in the middle of anything.
        t.send("stty cols 1000")
        t.expect(rb"# $", 60)
        return t


class Text:
    """The text console, through the same WebSocket as the page."""
    asked, PATH = 0, "serial"

    def __init__(self, node, vm):
        self.node, self.vm = node, vm
        self.open()

    def open(self):
        node, vm, self.heard = self.node, self.vm, time.time()
        self.s = socket.create_connection(("127.0.0.1", node.port), 60)
        self.seen, self.raw = b"", b""
        self.s.sendall((f"GET /api/vms/{vm}/{self.PATH} HTTP/1.1\r\nHost: 127.0.0.1:{node.port}\r\nOrigin: http://127.0.0.1:{node.port}\r\nCookie: {node.cookie}\r\n"
                        f"Connection: Upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Key: {base64.b64encode(os.urandom(16)).decode()}\r\n\r\n").encode())
        while b"\r\n\r\n" not in self.raw:
            self.raw += self.s.recv(4096) or self.over()
        head, self.raw = self.raw.split(b"\r\n\r\n", 1)
        assert b" 101 " in head.split(b"\r\n")[0], head

    def over(self):
        raise SystemExit(f"FAILED: the text console closed. The last it said:\n{self.seen[-3000:].decode(errors='replace')}")

    def frame(self, kind, data):
        mask = os.urandom(4)
        size = bytes([0x80 | len(data)]) if len(data) < 126 else b"\xfe" + struct.pack(">H", len(data))
        self.s.sendall(bytes([0x80 | kind]) + size + mask + bytes(b ^ mask[i % 4] for i, b in enumerate(data)))

    def read(self):
        """One message, or nothing if there is none yet."""
        self.heard = time.time()
        def need(n):
            while len(self.raw) < n:
                self.raw += self.s.recv(65536) or self.over()
        try:
            need(2)
            size, at = self.raw[1] & 127, 2
            if size > 125:
                at = 4 if size == 126 else 10
                need(at)
                size = int.from_bytes(self.raw[2:at], "big")
            need(at + size)
        except TimeoutError:
            return
        kind, data, self.raw = self.raw[0] & 15, self.raw[at:at + size], self.raw[at + size:]
        if kind == 2:
            self.seen += data
        elif kind == 9:
            self.frame(10, data)
        elif kind == 1:
            self.seen += b"\n" + data
        elif kind == 8:
            self.over()

    def expect(self, pattern, limit):
        end = time.time() + limit
        while time.time() < end:
            # Colours and questions for the terminal are not text.
            clean = re.sub(rb"\x1b\[[0-9;?]*[a-zA-Z]", b"", self.seen)
            if m := re.search(pattern, clean):
                self.seen = b""
                return clean[:m.end()].decode(errors="replace")
            self.s.settimeout(2)
            self.read()
        raise SystemExit(f"FAILED: {pattern} did not appear in {limit} s. The last it said:\n{self.seen[-3000:].decode(errors='replace')}")

    def send(self, line):
        self.frame(2, line.encode() + b"\r")

    def run(self, command, limit=300):
        """What it prints; it must end well."""
        # The server leaves who does not answer its pings in 45 s, and here nobody reads while
        # something else is done. A browser answers them by itself.
        if time.time() - self.heard > 20:
            self.open()
        # What was said before comes again then: each question has its number.
        Text.asked += 1
        end = f"END-{Text.asked}-"
        # What is left running has its end already.
        self.send(f"{command}{'' if command.endswith('&') else ';'} echo {end}$?-")
        out = self.expect(end.encode() + rb"\d+-[\s\S]*# $", limit)
        out = out.rsplit(f"echo {end}$?-", 1)[-1]
        assert f"{end}0-" in out, (command, out)
        return out.split(end)[0].strip()


def machine(id, **settings):
    return {"id": id, "disks": [{"size_gib": 2}],
            "settings": {"name": f"arm-{id}", "cores": 2, "memory_mib": 1024, "arch": ARCH, "firmware": "uefi", "iso": NAME, "networks": [{"mode": "user"}],
                         "screen": {"card": "virtio", "pointer": "tablet", "tools": True}, **settings}}


def upload(node):
    with open(DISC, "rb") as f:
        code, body, _ = node.raw("PUT", f"/api/isos/{NAME}", f)
    assert code < 300, (code, body)
    disc = node.get("/isos")[0]
    assert disc["arch"] == [ARCH], disc
    say("the disc is read as one for ARM and nothing else")


def firmware(node, id, began):
    """The one of ARM waits 5 s for a key unless told otherwise: that wait must not come back."""
    try:
        Text(node, id).expect(rb"BdsDxe: (loading|starting)", 60)
    except SystemExit:
        return say("    its firmware does not say when it ends")
    took = time.time() - began
    say(f"its firmware goes on to the system {took:.1f} s after starting")
    assert took < 4.5, "the firmware waits for a key"


def menu(node, id=100):
    """Started in its boot menu, it waits, and Esc opens it, as the page does."""
    node.must("POST", f"/vms/{id}/power/start-menu")
    t = Text(node, id)
    for i in range(12):
        code, _, _ = node.raw("POST", f"/api/vms/{id}/input", [{"type": "key", "code": "esc", "down": d} for d in (True, False)])
        assert code == 204, code
        try:
            t.expect(rb"Boot Manager|Boot Maintenance", 2)
            break
        except SystemExit:
            assert i < 11, "the boot menu does not open"
    node.picture(id, "screen-menu.png")
    say("started in its boot menu, Esc opens it")
    node.must("POST", f"/vms/{id}/power/stop")
    node.off(id)


def install(node, id=100):
    """From the disc to a system on its own disk."""
    node.must("POST", "/vms", machine(id))
    began = time.time()
    node.must("POST", f"/vms/{id}/power/start")
    firmware(node, id, began)
    t = node.sign_in(id)
    say(f"the disc asks who is there on its text console {time.time() - began:.0f} s after starting")
    assert t.run("uname -m") == SAYS
    size, bytes_ = node.picture(id, f"screen-disc-{id}.png")
    say(f"picture of its screen: {size[0]}x{size[1]}, {bytes_} bytes")
    t.run("ip link set eth0 up && udhcpc -i eth0 -n -q", 120)
    # The installed system takes from this one which services start: this one is for the power button.
    t.run("rc-update add acpid default")
    t.run(f"echo {PACKAGES} >> /etc/apk/repositories")
    t.run("for i in 1 2 3 4; do apk update && apk add sfdisk dosfstools e2fsprogs grub-efi && break; sleep 10; false; done", 900)
    say("it reaches the network and has what the installation needs")
    began = time.time()
    t.run("export ERASE_DISKS=/dev/vda BOOTLOADER=grub")
    t.run("for i in 1 2 3; do setup-disk -m sys -s 0 /dev/vda && break; umount /mnt/boot/efi /mnt/proc /mnt/dev /mnt/sys /mnt; sleep 10; false; done", 1500)
    say(f"installed on its disk in {time.time() - began:.0f} s")
    t.run("sync")
    node.must("POST", f"/vms/{id}/power/stop")
    node.off(id)
    now = node.get(f"/vms/{id}")["settings"]
    node.must("PUT", f"/vms/{id}", {**now, "iso": None})
    menu(node, id)
    # Its firmware keeps the last time it was told: the menu of before must not stay.
    began = time.time()
    node.must("POST", f"/vms/{id}/power/start")
    firmware(node, id, began)
    t = node.sign_in(id)
    say(f"the installed system asks who is there {time.time() - began:.0f} s after starting")
    return t


def ready(node, id=100):
    """A system that starts from its own disk without installing it, and another disk for what it writes."""
    with open(DISC, "rb") as f:
        code, body, _ = node.raw("PUT", "/api/imports/ready.img", f)
    assert code < 300, (code, body)
    node.must("POST", "/imports/ready.img", {"id": id, "arch": ARCH, "memory_mib": 1024})
    node.must("POST", f"/vms/{id}/disks", {"size_gib": 2, "bus": "virtio"})
    vm = node.get(f"/vms/{id}")
    assert vm["settings"]["arch"] == ARCH and [d["bus"] for d in vm["disks"]] == ["virtio"] * 2, vm
    began = time.time()
    node.must("POST", f"/vms/{id}/power/start")
    t = node.sign_in(id)
    say(f"imported from an image, it asks who is there {time.time() - began:.0f} s after starting")
    assert t.run("cat /sys/block/vdb/size") == str(2 << 21)
    t.run("rc-service acpid start")
    if SMALL:
        # It is told of its power button in another way, by a pin, and the disc of Alpine may not know those.
        say("its power button:", t.run("modprobe gpio_pl061; modprobe gpio_keys; sleep 1; cat /proc/device-tree/gpio-keys/poweroff/label /sys/class/input/*/name | tr '\\0' ' '; rc-service acpid restart >/dev/null; true"))
    return t


def off(node, id, t):
    """Shut down when asked, or by its own command where its system does not know the button."""
    ok, said = node.do("POST", f"/vms/{id}/power/shutdown")
    assert ok or SMALL, said
    if not ok:
        say("the system of this disc does not listen to the power button")
        # The server left this console while nobody answered it.
        t.open()
        t.send("poweroff")
    node.off(id)


def told(t, words, command):
    """What the guest says of itself, line by line; a guest that no longer answers is one more thing to say."""
    try:
        for line in t.run(f"{{ {command}; }} 2>&1 | cut -c1-150 || true", 30).splitlines():
            if line.strip():
                say(f"    {words}: {line.strip()}")
    except (SystemExit, AssertionError, OSError) as e:
        say(f"    {words}: no answer: {str(e)[-600:]}")


def button(t):
    """Everything between the power button of the machine and who listens to it."""
    told(t, "service", "rc-service acpid status; ls /etc/runlevels/default")
    told(t, "listens to", "ls -l /proc/$(pidof acpid)/fd | grep input")
    told(t, "modules", "lsmod | grep -E '^(button|evdev)'")
    told(t, "devices", "ls /dev/input; grep -A4 -i 'power button' /proc/bus/input/devices")
    told(t, "kernel", "dmesg | grep -iE 'power button|gpio-keys'")
    told(t, "interrupts", "grep -iE 'acpi|ged|gpio|pl061' /proc/interrupts")
    told(t, "log", "tail -n 5 /var/log/acpid.log; tail -n 5 /var/log/messages")


def leaves(node, t, when, id=100):
    """Whether it shuts down when asked to. If not, why, and it stays running."""
    say(f"{when}, before asking it to shut down:")
    button(t)
    began = time.time()
    ok, said = node.do("POST", f"/vms/{id}/power/shutdown")
    if ok:
        node.off(id)
        say(f"{when}, it shuts down in {time.time() - began:.0f} s when asked to")
        return True
    try:
        pid = json.load(open(f"{node.dir}/vms/{id}/runtime.json"))["pid"]
        with open(f"/proc/{pid}/stat") as f:
            state = f.read().rsplit(") ", 1)[1][0]
    except OSError:
        state = "gone"
    say(f"{when}, it does NOT shut down: {said}. Its QEMU is in the state {state}. After asking:")
    button(t)
    return False


def awake(node, t, id=100):
    """Whether it was only that nobody listened: the service is started now, whatever it did before."""
    told(t, "started again", "rc-service acpid restart")
    ok = leaves(node, t, "with the service started by hand", id)
    if not ok:
        node.must("POST", f"/vms/{id}/power/stop")
        node.off(id)
    return ok


def part_button():
    n = Node("one")
    with open(DISC, "rb") as f:
        assert n.raw("PUT", f"/api/isos/{NAME}", f)[0] < 300
    arch, = n.get("/isos")[0]["arch"]
    n.must("POST", "/vms", machine(100, arch=arch))
    n.must("POST", "/vms/100/power/start")
    t = n.sign_in(100)
    assert t.run("uname -m") == arch
    if leaves(n, t, f"{arch}, as the disc starts"):
        return
    assert awake(n, t), "the power button does not reach it"


def part_install():
    n = Node("one")
    arm = n.get("/node")["arm"]
    arm = arm["small"] if SMALL else arm
    assert arm["missing"] is None and arm["translated"] == (os.uname().machine != "aarch64"), arm
    upload(n)
    for words, change in {"UEFI": dict(firmware="bios"), "TPM": dict(tpm=True), "Secure Boot": dict(secure_boot=True), "Cirrus": dict(screen={"card": "cirrus"})}.items():
        n.refuses(words, "POST", "/vms", machine(100, **change))
    n.refuses("no SATA", "POST", "/vms", {**machine(100), "disks": [{"size_gib": 1, "bus": "sata"}]})
    t = install(n)
    vm = n.get("/vms/100")
    assert vm["confinement"]["level"] == "full" and not vm["confinement"]["missing"], vm["confinement"]
    say("its QEMU is confined as much as any other")
    n.refuses("cannot change", "PUT", "/vms/100", {**vm["settings"], "arch": "x86_64"})
    card = t.run("ls /sys/class/net")
    t.run("ip link set eth0 up && udhcpc -i eth0 -n -q", 120)
    say(f"its cards are {card.split()}, and it gets an address")
    t.run("grep -q org.qemu.guest_agent.0 /sys/class/virtio-ports/*/name")
    wrong = []
    if SMALL:
        off(n, 100, t)
    elif not leaves(n, t, "installed"):
        wrong.append(f"installed, with the service started by hand: {awake(n, t)}")
    n.must("POST", "/vms/100/power/start")
    n.sign_in(100)
    pid = json.load(open(f"{n.dir}/vms/100/runtime.json"))["pid"]
    n.stop()
    n.start()
    until("the machine is known again", lambda: n.get("/vms/100")["status"] == "running", 60)
    assert json.load(open(f"{n.dir}/vms/100/runtime.json"))["pid"] == pid
    t = Text(n, 100)
    assert t.run("uname -m") == SAYS
    say("another server takes charge of it while it runs")
    n.picture(100, "screen-installed.png")
    if SMALL:
        off(n, 100, t)
    elif not leaves(n, t, "with another server"):
        wrong.append(f"with another server, with the service started by hand: {awake(n, t)}")
    assert not wrong, wrong


def part_keep():
    n = Node("one")
    t = ready(n)
    t.run("echo before > /dev/vdb && sync")
    n.must("POST", "/vms/100/backups")
    backup = n.get("/backups")["items"][0]["id"]
    say("backed up while it runs")
    t.run("echo after > /dev/vdb && sync")
    off(n, 100, t)

    def mark(id, wanted):
        n.must("POST", f"/vms/{id}/power/start")
        t = n.sign_in(id)
        said = t.run("head -n1 /dev/vdb")
        assert said == wanted, (id, said, wanted)
        n.must("POST", f"/vms/{id}/power/stop")
        n.off(id)

    n.must("POST", "/vms/100/snapshots", {"name": "one"})
    mark(100, "after")
    n.must("POST", "/vms/100/snapshots/one/rollback")
    mark(100, "after")
    say("a snapshot is taken and brought back")
    n.must("POST", "/vms/100/clone", {"name": "copy", "id": 101})
    mark(101, "after")
    say("a copy starts")
    n.must("POST", f"/backups/{backup}/restore", {"id": 102})
    assert n.get("/vms/102")["settings"]["arch"] == ARCH
    mark(102, "before")
    say("restored to another machine, with what there was")
    n.must("POST", f"/backups/{backup}/run", {"id": 103})
    t = n.sign_in(103)
    assert t.run("head -n1 /dev/vdb") == "before"
    say("it runs from its backup while its disk arrives")
    until("its disk arrived", lambda: not n.get("/vms/103").get("arriving"), 600)
    n.must("POST", "/vms/103/power/stop")
    n.off(103)
    n.must("POST", f"/backups/{backup}/put-back", {"disks": [], "start": False})
    mark(100, "before")
    say("put back over the machine itself")
    n.must("POST", f"/backups/{backup}/trial", limit=1500)
    trial = next(b for b in n.get("/backups")["items"] if b["id"] == backup)["trial"]
    code, body, _ = n.raw("GET", f"/api/backups/{backup}/trial/screen")
    if code == 200:
        with open("screen-trial.png", "wb") as f:
            f.write(body)
    assert trial["outcome"] == "started", trial
    say(f"its test restore says: {trial['detail']}")


def part_move():
    a, b = Node("one"), Node("two")
    for n, o in ((a, b), (b, a)):
        n.must("POST", "/nodes", {"name": o.name, "fingerprint": o.get("/nodes")["fingerprint"], "address": f"127.0.0.1:{o.peers}"})
    t = ready(a)
    t.run("echo alive > /dev/vdb && sync")
    t.run("echo alive > /dev/shm/mark; (while :; do date +%s >> /dev/shm/beats; sleep 1; done) & true")
    to = b.get("/nodes")["fingerprint"]
    code, check, _ = a.raw("POST", "/api/vms/100/migrate/check", {"node": to})
    check = json.loads(check)
    assert code == 200 and check["live"] and not check["reasons"], check
    began = time.time()
    a.must("POST", "/vms/100/migrate", {"node": to})
    until("it runs on the other node", lambda: b.get("/vms/100")["status"] == "running", 120)
    say(f"moved while it runs in {time.time() - began:.0f} s")
    t = Text(b, 100)
    assert t.run("cat /dev/shm/mark") == "alive", "it is not the same one"
    t.run("echo 3 > /proc/sys/vm/drop_caches")
    assert t.run("head -n1 /dev/vdb") == "alive", "its disk did not come"
    beats = [int(x) for x in t.run("cat /dev/shm/beats").split()]
    say(f"it went on, and between two of its seconds there were at most {max(y - x for x, y in zip(beats, beats[1:]))}")
    b.picture(100, "screen-moved.png")
    off(b, 100, t)
    b.must("POST", "/vms/100/migrate", {"node": a.get("/nodes")["fingerprint"]})
    until("it is back", lambda: a.get("/vms/100")["status"] == "stopped", 120)
    a.must("POST", "/vms/100/power/start")
    assert a.sign_in(100).run("head -n1 /dev/vdb") == "alive"
    say("and moved back while it was off")


def part_missing():
    n = Node("one")
    why = n.get("/node")["arm"]["missing"]
    assert why and "qemu-system-arm" in why and "qemu-efi-aarch64" in why, why
    upload(n)
    n.refuses("install", "POST", "/vms", machine(100))
    assert n.get("/vms") == []
    pc = machine(101, arch="x86_64", iso=None)
    n.must("POST", "/vms", pc)
    n.must("POST", "/vms/101/power/start")
    say("machines for the node's own kind go on as always")
    n.must("POST", "/vms/101/power/stop")


def end(good):
    """What the servers wrote if something failed, and nothing left of this trial."""
    if not good:
        for d, _, files in os.walk(ROOT):
            for f in files:
                if f in ("server.log", "qemu.log", "helper.log"):
                    lines = open(os.path.join(d, f), errors="replace").read().split("\n")
                    print(f"---- {d}/{f}\n" + "\n".join(l for l in lines if "password" not in l.lower())[-3000:])
    # Only what this trial started: its folder is in the command of each one.
    for p in filter(str.isdigit, os.listdir("/proc")):
        try:
            if ROOT.encode() in open(f"/proc/{p}/cmdline", "rb").read():
                os.kill(int(p), signal.SIGKILL)
        except OSError:
            pass
    if good:
        shutil.rmtree(ROOT, ignore_errors=True)


def attempt(name, f):
    """Runs it, and at the end leaves nothing of it running."""
    good = False
    try:
        f()
        say(f"{name}: ALL WELL")
        good = True
    finally:
        end(good)


if __name__ == "__main__":
    PROGRAM, DISC = map(os.path.abspath, sys.argv[1:3])
    attempt(sys.argv[3], globals()[f"part_{sys.argv[3]}"])
