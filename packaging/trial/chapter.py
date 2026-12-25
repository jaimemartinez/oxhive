"""What a reader of the guide has: a chapter with its blocks of commands, a clean server, and a terminal in it.

    from chapter import Chapter, Server, Terminal, check, finish

    with Server("node", "debian-13", "192.0.2.10", work="/mnt/trial") as node:      # clean, with systemd and its own kernel and disk
        t = node.terminal()                                                         # by SSH, as the user of a person, with sudo
        for block in Chapter("docs/guide/01-install.md").blocks("sh"):
            t.block(block)                                                          # typed line by line; fails if one of them fails

A block that cannot be typed as it is carries its reason in the chapter, in the line before it, and is not run: `<!-- trial: WHY -->`.
Questions of the programs are answered as a person would who accepts what is proposed (`Terminal.answers`); any other one ends the
trial. `node.cut()` is pulling the plug, and `node.start()` afterwards is giving the power back.

Only for a computer that is thrown away, with KVM and root: it makes a network and downloads the images of Debian and Ubuntu,
whose sums it checks. Nothing here says a password."""
import codecs, hashlib, os, pty, re, secrets, select, shutil, signal, subprocess, sys, time, urllib.request
from pathlib import Path

IMAGES = {
    "debian-13": ("https://cloud.debian.org/images/cloud/trixie/latest/", "debian-13-generic-amd64.qcow2", "SHA512SUMS", hashlib.sha512),
    "ubuntu-24.04": ("https://cloud-images.ubuntu.com/releases/noble/release/", "ubuntu-24.04-server-cloudimg-amd64.img", "SHA256SUMS", hashlib.sha256),
}
BRIDGE, HOST = "trial0", "192.0.2.1"
PROMPT = re.compile(r"@@(\d+)@@ $")
COLOURS = re.compile(r"\x1b(?:\[[0-?]*[ -/]*[@-~]|\][^\x07\x1b]*(?:\x07|\x1b\\)|[()][A-Z0-9]|[=>78cDEHMNOZ])")
BEGAN, failed = time.time(), []


def say(*a):
    print(f"[{time.time() - BEGAN:7.1f}]", *a, flush=True)


def check(what, good, detail=""):
    say("ok    " if good else "FAILED", what, "" if good else detail)
    if not good:
        failed.append(what)
    return good


def finish():
    say(f"{len(failed)} failed: {'; '.join(failed)}" if failed else "everything good")
    sys.exit(bool(failed))


def run(*cmd, **more):
    r = subprocess.run([str(c) for c in cmd], text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, **more)
    if r.returncode:
        raise SystemExit(f"{' '.join(str(c) for c in cmd)[:200]} ended with {r.returncode}:\n{r.stdout[-3000:]}")
    return r.stdout


class Block:
    def __init__(self, heading, language, text, line, why_not):
        self.heading, self.language, self.text, self.line, self.why_not = heading, language, text, line, why_not

    def commands(self):
        """One by one, as they are typed: a line that goes on, a text until its mark or an open quote are one."""
        out, now = [], ""
        for line in self.text.split("\n"):
            now += line + "\n"
            r = subprocess.run(["bash", "-n"], input=now, text=True, capture_output=True)
            if line.endswith("\\") or r.returncode or "here-document" in r.stderr:
                continue
            if now.strip() and not all(x.lstrip().startswith("#") or not x.strip() for x in now.split("\n")):
                out.append(now.rstrip("\n"))
            now = ""
        if now.strip():
            raise SystemExit(f"line {self.line}: a command does not end:\n{now}")
        return out


class Chapter:
    def __init__(self, path):
        self.path, self.text = Path(path), Path(path).read_text(encoding="utf-8").replace("\r\n", "\n")

    def blocks(self, language=None, heading=None):
        found, title, why, at, lines = [], "", None, None, self.text.split("\n")
        for n, line in enumerate(lines, 1):
            m = re.match(r"^\s{0,3}```(\w*)\s*$", line)
            if at:
                if m and not m[1]:
                    found.append(Block(title, at[1], "\n".join(lines[at[0]:n - 1]), at[0], why))
                    at = why = None
                continue
            if m:
                at = (n, m[1])
            elif re.match(r"^#{1,6} ", line):
                title, why = line.lstrip("#").strip(), None
            elif re.match(r"^\s*<!-- trial: ", line):
                why = line.strip()[len("<!-- trial: "):].removesuffix("-->").strip()
            elif line.strip():
                why = None
        return [b for b in found if (language is None or b.language == language) and (heading is None or b.heading == heading)]


class Terminal:
    """A real terminal: programs ask in it, draw in it and hide the passwords that are written."""

    def __init__(self, command, password, columns=160, log=True):
        self.password, self.raw, self.before, self.log = password, "", "", log
        self.secrets = []
        # (what it asks, what is written, whether it may be said)
        self.answers = [
            (r"\[sudo\] password for \S+: $", lambda: password + "\n"),
            (r"(?i)do you want to continue\? \[Y/n\] $", lambda: "\n"),
            (r"1\) Proceed with [^\n]*\n(?:[^\n]*\n)*?>\s*$", lambda: "\n"),
            (r"\(yes/no(?:/\[fingerprint\])?\)\? $", lambda: "yes\n"),
            (r"(?:\(END\)|\n:)$", lambda: "q"),
        ]
        self.pid, self.fd = pty.fork()
        if not self.pid:
            os.environ["TERM"] = "xterm"
            os.execvp(command[0], command)
        import fcntl, struct, termios
        fcntl.ioctl(self.fd, termios.TIOCSWINSZ, struct.pack("HHHH", 50, columns, 0, 0))
        self.decode = codecs.getincrementaldecoder("utf-8")("replace").decode
        self.wait(r"[$#] $", 60)
        self.line("bind 'set enable-bracketed-paste off'; PROMPT_COMMAND=; PS2=; PS1='@@$?@@ '", 20)

    def write(self, text):
        os.write(self.fd, text.encode())

    def public(self, text):
        """Without the passwords: what a trial prints is seen by everybody."""
        for secret in [self.password, *self.secrets]:
            text = text.replace(secret, "…") if secret else text
        return re.sub(r"(User: \S+  Password: )\S+", r"\1…", text)

    def key(self, name):
        self.write({"Enter": "\r", "Down": "\x1b[B", "Up": "\x1b[A", "Home": "\x1b[H", "End": "\x1b[F"}.get(name) or chr(ord(name[-1].upper()) - 64))

    def text(self):
        return re.sub(r"[^\n]*\r(?!\n)", "", COLOURS.sub("", self.raw).replace("\r\n", "\n"))

    def wait(self, pattern, seconds, answering=False):
        """Until that is at the end of what was written, or anywhere with a pattern that does not end in $."""
        end = time.time() + seconds
        while True:
            text = self.text()
            m = re.search(pattern, text[-4000:])
            if m:
                return m
            if answering:
                for what, reply in self.answers:
                    if re.search(what, text[-1500:]):
                        # A question is answered once: what comes later is looked at apart.
                        self.before += text + "\n"
                        self.raw = ""
                        self.write(reply())
                        break
            left = end - time.time()
            if left <= 0:
                raise SystemExit(f"after {seconds} s it still waits for {pattern}. The last that it wrote:\n{self.public(text[-1500:])}")
            if select.select([self.fd], [], [], min(left, 1))[0]:
                try:
                    self.raw += self.decode(os.read(self.fd, 65536))
                except OSError:
                    raise SystemExit(f"the terminal closed. The last that it wrote:\n{self.public(self.text()[-1500:])}") from None

    def line(self, command, seconds=120, good=True):
        """Types a command and gives what it wrote. With `good`, it has to end well."""
        self.raw = self.before = ""
        self.write(command.replace("\n", "\r") + "\r")
        code = int(self.wait(PROMPT, seconds, answering=True)[1])
        # The echo of what was typed is not what the command wrote.
        text = PROMPT.sub("", self.before + self.text())
        for typed in command.split("\n"):
            head, found, tail = text.partition(typed[:100])
            if found and len(head) < 4:
                text = tail.partition("\n")[2] if len(typed) > 100 else tail
        text = text.strip("\n")
        if self.log:
            lines = self.public(text).split("\n")
            say("$ " + self.public(command).replace("\n", "\n    "))
            print("\n".join("    " + x for x in (lines if len(lines) < 60 else lines[:15] + ["…"] + lines[-40:])), flush=True)
        self.code = code
        if good and code:
            raise SystemExit(f"it ended with {code}: {self.public(command)}\n{self.public(text[-1500:])}")
        return text

    def block(self, block, seconds=300):
        if block.why_not:
            say(f"not run, line {block.line}: {block.why_not}")
            return []
        return [self.line(c, seconds) for c in block.commands()]


class Server:
    """A clean server in this computer: its own kernel, memory, disk and address, as the maker of the system gives it."""

    def __init__(self, name, system, address, work, cpus=4, memory=8192, disk=60, user="ana", inside=()):
        self.name, self.system, self.address, self.user = name, system, address, user
        self.cpus, self.memory, self.password, self.p = cpus, memory, secrets.token_hex(12), None
        self.work = Path(work) / name
        shutil.rmtree(self.work, ignore_errors=True)
        self.work.mkdir(parents=True)
        self.key = self.work / "key"
        run("ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-C", "trial", "-f", self.key)
        base = image(system, Path(work))
        run("qemu-img", "create", "-q", "-f", "qcow2", "-b", base, "-F", "qcow2", self.work / "disk.qcow2", f"{disk}G")
        self.mac = "52:54:00:%02x:%02x:%02x" % tuple(hashlib.sha256(address.encode()).digest()[:3])
        hashed = run("openssl", "passwd", "-6", "-stdin", input=self.password).strip()
        (self.work / "meta-data").write_text(f"instance-id: {name}\nlocal-hostname: {name}\n")
        # The user of a person: a password, sudo that asks for it, and a key so that the trial comes in.
        (self.work / "user-data").write_text(f"#cloud-config\nusers:\n  - name: {user}\n    groups: [sudo]\n    shell: /bin/bash\n    lock_passwd: false\n    passwd: '{hashed}'\n    ssh_authorized_keys: ['{self.key.with_suffix('.pub').read_text().strip()}']\n" + "".join(inside))
        (self.work / "network-config").write_text(f"version: 2\nethernets:\n  net:\n    match: {{macaddress: '{self.mac}'}}\n    addresses: [{address}/24]\n    routes: [{{to: 0.0.0.0/0, via: {HOST}}}]\n    nameservers: {{addresses: [{resolver()}]}}\n")
        run("genisoimage", "-quiet", "-output", self.work / "seed.iso", "-volid", "cidata", "-joliet", "-rock", *(self.work / f for f in ("meta-data", "user-data", "network-config")))
        network()
        self.tap = f"t{hashlib.sha256(name.encode()).hexdigest()[:8]}"
        run("ip", "tuntap", "add", self.tap, "mode", "tap")
        run("ip", "link", "set", self.tap, "master", BRIDGE, "up")

    def __enter__(self):
        self.start()
        return self

    def __exit__(self, *_):
        self.cut()
        subprocess.run(["ip", "link", "del", self.tap], check=False)

    def start(self):
        self.p = subprocess.Popen(["qemu-system-x86_64", "-machine", "q35", "-accel", "kvm", "-cpu", "host", "-smp", str(self.cpus), "-m", str(self.memory), "-display", "none", "-device", "virtio-rng-pci",
                                   "-drive", f"file={self.work}/disk.qcow2,if=virtio,discard=unmap", "-drive", f"file={self.work}/seed.iso,media=cdrom,readonly=on",
                                   "-netdev", f"tap,id=n,ifname={self.tap},script=no,downscript=no", "-device", f"virtio-net-pci,netdev=n,mac={self.mac}", "-serial", f"file:{self.work}/console.log"], stdin=subprocess.DEVNULL)
        end = time.time() + 300
        while subprocess.run(self.ssh("true"), capture_output=True).returncode:
            if time.time() > end or self.p.poll() is not None:
                raise SystemExit(f"{self.name} does not answer:\n{(self.work / 'console.log').read_text(errors='replace')[-3000:]}")
            time.sleep(2)
        subprocess.run(self.ssh("cloud-init status --wait"), capture_output=True, timeout=300)
        say(f"{self.name} is on:", subprocess.run(self.ssh(". /etc/os-release; echo $PRETTY_NAME, $(uname -r)"), capture_output=True, text=True).stdout.strip())

    def cut(self):
        """The plug: what its system had not written is lost."""
        if self.p and self.p.poll() is None:
            self.p.send_signal(signal.SIGKILL)
            self.p.wait()

    def ssh(self, *command, tty=False):
        return ["ssh", "-q", "-i", str(self.key), "-o", "StrictHostKeyChecking=no", "-o", "UserKnownHostsFile=/dev/null", "-o", "ConnectTimeout=5", "-o", "ServerAliveInterval=15", *(["-tt"] if tty else []), f"{self.user}@{self.address}", *command]

    def terminal(self, **more):
        return Terminal(self.ssh(tty=True), self.password, **more)

    def send(self, file, to):
        run("scp", "-q", "-r", *self.ssh()[2:-1], file, f"{self.user}@{self.address}:{to}")


def resolver():
    """The server of names that this computer uses: the runners have one of their own."""
    for file in ("/run/systemd/resolve/resolv.conf", "/etc/resolv.conf"):
        if os.path.exists(file):
            for m in re.findall(r"^nameserver (\d+\.\d+\.\d+\.\d+)$", Path(file).read_text(), re.M):
                if not m.startswith("127."):
                    return m
    raise SystemExit("this computer has no server of names")


def network():
    if os.path.exists(f"/sys/class/net/{BRIDGE}"):
        return
    run("ip", "link", "add", BRIDGE, "type", "bridge")
    run("ip", "addr", "add", f"{HOST}/24", "dev", BRIDGE)
    run("ip", "link", "set", BRIDGE, "up")
    run("sysctl", "-q", "-w", "net.ipv4.ip_forward=1")
    run("iptables", "-t", "nat", "-A", "POSTROUTING", "-s", "192.0.2.0/24", "!", "-o", BRIDGE, "-j", "MASQUERADE")
    # Docker leaves the way through this computer closed.
    for way in ("-i", "-o"):
        run("iptables", "-I", "FORWARD", way, BRIDGE, "-j", "ACCEPT")


def image(system, work):
    place, name, sums, kind = IMAGES[system]
    to = work / name
    if not to.exists():
        part = to.with_suffix(".part")
        say("downloading", place + name)
        made = kind()
        with urllib.request.urlopen(place + name, timeout=60) as r, open(part, "wb") as f:
            while piece := r.read(1 << 20):
                f.write(piece)
                made.update(piece)
        wanted = urllib.request.urlopen(place + sums, timeout=60).read().decode()
        if not re.search(rf"^{made.hexdigest()} [ *]{re.escape(name)}$", wanted, re.M):
            raise SystemExit(f"{name} is not what its maker says")
        part.rename(to)
    return to
