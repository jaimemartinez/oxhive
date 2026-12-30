#!/usr/bin/env python3
"""Several separate servers inside one computer that is thrown away: each one is a virtual machine with its own
kernel, its own drives and its own network cards, and the package installed in it as a person does.

    sudo packaging/trial/servers.py --throwaway --image debian-13-generic-amd64.qcow2 [--deb FILE] [--work DIR]

That tries this file: three servers, and with a package a cluster of them with a network drive. Other trials import it:

    from servers import Servers, Disk
    with Servers(["a", "b", "c"], image=IMAGE, disks={"a": [Disk("8G")]}) as s:
        a, b, c = s
        s.install(DEB)
        s.cluster(a, b, c)
        s.pair(a, b, c)
        s.nfs(a, on=[a, b, c], name="nas")
        print(b.sh("uname -r"))
        a.cut_power()
        a.start()

A trial of several parts is a `Trial`, which has their options, what one part needs of another, and how it ends. With `--rehearse` it goes
through all its steps in some minutes, to see that the trial itself is right before the long one: see `pace`, `rest` and `lasting`.

What it needs in the computer: root, KVM, qemu-system-x86, qemu-utils, genisoimage, nftables, iproute2 and an SSH client.

- `ox0` of each server is its network, 10.213.78.0/24, where the servers see each other and where the computer is
  10.213.78.1 on the bridge `oxsrv`. This is the one that is cut and slowed. `ctl0` is only for the trial:
  commands, the page and the way out to the Internet, which it has. It goes on when the other one is cut, and
  no server reaches another through it.
- Cutting the power is killing its QEMU. What the server had not flushed is then still in the memory of the computer, so
  nothing is lost: for data that is not a power cut, except in the drives with `forgets`. See `Disk`.
- With nested KVM the machines inside have KVM: `kvm` of each server tells. Without it, QEMU emulates them.
- Nothing puts the clock of a server right while it runs. After a cut it starts with the one of the computer, plus
  the seconds in its `ahead`.
"""
import argparse, base64, http.client, json, os, re, shlex, shutil, signal, socket, subprocess, sys, threading, time, traceback, zlib

from installed import slow as here

HERE = os.path.dirname(os.path.abspath(__file__))
NET, CTL = "10.213.78", "10.213.79"
BRIDGE, CONTROL = "oxsrv", "oxctl"
PAIR_PORT, CLUSTER_PORT = 8445, 8700
SHARES = "/srv/oxhive"
SSH = ["-o", "StrictHostKeyChecking=no", "-o", "UserKnownHostsFile=/dev/null", "-o", "LogLevel=ERROR", "-o", "BatchMode=yes",
       "-o", "ConnectTimeout=5", "-o", "ServerAliveInterval=3", "-o", "ServerAliveCountMax=4"]
MODULES = {
    "cluster": ("oxhive-cluster", ["--data", "/var/lib/oxhive/cluster", "serve"], 8701),
    "ha": ("oxhive-ha", ["serve", "--cluster-dir", "/var/lib/oxhive/cluster"], 8095),
    "balance": ("oxhive-balance", ["serve", "--cluster-dir", "/var/lib/oxhive/cluster"], 8098),
}
BEGAN = time.time()
# The same steps, with as little waiting as they can do with. What it measures is not worth anything.
REHEARSE = "--rehearse" in sys.argv
# What a wait may last then. A system inside of a machine may need some minutes to start.
CEILING = 240


def pace(whole, short):
    """The second one when it is a rehearsal: turns, sizes, machines."""
    return short if REHEARSE else whole


# How many seconds a system took to start with QEMU alone, the last time that `fit` looked. In what GitHub lends, from 33 in an Intel to 117 in
# an AMD, and there every start takes longer than the one before.
takes = None
QUICK = 45


def patience(limit):
    """What a wait for a system may last in this computer, if in a quick one it is `limit`. The same for what should not start: before
    this, that it did not proves nothing."""
    if takes:
        return limit * max(1, takes / QUICK)
    if here > 1:
        return limit * here
    slow = "AMD" in open("/proc/cpuinfo").read(1000)
    return limit * 2.5 if slow else limit


def rest(seconds, short=2):
    time.sleep(pace(seconds, min(short, seconds)))


def say(*a):
    print(f"[{time.time() - BEGAN:7.1f}]", *a, flush=True)


class Failed(Exception):
    pass


def host(*a, ok=True, **k):
    """In the computer."""
    r = subprocess.run(a, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, **k)
    if ok and r.returncode:
        raise Failed(f"{shlex.join(a)}: {r.stdout.strip()}")
    return r.stdout.strip()


def until(what, f, limit=120, every=0.5):
    """What `f` gives once it is something. What it raises meanwhile is told only at the end."""
    limit = pace(limit, min(limit, CEILING))
    end, last = time.time() + limit, None
    while time.time() < end:
        try:
            if v := f():
                return v
        except (OSError, http.client.HTTPException, Failed, KeyError, TypeError, ValueError, subprocess.TimeoutExpired) as e:
            last = e
        time.sleep(every)
    raise Failed(f"never, in {limit} s: {what} ({last})")


def together(f, those):
    """At the same time in all. The first failure is raised, once all have ended."""
    out, bad = {}, []

    def one(x):
        try:
            out[x] = f(x)
        except BaseException as e:
            bad.append(e)
    threads = [threading.Thread(target=one, args=(x,)) for x in those]
    for t in threads:
        t.start()
    for t in threads:
        t.join()
    if bad:
        raise bad[0]
    return [out[x] for x in those]


class Disk:
    """One more drive of a server. Inside it is /dev/disk/by-id/virtio-NAME.

    size     if it is made here, empty: "8G"
    path     instead, a file or a device that is there already, in the format raw, or an address (nbd:...)
    options  more options of its `-drive`: "cache=none,aio=native"
    forgets  what a power cut does to it: of the blocks that were written and not flushed, the share that stays,
             from 0 to 1, chosen by chance. It goes through `forgetful.py`, which is beside this file.
             True is half of them. Without it, a cut loses nothing.
    lies     it says that it flushed, and it did not
    witness  with `forgets`, something apart from the rest looks after each cut whether what was flushed is there. If it is not,
             the drive of the trial is wrong and not what is tried, and it fails with those words. It takes some seconds
    """

    def __init__(self, size=None, options=None, path=None, name=None, forgets=None, lies=False, witness=True):
        assert (size is None) != (path is None), "a drive has a size or a path"
        assert forgets is None or options is None, "with `forgets` it has the options that this needs"
        self.size, self.options, self.path, self.name, self.forgets = size, options, path, name, 0.5 if forgets is True or lies and forgets is None else forgets
        self.lies, self.witness = lies, witness
        self.kind, self.p, self.told, self.unread = "raw", None, 0, False

    def open(self, folder):
        """What QEMU opens."""
        if self.forgets is None:
            return self.path
        self.log, self.hold, sock = f"{folder}/{self.name}.log", f"{folder}/{self.name}.hold", f"{folder}/{self.name}.sock"
        if self.p is None:
            self.p = subprocess.Popen([sys.executable, f"{HERE}/forgetful.py", "--file", self.path, "--socket", sock, "--hold", f"{folder}/{self.name}.hold", "--keeps", str(self.forgets), "--seed", str(zlib.crc32((folder + self.name).encode())), *(["--lies"] if self.lies else []), *(["--witness"] if self.witness else [])],
                                      stdout=open(self.log, "wb"), stderr=subprocess.STDOUT, stdin=subprocess.DEVNULL, start_new_session=True)
            until(f"{self.name} is ready to forget", lambda: "ready" in self.says() or self.p.poll() is not None, 30, 0.05)
        if self.p.poll() is not None:
            raise Failed(f"forgetful.py: {self.says()}")
        return f"nbd:unix:{sock}"

    def says(self):
        return open(self.log, errors="replace").read()

    def stop_in_the_middle(self, blocks, limit=5):
        """Waits until it is asked to keep at least that many blocks, and it does not answer any more: the power has to go now. If that
        does not come in `limit` seconds it goes on as before. Whether it came."""
        before = self.says().count("held with")
        with open(self.hold + "-", "w") as f:
            f.write(str(blocks))
        os.rename(self.hold + "-", self.hold)
        try:
            until(f"{self.name} is asked to keep something", lambda: self.says().count("held with") > before or self.p.poll() is not None, limit, 0.005)
        except Exception:
            pass
        os.remove(self.hold)
        return self.says().count("held with") > before

    def lost(self, limit=180):
        """After a cut, what it says that was lost. With 0 of 0, that cut proves nothing about the drive."""
        said = lambda what: re.findall(rf"^{what}:.*$", self.says(), re.M)
        lines = until(f"{self.name} forgets", lambda: (l := said("power cut"))[self.told:] and l, limit, 0.05)
        self.told, self.unread = len(lines), False
        if not self.witness:
            return lines[-1]
        seen = until(f"the witness of {self.name} has looked", lambda: (l := said("witness"))[self.told - 1:] and l, limit, 0.1)[-1]
        if not self.lies and not seen.startswith("witness: 0 blocks lost"):
            raise Failed(f"the drive of the trial lost what it had said to keep, so this proves nothing: {seen}")
        return f"{lines[-1]}; {seen}"

    def close(self):
        if self.p and self.p.poll() is None:
            self.p.kill()
            self.p.wait()


class Qmp:
    def __init__(self, path):
        self.s = socket.socket(socket.AF_UNIX)
        self.s.settimeout(20)
        self.s.connect(path)
        self.f = self.s.makefile("rw")
        self.f.readline()
        self("qmp_capabilities")

    def __call__(self, command, **arguments):
        self.f.write(json.dumps({"execute": command, "arguments": arguments}) + "\n")
        self.f.flush()
        while line := self.f.readline():
            v = json.loads(line)
            if "error" in v:
                raise Failed(f"{command}: {v['error']['desc']}")
            if "return" in v:
                return v["return"]
        raise Failed(f"{command}: QEMU closed")

    def close(self):
        self.f.close()
        self.s.close()


# Who sends to whom a signal that ends a program, and when each QEMU and each guard ends. The kernel says it, and it is kept through a restart of
# the server. A code of -2 is a timer of the program itself, as that of a guard; 128 is the kernel, and 0 is another program, the one of the line.
SIGNALS = r"""cat > /usr/local/sbin/trial-signals <<'END'
#!/bin/sh
cd /sys/kernel/tracing 2>/dev/null || exit 0
[ -d events ] || mount -t tracefs nodev . && cd /sys/kernel/tracing
echo 'sig == 3 || sig == 4 || sig == 6 || sig == 7 || sig == 9 || sig == 11 || sig == 15' > events/signal/signal_generate/filter
echo 'comm ~ "qemu*" || comm ~ "oxhive*"' > events/sched/sched_process_exit/filter
echo 1 > events/signal/signal_generate/enable; echo 1 > events/sched/sched_process_exit/enable
echo "== it is $(date -u +%H:%M:%S.%N) and the clock of what follows is at $(cut -d' ' -f1 /proc/uptime)" >> /var/log/trial-signals
exec cat trace_pipe >> /var/log/trial-signals
END
chmod 755 /usr/local/sbin/trial-signals
printf '[Service]\nExecStart=/usr/local/sbin/trial-signals\n[Install]\nWantedBy=multi-user.target\n' > /etc/systemd/system/trial-signals.service
systemctl daemon-reload; systemctl enable -q --now trial-signals"""


class Server:
    def __init__(self, all, number, name, image, disks, cards, cpus, memory, qemu, machine):
        self.all, self.number, self.name, self.image, self.disks = all, number, name, image, disks
        self.cpus, self.memory, self.qemu, self.machine = cpus, memory, qemu, machine
        self.ip = self.address = f"{NET}.{number + 10}"
        self.control = f"{CTL}.{number + 10}"
        self.tap, self.ctl = f"oxs{number}", f"oxc{number}"
        # Of the network, the first one is `ox0`.
        self.taps = [self.tap, *(f"oxs{number}x{i + 1}" for i in range(len(cards)))]
        self.dir = f"{all.work}/{name}"
        self.p, self.pid, self.password, self.ahead, self.was_cut = None, None, None, 0, False
        self.tunnel, self.port, self.cookie = None, None, None
        self.lock = threading.Lock()
        os.makedirs(self.dir)
        for i, d in enumerate(disks):
            d.name = d.name or f"d{i + 1}"
            if d.size:
                d.path = f"{self.dir}/{d.name}.raw"
                host("truncate", "-s", d.size, d.path)
        self._root(image)
        self._seed()

    def _root(self, image):
        kind = json.loads(host("qemu-img", "info", "--output=json", image))["format"]
        of = self.all
        if of.root_forgets is None:
            self.root = Disk(path=f"{self.dir}/root.qcow2", name="root", options=of.root_options)
            self.root.kind = "qcow2"
            host("qemu-img", "create", "-q", "-f", "qcow2", "-b", os.path.abspath(image), "-F", kind, self.root.path, of.root_size)
        else:
            self.root = Disk(path=f"{self.dir}/root.raw", name="root", forgets=of.root_forgets)
            host("qemu-img", "convert", "-f", kind, "-O", "raw", image, self.root.path)
            host("truncate", "-s", of.root_size, self.root.path)

    def __repr__(self):
        return self.name

    def mac(self, card=0):
        """0 is `ox0`, 1 `ox1`... and "ctl" the one of the trial."""
        return f"52:54:00:78:{0xff if card == 'ctl' else card:02x}:{self.number + 10:02x}"

    def _seed(self):
        d = f"{self.dir}/seed"
        os.makedirs(d)
        write = lambda f, v: open(f"{d}/{f}", "w").write(v if isinstance(v, str) else json.dumps(v))
        hosts = "".join(f"{NET}.{i + 10} {n}\n" for i, n in enumerate(self.all.names))
        # JSON is YAML too.
        write("meta-data", {"instance-id": f"trial-{self.name}", "local-hostname": self.name})
        cards = {f"ox{i}": {"match": {"macaddress": self.mac(i)}, "set-name": f"ox{i}", "optional": True} for i in range(len(self.taps))}
        cards["ox0"]["addresses"] = [f"{self.ip}/24"]
        cards["ctl0"] = {"match": {"macaddress": self.mac("ctl")}, "set-name": "ctl0", "addresses": [f"{self.control}/24"],
                         "routes": [{"to": "0.0.0.0/0", "via": f"{CTL}.1"}], "nameservers": {"addresses": self.all.dns}}
        write("network-config", {"version": 2, "ethernets": cards})
        write("user-data", "#cloud-config\n" + json.dumps({
            "disable_root": False, "ssh_pwauth": False, "manage_etc_hosts": False,
            "users": [{"name": "root", "lock_passwd": True, "ssh_authorized_keys": [self.all.key]}],
            "write_files": [{"path": "/etc/hosts", "append": True, "content": hosts}],
            "runcmd": [["systemctl", "disable", "--now", "systemd-timesyncd"], ["systemctl", "mask", "--now", "apt-daily.timer", "apt-daily-upgrade.timer", "unattended-upgrades.service"]]}))
        host("genisoimage", "-quiet", "-output", f"{self.dir}/seed.iso", "-volid", "cidata", "-joliet", "-rock", *(f"{d}/{f}" for f in sorted(os.listdir(d))))

    # ---- Its power ----

    @property
    def on(self):
        return self.p is not None and self.p.poll() is None

    def begin(self):
        """Switches it on, without waiting for it."""
        assert not self.on, f"{self.name} is on"
        for d in [self.root, *self.disks]:
            # Unless the trial has asked it already: it says it once.
            if self.was_cut and d.forgets is not None and d.unread:
                say(f"{self.name}, drive {d.name}:", d.lost())
        self.was_cut = False
        drives = []
        for i, d in enumerate([self.root, *self.disks]):
            more = f",{d.options}" if d.options else ""
            drives += ["-drive", f"file={d.open(self.dir)},format={d.kind},if=none,id={d.name}{more}", "-device", f"virtio-blk-pci,drive={d.name},serial={d.name}" + (",bootindex=1" if i == 0 else "")]
        cards = []
        for i, (tap, mac) in enumerate([*((t, self.mac(n)) for n, t in enumerate(self.taps)), (self.ctl, self.mac("ctl"))]):
            cards += ["-netdev", f"tap,id=n{i},ifname={tap},script=no,downscript=no", "-device", f"virtio-net-pci,netdev=n{i},id=card{i},mac={mac}"]
        clock = "utc" if not self.ahead else time.strftime("%Y-%m-%dT%H:%M:%S", time.gmtime(time.time() + self.ahead))
        # The same each time: what a trial added has to be there after a cut too.
        self.command = ["qemu-system-x86_64", "-name", f"trial-{self.name}", "-machine", self.machine, "-accel", "kvm", "-cpu", "host", "-smp", str(self.cpus), "-m", str(self.memory),
                        "-display", "none", "-nodefaults", "-vga", "std", "-rtc", f"base={clock}", *drives, "-drive", f"file={self.dir}/seed.iso,format=raw,media=cdrom,readonly=on", *cards,
                        "-device", "virtio-rng-pci", "-qmp", f"unix:{self.dir}/qmp,server=on,wait=off", "-chardev", f"file,id=s,path={self.dir}/serial.log,append=on", "-serial", "chardev:s", *self.qemu]
        log = open(f"{self.dir}/qemu.log", "ab")
        self.p = subprocess.Popen(self.command, stdout=log, stderr=log, stdin=subprocess.DEVNULL, start_new_session=True)
        self.pid = self.p.pid

    def start(self, limit=240):
        """Switches it on with the drives, cards and options that it had, and waits until it takes commands. Its page may
        take some seconds more: `until("the page", lambda: a.api("GET", "/modules")[0] == 200)`."""
        self.begin()
        return self.wait(limit)

    def wait(self, limit=240):
        def ready():
            if not self.on:
                raise SystemExit(f"{self.name} ended by itself: {open(self.dir + '/qemu.log').read()[-2000:]}")
            return self.run("true", 10)[0] == 0
        began = time.time()
        until(f"{self.name} takes commands", ready, limit)
        return time.time() - began

    def cut_power(self):
        """As pulling the plug. In the drives with `forgets`, part of what was not flushed is lost."""
        self.all.cut_power(self)

    def _untie(self):
        if self.tunnel:
            self.tunnel.kill()
            self.tunnel.wait()
            self.tunnel = None

    def shut_down(self, limit=180):
        """In order, from inside."""
        self.run("systemctl --no-block poweroff", 20)
        self.p.wait(limit)
        self._untie()

    def restart(self, limit=300):
        """In order, from inside, and waits for the new boot."""
        before = self.sh("cat /proc/sys/kernel/random/boot_id")
        self.run("systemctl --no-block reboot", 20)
        self._untie()
        until(f"{self.name} restarts", lambda: (r := self.run("cat /proc/sys/kernel/random/boot_id", 10))[0] == 0 and r[1].strip() != before, limit)

    def qmp(self, command, **arguments):
        q = Qmp(f"{self.dir}/qmp")
        try:
            return q(command, **arguments)
        finally:
            q.close()

    def freeze(self):
        """Its processors stop, and with them its clock: as when a hypervisor pauses it."""
        self.qmp("stop")

    def thaw(self):
        self.qmp("cont")

    def suspend(self):
        """To memory, asked from inside, as a computer that sleeps. Its clock goes on."""
        self.run("systemd-run --on-active=1 systemctl suspend", 10)
        until(f"{self.name} sleeps", lambda: self.qmp("query-status")["status"] == "suspended", 60)

    def wake(self):
        self.qmp("system_wakeup")

    # ---- Its network ----

    def cut_wire(self):
        """Nothing goes in or out of `ox0`, and the server is not told: as when a switch fails."""
        self.all.cut.add(self.name)
        self.all.wires()

    def mend_wire(self):
        self.all.cut.discard(self.name)
        self.all.wires()

    def pull_cable(self, card=0):
        """The card itself says that it has no cable."""
        self.qmp("set_link", name=f"card{card}", up=False)

    def put_cable(self, card=0):
        self.qmp("set_link", name=f"card{card}", up=True)

    def move_cable(self, card, bridge):
        """To another switch: one of `cards`, or `oxsrv`. The card notices nothing."""
        host("ip", "link", "set", self.taps[card], "master", bridge)

    def slow_wire(self, mbit=None, delay_ms=0, loss=0):
        """`ox0`, in both directions. The queue holds some 50 ms, as that of a switch. Without a limit, it is as at first."""
        ifb = f"oxi{self.number}"
        host("tc", "qdisc", "del", "dev", self.tap, "root", ok=False)
        host("tc", "qdisc", "del", "dev", self.tap, "ingress", ok=False)
        host("ip", "link", "del", ifb, ok=False)
        if not mbit and not delay_ms and not loss:
            return
        host("ip", "link", "add", ifb, "type", "ifb")
        host("ip", "link", "set", ifb, "up")
        host("tc", "qdisc", "add", "dev", self.tap, "handle", "ffff:", "ingress")
        host("tc", "filter", "add", "dev", self.tap, "parent", "ffff:", "matchall", "action", "mirred", "egress", "redirect", "dev", ifb)
        for dev in (self.tap, ifb):
            parent = ["root", "handle", "1:"]
            if mbit:
                host("tc", "qdisc", "add", "dev", dev, *parent, "tbf", "rate", f"{mbit}mbit", "burst", str(max(65536, int(mbit * 1250))), "latency", "50ms")
                parent = ["parent", "1:1", "handle", "2:"]
            if delay_ms or loss:
                # It holds what is on its way, and not a queue: enough for all that goes by in that time.
                many = 1000 + int((mbit or 10000) * delay_ms / 8)
                host("tc", "qdisc", "add", "dev", dev, *parent, "netem", "delay", f"{delay_ms}ms", *(["loss", f"{loss}%"] if loss else []), "limit", str(many))

    # ---- Its drives ----

    def slow_disk(self, name="root", writes=0, bytes=0):
        """At most so many writes and bytes written each second, or 0 for no limit."""
        self.qmp("block_set_io_throttle", device=name, bps=0, bps_rd=0, bps_wr=bytes, iops=0, iops_rd=0, iops_wr=writes)

    # ---- Commands ----

    def _ssh(self, *more):
        return ["ssh", "-i", f"{self.all.work}/key", *SSH, *more, f"root@{self.control}"]

    def run(self, command, limit=60, input=None):
        """As root, with a shell: its result and what it says. What does not end in time gives None, and may go on there."""
        feed = {"stdin": subprocess.DEVNULL} if input is None else {"input": input if isinstance(input, bytes) else input.encode()}
        try:
            r = subprocess.run([*self._ssh(), command], stdout=subprocess.PIPE, stderr=subprocess.STDOUT, timeout=limit, **feed)
            return r.returncode, r.stdout.decode(errors="replace")
        except subprocess.TimeoutExpired as e:
            return None, (e.stdout or b"").decode(errors="replace")

    def sh(self, command, limit=60, input=None):
        code, text = self.run(command, limit, input)
        if code != 0:
            raise Failed(f"{self.name}: {command[:300]}: {'it did not end in ' + str(limit) + ' s' if code is None else code}: {text.strip()[-3000:]}")
        return text.strip()

    def put(self, here, there, limit=600):
        host("scp", "-q", "-r", "-i", f"{self.all.work}/key", *SSH, here, f"root@{self.control}:{there}", timeout=limit)

    def get(self, there, here, limit=600):
        host("scp", "-q", "-r", "-i", f"{self.all.work}/key", *SSH, f"root@{self.control}:{there}", here, timeout=limit)

    @property
    def kvm(self):
        """Whether the machines that run in it have KVM."""
        return self.run("test -c /dev/kvm")[0] == 0

    def packages(self, *names, limit=600):
        """Of its distribution, from the Internet."""
        self.sh("cloud-init status --wait >/dev/null 2>&1; true", 300)
        self.sh(f"export DEBIAN_FRONTEND=noninteractive; get() {{ apt-get update -q && apt-get install -qy -o DPkg::Lock::Timeout=300 {shlex.join(names)}; }}; get || {{ sleep 10; get; }} || {{ sleep 30; get; }}", limit)

    def zfs(self):
        """Debian gives its source, and it is built in the server: some minutes."""
        with open(f"{HERE}/../debian/zfs.sh") as script, open(f"{HERE}/../iso/day") as day:
            self.sh("cloud-init status --wait >/dev/null 2>&1; true", 300)
            self.sh(f"export DAY={day.read().strip()}\n" + script.read(), 2400)

    def install(self, deb, limit=900):
        """As a person: `apt` brings what it needs."""
        self.run(SIGNALS, 30)
        self.put(deb, "/root/oxhive.deb")
        self.packages("/root/oxhive.deb", limit=limit)
        until(f"the page of {self.name}", lambda: self.first_password() and self.api("GET", "/modules")[0] == 200, 180)

    # ---- Its page and its API ----

    def first_password(self):
        if not self.password:
            m = re.search(r"Password: (\S+)", self.run("cat /var/lib/oxhive/logs/vm.log")[1])
            self.password = m and m.group(1)
        return self.password

    def page(self):
        """Its page from the computer, at 127.0.0.1 and `port`. The address stays the same after a cut. The user is `admin`, with `password`."""
        with self.lock:
            if not self.port:
                with socket.socket() as s:
                    s.bind(("127.0.0.1", 0))
                    self.port = s.getsockname()[1]
            if self.tunnel is None or self.tunnel.poll() is not None:
                self.tunnel = subprocess.Popen(self._ssh("-N", "-o", "ExitOnForwardFailure=yes", "-L", f"127.0.0.1:{self.port}:127.0.0.1:8080"), stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
                for _ in range(100):
                    try:
                        socket.create_connection(("127.0.0.1", self.port), 1).close()
                        break
                    except OSError:
                        if self.tunnel.poll() is not None:
                            break
                        time.sleep(0.05)
        return f"http://127.0.0.1:{self.port}"

    def _call(self, method, path, body, limit):
        self.page()
        c = http.client.HTTPConnection("127.0.0.1", self.port, timeout=limit)
        head = {"x-oxhive": "1", "content-type": "application/json"} | ({"cookie": self.cookie} if self.cookie else {})
        try:
            c.request(method, "/api" + path, None if body is None else json.dumps(body), head)
            r = c.getresponse()
            text = r.read().decode()
        except (OSError, http.client.HTTPException) as e:
            return 0, str(e)
        finally:
            c.close()
        if r.getheader("set-cookie"):
            self.cookie = r.getheader("set-cookie").split(";")[0]
        return r.status, json.loads(text) if text[:1] in ("{", "[") else text

    def api(self, method, path, body=None, limit=60):
        """As its administrator: the status and what it answers. With 0, it did not. It signs in by itself, and
        then its session is `cookie`."""
        r = self._call(method, path, body, limit) if self.cookie else (401, "")
        if r[0] == 401 and self.first_password():
            r = self._call("POST", "/login", {"user": "admin", "password": self.password}, limit)
            if r[0] == 200:
                r = self._call(method, path, body, limit)
        return r

    def task(self, method, path, body=None, limit=300):
        """The same as `api`, and if it is a task, waits until it ends: (202, the task)."""
        status, v = self.api(method, path, body)
        if status != 202:
            return status, v

        # What was asked of another node is a task of that node.
        at = "/".join(path.split("/")[:3]) if path.startswith("/at/") else ""

        def ended():
            t = self.api("GET", f"{at}/tasks/{v['task']}")[1]
            return t if isinstance(t, dict) and t.get("state") in ("ok", "error") else None
        return status, until(f"{self.name}: {method} {path}", ended, limit)

    def must(self, method, path, body=None, limit=300):
        """What `task` answers, without the status: it has to go well."""
        status, v = self.task(method, path, body, limit)
        if not 200 <= status < 300 or status == 202 and v["state"] != "ok":
            raise Failed(f"{self.name}: {method} {path}: {status} {v}")
        return v

    def add_module(self, name):
        """As the documents say: a block in its file, and the service again."""
        command, args, port = MODULES[name]
        block = f'\n[[modules]]\nname = "{name}"\ncommand = "{command}"\nargs = {json.dumps(args)}\nhealth_url = "http://127.0.0.1:{port}/healthz"\n'
        self.sh("cat >>/etc/oxhive/oxhive.toml && systemctl restart oxhive", input=block)
        until(f"{name} in {self.name}", lambda: self.run(f"python3 -c 'import urllib.request as u; u.urlopen(\"http://127.0.0.1:{port}/healthz\", timeout=5)'")[0] == 0, 120)


class Servers:
    """names    the servers, and what they are called
    image    the drive that they start from: a cloud image with systemd, of Debian or Ubuntu
    images   another one for some: {"b": FILE}
    disks    more drives: {"a": [Disk("8G")]}
    cards    more network cards, without an address, each one in the bridge that it says: {"a": ["oxsrv", "nowhere"]}. A
             bridge that is not there is made, and leads nowhere. Inside they are `ox1`, `ox2`...
    memory, cpus    of each one, or {"a": 2048, None: 4096}, where None is the others
    qemu, machine   more options, and another machine than `q35`, for some: {"a": ["-device", "..."]}, {"a": "q35,kernel-irqchip=split"}
    root_size, root_options, root_forgets    of the drive of the system, as in `Disk`
    """

    def __init__(self, names, image=None, images={}, disks={}, cards={}, memory=4096, cpus=2, qemu={}, machine={}, work="/var/tmp/oxhive-servers", root_size="20G", root_options=None, root_forgets=None):
        if os.geteuid() != 0:
            raise SystemExit("It needs root: it makes network cards")
        if not os.path.exists("/dev/kvm"):
            raise SystemExit("It needs KVM")
        self.names, self.work, self.root_size, self.root_options, self.root_forgets = list(names), os.path.abspath(work), root_size, root_options, root_forgets
        if REHEARSE and root_forgets is None and root_options is None:
            # It does not wait for the drive of the computer. A cut of power takes nothing away from it either.
            self.root_options = "cache=unsafe"
        self.cut, self.pairs, self.list, self.bridges, self.looks = set(), set(), [], [], None
        of = lambda v, n: v.get(n, v.get(None)) if isinstance(v, dict) else v
        image = image or os.environ.get("TRIAL_IMAGE")
        shutil.rmtree(self.work, ignore_errors=True)
        os.makedirs(self.work, mode=0o755)
        host("ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-f", f"{self.work}/key")
        self.key = open(f"{self.work}/key.pub").read().strip()
        self.dns = self._dns()
        try:
            self._no_network()
            for i, n in enumerate(self.names):
                self.list.append(Server(self, i, n, images.get(n, image), disks.get(n, []), cards.get(n, []), of(cpus, n), of(memory, n), qemu.get(n, []), machine.get(n, "q35")))
            self._network({n: cards.get(n, []) for n in self.names})
            for s in self.list:
                s.begin()
            together(lambda s: s.wait(), self.list)
        except BaseException:
            self.end()
            raise

    def __iter__(self):
        return iter(self.list)

    def __getitem__(self, name):
        return next(s for s in self.list if s.name == name)

    def __enter__(self):
        return self

    def __exit__(self, kind, e, trace):
        if e is not None:
            traceback.print_exception(kind, e, trace)
        try:
            self.keep_logs()
        finally:
            self.end()

    # ---- The network of the computer ----

    @staticmethod
    def _dns():
        """Those of the computer: some networks let no others through."""
        out = []
        for f in ("/run/systemd/resolve/resolv.conf", "/etc/resolv.conf"):
            if os.path.exists(f):
                out += [a for a in re.findall(r"^nameserver ([\d.]+)$", open(f).read(), re.M) if not a.startswith("127.") and a not in out]
        return out or ["1.1.1.1"]

    def _network(self, cards):
        for b in (BRIDGE, CONTROL, *(b for l in cards.values() for b in l)):
            if not os.path.exists(f"/sys/class/net/{b}"):
                host("ip", "link", "add", b, "type", "bridge")
                host("ip", "link", "set", b, "up")
                self.bridges.append(b)
        host("ip", "addr", "add", f"{NET}.1/24", "dev", BRIDGE)
        host("ip", "addr", "add", f"{CTL}.1/24", "dev", CONTROL)
        for s in self.list:
            for tap, b in [*zip(s.taps, [BRIDGE, *cards[s.name]]), (s.ctl, CONTROL)]:
                host("ip", "tuntap", "add", tap, "mode", "tap")
                host("ip", "link", "set", tap, "master", b, "up")
            host("bridge", "link", "set", "dev", s.ctl, "isolated", "on")
        host("sysctl", "-qw", "net.ipv4.ip_forward=1")
        host("nft", "-f", "-", input=f'table ip {BRIDGE} {{\nchain out {{\ntype nat hook postrouting priority 100;\nip saddr {CTL}.0/24 oifname != "{CONTROL}" masquerade;\n}}\n}}\n')
        # Docker, if it is there, lets nothing else be forwarded, nor go through a bridge.
        if shutil.which("iptables"):
            for b in self.bridges:
                for way in ("-i", "-o"):
                    host("iptables", "-I", "FORWARD", way, b, "-j", "ACCEPT", ok=False)
        self.wires()

    def _no_network(self):
        for l in json.loads(host("ip", "-j", "link", "show")):
            if re.fullmatch(r"ox[sci]\d+(x\d+)?", l["ifname"]) or l["ifname"] in (BRIDGE, CONTROL, *self.bridges):
                host("ip", "link", "del", l["ifname"], ok=False)
        host("nft", "delete", "table", "ip", BRIDGE, ok=False)
        host("nft", "delete", "table", "bridge", BRIDGE, ok=False)
        if shutil.which("iptables"):
            for b in {BRIDGE, CONTROL, *self.bridges}:
                for way in ("-i", "-o"):
                    host("iptables", "-D", "FORWARD", way, b, "-j", "ACCEPT", ok=False)

    def wires(self):
        """Everything that is cut now, at once."""
        taps = [self[n].tap for n in self.cut]
        into, out = [f'iifname "{t}" drop;' for t in taps], [f'oifname "{t}" drop;' for t in taps]
        two = [f'iifname "{self[x].tap}" oifname "{self[y].tap}" drop;' for a, b in map(sorted, self.pairs) for x, y in ((a, b), (b, a))]
        chain = lambda hook, rules: "\n".join([f"chain {hook} {{", f"type filter hook {hook} priority 0;", *rules, "}\n"])
        host("nft", "-f", "-", input=f"add table bridge {BRIDGE}\ndelete table bridge {BRIDGE}\ntable bridge {BRIDGE} {{\n{chain('forward', into + out + two)}{chain('input', into)}{chain('output', out)}}}\n")

    def cut_between(self, a, b):
        """Those two do not reach each other, and each one goes on reaching the rest."""
        self.pairs.add(frozenset((a.name, b.name)))
        self.wires()

    def mend_between(self, a, b):
        self.pairs.discard(frozenset((a.name, b.name)))
        self.wires()

    # ---- All of them ----

    def cut_power(self, *those):
        """All at the same moment. It returns when their processes are gone, some milliseconds later."""
        if off := [s.name for s in those if not s.on]:
            raise Failed(f"{', '.join(off)} had no power already: what was done before did not leave it as it was")
        for s in those:
            os.kill(s.pid, signal.SIGKILL)
        for s in those:
            s.p.wait(30)
            s.was_cut = True
            for d in [s.root, *s.disks]:
                d.unread = True
            s._untie()

    def start(self, *those):
        for s in those:
            s.begin()
        together(lambda s: s.wait(), those)

    def install(self, deb, on=None):
        """The package in all, or in `on`. With {"a": FILE, None: FILE}, another one for some."""
        pick = lambda s: deb.get(s.name, deb.get(None)) if isinstance(deb, dict) else deb
        together(lambda s: s.install(pick(s)), [s for s in on or self.list if pick(s)])

    def need(self, *commands, on, system=None):
        """That those servers have these commands, before anything is tried that would break for lack of one. With `system`, the image of a
        cloud, also that a machine inside of them reaches its system in a reasonable time: see `fit`."""
        gone = {s.name: x for s in on if (x := s.sh("for c in " + shlex.join(commands) + "; do command -v $c >/dev/null || echo $c; done").split())}
        if gone:
            raise SystemExit(f"commands that the trial needs and the servers do not have: {gone}")
        # In a rehearsal the first machine tells it.
        if system and not REHEARSE and (s := next((s for s in on if s.kvm), None)):
            s.put(system, "/root/quick.img")
            self.looks = s
            self.fit()

    def fit(self, limit=150):
        """How long a system takes now to start with QEMU alone, in the server that `need` was given. `patience` goes by it. If it is too much,
        whatever is tried with a system would prove nothing, and it ends here with that reason: it is the computer, and not Oxhive."""
        global takes
        if self.looks and self.looks.on:
            before, takes = takes, self.system(self.looks, "with QEMU alone", limit)
            if not takes:
                raise SystemExit(f"this computer is too slow now: with QEMU alone, without Oxhive, a system does not start in {limit} s" + (f". Before it took {before:.0f} s" if before else ""))

    @staticmethod
    def system(server, what, limit, options=()):
        """The seconds that the system of /root/quick.img takes to start in a machine of that server, which is itself a virtual one, or None."""
        run, out = "of-trial-quick", "/run/of-trial-quick"
        server.run(f"systemctl stop {run}; rm -f {out}")
        # Of what is said twice, the last one counts.
        server.sh(f"systemd-run -q --collect --unit={run} -- " + shlex.join(["qemu-system-x86_64", "-machine", "q35", "-accel", "kvm", "-cpu", "host", "-m", "768M", "-display", "none", "-nic", "none", "-monitor", "none",
            "-serial", f"file:{out}", "-drive", "file=/root/quick.img,if=virtio,format=qcow2,snapshot=on", *options]))
        began, there = time.time(), False
        while not there and time.time() - began < limit:
            time.sleep(1)
            there = server.run(f"grep -aqE 'Welcome to |login:' {out}", 10)[0] == 0
        took, alive = time.time() - began, server.run(f"systemctl is-active {run}")[0] == 0
        last = "" if there else "The last that it said: " + server.run(f"tail -c 200 {out}")[1].strip()
        why = "" if there or alive else server.run(f"journalctl -u {run} -o cat --no-pager | tail -5")[1].strip()
        server.run(f"systemctl stop {run}")
        say(f"MEASURE a system {what}: {f'{took:.0f} s' if there else f'not in {limit} s'}", why or last)
        if why:
            raise SystemExit(f"QEMU ended by itself, so nothing is known of how fast this server is: {why}")
        return took if there else None

    def cluster(self, *those, modules=("cluster", "ha"), told=None):
        """A cluster of those, with the names that they have here. `told` is the memory that each one says that it has, if it is not its own."""
        first = those[0]
        run = "runuser -u oxhive -- /usr/lib/oxhive/oxhive-cluster --data /var/lib/oxhive/cluster"
        about = lambda s: f"--name {s.name} --address {s.ip}:{CLUSTER_PORT} --memory-mib {told or s.memory}"
        first.sh(f"{run} init {about(first)}")
        first.add_module("cluster")
        for s in those[1:]:
            invite = until("an invitation", lambda: first.sh(f"{run} invite 2>/dev/null").split()[-1], 60)
            s.sh(f"{run} join - {about(s)}", 90, input=invite + "\n")
            s.add_module("cluster")
        self.wait_cluster(*those)
        for m in modules:
            if m != "cluster":
                together(lambda s: s.add_module(m), those)
        self.wait_cluster(*those)

    def wait_cluster(self, *those, limit=180):
        """All vote, and each one says that there is a majority."""
        def ready():
            for s in those:
                status, v = s.api("GET", "/cluster")
                v = v.get("data", v) if isinstance(v, dict) else {}
                if status != 200 or not v.get("quorum") or v.get("voters") != len(those):
                    raise Failed(f"{s.name}: {status} {str(v)[:300]}")
            return True
        until("the cluster has a majority everywhere", ready, limit, 1)

    def pair(self, *those, manage="administrator"):
        """Each one with all the others, by the names that they have here. `manage` is what each lets the others do in it, or None."""
        prints = {}
        for s in those:
            v = s.must("GET", "/nodes")
            prints[s] = v["fingerprint"]
            if not v["listen"]:
                s.must("PUT", "/nodes/listen", {"port": PAIR_PORT})
        for s in those:
            known = {p["fingerprint"] for p in s.must("GET", "/nodes")["nodes"]}
            for o in those:
                if o is not s and prints[o] not in known:
                    s.must("POST", "/nodes", {"name": o.name, "fingerprint": prints[o], "address": f"{o.ip}:{PAIR_PORT}"})
                    if manage:
                        s.must("PUT", f"/nodes/{prints[o]}/manage", {"role": manage})

    def nfs(self, server, on, name="nas", options="rw,sync,no_subtree_check"):
        """A folder of `server`, which may be one of the nodes, as a storage location of the nodes of `on`, connected from their page."""
        folder = f"{SHARES}/{name}"
        user = {s.sh("id -u oxhive") for s in on}
        if len(user) != 1:
            raise Failed(f"oxhive is not the same user in all: {user}")
        if server.run("command -v exportfs")[0] != 0:
            server.packages("nfs-kernel-server")
        server.sh(f"mkdir -p {folder} && chown {user.pop()} {folder} && echo '{folder} {NET}.0/24({options})' >>/etc/exports && systemctl start nfs-server && exportfs -ra && systemctl is-active nfs-server && touch {folder}/.of-trial && chmod 666 {folder}/.of-trial")
        # One that has just started gives no locks for up to 90 s, and Oxhive says so. Asked of the kernel alone, as Oxhive does: the
        # nodes do not need nfs-common, and `-i` with the address does without its mount.nfs4.
        at = "/run/of-trial-nfs"
        on[0].sh(f"mkdir -p {at} && mount -i -t nfs4 -o vers=4.2,addr={server.ip},clientaddr={on[0].ip},proto=tcp {server.ip}:{folder} {at} || {{ dmesg | tail -n 5; exit 1; }}; "
                 f"flock {at}/.of-trial true; r=$?; umount {at}; exit $r", 150)
        server.sh(f"rm {folder}/.of-trial")
        for s in on:
            s.must("POST", "/shares", {"name": name, "kind": "nfs", "server": server.ip, "folder": folder, "safe_writes": "yes"})

    # ---- The end ----

    def keep_logs(self):
        """In the folder `logs` of each one, without the passwords."""
        def one(s):
            if s.on and s.run("true", 10)[0] == 0:
                os.makedirs(f"{s.dir}/logs", exist_ok=True)
                hide = r"sed -E 's/Password: \S+/Password: (hidden)/'"
                for f, command in (("journal", f"journalctl --no-pager -o short-precise -n 20000 | {hide}"), ("oxhive", f"tail -n 5000 /var/lib/oxhive/logs/* | {hide}"), ("network", "ip addr; ip route; ss -tnp"), ("processes", "ps auxf; free -m; df -h"),
                                   ("signals", "tail -n 2000 /var/log/trial-signals")):
                    open(f"{s.dir}/logs/{f}", "w").write(s.run(command, 60)[1])
                # What QEMU said, and what its guard did and why: one file for each machine.
                for id in s.run("ls /var/lib/oxhive/vms", 10)[1].split():
                    if id.isdigit() and (said := s.run(f"cd /var/lib/oxhive/vms/{id} && for f in *.log; do [ -f $f ] && echo \"---- $f\" && tail -n 70 $f | cut -c1-600; done | {hide}", 30)[1]):
                        open(f"{s.dir}/logs/machine-{id}", "w").write(said)
        try:
            together(one, self.list)
        except Exception as e:
            say("the logs could not be kept:", e)

    def end(self):
        for s in self.list:
            if s.on:
                os.kill(s.pid, signal.SIGKILL)
                s.p.wait()
            s._untie()
            for d in [s.root, *s.disks]:
                d.close()
        self._no_network()


# ---- Small machines, for the trials that need some to run ----

# It has no system: it writes one block of its drive after another, about one each second, and that is all. It counts 18 ticks of
# the clock with its processor halted: the wait of the BIOS took most of a processor of a server that is itself a virtual one.
GUEST = """
.code16
start: xor %ax,%ax; mov %ax,%ds; mov %ax,%ss; mov $0x7c00,%sp; sti
again: mov $dap,%si; mov $0x4300,%ax; mov $0x80,%dl; int $0x13; incl lba
       mov $18,%cx; sti
ticks: hlt; loop ticks; jmp again
dap: .byte 16,0; .word 1; .word 0x8000,0
lba: .long 2048; .long 0
.org 510
.word 0xaa55
"""


def sector(work):
    """The first one of the drive of that machine."""
    if not os.path.exists(f"{work}/guest"):
        open(f"{work}/g.s", "w").write(GUEST)
        host("as", "--32", "-o", f"{work}/g.o", f"{work}/g.s")
        host("ld", "-m", "elf_i386", "-Ttext", "0x7c00", "--oformat", "binary", "-e", "start", "-o", f"{work}/guest", f"{work}/g.o")
    return open(f"{work}/guest", "rb").read()


LOCKED = 'Failed to get "write" lock'


def small_machine(server, id, name, location="nas", memory=64, start=True, boots=None):
    """Without a system, and with its drive in a location that `Servers.nfs` made. `boots` is another first sector than that of GUEST."""
    server.must("POST", "/vms", {"id": id, "settings": {"name": name, "cores": 1, "memory_mib": memory, "networks": []}, "disks": [{"size_gib": 1, "location": location}]})
    # From what the machine says of itself: another one with that name may have its drive in the same place.
    (disk,) = server.must("GET", f"/vms/{id}")["disks"]
    where = f"/var/lib/oxhive-shares/at/{location}/oxhive-disks/{disk['place']['file']}"
    # That folder is only for oxhive, and the NFS server takes the root of another server for nobody.
    server.sh("base64 -d >/tmp/sector && chmod 644 /tmp/sector", input=base64.b64encode(boots or sector(server.all.work)))
    write_when_free(server, f"cd / && runuser -u oxhive -- qemu-io -f qcow2 -c 'write -s /tmp/sector 0 512' {shlex.quote(where)}", where)
    if start:
        server.must("POST", f"/vms/{id}/power/start")


def write_when_free(server, command, where, patience=20):
    """Something may still hold for a moment the disk of a machine that was just made. Only that is waited for: who had it and for how
    long is told, and one that is not let go is a failure."""
    began = time.time()
    code, text = server.run(command)
    if code == 0 or LOCKED not in text:
        if code != 0:
            raise Failed(f"{server.name}: {command[:300]}: {code}: {text.strip()[-3000:]}")
        return
    # Those of this server that have it open. If there is nobody, it is the server of the drive that keeps the lock.
    who = server.run(f"for f in /proc/[0-9]*/fd/*; do [ \"$(readlink $f)\" = {shlex.quote(where)} ] && p=${{f#/proc/}} && p=${{p%%/*}} && echo \"$p $(tr '\\0' ' ' </proc/$p/cmdline | cut -c1-200)\"; done; true")[1].strip()
    say(f"{server.name}: {where} is locked, with the machine off, by: {who or 'nobody of this server'}")
    while code != 0:
        if LOCKED not in text or time.time() - began > patience:
            raise Failed(f"{server.name}: {command[:300]}: {code}, {time.time() - began:.1f} s after the first time: {text.strip()[-3000:]}")
        time.sleep(0.2)
        code, text = server.run(command)
    say(f"{server.name}: {where} was locked for {time.time() - began:.1f} s")


def protect(server, id, order=1):
    """With high availability, a machine that runs there. It knows the machines from its last look, and says of one that has just started
    that it is off: only then is it asked again, and it is told how long that lasted."""
    began = time.time()

    def asked():
        status, v = server.api("PUT", f"/ha/machines/{id}", {"order": order})
        old = status == 409 and "it is off" in str(v) and server.must("GET", f"/vms/{id}")["status"] == "running" and running(server, id) == 1
        return None if old else (status, v)
    first = asked()
    status, v = first or until(f"high availability of {server.name} sees that {id} runs", asked, 30, 0.2)
    if not first:
        say(f"high availability of {server.name} said that {id} was off while it was running, for {time.time() - began:.1f} s")
    if not 200 <= status < 300:
        raise Failed(f"{server.name}: protect {id}: {status} {v}, and the machine is {server.must('GET', f'/vms/{id}')['status']}")


def running(server, id):
    """How many QEMUs of that machine there are in that server, whoever started them."""
    return int(server.run(f"pgrep -fc '^[^ ]*qemu-system[^ ]* .*-name oxhive-{id}( |$)'", 10)[1].strip() or 0)


def runs_again(id, *those, since, limit=300, lasts=6):
    """The server of those where the machine runs again, and how many seconds after `since` that QEMU began. A start that does not find its disk
    free, because the server of the drive keeps the lock of a node that died, has a process for a moment too, and it is tried again later: so it
    has to last, and its node has to say that it runs. How many did not last is told."""
    began = {}

    def lives():
        for s in those:
            if not s.on:
                continue
            for line in s.run(f"for p in $(pgrep -f '^[^ ]*qemu-system[^ ]* .*-name oxhive-{id}( |$)'); do ps -o pid=,etimes= -p $p; done", 10)[1].splitlines():
                pid, age = map(int, line.split())
                began.setdefault((s.name, pid), time.time() - since - age)
                if age >= lasts and (r := s.api("GET", f"/vms/{id}"))[0] == 200 and r[1]["status"] == "running":
                    return s, began[s.name, pid]
    s, took = until(f"machine {id} runs, and goes on", lives, limit, 0.3)
    if len(began) > 1:
        say(f"machine {id}: {len(began) - 1} starts did not last, seen at these seconds:", sorted(round(t) for t in began.values())[:-1])
    return s, took


# ---- Its own trial ----

failed, broke = [], []


def check(good, *what, lasting=False):
    """`lasting` is what is only true after the whole time that the trial gives it: a rehearsal tells it, and does not count it."""
    if lasting and REHEARSE:
        say("ok  " if good else "short", *what)
        return good
    say("ok  " if good else "FAIL", *what)
    if not good:
        failed.append(what)
    return good


def provoked(what, f, limit=30, every=0.5):
    """That what the trial itself did has happened, before Oxhive is asked for it. If not, it is the trial that broke."""
    try:
        return until(what, f, limit, every)
    except Failed as e:
        raise SystemExit(f"the trial did not provoke it, so what follows proves nothing: {e}")


def expect(what, f, limit=120, every=0.5):
    """What Oxhive has to do by itself, waited for. If it does not, that is a FAIL and not a fault of the trial, and it gives None."""
    try:
        return until(what, f, limit, every)
    except Failed as e:
        check(False, e)


class Over(BaseException):
    """A rehearsal that lasts too long. No part catches it."""


class Trial:
    """A trial made of parts, which are functions.

        T = Trial(__doc__, [one, two], needs={two: [one]}, old="a file")     # more files, with what they are; in `must`, those it needs
        with T, Servers(["a", "b"], image=T.image, work=T.work) as S:
            S.install(T.deb)
            T.run(S["a"], S["b"])
        T.end()

    Whatever is raised, before the parts or in one of them, is BROKE: the trial proves nothing there, and the other parts are done. A part that
    needs another one that broke is not done, and that is BROKE too. A `check` that is not true is FAIL. It ends with 1 if there is a FAIL, with 2
    if there is only BROKE, and with 0 if everything was done and was good.

    `systems` are the parts that start a system in a machine. Before each one it is looked at again how long that takes in this computer, and a
    part that cannot be done there is not tried: see `Servers.fit`."""

    def __init__(self, doc, parts, needs={}, minutes=20, must={}, systems=(), **more):
        p = argparse.ArgumentParser(description=doc, formatter_class=argparse.RawDescriptionHelpFormatter)
        p.add_argument("--deb", required=True)
        p.add_argument("--image", required=True)
        p.add_argument("--only", help="some of: " + ", ".join(f.__name__ for f in parts))
        p.add_argument("--work", default="/var/tmp/oxhive-servers")
        p.add_argument("--rehearse", action="store_true", help=f"all the steps with little waiting, in {minutes} minutes at most")
        for name, what in must.items():
            p.add_argument(f"--{name}", help=what, required=True)
        for name, what in more.items():
            p.add_argument(f"--{name}", help=what)
        self.parts, self.needs, self.minutes, self.systems, self.lost, self.done = parts, needs, minutes, systems, set(), set()
        self.options = o = p.parse_args()
        self.deb, self.image, self.work = o.deb, o.image, o.work
        names = o.only.split(",") if o.only else [f.__name__ for f in parts]
        if wrong := set(names) - {f.__name__ for f in parts}:
            p.error(f"there is no part {', '.join(sorted(wrong))}")
        self.wanted = [f for f in parts if f.__name__ in names]
        for f in self.wanted:
            if without := [n.__name__ for n in needs.get(f, []) if n not in self.wanted]:
                p.error(f"the part {f.__name__} needs {', '.join(without)}, and it was not asked for")
        for file in (o.deb, o.image, *(v for k in (*must, *more) if (v := getattr(o, k)))):
            if not os.path.isfile(file):
                p.error(f"{file} is not there")
        say("a rehearsal:" if REHEARSE else "the whole trial:", ", ".join(f.__name__ for f in self.wanted))

    def wants(self, *parts):
        return any(f in self.wanted for f in parts)

    def _break(self, what):
        broke.append(what)
        say("BROKE", what)

    def __enter__(self):
        if REHEARSE:
            def over(*_):
                raise Over()
            signal.signal(signal.SIGALRM, over)
            signal.alarm(max(1, int(self.minutes * 60 - (time.time() - BEGAN))))
        return self

    def __exit__(self, kind, e, trace):
        signal.alarm(0)
        if kind is Over:
            at = [f"{os.path.basename(f.filename)}:{f.lineno} {f.name}" for f in traceback.extract_tb(trace) if f.filename.startswith(HERE)]
            self._break(f"the rehearsal is not over in {self.minutes} minutes. It was at {' > '.join(at)}")
        elif e is not None and not isinstance(e, KeyboardInterrupt):
            self._break(f"what the parts need was not ready, or the servers did not end: {''.join(traceback.format_exception(kind, e, trace))}")
        else:
            return False
        return True

    def run(self, *arguments, parts=None, after=None):
        """Those that were asked for, or the ones of `parts` that were. `after(part, arguments, good)` puts things right for the next one. If it
        cannot, the others are not tried: they would only say again what went wrong here."""
        spoiled = None
        for f in [f for f in parts or self.parts if f in self.wanted]:
            if spoiled:
                self.done.add(f)
                self.lost.add(f)
                self._break(f"{f.__name__} was not tried: what {spoiled} left could not be put right")
                continue
            say(f"== {f.__name__}")
            began, good = time.time(), False
            if lost := [n.__name__ for n in self.needs.get(f, []) if n in self.lost]:
                self._break(f"{f.__name__} was not tried: it needs {', '.join(lost)}, which did not get to its end")
            else:
                try:
                    if f in self.systems and (s := next((a for a in arguments if isinstance(a, Server)), None)):
                        s.all.fit()
                    f(*arguments)
                    good = True
                except (Exception, SystemExit):
                    self._break(f"{f.__name__} did not get to its end: {traceback.format_exc()}")
            self.done.add(f)
            if not good:
                self.lost.add(f)
            say(f"{f.__name__} took {time.time() - began:.0f} s")
            if after:
                try:
                    after(f, arguments, good)
                except (Exception, SystemExit):
                    self._break(f"what {f.__name__} left could not be put right: {traceback.format_exc()}")
                    spoiled = f.__name__

    def end(self):
        for f in self.wanted:
            if f not in self.done:
                self._break(f"{f.__name__} was not done, or not to its end")
        say(f"{len(failed)} failed, {len(broke)} broke" + (", and it was a rehearsal: what it measured is not worth anything" if REHEARSE else ""))
        for kind, what in [*(("FAIL", " ".join(map(str, f))) for f in failed), *(("BROKE", b) for b in broke)]:
            # What went wrong is at the end of what it says.
            say(kind, what if len(what) < 700 else f"{what[:200]} ... {what[-480:]}")
        sys.exit(1 if failed else 2 if broke else 0)


def reaches(a, b):
    return a.run(f"ping -c 1 -W 1 {b.ip}", 10)[0] == 0


def raising(s):
    a, b, c = s
    boot = lambda x: x.sh("cat /proc/sys/kernel/random/boot_id")
    for x in s:
        say(x, x.sh("uname -r; . /etc/os-release; echo $PRETTY_NAME").replace("\n", ", "), "| KVM inside:", x.kvm)
    check(len({boot(x) for x in s}) == 3, "each one has a kernel of its own")
    check(a.sh("hostname") == "a" and a.run("exit 7")[0] == 7 and a.run("sleep 30", 3)[0] is None, "commands: what they say, how they end, and those that do not")
    more = lambda: a.sh("lsblk -dno SIZE $(readlink -f /dev/disk/by-id/virtio-more)").strip()
    check(more() == "1G", "the drive that was added:", more())
    check(all(reaches(x, y) for x in s for y in s if x is not y), "they reach each other")
    check(a.run(f"ping -c 1 -W 1 {b.control}", 10)[0] != 0, "and not by the card of the trial")
    check(a.run("getent hosts deb.debian.org", 20)[0] == 0, "they have a way out")
    s.cut_between(a, b)
    check(not reaches(a, b) and not reaches(b, a) and reaches(a, c) and reaches(b, c), "cut between two, and only there")
    s.mend_between(a, b)
    check(reaches(a, b), "mended")
    c.cut_wire()
    check(not reaches(a, c) and not reaches(c, a) and reaches(a, b) and c.sh("cat /sys/class/net/ox0/carrier") == "1", "one cut off, that is not told")
    c.mend_wire()
    c.pull_cable()
    check(until("no cable", lambda: c.sh("cat /sys/class/net/ox0/carrier") == "0", 10), "one with its cable out, that is told")
    c.put_cable()
    check(until("the cable", lambda: reaches(a, c), 20), "and in again")
    for x in (a, b):
        x.sh(f"truncate -s 200M /srv/big; systemd-run -q --unit=serves python3 -m http.server --bind {x.ip} --directory /srv 8000")
    speed = lambda x, y: float(until("a download", lambda: x.sh(f"python3 -c \"import time,urllib.request as u; t=time.time(); n=len(u.urlopen('http://{y.ip}:8000/big').read()); print(n*8/1e6/(time.time()-t))\"", 120), 30))
    fast = speed(b, a)
    a.slow_wire(100, 5)
    out, into, ping = speed(b, a), speed(a, b), float(re.search(r"= [\d.]+/([\d.]+)/", b.sh(f"ping -c 10 -i 0.2 {a.ip}")).group(1))
    check(fast > 300 and 70 < out < 105 and 70 < into < 105 and 9 < ping < 25, f"slowed to 100 Mbit/s and 5 ms each way: {fast:.0f} before, {out:.0f} out, {into:.0f} in, {ping:.1f} ms to go and come back")
    a.slow_wire()
    check(speed(b, a) > 300, "and as before")
    a.sh("echo flushed >/root/one && sync /root/one")
    a.sh("fallocate -l 20M /root/apart && sync /root/apart && dd if=/dev/urandom of=/root/apart bs=4k count=2000 oflag=direct conv=notrunc status=none")
    before, t = boot(a), time.time()
    s.cut_power(a, b)
    check(not a.on and not b.on and c.on and time.time() - t < 3, f"two without power in {time.time() - t:.2f} s")
    check(not reaches(c, a), "nobody answers there")
    a.ahead = 86400
    s.start(a, b)
    check(a.sh("cat /root/one") == "flushed" and boot(a) != before, f"on again with their drives, {time.time() - t:.0f} s after the cut")
    check(more() == "1G", "with the drive that was added")
    if s.root_forgets is not None:
        lost = re.findall(r"^power cut: (\d+)", a.root.says(), re.M)
        check(lost and int(lost[0]) > 0, "and without what was written and not flushed:", lost, "blocks")
    check(abs(int(a.sh("date +%s")) - time.time() - 86400) < 30 and abs(int(b.sh("date +%s")) - time.time()) < 30, "one of them a day ahead")
    a.ahead = 0
    a.restart()
    check(a.sh("cat /root/one") == "flushed", "restarted in order")
    s.cut_power(a)
    a.start()
    b.freeze()
    time.sleep(5)
    check(b.run("true", 4)[0] != 0, "frozen")
    b.thaw()
    check(until("it goes on", lambda: b.run("true", 10)[0] == 0, 60), "and it goes on")
    try:
        up = lambda: float(c.sh("cat /proc/uptime").split()[0])
        now, t = up(), time.time()
        c.suspend()
        time.sleep(10)
        c.wake()
        until("it wakes up", lambda: c.run("true", 10)[0] == 0, 60)
        check(abs(up() - now - (time.time() - t)) < 3, f"suspended and awake, and its clock went on: {up() - now:.1f} s of {time.time() - t:.1f}")
    except Failed as e:
        check(False, "suspending:", e)


def product(s, deb):
    a, b, c = s
    s.install(deb)
    check(all(x.api("GET", "/modules")[0] == 200 for x in s), "the package is installed, and its page answers in all")
    s.cluster(a, b, c)
    check(True, "a cluster of three, with high availability")
    s.pair(a, b, c)
    check(all(len(x.must("GET", "/nodes")["nodes"]) == 2 for x in s), "all paired")
    s.nfs(c, on=[a, b, c])
    check(all("nas" in json.dumps(x.must("GET", "/storage")) for x in s), "a network drive in all, that c serves")
    small_machine(a, 100, "one")
    check(a.must("GET", "/vms/100")["status"] == "running" and running(a, 100) == 1, "a small machine runs on a")
    protect(a, 100)

    def ready():
        """Another node could start it."""
        v = b.must("GET", "/ha")
        return any("100" in json.dumps(m) and m.get("armed", True) for m in find(v, "machines")) and v
    say(json.dumps(until("high availability knows it", ready, 60))[:3000])
    time.sleep(30)
    a.cut_power()
    t = time.time()
    told = {}

    def runs():
        """What each of the two says meanwhile, when it changes: that is where the time goes."""
        for x in (b, c):
            try:
                v = x.api("GET", "/ha", limit=5)[1]
                d = (json.loads(v) if isinstance(v, str) else v)["ha"].get("data") or {}
                m = next((m for m in d.get("machines", []) if m["id"] == 100), {})
                now = (d.get("coordinator"), m.get("target"), m.get("claim"), m.get("running"), m.get("text"), m.get("note"), json.dumps(m.get("cannot")), str(d.get("problems"))[:200])
            except Exception as e:
                now = (repr(e)[:120],)
            if told.get(x.name) != now:
                told[x.name] = now
                say(f"  {time.time() - t:5.1f} s, {x.name}:", *now)
        return any(running(x, 100) for x in (b, c)) and time.time() - t
    # Its lease ends in some 20 s. The server of the drive keeps the disk locked for the dead node until 90 s have passed, and to start it before could
    # be two writing on it: see docs/HA.md.
    took = until("it runs on b or c", runs, 180, 0.2)
    check(15 < took < 130, f"its node without power, it runs on another after {took:.1f} s")
    check(any("locked" in str(x) for x in told.values()) or took < 60, "and if it took longer it is because of that lock, and it says so", told)
    a.start()
    s.wait_cluster(a, b, c)
    time.sleep(10)
    check(sum(running(x, 100) for x in s) == 1, "its node is back, and it runs once")


def find(v, key):
    """What is under that key, wherever it is."""
    if isinstance(v, dict):
        if isinstance(v.get(key), list):
            return v[key]
        v = list(v.values())
    return next((r for x in v if (r := find(x, key))), []) if isinstance(v, list) else []


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--throwaway", action="store_true", required=True)
    p.add_argument("--image", required=True)
    p.add_argument("--deb")
    p.add_argument("--forgets", type=float, help="the drives of the systems lose in a cut what was not flushed, except this share")
    p.add_argument("--work", default="/var/tmp/oxhive-servers")
    A = p.parse_args()
    with Servers(["a", "b", "c"], image=A.image, disks={"a": [Disk("1G", name="more")]}, memory=3584, work=A.work, root_forgets=A.forgets) as S:
        say("three servers are up")
        raising(S)
        if A.deb:
            product(S, A.deb)
    say(f"{len(failed)} failed")
    sys.exit(bool(failed))
