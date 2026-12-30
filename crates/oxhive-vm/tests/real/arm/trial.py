#!/usr/bin/env python3
"""How fast an ARM machine runs on a node with an Intel or AMD processor, and what makes it faster.

    sudo python3 trial.py prepare DIR [iso|iso-x86]   downloads (sums checked) and builds what the guests need
    sudo python3 trial.py run DIR GROUP [TIMES]  measures one group of GROUPS and prints a table

Each group compares one change at a time with its first line, in the same computer and taking turns, so
that a computer with a bad minute spoils all of them alike. Never compare seconds of two computers:
servers of GitHub are not all the same. OXHIVE_TRIAL_ONLY="a;b" leaves only those variants.

The guest is not installed: an Alpine root with a static program (work.c), OpenSSL and GCC, started
directly with the kernel of Ubuntu 24.04, whose drivers for virtio are inside. The group "iso" is the
other half: the real ISO of Alpine for ARM, with its UEFI, until it asks who is there. What this cannot
say: how it goes on a node with other work, with Windows for ARM, or during days.
"""
import hashlib, os, random, re, select, shutil, statistics, subprocess, sys, tempfile, time, urllib.request

HERE = os.path.dirname(os.path.abspath(__file__))
ALPINE = "https://dl-cdn.alpinelinux.org/alpine/v3.25/releases"
PORTS = "http://ports.ubuntu.com/ubuntu-ports/pool/main/l/linux"
UBUNTU = "http://archive.ubuntu.com/ubuntu/pool/main/l/linux"
KERNEL = "linux-image-unsigned-6.8.0-31-generic"
FILES = {  # Published by each project in its own index.
    "x86.tar.gz": (f"{ALPINE}/x86_64/alpine-minirootfs-3.25.1-x86_64.tar.gz", "b1382140c8e6c1b83d2aa7a1e2f1ea96d049110e9e75f79ea64af63ec0fa5a53"),
    "arm.tar.gz": (f"{ALPINE}/aarch64/alpine-minirootfs-3.25.1-aarch64.tar.gz", "ec3045bc27d4fdb0a6f4405f7f8a71058477832225c03f853f062e949d442964"),
    "arm-4k.deb": (f"{PORTS}/{KERNEL}_6.8.0-31.31_arm64.deb", "370c09d374978f7bd6b157adc8dfae9b4498d9a4ae24aa8068000f0c61a0273e"),
    "arm-64k.deb": (f"{PORTS}/{KERNEL}-64k_6.8.0-31.31_arm64.deb", "a706d1a8cfb2928c24563923f352bfb17fbef9f1ee2f0da7a5e916fa30cfedfd"),
    "x86-4k.deb": (f"{UBUNTU}/{KERNEL}_6.8.0-31.31_amd64.deb", "35115ceb5ddc1e73034a73d6b064b9c6d38c534f20279fd7229c510515b931d8"),
    "alpine.iso": (f"{ALPINE}/aarch64/alpine-virt-3.25.1-aarch64.iso", "cf1d3e11b10a910f56c09f5c72209f895ad568cc1bf05518958c3d1675bd4ebd"),
    "alpine-arm.iso": (f"{ALPINE}/armv7/alpine-virt-3.25.1-armv7.iso", "5c15f04b1cf022320dff8f0c779545666f5377a711cd6845211c7678af5dfe79"),
    "alpine-x86.iso": (f"{ALPINE}/x86_64/alpine-virt-3.25.1-x86_64.iso", "898a1dbca84095f8d154feb34c190d2e7d0c158057bf4013b41b666212d57352"),
}
SECONDS = 1
NODE = "192.0.2.1"  # The node, for a guest with a card of its own.
TAP = "oxarmtrial0"
BINFMT = "/proc/sys/fs/binfmt_misc"

IMPDEF = "max,pauth-impdef=on"
LEAN = "max,pauth-impdef=on,sve=off,sme=off,lpa2=off"
CANDIDATE = "max,pauth=off,sve=off,sme=off"
BASE = dict(how="guest", arch="arm", sets="cpu", cpu=IMPDEF, smp=2, mem=2048, accel="tcg", machine="", pages="4k",
            disk="cache=writeback", iothread=False, net=None, huge=False, qemu=None, boot="", more="", disc="virtio-blk-pci,drive=iso", pin=None)
naive = dict(cpu="max")
GROUPS = {
    # What the model of processor costs. "naive" is what everybody writes first.
    "cpu": {"naive": naive, "impdef": {}, "no pauth": dict(cpu="max,pauth=off"), "no sve, sme": dict(cpu="max,sve=off,sme=off"),
            "no lpa2": dict(cpu="max,lpa2=off")},
    "models": {"naive": naive, "lean max": dict(cpu=LEAN), "a72": dict(cpu="cortex-a72"), "a76": dict(cpu="cortex-a76"),
               "n1": dict(cpu="neoverse-n1")},
    # From here on the quick signature of pointers, which QEMU 10 has by default, not to drown the rest.
    "engine": {"default": {}, "one thread": dict(accel="tcg,thread=single"), "cache 128M": dict(accel="tcg,tb-size=128"),
               "cache 2G": dict(accel="tcg,tb-size=2048"), "huge pages": dict(huge=True)},
    "processors": {"2": {}, "1": dict(smp=1), "4": dict(smp=4), "8": dict(smp=8), "4, one thread": dict(smp=4, accel="tcg,thread=single")},
    "interrupts": {"default": dict(smp=4), "gic 2": dict(smp=4, machine=",gic-version=2"), "gic 3": dict(smp=4, machine=",gic-version=3"),
                   "gic 3, no its": dict(smp=4, machine=",gic-version=3,its=off")},
    "pages": {"4k": {}, "64k": dict(pages="64k")},
    "disk": {"default": dict(sets="disk"), "native": dict(sets="disk", disk="cache=none,aio=native"),
             "io_uring": dict(sets="disk", disk="cache=none,aio=io_uring"),
             "io_uring, thread": dict(sets="disk", disk="cache=none,aio=io_uring", iothread=True),
             # Without a drive behind: only what the way through QEMU costs.
             "nothing": dict(sets="disk", disk=None), "nothing, thread": dict(sets="disk", disk=None, iothread=True)},
    "net": {"user": dict(sets="net", net="user"), "tap": dict(sets="net", net="tap"), "vhost": dict(sets="net", net="vhost")},
    # Where it stands: an ordinary machine on the same node, the node itself, and only the programs translated.
    "reference": {"arm machine": {}, "x86 machine": dict(arch="x86", cpu="host", accel="kvm"), "node": dict(how="node", arch="x86"),
                  "arm programs": dict(how="programs", cpu=IMPDEF)},
    "iso": {"naive": dict(how="iso", cpu="max"), "impdef": dict(how="iso"), "lean max": dict(how="iso", cpu=LEAN),
            "n1": dict(how="iso", cpu="neoverse-n1"), "n1, gic 3": dict(how="iso", cpu="neoverse-n1", machine=",gic-version=3")},
    # The second round: what the first one left as best, all together. A real model of ARM is there with
    # and without the random address of its kernel, which makes Linux keep its tables apart from those of
    # programs (KPTI) in models without E0PD. That empties the cache of translations in each system call.
    "candidate": {"naive": naive, "candidate": dict(cpu=CANDIDATE), "no pauth": dict(cpu="max,pauth=off"), "n1": dict(cpu="neoverse-n1"),
                  "n1, no kaslr": dict(cpu="neoverse-n1", boot=" nokaslr")},
    "candidate 4": {"naive": dict(cpu="max", smp=4, accel="tcg,thread=multi"), "candidate": dict(cpu=CANDIDATE, smp=4, accel="tcg,thread=multi"),
                    "no pauth": dict(cpu="max,pauth=off", smp=4, accel="tcg,thread=multi")},
    "candidate iso": {"naive": dict(how="iso", cpu="max"), "candidate": dict(how="iso", cpu=CANDIDATE), "no pauth": dict(how="iso", cpu="max,pauth=off"),
                      "n1": dict(how="iso", cpu="neoverse-n1")},
    "candidate iso 4": {"naive": dict(how="iso", cpu="max", smp=4), "candidate": dict(how="iso", cpu=CANDIDATE, smp=4)},
    # The firmware waits some seconds for a key before it starts the ISO.
    "firmware iso": {"as it comes": dict(how="iso", cpu=CANDIDATE), "without its wait": dict(how="iso", cpu=CANDIDATE, more="-boot menu=on,splash-time=0")},
    # What the ISO is in. The firmware and GRUB read the kernel from it with drivers of their own.
    "disc iso": {n: dict(how="iso", cpu=CANDIDATE, more="-boot menu=on,splash-time=0", disc=d) for n, d in {
        "virtio-blk": "virtio-blk-pci,drive=iso", "virtio-scsi": "virtio-scsi-pci;scsi-cd,drive=iso", "usb": "qemu-xhci;usb-storage,drive=iso",
        "nvme": "nvme,serial=iso,drive=iso", "ahci": "ich9-ahci,id=sata;ide-cd,bus=sata.0,drive=iso"}.items()},
    "atomic": {"naive": dict(sets="atomic", cpu="max"), "candidate": dict(sets="atomic", cpu=CANDIDATE), "no pauth": dict(sets="atomic", cpu="max,pauth=off"),
               "n1": dict(sets="atomic", cpu="neoverse-n1")},
    # One address for what is translated, or one to write to it and another to run it, which is how Oxhive starts it.
    "apart": {"together": dict(cpu=CANDIDATE), "apart": dict(cpu=CANDIDATE, accel="tcg,split-wx=on")},
    "apart iso": {"together": dict(how="iso", cpu=CANDIDATE, more="-boot menu=on,splash-time=0"),
                  "apart": dict(how="iso", cpu=CANDIDATE, more="-boot menu=on,splash-time=0", accel="tcg,split-wx=on")},
    # A build of our own against the one of the node, and what comes after it.
    "build": {"debian": dict(cpu=CANDIDATE), "ours": dict(cpu=CANDIDATE, qemu=os.environ.get("OXHIVE_TRIAL_QEMU"))},
    # The same build without and with our changes.
    "patched": {"ours": dict(cpu=CANDIDATE, qemu=os.environ.get("OXHIVE_TRIAL_BASE")), "patched": dict(cpu=CANDIDATE, qemu=os.environ.get("OXHIVE_TRIAL_QEMU"))},
    "patched iso": {"ours": dict(how="iso", cpu=CANDIDATE, qemu=os.environ.get("OXHIVE_TRIAL_BASE")),
                    "patched": dict(how="iso", cpu=CANDIDATE, qemu=os.environ.get("OXHIVE_TRIAL_QEMU"))},
}
# Several builds in the same computer: OXHIVE_TRIAL_SEVERAL="name=path;name=path", the first to compare with.
SEVERAL = [x.split("=", 1) for x in os.environ.get("OXHIVE_TRIAL_SEVERAL", "").split(";") if x]
for name, more in {"several": {}, "several iso": dict(how="iso", more="-boot menu=on,splash-time=0"), "several start": dict(sets="none"), "several compile": dict(sets="build"),
                   # The same number for two processors: it depends on where the node puts them.
                   **{f"several atomic {p}": dict(sets="atomic", pin=p) for p in ("free", "same core", "two cores")}}.items():
    GROUPS[name] = {n: dict(cpu=CANDIDATE, qemu=path, **more) for n, path in SEVERAL}
# The same for builds that translate only programs, and the programs of the node itself to compare with.
GROUPS["several programs"] = {**{n: dict(how="programs", cpu=CANDIDATE, qemu=path) for n, path in SEVERAL}, "node": dict(how="node", arch="x86")}


def run(*cmd, **k):
    return subprocess.run(cmd, check=True, **k)


def output(*cmd):
    try:
        return subprocess.run(cmd, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True).stdout.strip()
    except OSError as e:
        return str(e)


def read(path, other=""):
    try:
        return open(path).read().strip()
    except OSError:
        return other


def fetch(name):
    url, want = FILES[name]
    path = f"{DIR}/{name}"
    for attempt in range(4):
        try:
            with urllib.request.urlopen(url, timeout=60) as r, open(path, "wb") as f:
                shutil.copyfileobj(r, f)
            break
        except OSError as e:
            if attempt == 3:
                raise SystemExit(f"FAILED to download {url}: {e}")
            time.sleep(5 * (attempt + 1))
    with open(path, "rb") as f:
        got = hashlib.file_digest(f, "sha256").hexdigest()
    if got != want:
        raise SystemExit(f"FAILED: the sum of {url} is {got} and should be {want}")
    return path


def big_source():
    """A program that is always the same, for the compiler to work on."""
    r, out = random.Random(7), ["#include <stddef.h>\nstruct s { int a, b; double d; struct s *n; };"]
    for i in range(30):
        cases = "".join(f"case {c}: x = x * {r.randrange(3, 99)} + (p ? p->a : {c}); break;" for c in range(12))
        back = f"f{r.randrange(i)}(p, x & 7)" if i else "x"
        out.append(f"int f{i}(struct s *p, int x) {{ int v[32]; double e = x; for (int i = 0; i < 32; i++) v[i] = x ^ (i * {r.randrange(1, 999)});"
                   f"for (; p; p = p->n) {{ switch (x & 15) {{ {cases} default: x += v[x & 31]; }} e += p->d * x; p->b = (int)e; }}"
                   f"for (int i = 1; i < 32; i++) x += v[i] * v[i - 1]; return x + {back}; }}")
    return "\n".join(out)


def inside(root, *cmd):
    """In a changed root, with mounts that go away by themselves."""
    script = 'r=$1; shift; mount -t proc proc "$r/proc" && mount --bind /dev "$r/dev" && mount -t tmpfs tmp "$r/tmp" && exec chroot "$r" "$@"'
    return ["unshare", "-m", "sh", "-c", script, "sh", root, *cmd]


def prepare(what):
    os.makedirs(DIR, exist_ok=True)
    if what in ("iso", "iso-x86", "iso-arm"):
        fetch(f"alpine{what[3:]}.iso")
        return
    x86, arm = f"{DIR}/x86", f"{DIR}/arm"
    packages = ["gcc", "musl-dev", "openssl"]
    for root in (x86, arm):
        os.makedirs(root)
        run("tar", "-xzf", fetch(os.path.basename(root) + ".tar.gz"), "-C", root)
    shutil.copy("/etc/resolv.conf", f"{x86}/etc/resolv.conf")
    run(*inside(x86, "apk", "add", "-q", *packages))
    # The apk of this processor fills the other root too. It checks the signatures of both.
    os.rename(arm, f"{x86}/other")
    try:
        run(*inside(x86, "apk", "--root", "/other", "--arch", "aarch64", "--no-scripts", "-q", "add", *packages))
    finally:
        os.rename(f"{x86}/other", arm)
    for root, cc, more in ((x86, "gcc", []), (arm, "aarch64-linux-gnu-gcc", ["-mbranch-protection=standard"])):
        os.makedirs(f"{root}/trial")
        run(cc, "-O2", "-Wall", "-static", "-pthread", *more, f"{HERE}/work.c", "-o", f"{root}/trial/work")
        if root == arm:
            run(cc, "-O2", "-Wall", "-static", f"{HERE}/exact.c", f"{HERE}/exact.S", "-o", f"{root}/trial/exact")
        shutil.copy(f"{HERE}/guest.sh", f"{root}/trial/guest.sh")
        os.chmod(f"{root}/trial/guest.sh", 0o755)
        open(f"{root}/trial/big.c", "w").write(big_source())
        image(root)
    for name in ("arm-4k", "arm-64k", "x86-4k"):
        with tempfile.TemporaryDirectory(dir=DIR) as t:
            run("dpkg-deb", "-x", fetch(f"{name}.deb"), t)
            kernel, = (f for f in os.listdir(f"{t}/boot") if f.startswith("vmlinuz"))
            shutil.move(f"{t}/boot/{kernel}", f"{DIR}/{name}.kernel")


def image(root):
    with open(f"{root}.img", "wb") as f:
        f.truncate(1536 << 20)
    run("mkfs.ext4", "-q", "-F", "-d", root, f"{root}.img")


def command(v):
    arm = v["arch"] == "arm"
    qemu = v["qemu"] or ("qemu-system-aarch64" if arm else "qemu-system-x86_64")
    machine = ("virt" if arm else "q35") + v["machine"]
    c = [qemu, "-accel", v["accel"], "-cpu", v["cpu"], "-smp", str(v["smp"]), "-m", str(v["mem"]),
         "-nodefaults", "-display", "none", "-monitor", "none", "-serial", "stdio", "-no-reboot"]
    if v["pin"]:
        c += ["-name", "trial,debug-threads=on"]
    if v["huge"]:
        c += ["-object", f"memory-backend-memfd,id=ram,size={v['mem']}M,hugetlb=on,prealloc=on"]
        machine += ",memory-backend=ram"
    c += ["-machine", machine]
    if v["how"] == "iso":
        shutil.copy("/usr/share/AAVMF/AAVMF_VARS.fd", f"{DIR}/vars.fd")
        return c + ["-drive", "if=pflash,format=raw,readonly=on,file=/usr/share/AAVMF/AAVMF_CODE.fd",
                    "-drive", f"if=pflash,format=raw,file={DIR}/vars.fd",
                    "-drive", f"if=none,id=iso,format=raw,readonly=on,file={DIR}/alpine.iso", *(x for d in v["disc"].split(";") for x in ("-device", d)), *v["more"].split()]
    trial, more = f"{v['sets']},{v['smp']},{SECONDS},/dev/vdb", ""
    c += ["-drive", f"if=none,id=root,format=raw,snapshot=on,file={DIR}/{v['arch']}.img", "-device", "virtio-blk-pci,drive=root"]
    if v["sets"] == "disk":
        c += ["-drive", f"if=none,id=data,format=raw,file={DIR}/drive.raw,{v['disk']}" if v["disk"] else
              "if=none,id=data,driver=null-co,size=1G,read-zeroes=on"]
        c += ["-object", "iothread,id=io"] if v["iothread"] else []
        c += ["-device", "virtio-blk-pci,drive=data" + (",iothread=io" if v["iothread"] else "")]
    if v["net"]:
        user = v["net"] == "user"
        c += ["-netdev", "user,id=net" if user else f"tap,id=net,ifname={TAP},script=no,downscript=no,vhost={'on' if v['net'] == 'vhost' else 'off'}",
              "-device", "virtio-net-pci,netdev=net,romfile="]
        trial += f",{'10.0.2.2' if user else NODE},{PORT}"
        more = f" address={'10.0.2.15/24' if user else '192.0.2.2/30'}"
    return c + ["-kernel", f"{DIR}/{v['arch']}-{v['pages']}.kernel", "-append",
                f"root=/dev/vda rw quiet loglevel=1 panic=-1 console={'ttyAMA0' if arm else 'ttyS0'} init=/trial/guest.sh trial={trial}{more}{v['boot']}"]


class Where:
    """In which processors of the node the two of the guest are: put there, or only looked at."""
    def __init__(self, pin, pid):
        self.pin, self.pid, self.same, self.looks, self.put = pin, pid, 0, 0, pin == "free"
        self.cores = {}
        for c in os.sched_getaffinity(0):
            self.cores[c] = read(f"/sys/devices/system/cpu/cpu{c}/topology/thread_siblings_list", str(c))

    def threads(self):
        found = []
        for t in os.listdir(f"/proc/{self.pid}/task"):
            if re.match(r"CPU \d+/TCG", read(f"/proc/{self.pid}/task/{t}/comm")):
                found.append(int(t))
        return sorted(found)

    def look(self):
        threads = self.threads()
        if len(threads) != 2:
            return
        if not self.put:
            groups = {}
            for c, core in sorted(self.cores.items()):
                groups.setdefault(core, []).append(c)
            pairs = [g[:2] for g in groups.values() if len(g) > 1] if self.pin == "same core" else [[g[0] for g in groups.values()][:2]]
            if not pairs or len(pairs[0]) < 2:
                raise SystemExit(f"FAILED: this computer has no {self.pin}: {self.cores}")
            for t, c in zip(threads, pairs[0]):
                os.sched_setaffinity(t, {c})
            self.put = True
        now = [read(f"/proc/{self.pid}/task/{t}/stat").rpartition(")")[2].split() for t in threads]
        if all(len(s) > 36 and s[0] == "R" for s in now):
            self.looks += 1
            self.same += self.cores.get(int(now[0][36])) == self.cores.get(int(now[1][36]))


def translator(user=None):
    """Who runs the programs for ARM of the node from now on, or nobody."""
    if os.path.exists(f"{BINFMT}/{TAP}"):
        open(f"{BINFMT}/{TAP}", "w").write("-1")
    if user:
        magic = r"\x7fELF\x02\x01\x01" + r"\x00" * 9 + r"\x02\x00\xb7\x00"
        mask = r"\xff" * 7 + r"\x00" + r"\xff" * 8 + r"\xfe\xff\xff\xff"
        open(f"{BINFMT}/register", "w").write(f":{TAP}:M::{magic}:{mask}:{user}:F")


def once(v, limit=420):
    """One run: what it measured, and what it said besides."""
    env = dict(os.environ)
    first = "FINISHED"
    if v["how"] in ("guest", "iso"):
        cmd = command(v)
        first = "login:" if v["how"] == "iso" else first
    else:
        root = f"{DIR}/{v['arch']}"
        if v["how"] == "programs":
            user = v["qemu"] or shutil.which("qemu-aarch64-static") or shutil.which("qemu-aarch64")
            if not user:
                raise SystemExit("FAILED: qemu-aarch64 is not installed")
            translator(user)
        cmd = ["taskset", "-c", f"0-{v['smp'] - 1}", *inside(root, "/trial/guest.sh", v["sets"], str(v["smp"]), str(SECONDS))]
        env["QEMU_CPU"] = v["cpu"]
    began, text, found = time.time(), "", {}
    p = subprocess.Popen(cmd, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, env=env)
    where = Where(v["pin"], p.pid) if v["pin"] else None
    try:
        while time.time() - began < limit:
            if where and "READY" in text and "atomic-all" not in text:
                where.look()
            if not select.select([p.stdout], [], [], 0.05 if where else 1)[0]:
                continue
            more = os.read(p.stdout.fileno(), 65536)
            if not more:
                break
            text += more.decode(errors="replace").replace("\r", "")
            if "READY" in text and "start" not in found:
                found["start"] = (time.time() - began, "s")
            if first in text:
                if v["how"] == "iso":
                    found["login"] = (time.time() - began, "s")
                    p.terminate()
                break
        p.wait(20)
    except subprocess.TimeoutExpired:
        pass
    finally:
        if p.poll() is None:
            p.kill()
        p.wait()
        p.stdout.close()
    for name, value, unit in re.findall(r"^R (\S+) ([\d.]+) (.+)$", text, re.M):
        found[name] = (float(value), unit)
    if first not in text:
        return {}, f"did not finish in {time.time() - began:.0f} s: " + " / ".join(text.strip().split("\n")[-6:])[-900:]
    if where:
        print(f"  both at work in the same core of the node: {where.same} of {where.looks} looks", flush=True)
    said = [l for l in text.split("\n") if v["how"] != "iso" and l.strip() and not l.startswith(("R ", "READY", "FINISHED"))]
    return found, " / ".join(said)[:900]


class Needs:
    """What some variants need from the node, which is given back at the end."""
    def __init__(self, variants):
        self.undo, self.variants = [], variants

    def __enter__(self):
        try:
            self.take()
        except BaseException:
            self.__exit__()
            raise

    def take(self):
        l = list(self.variants.values())
        if any(v["huge"] for v in l):
            path = "/proc/sys/vm/nr_hugepages"
            before = read(path)
            self.undo.append(lambda: open(path, "w").write(before))
            open(path, "w").write(str(int(before) + BASE["mem"] // 2 + 16))
        if any(v["sets"] == "disk" for v in l):
            self.undo.append(lambda: os.remove(f"{DIR}/drive.raw"))
            block = os.urandom(1 << 20)
            with open(f"{DIR}/drive.raw", "wb") as f:
                for _ in range(1024):
                    f.write(block)
                os.fsync(f.fileno())
        if any(v["net"] for v in l):
            server = subprocess.Popen([f"{DIR}/x86/trial/work", "serve", str(PORT)])
            self.undo.append(lambda: (server.terminate(), server.wait()))
        if any(v["net"] in ("tap", "vhost") for v in l):
            subprocess.run(["modprobe", "vhost_net"])
            run("ip", "tuntap", "add", TAP, "mode", "tap")
            self.undo.append(lambda: run("ip", "link", "del", TAP))
            run("ip", "addr", "add", f"{NODE}/30", "dev", TAP)
            run("ip", "link", "set", TAP, "up")
        if any(v["how"] == "programs" for v in l):
            if not os.path.exists(f"{BINFMT}/register"):
                run("mount", "-t", "binfmt_misc", "binfmt_misc", BINFMT)
            self.undo.append(translator)

    def __exit__(self, *_):
        for f in reversed(self.undo):
            try:
                f()
            except Exception as e:
                print("could not undo:", e, flush=True)


def number(x):
    return f"{x:,.0f}" if x >= 100 else f"{x:.1f}" if x >= 10 else f"{x:.2f}"


def times_faster(x):
    return f"{x:.2f}" if x >= 0.1 else f"{x:.4f}"


def table(group, times, names, results):
    """The first variant in its units, and the others as times faster than it, each with its extremes."""
    base, *others = names
    metrics = [m for n in names for m in results[n]]
    out = [f"### {group}: {times} times each", "", "| | " + " | ".join(names) + " |", "|---" * (len(names) + 1) + "|"]
    means = {n: [] for n in others}
    for m in dict.fromkeys(metrics):
        a = [x for x, _ in results[base].get(m, [])]
        unit = next(results[n][m][0][1] for n in names if m in results[n])
        row = [f"{m} ({unit})", f"{number(statistics.median(a))} ({number(min(a))} to {number(max(a))})" if a else "-"]
        for n in others:
            b = [x for x, _ in results[n].get(m, [])]
            if not a or not b:
                row.append(f"{number(statistics.median(b))} {unit}" if b else "-")
                continue
            # Of what is measured in seconds, less is better.
            faster = (lambda x: statistics.median(a) / x) if unit == "s" else (lambda x: x / statistics.median(a))
            r = sorted(map(faster, b))
            means[n].append(statistics.median(r))
            noise = min(b) <= max(a) and min(a) <= max(b)
            row.append(f"x{times_faster(statistics.median(r))} ({times_faster(r[0])} to {times_faster(r[-1])})" + (" ~" if noise else ""))
        out.append("| " + " | ".join(row) + " |")
    if any(means.values()):
        out.append("| geometric mean | x1 | " + " | ".join(f"x{times_faster(statistics.geometric_mean(means[n]))}" if means[n] else "-" for n in others) + " |")
    return "\n".join(out + ["", "xN: so many times faster than the first column; ~: the extremes overlap, so it may be only noise.", ""])


def main(group, times):
    variants = dict(GROUPS[group])
    only = os.environ.get("OXHIVE_TRIAL_ONLY")
    variants = {n: {**BASE, **v} for n, v in variants.items() if not only or n in only.split(";")}
    print("node:", re.search(r"model name\s*: (.*)", read("/proc/cpuinfo"))[1], "with", os.cpu_count(), "processors,",
          read("/proc/meminfo").split("\n")[0], "\nkernel:", os.uname().release,
          "\nhuge pages:", read("/sys/kernel/mm/transparent_hugepage/enabled"))
    for q in dict.fromkeys(v["qemu"] or "qemu-system-aarch64" for v in variants.values()):
        print(q, output(q, "--version").split("\n")[0])
    results, notes, broken = {n: {} for n in variants}, {}, {}
    with Needs(variants):
        for t in range(times):
            order = list(variants)
            order = order[t % len(order):] + order[:t % len(order)]
            for n in order:
                if broken.get(n, 0) > 1:
                    continue
                found, said = once(variants[n])
                if not found:
                    broken[n] = broken.get(n, 0) + 1
                    print(f"{n}: {said}", flush=True)
                    continue
                notes.setdefault(n, said)
                for m, x in found.items():
                    results[n].setdefault(m, []).append(x)
                print(f"{t + 1} {n}:", ", ".join(f"{m} {number(x)}" for m, (x, _) in found.items()), flush=True)
    for n, said in notes.items():
        print(f"{n} said: {said}")
    for n, v in variants.items():
        print(f"{n} is", " ".join(command(v)) if v["how"] in ("guest", "iso") else v["how"])
    text = table(group, times, list(variants), results)
    print("\n" + text, flush=True)
    if "GITHUB_STEP_SUMMARY" in os.environ:
        with open(os.environ["GITHUB_STEP_SUMMARY"], "a") as f:
            f.write(f"{os.environ.get('OXHIVE_TRIAL_TITLE', '')}\n\n{text}\n")
    if broken:
        raise SystemExit(f"FAILED at least once: {broken}")


if __name__ == "__main__":
    if len(sys.argv) < 3 or sys.argv[1] not in ("prepare", "run") or (sys.argv[1] == "run" and (len(sys.argv) < 4 or sys.argv[3] not in GROUPS)):
        raise SystemExit(__doc__)
    DIR, PORT = os.path.abspath(sys.argv[2]), 5999
    if sys.argv[1] == "prepare":
        prepare(sys.argv[3] if len(sys.argv) > 3 else "")
    else:
        main(sys.argv[3], int(sys.argv[4]) if len(sys.argv) > 4 else 5)
