"""Nodes for the trials of the guide: servers with a kernel, drives and a network of their own, each one a machine of QEMU, and a
browser that presses the page of one of them. Only for a computer that is thrown away.

It needs qemu-system-x86, cloud-image-utils, KVM, a cloud image of Debian 13 and the package. Two cards in each: one reaches the internet
through this computer, and the other one, 10.87.0.N, only the other nodes. Killing QEMU is the power cut, and its cable can be taken out."""
import atexit, http.client, json, os, re, shlex, socket, subprocess, sys, time, urllib.request

failed = []
# The most that is waited for anything, in seconds.
most = float("inf")
began = time.monotonic()


def say(*a):
    print("\n##", *a, f"({time.monotonic() - began:.0f} s)", flush=True)


def check(good, *what):
    print("ok  " if good else "FAIL", *what, flush=True)
    if not good:
        failed.append(" ".join(map(str, what))[:300])
    return good


def show(*a):
    print("    ", *(x if isinstance(x, str) else json.dumps(x)[:1500] for x in a), flush=True)


def sh(*a, **k):
    return subprocess.run(a, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, check=True, **k).stdout


def wait(what, seconds=90, every=1):
    end = time.time() + min(seconds, most)
    while True:
        v = what()
        if v or time.time() > end:
            return v
        time.sleep(every)


class Node:
    """`drives` are {"FAST": 6}: name, which is its serial number, and GiB."""
    all = []

    def __init__(self, name, number, image, work, memory=3072, cores=2, drives=None):
        self.name, self.n, self.memory, self.cores = name, number, memory, cores
        self.dir = os.path.join(work, name)
        self.ip = f"10.87.0.{number}"
        self.ssh_port, self.page = 22000 + number, 18100 + number
        self.missing, self.proc, self.words = set(), None, None
        os.makedirs(self.dir)
        self.key = os.path.join(work, "key")
        if not os.path.exists(self.key):
            sh("ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-f", self.key)
        sh("qemu-img", "create", "-q", "-f", "qcow2", "-b", os.path.realpath(image), "-F", "qcow2", f"{self.dir}/disk.qcow2", "40G")
        self.drives = drives or {}
        for d, gib in self.drives.items():
            sh("truncate", "-s", f"{gib}G", f"{self.dir}/{d}.raw")
        mac = lambda card: f"52:54:00:77:0{card}:{number:02x}"
        self.macs = [mac(0), mac(1)]
        lan = f"network: {{version: 2, ethernets: {{lan: {{match: {{macaddress: '{mac(1)}'}}, set-name: lan, addresses: [{self.ip}/24], optional: true}}}}}}"
        user = {"hostname": name, "users": [{"name": "ana", "sudo": "ALL=(ALL) NOPASSWD:ALL", "shell": "/bin/bash", "ssh_authorized_keys": [open(self.key + ".pub").read().strip()]}],
                "write_files": [{"path": "/etc/netplan/60-lan.yaml", "permissions": "0600", "content": lan + "\n"}], "runcmd": ["netplan apply"], "package_update": False}
        with open(f"{self.dir}/user", "w") as f:
            f.write("#cloud-config\n" + json.dumps(user))
        with open(f"{self.dir}/meta", "w") as f:
            f.write(json.dumps({"instance-id": name, "local-hostname": name}))
        sh("cloud-localds", f"{self.dir}/seed.iso", f"{self.dir}/user", f"{self.dir}/meta")
        Node.all.append(self)

    def on(self, seconds=300):
        a = ["qemu-system-x86_64", "-machine", "q35", "-accel", "kvm", "-cpu", "host", "-smp", str(self.cores), "-m", str(self.memory), "-display", "none",
             "-drive", f"file={self.dir}/disk.qcow2,if=none,id=sys,cache=writeback,discard=unmap", "-device", "virtio-blk-pci,drive=sys,bootindex=1", "-drive", f"file={self.dir}/seed.iso,media=cdrom,readonly=on",
             "-netdev", f"user,id=out,hostfwd=tcp:127.0.0.1:{self.ssh_port}-:22", "-device", f"virtio-net-pci,netdev=out,mac={self.macs[0]}",
             "-netdev", "socket,id=lan,mcast=230.0.0.77:17777,localaddr=127.0.0.1", "-device", f"virtio-net-pci,netdev=lan,mac={self.macs[1]},id=lan0",
             "-qmp", f"unix:{self.dir}/qmp,server=on,wait=off", "-serial", f"file:{self.dir}/serial.log"]
        for i, d in enumerate(self.drives):
            # Each in a port of its own, so that it can be pulled out and put back while the node works.
            a += ["-device", f"pcie-root-port,id=port-{d},chassis={i + 1}"]
            if d not in self.missing:
                a += ["-drive", f"file={self.dir}/{d}.raw,format=raw,if=none,id={d},cache=writeback,discard=unmap", "-device", f"virtio-blk-pci,id=dev-{d},bus=port-{d},drive={d},serial={d}"]
        self.log = open(f"{self.dir}/qemu.log", "ab")
        self.proc = subprocess.Popen(a, stdout=self.log, stderr=self.log, stdin=subprocess.DEVNULL)
        up = wait(lambda: self.run("cloud-init status --wait >/dev/null 2>&1; echo up", quiet=True)[1].strip().endswith("up"), seconds, 3)
        if not up:
            raise RuntimeError(f"{self.name} did not start: " + open(f"{self.dir}/serial.log", errors="replace").read()[-3000:])
        self.tunnel()
        return self

    def tunnel(self):
        if getattr(self, "pipe", None):
            self.pipe.kill()
            self.pipe.wait()
        self.pipe = subprocess.Popen(["ssh", *self.options(), "-N", "-o", "ExitOnForwardFailure=yes", "-L", f"127.0.0.1:{self.page}:127.0.0.1:8080", "ana@127.0.0.1"], stdin=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        wait(lambda: not socket.socket().connect_ex(("127.0.0.1", self.page)), 20)

    def options(self):
        return ["-q", "-i", self.key, "-p", str(self.ssh_port), "-o", "BatchMode=yes", "-o", "ConnectTimeout=5", "-o", "ServerAliveInterval=5", "-o", "StrictHostKeyChecking=no", "-o", "UserKnownHostsFile=/dev/null"]

    def run(self, script, timeout=600, quiet=False, more=()):
        """What a person types there. It gives the code and what was written."""
        try:
            p = subprocess.run(["ssh", *self.options(), *more, "ana@127.0.0.1", "bash -s"], input=script, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, errors="replace", timeout=timeout)
            code, out = p.returncode, p.stdout.strip()
        except subprocess.TimeoutExpired as e:
            code, out = 124, f"nothing after {timeout} s: {(e.stdout or b'')[-500:]}"
        if not quiet:
            for line in script.strip().splitlines():
                print("     $", line, flush=True)
            for line in out.splitlines()[-40:]:
                print("       ", line, flush=True)
        return code, out

    def ok(self, script, **k):
        code, out = self.run(script, **k)
        if code:
            raise RuntimeError(f"{self.name}: {script}: {out[-1500:]}")
        return out

    def install(self, deb):
        subprocess.run(["scp", *[("-P" if x == "-p" else x) for x in self.options()], deb, "ana@127.0.0.1:/tmp/oxhive.deb"], check=True)
        self.ok("sudo apt-get update -q >/dev/null; sudo DEBIAN_FRONTEND=noninteractive apt-get install -qy /tmp/oxhive.deb >/tmp/apt.log 2>&1 || { tail -30 /tmp/apt.log; exit 1; }; systemctl is-active oxhive", timeout=1500)

    def restart(self):
        """As a person: `sudo reboot`."""
        before = self.ok("cat /proc/sys/kernel/random/boot_id", quiet=True)
        self.run("sudo systemctl reboot", timeout=30)
        if not wait(lambda: (lambda r: r[0] == 0 and r[1] != before)(self.run("cat /proc/sys/kernel/random/boot_id", quiet=True, timeout=20)), 300, 3):
            raise RuntimeError(f"{self.name} did not come back: " + open(f"{self.dir}/serial.log", errors="replace").read()[-3000:])
        self.tunnel()

    def power_cut(self):
        self.proc.kill()
        self.proc.wait()

    def shut_down(self):
        self.run("sudo systemctl poweroff", timeout=30, quiet=True)
        try:
            self.proc.wait(180)
        except subprocess.TimeoutExpired:
            self.power_cut()

    def qmp(self, command, **arguments):
        with socket.socket(socket.AF_UNIX) as s:
            s.settimeout(20)
            s.connect(f"{self.dir}/qmp")
            f = s.makefile("rw")
            f.readline()
            for c in ({"execute": "qmp_capabilities"}, {"execute": command, "arguments": arguments}):
                f.write(json.dumps(c) + "\n")
                f.flush()
                while "event" in (r := json.loads(f.readline())):
                    pass
            return r

    def pull(self, d):
        """The drive is pulled out while the node works."""
        show(f"the drive {d} is pulled out", self.qmp("device_del", id=f"dev-{d}"))
        check(wait(lambda: self.run(f"test -e /dev/disk/by-id/virtio-{d}", quiet=True)[0] != 0, 60), "the node does not have it any more")

    def plug(self, d):
        self.plugged = getattr(self, "plugged", 0) + 1
        name = f"{d}-{self.plugged}"
        show(f"the drive {d} is connected", self.qmp("blockdev-add", **{"driver": "raw", "node-name": name, "file": {"driver": "file", "filename": f"{self.dir}/{d}.raw"}}),
             self.qmp("device_add", driver="virtio-blk-pci", id=f"dev-{d}", bus=f"port-{d}", drive=name, serial=d))
        check(wait(lambda: self.run(f"test -e /dev/disk/by-id/virtio-{d}", quiet=True)[0] == 0, 60), "the node sees it")

    def cable(self, on):
        """That of the network between nodes."""
        self.qmp("set_link", name="lan0", up=on)

    def write(self, path, text, sudo=True):
        self.ok(f"{'sudo ' if sudo else ''}tee {shlex.quote(path)} >/dev/null <<'END-OF-FILE'\n{text}\nEND-OF-FILE", quiet=True)

    def edit(self, command, change):
        """Runs a command that opens an editor. `change` is a program that receives the file in "$1"."""
        self.write("/tmp/editor", "#!/bin/bash\nfor f; do :; done\nset -- \"$f\"\n" + change, sudo=False)
        self.ok("chmod 755 /tmp/editor", quiet=True)
        print("      (the editor does: " + change.strip().replace("\n", "; ") + ")", flush=True)
        # The page gives what root types in a node of the image. Here a user with `sudo` comes in.
        command = command.removeprefix("sudo ")
        file = re.fullmatch(r"(?:nano|sudoedit) (\S+)", command)
        inner = f"/tmp/editor {file[1]}" if file else command
        print("     $", command, flush=True)
        # It asks for a terminal, as the one that a person has, and its input has to stay open.
        p = subprocess.Popen(["ssh", *self.options(), "-tt", "ana@127.0.0.1", "sudo env SYSTEMD_EDITOR=/tmp/editor " + inner], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
        code, out = wait(lambda: p.poll() is not None and (p.returncode, p.stdout.read().decode(errors="replace")), 60, 0.3) or (124, "it does not end")
        p.stdin.close()
        print("       ", out.strip(), flush=True)
        if code:
            raise RuntimeError(f"{self.name}: {command}: {out[-800:]}")

    def add_args(self, text):
        """The "args" of the module "vm" of /etc/oxhive/oxhive.toml."""
        self.edit("sudoedit /etc/oxhive/oxhive.toml", f"python3 - \"$1\" <<'PY'\nimport re, sys\np = sys.argv[1]; t = open(p).read()\nt = re.sub(r'(name = \"vm\".*?args = \\[[^\\]]*)\\]', lambda m: m.group(1) + ', ' + {text!r} + ']', t, count=1, flags=re.S)\nopen(p, 'w').write(t)\nPY")

    # ---- Its API ----

    def login(self):
        self.words = self.words or wait(lambda: (re.findall(r"Password: (\S+)", self.run("sudo cat /var/lib/oxhive/logs/vm.log", quiet=True)[1]) or [None])[-1], 60)
        self.cookie = None
        return wait(lambda: self.call("POST", "/login", {"user": "admin", "password": self.words})[0] == 200, 60)

    def call(self, method, path, body=None, timeout=120):
        head = {"x-oxhive": "1", "content-type": "application/json"} | ({"cookie": self.cookie} if getattr(self, "cookie", None) else {})
        c = http.client.HTTPConnection("127.0.0.1", self.page, timeout=timeout)
        try:
            c.request(method, "/api" + path, None if body is None else json.dumps(body), head)
            r = c.getresponse()
            text = r.read()
        except (OSError, http.client.HTTPException) as e:
            return 0, str(e)
        if r.getheader("set-cookie"):
            self.cookie = r.getheader("set-cookie").split(";")[0]
        try:
            return r.status, json.loads(text) if text else None
        except ValueError:
            return r.status, text
        finally:
            c.close()

    def get(self, path):
        s, v = self.call("GET", path)
        if s == 401:
            self.login()
            s, v = self.call("GET", path)
        if s != 200:
            raise RuntimeError(f"{self.name}: GET {path}: {s} {v}")
        return v

    def do(self, method, path, body=None, seconds=1800, good=True):
        """A change and its task. With `good` None, whatever it says is all right."""
        begun = time.time()
        s, v = self.call(method, path, body)
        if s == 202 and isinstance(v, dict) and "task" in v:
            v = wait(lambda: (lambda t: t[1] if t[0] == 200 and t[1]["state"] in ("ok", "error") else None)(self.call("GET", f"/tasks/{v['task']}")), seconds, 0.3) or {"state": "error", "message": f"it did not end in {seconds} s"}
            went = v["state"] == "ok"
        else:
            went = 200 <= s < 300
        text = f"{self.name}: {method} {path}, {time.time() - begun:.1f} s, {json.dumps(v.get('message') if isinstance(v, dict) and 'message' in v else v)[:500]}"
        if good is None:
            show(text)
        else:
            check(went == good, text)
        return v

    def upload(self, path, file):
        size = os.path.getsize(file)
        c = http.client.HTTPConnection("127.0.0.1", self.page, timeout=900)
        with open(file, "rb") as f:
            c.request("PUT", "/api" + path, f, {"x-oxhive": "1", "cookie": self.cookie, "content-length": str(size)})
            r = c.getresponse()
            return check(r.status in (200, 201, 204), self.name, "the image is uploaded", r.status, r.read()[:300])

    def end(self):
        for p in (getattr(self, "pipe", None), self.proc):
            if p and p.poll() is None:
                p.kill()
                p.wait()


atexit.register(lambda: [n.end() for n in Node.all])

# ---- The browser ----

FIND = r"""
const [what, text, near, exact] = arguments;
const seen = (e) => e.getClientRects().length && getComputedStyle(e).visibility !== 'hidden';
const words = (e) => (e.getAttribute('aria-label') || e.textContent).replace(/\s+/g, ' ').trim();
const open = [...document.querySelectorAll('dialog[open]')], menu = [...document.querySelectorAll('[role=menu]')].filter(seen);
let root = menu.at(-1) ?? open.at(-1) ?? document.body;
// A button that asks something before doing it ends in an ellipsis, and that comes and goes with what it does.
const bare = (s) => s.replace(/\s+/g, ' ').trim().replace(/…$/, '');
const same = (e, t) => exact ? bare(words(e)) === bare(t) || bare(e.textContent) === bare(t) : words(e).includes(t);
if (what === 'button') {
  let all = [...root.querySelectorAll('button, a, [role=menuitem], summary')].filter((e) => seen(e) && same(e, text));
  if (near) {
    const holds = (e) => { let n = 0; for (let p = e.parentElement; p && p !== root.parentElement; p = p.parentElement) { n++; if (p.textContent.includes(near)) return n; } return 1e9; };
    all = all.filter((e) => holds(e) < 1e9).sort((a, b) => holds(a) - holds(b));
  }
  return all[0] ?? null;
}
const label = [...root.querySelectorAll('label')].filter(seen).find((l) => { const s = l.querySelector('span'); return s && s.textContent.replace(/\s+/g, ' ').trim() === text; })
  ?? [...root.querySelectorAll('label')].filter(seen).find((l) => l.textContent.includes(text));
return label?.querySelector('input, select, textarea') ?? null;
"""


class Browser:
    """Chrome through chromedriver, with nothing else to install. A page is pressed by what it says, as a person does."""

    def __init__(self, work, size="1400,1000"):
        path = os.path.join(os.environ.get("CHROMEWEBDRIVER", "/usr/local/share/chromedriver-linux64"), "chromedriver")
        self.port, self.work, self.shot = 19515, work, 0
        self.proc = subprocess.Popen([path, f"--port={self.port}"], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        atexit.register(self.proc.kill)
        wait(lambda: not socket.socket().connect_ex(("127.0.0.1", self.port)), 30)
        v = self.ask("POST", "/session", {"capabilities": {"alwaysMatch": {"browserName": "chrome", "goog:chromeOptions": {"args": ["--headless=new", "--no-sandbox", f"--window-size={size}", "--lang=en"]}}}})
        self.base = f"/session/{v['sessionId']}"

    def ask(self, method, path, body=None):
        r = urllib.request.Request(f"http://127.0.0.1:{self.port}{path}", method=method, data=None if body is None else json.dumps(body).encode(), headers={"content-type": "application/json"})
        try:
            with urllib.request.urlopen(r, timeout=90) as a:
                return json.loads(a.read())["value"]
        except urllib.error.HTTPError as e:
            raise RuntimeError(json.loads(e.read())["value"]["message"][:400]) from None

    def js(self, script, *a):
        return self.ask("POST", f"{self.base}/execute/sync", {"script": script, "args": list(a)})

    def find(self, what, text, near=None, exact=True, seconds=20):
        def look():
            try:
                return self.js(FIND, what, text, near, exact)
            except RuntimeError:
                return None
        e = wait(look, seconds, 0.4)
        if not e:
            self.picture("not-found")
            raise RuntimeError(f"the page has no {what} «{text}»{f' near «{near}»' if near else ''}. It says: {self.text()[:1500]}")
        return next(iter(e.values()))

    def press(self, text, near=None, exact=True, seconds=20):
        # What is redrawn between finding and pressing is looked for again.
        for left in range(4, -1, -1):
            try:
                self.ask("POST", f"{self.base}/element/{self.find('button', text, near, exact, seconds)}/click", {})
                break
            except RuntimeError as e:
                if not left or "the page has no" in str(e):
                    raise
                time.sleep(0.5)
        print(f"     [press] {text}{f' ({near})' if near else ''}", flush=True)
        time.sleep(0.4)

    def fill(self, label, value):
        e = self.find("field", label)
        kind = self.js("return [arguments[0].tagName, arguments[0].type]", {"element-6066-11e4-a52e-4f735466cecf": e})
        if kind[0] == "SELECT":
            self.js("const [s, t] = arguments; const o = [...s.options].find((o) => o.textContent.includes(t)); if (!o) throw new Error('no choice ' + t + ' in ' + s.textContent); s.value = o.value; s.dispatchEvent(new Event('input', { bubbles: true })); s.dispatchEvent(new Event('change', { bubbles: true }));", {"element-6066-11e4-a52e-4f735466cecf": e}, value)
        elif kind[1] in ("checkbox", "radio"):
            self.ask("POST", f"{self.base}/element/{e}/click", {})
        else:
            self.ask("POST", f"{self.base}/element/{e}/clear", {})
            self.ask("POST", f"{self.base}/element/{e}/value", {"text": str(value)})
        print(f"     [write] {label}: {'(hidden)' if kind[1] == 'password' or 'Code' in label or 'Type it' in label else value}", flush=True)

    def text(self):
        try:
            return self.js("return (([...document.querySelectorAll('dialog[open]')].at(-1)) ?? document.body).innerText")
        except RuntimeError as e:
            return str(e)

    def sees(self, text, seconds=30, whole=False):
        look = lambda: text in (self.js("return document.body.innerText") if whole else self.text())
        good = wait(look, seconds, 0.5)
        if not good:
            self.picture("not-seen")
            show("the page says:", self.text()[:1500])
        return check(good, "the page says", f"«{text}»")

    def closed(self, seconds=60):
        """The dialog closed, so what it did went well."""
        if not wait(lambda: not self.js("return document.querySelectorAll('dialog[open]').length"), seconds, 0.4):
            self.picture("not-closed")
            return check(False, "the dialog stays open:", self.text()[:800])
        return True

    def blocks(self):
        return self.js("return [...[...document.querySelectorAll('dialog[open]')].at(-1).querySelectorAll('.code pre')].map((p) => p.textContent)")

    def picture(self, name):
        import base64
        self.shot += 1
        os.makedirs(f"{self.work}/pictures", exist_ok=True)
        with open(f"{self.work}/pictures/{self.shot:02}-{name}.png", "wb") as f:
            f.write(base64.b64decode(self.ask("GET", f"{self.base}/screenshot")))

    def open(self, node, path=""):
        """The page of a node, signing in if it asks."""
        at = f"http://127.0.0.1:{node.page}/"
        self.ask("POST", f"{self.base}/url", {"url": "about:blank"})
        self.ask("POST", f"{self.base}/url", {"url": at + (f"#{path}" if path else "")})
        if not node.words:
            node.login()
        wait(lambda: self.js("return !!document.querySelector('.login') || !!document.querySelector('h1')"), 30, 0.4)
        if self.js("return !!document.querySelector('.login')"):
            self.fill("User", "admin")
            self.fill("Password", node.words)
            self.press("Log in")
            wait(lambda: not self.js("return !!document.querySelector('.login')"), 30, 0.4)
            if path:
                self.js("location.hash = arguments[0]", path)
        time.sleep(1.5)


def run_parts(parts, work):
    """Each part on its own: what breaks one does not hide the others."""
    import traceback
    with open("/proc/cpuinfo") as f:
        print(next((l.strip() for l in f if l.startswith("model name")), "the processor is not known"), flush=True)
    for name, part in parts:
        say(name)
        try:
            part()
        except Exception as e:
            traceback.print_exc(file=sys.stdout)
            check(False, name, "broke:", str(e)[:600])
    print(f"\n{len(failed)} failed", *failed, sep="\n  ", flush=True)
    sys.exit(bool(failed))
