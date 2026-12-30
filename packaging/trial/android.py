#!/usr/bin/env python3
"""An Android made for virtual machines, started as Oxhive starts a machine: what is in it, how long it takes and how many pictures it gives.

    android.py --work DIR look FILE.zip            what is inside, without starting it
    android.py --work DIR speed FILE.zip NAME...   each way of drawing, by its name in WAYS
    android.py --work DIR --dex FILE phone FILE.zip APK...   what packaging/phone does inside, through the console of the machine
    android.py --work DIR --dex FILE arm FILE.zip TRANSLATOR.tar.gz APK...   the same with the translator, and applications that only have code of ARM

Only for a server that is thrown away: it needs root, and adb without a key inside the machine that it starts."""
import argparse, json, os, re, socket, struct, subprocess, sys, threading, time, zipfile

WAYS = {
    "default": {},
    "llvmpipe": {"grub_android_default": "advancedoptions-virtio_common>android-virtio_common-mesaswrast"},
    "vulkan": {"android_hwui_renderer": "skiavk"},
    "llvmpipe-vulkan": {"android_hwui_renderer": "skiavk", "grub_android_default": "advancedoptions-virtio_common>android-virtio_common-mesaswrast"},
}
SCREEN = (1280, 720)


def say(*a):
    print(*a, flush=True)


def sh(cmd, check=True, timeout=900):
    r = subprocess.run(cmd, shell=isinstance(cmd, str), stdout=subprocess.PIPE, stderr=subprocess.STDOUT, timeout=timeout)
    out = r.stdout.decode(errors="replace").strip()
    if check and r.returncode:
        raise SystemExit(f"{cmd}: {r.returncode}\n{out}")
    return out


class Screen(threading.Thread):
    """Someone who looks at the machine through the same door as Oxhive. Counts what changes, and points with a finger."""

    def __init__(self, path):
        super().__init__(daemon=True)
        self.s = socket.socket(socket.AF_UNIX)
        self.s.connect(path)
        self.f = self.s.makefile("rb")
        self.f.read(12)
        self.s.sendall(b"RFB 003.008\n")
        self.s.sendall(bytes([1])) if 1 in self.f.read(self.f.read(1)[0]) else None
        self.f.read(4)
        self.s.sendall(b"\1")
        self.w, self.h = struct.unpack(">HH", self.f.read(4))
        self.f.read(16)
        self.f.read(struct.unpack(">I", self.f.read(4))[0])
        self.s.sendall(struct.pack(">BxHii", 2, 2, 0, -223))
        self.px = bytearray(self.w * self.h * 4)
        self.seen = []
        self.lock = threading.Lock()
        self.ask(0)
        self.start()

    def ask(self, only_new=1):
        self.s.sendall(struct.pack(">BBHHHH", 3, only_new, 0, 0, self.w, self.h))

    def run(self):
        while (k := self.f.read(1)):
            if k == b"\0":
                n = struct.unpack(">xH", self.f.read(3))[0]
                points, full = 0, False
                for _ in range(n):
                    x, y, w, h, e = struct.unpack(">HHHHi", self.f.read(12))
                    if e == -223:
                        self.w, self.h, self.px, full = w, h, bytearray(w * h * 4), True
                        continue
                    b = self.f.read(w * h * 4)
                    with self.lock:
                        for r in range(h):
                            at = ((y + r) * self.w + x) * 4
                            self.px[at:at + w * 4] = b[r * w * 4:(r + 1) * w * 4]
                    points += w * h
                self.seen.append((time.monotonic(), points))
                self.ask(0 if full else 1)
            elif k == b"\1":
                self.f.read(struct.unpack(">xHH", self.f.read(5))[1] * 6)
            elif k == b"\3":
                self.f.read(struct.unpack(">3xI", self.f.read(7))[0])

    def point(self, down, x, y):
        self.s.sendall(struct.pack(">BBHH", 5, down, int(x * self.w / SCREEN[0]), int(y * self.h / SCREEN[1])))

    def drag(self, a, b, seconds):
        self.point(0, *a)
        n = max(2, int(seconds * 60))
        for i in range(n + 1):
            self.point(1, a[0] + (b[0] - a[0]) * i / n, a[1] + (b[1] - a[1]) * i / n)
            time.sleep(seconds / n)
        self.point(0, *b)

    def tap(self, x, y):
        self.point(1, x, y)
        time.sleep(0.08)
        self.point(0, x, y)

    def save(self, path):
        from PIL import Image
        with self.lock:
            Image.frombytes("RGB", (self.w, self.h), bytes(self.px), "raw", "BGRX").save(path)

    def rate(self, since):
        """Pictures in each second in which something moved, and the part of the screen that changed in each."""
        t = [(a, p) for a, p in self.seen if a >= since]
        if len(t) < 2:
            return 0, 0
        moving = sum(min(b[0] - a[0], 0.25) for a, b in zip(t, t[1:]))
        return len(t) / (time.monotonic() - since), (len(t) - 1) / moving


class Machine:
    def __init__(self, work, name, arch="x86_64", cores=4, memory=4096, tcg=False):
        self.work, self.name = work, name
        d = self.d = f"{work}/{name}"
        os.makedirs(d, exist_ok=True)
        disks = [f"{work}/{arch}/vda.img", f"{work}/{arch}/vdb.qcow2"]
        if arch == "x86_64":
            sh(f"cp /usr/share/OVMF/OVMF_VARS_4M.fd {d}/vars.fd")
            head = ["qemu-system-x86_64", "-machine", "q35,accel=kvm", "-cpu", "max,vmx=off,svm=off", "-vga", "virtio",
                    "-drive", "if=pflash,format=raw,readonly=on,file=/usr/share/OVMF/OVMF_CODE_4M.fd", "-drive", f"if=pflash,format=raw,file={d}/vars.fd"]
        else:
            sh(f"cp /usr/share/AAVMF/AAVMF_VARS.fd {d}/vars.fd")
            head = ["qemu-system-aarch64", "-machine", "virt", "-accel", "tcg,thread=multi", "-cpu", "max,pauth-impdef=on", "-device", "virtio-gpu-pci",
                    "-drive", "if=pflash,format=raw,readonly=on,file=/usr/share/AAVMF/AAVMF_CODE.fd", "-drive", f"if=pflash,format=raw,file={d}/vars.fd"]
        for i, f in enumerate(disks):
            head += ["-drive", f"file={f},if=none,id=d{i},format={'raw' if f.endswith('img') else 'qcow2'},cache=writeback,discard=unmap,detect-zeroes=unmap",
                     "-device", f"virtio-blk-pci,drive=d{i},serial=disk{i}" + (",bootindex=0" if i == 0 else "")]
        self.port = 15555
        self.args = head + ["-nodefaults", "-smp", str(cores), "-m", str(memory), "-device", "qemu-xhci", "-device", "usb-tablet", "-device", "usb-kbd",
            "-device", "ich9-intel-hda", "-device", "hda-output,audiodev=a", "-audiodev", "none,id=a", "-device", "virtio-rng-pci",
            "-netdev", f"user,id=n,hostfwd=tcp:127.0.0.1:{self.port}-:5555", "-device", "virtio-net-pci,netdev=n",
            "-device", "virtio-serial-pci,max_ports=16", "-chardev", f"socket,id=h0,path={d}/hvc0,server=on,wait=off,logfile={d}/hvc0.log", "-device", "virtconsole,chardev=h0",
            "-chardev", f"file,id=h1,path={d}/hvc1.log", "-device", "virtconsole,chardev=h1", "-serial", f"file:{d}/serial.log",
            "-vnc", f"unix:{d}/vnc,key-delay-ms=0", "-qmp", f"unix:{d}/qmp,server=on,wait=off"]
        self.t0 = time.monotonic()
        self.p = subprocess.Popen(self.args, stdout=open(f"{d}/qemu.log", "wb"), stderr=subprocess.STDOUT)
        for _ in range(100):
            if os.path.exists(f"{d}/qmp") and os.path.exists(f"{d}/vnc"):
                break
            time.sleep(0.1)
        time.sleep(0.5)
        self.q = socket.socket(socket.AF_UNIX)
        self.q.connect(f"{d}/qmp")
        self.qf = self.q.makefile("rb")
        self.qf.readline()
        self.qmp("qmp_capabilities")
        self.screen = Screen(f"{d}/vnc")

    def qmp(self, what, **a):
        self.q.sendall(json.dumps({"execute": what, "arguments": a}).encode() + b"\n")
        while True:
            r = json.loads(self.qf.readline())
            if "return" in r or "error" in r:
                return r

    def key(self, *codes):
        self.qmp("send-key", keys=[{"type": "qcode", "data": c} for c in codes])

    def adb(self, cmd, timeout=120):
        try:
            r = subprocess.run(["/usr/bin/adb", "-s", f"127.0.0.1:{self.port}", "shell", cmd], stdout=subprocess.PIPE, stderr=subprocess.STDOUT, timeout=timeout)
            return r.stdout.decode(errors="replace").strip()
        except subprocess.TimeoutExpired:
            return "(no answer)"

    def ready(self, most=600):
        """Seconds until it says that it has started."""
        while time.monotonic() - self.t0 < most and self.p.poll() is None:
            sh(["/usr/bin/adb", "connect", f"127.0.0.1:{self.port}"], check=False)
            if self.adb("getprop sys.boot_completed", 20) == "1":
                return round(time.monotonic() - self.t0, 1)
            sh(["/usr/bin/adb", "disconnect"], check=False)
            time.sleep(1)
        return None

    def picture(self, name):
        self.screen.save(f"{self.work}/screens/{self.name}-{name}.png")

    def used(self):
        f = open(f"/proc/{self.p.pid}/stat").read().rsplit(")", 1)[1].split()
        return (int(f[11]) + int(f[12])) / os.sysconf("SC_CLK_TCK")

    def stop(self):
        self.qmp("quit")
        self.p.wait(30)


def unpack(work, file, arch):
    """The two disks of a file for UTM; the first one raw, to be able to look in it."""
    d = f"{work}/{arch}"
    if os.path.exists(f"{d}/vda.img"):
        return d
    os.makedirs(d, exist_ok=True)
    t = time.monotonic()
    with zipfile.ZipFile(file) as z:
        for i in z.infolist():
            say(f"  {i.filename} {i.file_size} ({i.compress_size} in the file, way {i.compress_type})")
            if i.filename.endswith(("vda.qcow2", "vdb.qcow2")):
                with z.open(i) as a, open(f"{d}/{os.path.basename(i.filename)}", "wb") as b:
                    while (c := a.read(1 << 20)):
                        b.write(c)
    say(sh(f"qemu-img info {d}/vda.qcow2; qemu-img info {d}/vdb.qcow2"))
    sh(f"qemu-img convert -O raw {d}/vda.qcow2 {d}/vda.img && rm {d}/vda.qcow2")
    say(f"unpacked in {time.monotonic() - t:.0f} s")
    return d


def grub(work, arch, **change):
    """What its own menu reads when it starts: the same that its settings page would write."""
    d = f"{work}/{arch}/vda.img"
    where = f"{d}@@{int(re.search(r'^ +9 +([0-9]+)', sh(f'sgdisk -p {d}'), re.M)[1]) * 512}"
    sh(f"mcopy -no -i {where} ::/grubenv /tmp/grubenv")
    b = open("/tmp/grubenv", "rb").read()
    lines = dict(l.split("=", 1) for l in b.decode().split("\n")[1:] if "=" in l)
    lines.update(change)
    new = ("# GRUB Environment Block\n" + "".join(f"{k}={v}\n" for k, v in sorted(lines.items()))).encode()
    assert len(new) <= len(b) == 1024, (len(new), len(b))
    open("/tmp/grubenv", "wb").write(new.ljust(1024, b"#"))
    sh(f"mcopy -no -i {where} /tmp/grubenv ::/grubenv")


def look(work, arch):
    d = f"{work}/{arch}"
    loop = sh(f"losetup -Pf --show {d}/vda.img; udevadm settle")
    say(sh(f"sgdisk -p {loop}; lsblk -f {loop}", check=False))
    os.makedirs("/mnt/a", exist_ok=True)
    for n in (1, 5, 8, 9):
        say(f"--- partition {n}", sh(f"mount -o ro {loop}p{n} /mnt/a && (find /mnt/a -type f | head -60; cat /mnt/a/grubenv; umount /mnt/a)", check=False)[:6000])
    say(sh(f"mount -o ro {loop}p1 /mnt/a && (cat /mnt/a/boot/grub/grub.cfg | sed -n '/menuentry/,$p' | head -260; umount /mnt/a)", check=False))
    # The logical volumes of Android: liblp, metadata of version 10.
    f = open(f"{loop}p2", "rb")
    f.seek(12288)
    h = f.read(65536)
    size, tables = struct.unpack_from("<I", h, 8)[0], struct.unpack_from("<I", h, 44)[0]
    desc = [struct.unpack_from("<III", h, 80 + 12 * i) for i in range(4)]
    say("volumes", hex(struct.unpack_from("<I", h)[0]), size, tables, desc)
    row = lambda k, i: h[size + desc[k][0] + i * desc[k][2]:][:desc[k][2]]
    names = {}
    for i in range(desc[0][1]):
        n, _, first, count, _ = struct.unpack("<36sIIII", row(0, i))
        n = n.rstrip(b"\0").decode()
        table, at = "", 0
        for e in range(first, first + count):
            sectors, kind, data, _ = struct.unpack("<QIQI", row(1, e))
            table += f"{at} {sectors} " + (f"linear {loop}p2 {data}\n" if kind == 0 else "zero\n")
            at += sectors
        say("volume", n, at * 512, table.strip().replace("\n", " | "))
        if at:
            subprocess.run(["dmsetup", "create", "--readonly", f"a-{n}"], input=table.encode(), check=True)
            names[n] = f"/dev/mapper/a-{n}"
    for n, dev in names.items():
        m = f"/mnt/{n}"
        os.makedirs(m, exist_ok=True)
        say("---", n, sh(f"blkid {dev}; mount -o ro {dev} {m} 2>&1 || fsck.erofs --extract={m} {dev} 2>&1 | tail -2; df -h {m} | tail -1; ls {m} | head -60", check=False))
    say(sh("for f in /mnt/*/build.prop /mnt/*/*/build.prop /mnt/*/etc/build.prop /mnt/*/etc/prop.default; do [ -f $f ] && echo \"=== $f\" && grep -v '^#' $f | grep .; done", check=False)[:40000])
    say("=== firmware", sh("find /mnt/vendor/firmware /mnt/vendor/lib*/firmware /mnt/system/system/etc/firmware 2>/dev/null | head -300; du -sh /mnt/vendor/firmware", check=False))
    say("=== applications", sh("find /mnt -name '*.apk' | grep -v /overlay/ | xargs ls -s | sort -k2", check=False))
    say("=== translators", sh("find /mnt | grep -iE 'houdini|ndk_translation|berberis|digitalis|nativebridge|native_bridge|binfmt' | head -40; ls /mnt/system/system/lib64 | grep -c .; ls -d /mnt/system/system/lib /mnt/system/system/lib64", check=False))
    say("=== drawing", sh("find /mnt -path '*lib*' | grep -iE 'swiftshader|pastel|angle|mesa|gallium|vulkan|hwcomposer|gralloc|minigbm|gbm' | head -80; ls -la /mnt/*/apex | head -120", check=False))
    say("=== starts", sh("find /mnt -name '*.rc' | xargs grep -lE 'console|adb|swiftshader|graphics|low_perf|nobootanim|zram' | while read f; do echo \"== $f\"; grep -v '^#' \"$f\"; done", check=False)[:60000])
    say("=== text of licences and closed parts", sh("find /mnt -iname '*notice*' -o -iname '*licen*' | head -20; find /mnt -name '*.so' | grep -iE 'widevine|dolby|qti|qcom|nvidia|gms|google' | head", check=False))
    say("=== the kernel", sh(f"strings {loop}p6 | grep -m3 'Linux version'; strings {loop}p11 | grep -E 'androidboot|console=' | head -20", check=False))
    sh("umount " + " ".join(f"/mnt/{n}" for n in names) + "; " + "; ".join(f"dmsetup remove a-{n}" for n in names) + f"; losetup -d {loop}", check=False)


INSIDE = """getprop | grep -iE 'debugg|secure|bootstate|hwui|vulkan|egl|graphics|renderengine|surface_flinger|debug.sf|density|abi|native.bridge|low_ram|build.type|version.release|adb|dalvik.vm.(heap|isa|dex)'
wm size; wm density; id; getenforce; ls -la /dev/hvc* /dev/vport* /dev/ttyS* /dev/input; ps -AZ -o LABEL,USER,NAME | grep -iE 'console|sh$|surfaceflinger|composer|adbd'
cat /proc/cmdline; cat /proc/bootconfig; free -m; df -h /data; nproc; uname -a; cat /sys/power/state /sys/power/mem_sleep
cat /sys/class/drm/card0*/modes | head -30; cat /sys/module/virtio_gpu/parameters/*
settings list global; settings list secure; settings list system
pm list packages; dumpsys input | grep -A25 -iE 'tablet|keyboard' | head -150
cmd clipboard help; cmd statusbar help | head -40; cmd uimode help | head; cat /proc/asound/cards; ip addr; getprop | grep -i dns"""


def scenes(m):
    """Pictures in each second while a finger moves the same things, seen from outside and as its own screen program counts them."""
    s, out = m.screen, {}

    def one(name, act, seconds=8):
        m.adb("dumpsys SurfaceFlinger --timestats -disable -clear -enable")
        time.sleep(1)
        since, used = time.monotonic(), m.used()
        while time.monotonic() - since < seconds:
            act()
        (all_, moving), cpu = s.rate(since), (m.used() - used) / (time.monotonic() - since)
        stats = m.adb("dumpsys SurfaceFlinger --timestats -dump -maxlayers 3")
        own = re.findall(r"^(?:totalFrames|averageFPS|missedFrames|clientCompositionFrames|layerName) = .*", stats, re.M)
        out[name] = (round(all_, 1), round(moving, 1), round(cpu, 2))
        say(f"  {m.name} {name}: {all_:.1f} pictures/s seen, {moving:.1f} while it moves, {cpu:.2f} processors | " + "; ".join(own)[:420])
        m.picture(name)

    def fling():
        s.drag((900, 640), (900, 130), 0.3)
        time.sleep(0.25)
        s.drag((900, 130), (900, 640), 0.3)
        time.sleep(0.25)

    m.key("esc")
    m.adb("input keyevent HOME")
    time.sleep(3)
    m.picture("home")
    one("drawer", lambda: (s.drag((640, 600), (640, 80), 0.3), time.sleep(0.4), s.drag((640, 100), (640, 700), 0.3), time.sleep(0.4)))
    m.adb("am start -W -a android.settings.SETTINGS")
    time.sleep(3)
    one("list", fling)
    one("slowly", lambda: (s.drag((900, 640), (900, 200), 2), s.drag((900, 200), (900, 640), 2)))
    m.adb("input keyevent HOME")
    time.sleep(1)
    one("shade", lambda: (s.drag((300, 2), (300, 500), 0.3), time.sleep(0.4), s.drag((300, 600), (300, 20), 0.3), time.sleep(0.4)))
    return out


def speed(work, arch, ways, cores, tcg):
    os.makedirs(f"{work}/screens", exist_ok=True)
    table = []
    for n, way in enumerate(ways):
        env = dict(android_insecure_adb="1", grub_timeout="1", android_lcd_density="", **{"grub_android_default": "0", "android_hwui_renderer": "", **WAYS[way]})
        if arch == "x86_64":
            env["kms_display_resolution"] = "%dx%d" % SCREEN
        grub(work, arch, **env)
        m = Machine(work, way if arch == "x86_64" else "arm-" + way, arch, cores)
        try:
            for i in range(6):
                time.sleep(4)
                m.picture(f"start{i}")
            t = m.ready(3000 if tcg else 400)
            say(f"{m.name}: started after {t} s")
            m.picture("started")
            if t is None:
                say(sh(f"tail -c 3000 {m.d}/serial.log", check=False))
                continue
            sh(["/usr/bin/adb", "-s", f"127.0.0.1:{m.port}", "root"], check=False)
            time.sleep(3)
            sh(["/usr/bin/adb", "connect", f"127.0.0.1:{m.port}"], check=False)
            if n == 0:
                time.sleep(15)
                m.picture("first")
                with open(f"{work}/screens/{m.name}-inside.txt", "w") as f:
                    for line in INSIDE.split("\n"):
                        f.write(f"$ {line}\n{m.adb(line)}\n\n")
                m.adb("settings put global device_provisioned 1; settings put secure user_setup_complete 1; pm disable-user --user 0 org.lineageos.setupwizard; settings put system screen_off_timeout 2147483647; svc power stayon true")
            with open(f"{work}/screens/{m.name}-drawing.txt", "w") as f:
                f.write(m.adb("getprop | grep -iE 'hwui|egl|vulkan|graphics|renderengine'; dumpsys SurfaceFlinger; dumpsys gfxinfo; top -b -n1 -m 25"))
            time.sleep(20 if not tcg else 60)
            say("  processor:", m.adb("time sh -c 'head -c 134217728 /dev/zero | sha256sum'; time sh -c 'i=0; while [ $i -lt 200000 ]; do i=$((i+1)); done'", 600).replace("\n", " "))
            for app in ("com.android.settings/.Settings", "org.lineageos.jelly/.MainActivity", "com.android.calculator2/.Calculator"):
                m.adb("am force-stop " + app.split("/")[0])
                say("  open", app, re.findall(r"TotalTime: \d+|Error.*", m.adb("am start -W -n " + app, 300)))
                time.sleep(2)
            table.append((way, t, scenes(m)))
            if n == 0 and not tcg:
                keys(m)
        finally:
            m.stop()
    say(json.dumps(table, indent=1))


def keys(m):
    """Which keys do what the three buttons of a phone do, and what the button of the machine does."""
    front = lambda: re.findall(r"topResumedActivity=.*? u0 (\S+)", m.adb("dumpsys activity activities"))[:1]
    for name, codes in {"back-esc": ["esc"], "back-ac": ["ac_back"], "home-ac": ["ac_home"], "home-meta": ["meta_l"], "home-meta-ret": ["meta_l", "ret"], "recent-meta-tab": ["meta_l", "tab"], "back-meta": ["meta_l", "backspace"], "recent-alt-tab": ["alt", "tab"]}.items():
        m.adb("am start -W -n com.android.settings/.Settings")
        time.sleep(2)
        r = m.qmp("send-key", keys=[{"type": "qcode", "data": c} for c in codes])
        time.sleep(2.5)
        say(f"  key {name}: {front()} {r.get('error', '')}")
        m.picture(f"key-{name}")
        m.adb("input keyevent HOME")
        time.sleep(1)
    m.qmp("system_powerdown")
    time.sleep(6)
    m.picture("power")
    say("  after its button:", m.adb("dumpsys power | grep -E 'mWakefulness='"), m.p.poll())
    m.adb("input keyevent WAKEUP")
    time.sleep(2)
    # The console that is not a network.
    c = socket.socket(socket.AF_UNIX)
    c.connect(f"{m.d}/hvc0")
    c.settimeout(3)
    c.sendall(b"\nid; ls -la /data/local/tmp; getprop ro.debuggable; stty -a\n")
    got = b""
    try:
        while (b := c.recv(4096)):
            got += b
    except TimeoutError:
        pass
    say("  console:", got.decode(errors="replace"))
    say("  suspend:", m.adb("cat /sys/power/state; dumpsys suspend_control_internal | head -5"))
    m.adb("nohup sh -c 'sleep 1; svc power shutdown' >/dev/null 2>&1 &", 10)
    t = time.monotonic()
    while m.p.poll() is None and time.monotonic() - t < 60:
        time.sleep(0.5)
    say(f"  svc power shutdown: {m.p.poll()} after {time.monotonic() - t:.0f} s")
    if m.p.poll() is not None:
        m.stop = lambda: None


def patch(work, arch):
    """What manager/android.rs changes in the image, here in the raw one: words of the same length, each in the only place where it is."""
    import mmap
    with open(f"{work}/{arch}/vda.img", "r+b") as f, mmap.mmap(f.fileno(), 0) as m:
        old = b"""persist.pcc.audit_mode.enabled=0
persist.pcc.audit_mode.max_log_files=10
persist.pcc.audit_mode.max_log_file_size_kb=10240
persist.pcc.audit_mode.batching.enabled=1
persist.pcc.audit_mode.batching.max_batch_size=100
persist.pcc.audit_mode.batching.flush_time_ms=10000
"""
        new = b"ro.setupwizard.mode=DISABLED\npersist.sys.timezone=Europe/Madrid\n"
        for was, now in ((b"\non init && property:ro.debuggable=1\n    start console\n", b"\non property:sys.boot_completed=1   \n    start console\n"), (b"\nservice.adb.tcp.port=5555\n", b"\nservice.adb.tcp.port=0001\n"),
                         (b"\nro.product.locale=en-US\n", b"\nro.product.locale=es-ES\n"), (old, new + b"#" * (len(old) - len(new) - 1) + b"\n")):
            at, t = m.find(was), time.monotonic()
            again = m.find(was, at + 1)
            say(f"patch {was[:40]!r}: {at} {again}, {time.monotonic() - t:.1f} s")
            if at < 0:
                k = 0
                while (k := m.find(b"start console", k + 1)) > 0:
                    say(k, m[k - 200:k + 60])
            assert at > 0 and again < 0 or b"locale" in was, "it is not there once"
            assert len(was) == len(now)
            for k in (at, again):
                if k > 0:
                    m[k:k + len(was)] = now


class Phone:
    """The other side of packaging/phone, as src/screen/phone.rs is."""

    def __init__(self, m, dex):
        self.m, self.dex, self.heard = m, dex, []

    def connect(self, most=300):
        t = time.monotonic()
        self.s = socket.socket(socket.AF_UNIX)
        self.s.connect(f"{self.m.d}/hvc0")
        while time.monotonic() - t < most:
            self.s.sendall(b"\n" * 2100)
            if self.wait(b"READY-1", b"\nset +o emacs +o vi; stty -echo; export TMPDIR=/data/local/tmp; echo READY-$(getprop sys.boot_completed)\n", 5):
                break
        else:
            raise SystemExit("no shell")
        say(f"  shell after {time.monotonic() - self.m.t0:.1f} s of the machine")
        import base64
        t = time.monotonic()
        body = base64.encodebytes(self.dex).decode()
        self.wait(b"SENT-", ("base64 -d >/data/local/tmp/oxhive.dex <<'E'\n" + body + "E\necho SENT-$(sha256sum </data/local/tmp/oxhive.dex)\n").encode(), 30)
        say("  sent:", self.got[-90:], f"{time.monotonic() - t:.1f} s")
        self.wait(b"BEGUN-", open(BEGIN, "rb").read() + b"\necho BEGUN-$?\n", 60)
        say(f"  begun: {time.monotonic() - t:.1f} s", self.got[-60:])

    def wait(self, what, send, seconds):
        self.got = b""
        self.s.sendall(send)
        self.s.settimeout(1)
        t = time.monotonic()
        while time.monotonic() - t < seconds:
            try:
                self.got += self.s.recv(65536)
            except TimeoutError:
                continue
            if what in self.got and self.got[self.got.rindex(what):].count(b"\n"):
                return True
        return False

    def shell(self, cmd, seconds=60):
        self.wait(b"DONE-", f"{cmd}; echo DONE-$?\n".encode(), seconds)
        return self.got.decode(errors="replace").replace("console:/ $ ", "").strip()

    def begin(self):
        t = time.monotonic()
        ok = self.wait(b"OXHIVE-PHONE-1\n", b"stty raw -echo; CLASSPATH=/data/local/tmp/oxhive.dex app_process / Phone 2>/data/local/tmp/oxhive.log; stty sane\n", 30)
        say(f"  helper: {ok} after {time.monotonic() - t:.1f} s", "" if ok else self.got[-400:])
        self.buf = self.got[self.got.rindex(b"OXHIVE-PHONE-1\n") + 15:] if ok else b""
        threading.Thread(target=self.hear, daemon=True).start()
        self.say(6, struct.pack("<II", 1, 0))
        time.sleep(1)
        say("  heard", self.heard)

    def hear(self):
        self.s.settimeout(None)
        while (b := self.read()):
            self.buf += b
            while len(self.buf) >= 8 and len(self.buf) >= 8 + (n := struct.unpack("<I", self.buf[4:8])[0]):
                c, self.buf = self.buf[8:8 + n], self.buf[8 + n:]
                self.heard.append((round(time.monotonic() - self.m.t0, 2), struct.unpack("<I", c[4:8])[0], c[20:]))

    def read(self):
        try:
            return self.s.recv(65536)
        except OSError:
            return b""

    def say(self, kind, body):
        m = struct.pack("<IIQI", 1, kind, 0, len(body)) + body
        self.s.sendall(b"".join(struct.pack("<II", 1, len(c)) + c for c in (m[i:i + 2048] for i in range(0, len(m), 2048))))

    def file(self, name, data, most=120):
        del self.heard[:]
        t = time.monotonic()
        self.say(10, struct.pack("<I", 7) + f"[vdagent-file-xfer]\nname={name}\nsize={len(data)}\n\0".encode())
        while not self.heard and time.monotonic() - t < 10:
            time.sleep(0.05)
        for i in range(0, len(data), 65536):
            self.say(12, struct.pack("<IQ", 7, len(data[i:i + 65536])) + data[i:i + 65536])
        sent = time.monotonic() - t
        while len(self.heard) < 2 and time.monotonic() - t < most:
            time.sleep(0.1)
        say(f"  file {name} of {len(data)} bytes: sent in {sent:.1f} s, ended in {time.monotonic() - t:.1f} s, {self.heard}")

    def leave(self):
        # Closing alone leaves it open for the thread that reads from it.
        self.s.shutdown(socket.SHUT_RDWR)
        self.s.close()


BEGIN = os.path.join(os.path.dirname(os.path.abspath(__file__)), "../../crates/oxhive-vm/src/screen/phone/begin.sh")


def phone(work, arch, dex, apks):
    os.makedirs(f"{work}/screens", exist_ok=True)
    patch(work, arch)
    grub(work, arch, android_insecure_adb="0", grub_timeout="0", quiet="1", android_lcd_density="160", kms_display_resolution="1280x720", **WAYS["llvmpipe"])
    m = Machine(work, "phone", arch)
    front = lambda p: p.shell("dumpsys activity activities | grep topResumedActivity")
    try:
        p = Phone(m, open(dex, "rb").read())
        p.connect()
        m.picture("begun")
        time.sleep(10)
        m.picture("home")
        say(p.shell("getprop ro.debuggable; getprop ro.adb.secure; getprop service.adb.tcp.port; getprop ro.setupwizard.mode; getprop persist.sys.locale; getprop ro.product.locale; getprop persist.sys.timezone; date; settings get global adb_enabled; ss -ltn; getenforce; ps -A | grep -E 'adbd|setupwizard'"))
        say("  adb from outside:", sh(["/usr/bin/adb", "connect", f"127.0.0.1:{m.port}"], check=False), sh(["/usr/bin/adb", "devices"], check=False))
        p.begin()
        for name, code in {"home": 3, "recents": 187, "back": 4}.items():
            p.say(1001, struct.pack("<I", code))
            time.sleep(3)
            m.picture("button-" + name)
        p.leave()
        # Whoever comes after finds the shell again, or the helper that is still there.
        p.connect(60)
        say(p.shell("cat /data/local/tmp/oxhive.log"))
        say(p.shell("am start -a android.settings.SETTINGS"), front(p))
        p.begin()
        time.sleep(2)
        for name, code in {"back": 4, "recents": 187}.items():
            p.say(1001, struct.pack("<I", code))
            time.sleep(3)
            m.picture("settings-" + name)
        # A finger goes up its list, and two at once.
        def fingers(*at):
            p.say(1005, struct.pack("<q", int(time.monotonic() * 1000)) + bytes([len(at)]) + b"".join(struct.pack("<BHH", n, int(x * 65535), int(y * 65535)) for n, (x, y) in enumerate(at)))
        for i in range(30):
            fingers((0.15, 0.85 - i * 0.02))
            time.sleep(1 / 60)
        fingers()
        time.sleep(1.5)
        m.picture("finger")
        fingers((0.3, 0.5), (0.6, 0.5))
        time.sleep(0.1)
        fingers()
        p.say(1003, struct.pack("<i", 1))
        time.sleep(4)
        m.picture("turned")
        say("  heard", p.heard)
        p.say(1003, struct.pack("<i", 0))
        time.sleep(3)
        # A text with what no keyboard has, both ways.
        p.leave()
        p.connect(60)
        say(p.shell("am start -a android.intent.action.VIEW -d 'content://contacts/people' ; am start -a android.intent.action.INSERT -t vnd.android.cursor.dir/event; am start -a android.settings.SETTINGS"))
        time.sleep(3)
        m.screen.tap(640, 130)
        time.sleep(3)
        m.picture("search")
        p.begin()
        p.say(1002, "abc ñandú €".encode())
        time.sleep(3)
        m.picture("written")
        del p.heard[:]
        p.say(4, struct.pack("<II", 0, 1) + "Güell çà ñ 日本".encode())
        time.sleep(1)
        p.say(8, struct.pack("<II", 0, 1))
        time.sleep(1)
        p.say(1001, struct.pack("<I", 279))
        time.sleep(2)
        m.picture("pasted")
        say("  clipboard", [(a, b, c.decode(errors="replace")) for a, b, c in p.heard])
        p.file("letra ñ.bin", os.urandom(50_000_000))
        for a in apks:
            p.file(os.path.basename(a), open(a, "rb").read())
        p.leave()
        p.connect(60)
        say(p.shell("cat /data/local/tmp/oxhive.log; ls -la /sdcard/Download /data/local/tmp; pm list packages -3; settings list global | grep -E 'anim|blur|oxhive|provis'"))
        for a in apks:
            say(p.shell("x=$(pm list packages -3 | head -1 | cut -d: -f2); monkey -p $x 1"))
        time.sleep(8)
        m.picture("app")
        p.begin()
        t = time.monotonic()
        p.say(1004, b"")
        while m.p.poll() is None and time.monotonic() - t < 60:
            time.sleep(0.2)
        say(f"  off: {m.p.poll()} after {time.monotonic() - t:.1f} s")
        if m.p.poll() is not None:
            m.stop = lambda: None
    finally:
        m.picture("last")
        m.stop()


SYSTEM = (1462272, 8192)
"""Where the volume `system` of that image begins inside of the partition of all of them, in sectors, and the space that is let be."""


def with_arm(work, arch, bundle):
    """Puts the translator of ARM in the volume `system`, as its own list of files says, without mounting anything."""
    import glob, tarfile
    d, at = f"{work}/{arch}/vda.img", f"{work}/translator"
    os.makedirs(at, exist_ok=True)
    with tarfile.open(bundle) as t:
        t.extractall(at, filter="data")
    root = glob.glob(f"{at}/*/system")[0]
    first = int(re.search(r"^\s*2\s+(\d+)", sh(f"sgdisk -p {d}"), re.M)[1])
    where = f"{d}?offset={(first + SYSTEM[0]) * 512}"
    debugfs = lambda *c: sh(["debugfs", "-R", " ".join(c), where], check=False)
    say(debugfs("stats")[:1500])
    say(debugfs("ls -l /system"), debugfs("ea_get /system/lib64/libc++.so security.selinux"), debugfs("ea_get /system/lib64 security.selinux"), debugfs("stat /system/lib64/libc++.so"), debugfs("stat /system/bin"))
    debugfs(f"dump /system/build.prop {at}/build.prop")
    text = open(f"{at}/build.prop").read()
    assert text.count("\nro.dalvik.vm.native.bridge=0\n") == 1
    text = text.replace("\nro.dalvik.vm.native.bridge=0\n", "\nro.dalvik.vm.native.bridge=libberberis_arm64.so\nro.dalvik.vm.isa.arm64=x86_64\nro.enable.native.bridge.exec=1\n"
        "ro.product.product.cpu.abilist=x86_64,arm64-v8a\nro.product.product.cpu.abilist64=x86_64,arm64-v8a\n")
    open(f"{at}/build.prop", "w").write(text)
    orders, kinds = ["rm /system/build.prop", f"write {at}/build.prop /system/build.prop"], {"file": "u:object_r:system_file:s0", "lib": "u:object_r:system_lib_file:s0"}
    done = [("/system/build.prop", "file", 0o100600)]
    for k, v in kinds.items():
        open(f"{at}/{k}", "wb").write(v.encode() + b"\0")
    for folder, inner, files in os.walk(root):
        there = "/system" + folder[len(root):]
        kind = "lib" if there.startswith("/system/lib64") else "file"
        if debugfs(f"stat {there}").count("File not found"):
            orders.append(f"mkdir {there}")
            done.append((there, kind, 0o40755))
        for f in files:
            orders.append(f"write {folder}/{f} {there}/{f}")
            done.append((f"{there}/{f}", kind, 0o100755 if there.startswith("/system/bin") else 0o100644))
    for f, kind, mode in done:
        orders += [f"sif {f} mode 0{mode:o}", f"sif {f} uid 0", f"sif {f} gid {2000 if '/bin/' in f else 0}", f"ea_set -f {at}/{kind} {f} security.selinux"]
    open(f"{at}/orders", "w").write("\n".join(orders) + "\n")
    t = time.monotonic()
    said = sh(["debugfs", "-w", "-f", f"{at}/orders", where], check=False)
    bad = [l for l in said.split("\n") if l and not l.startswith(("debugfs:", "Allocated inode"))]
    say(f"translator put in {time.monotonic() - t:.1f} s: {len(done)} files", bad[:20])
    say(debugfs("ls -l /system/lib64/arm64")[:600], debugfs("ea_get /system/lib64/arm64/libc.so security.selinux"), debugfs("stats")[-900:])
    say(sh(f"dd if={d} of={at}/check.img bs=1M iflag=skip_bytes,count_bytes skip={(first + SYSTEM[0]) * 512} count=1099493376 status=none; e2fsck -fn {at}/check.img; rm {at}/check.img", check=False)[-1500:])


def arm(work, arch, dex, bundle, apks):
    """Applications that only have code of ARM, with a translator."""
    os.makedirs(f"{work}/screens", exist_ok=True)
    with_arm(work, arch, bundle)
    patch(work, arch)
    for permissive in ("0", "1"):
        grub(work, arch, android_insecure_adb="0", grub_timeout="0", quiet="1", android_lcd_density="160", kms_display_resolution="1280x720", android_selinux_permissive=permissive, **WAYS["llvmpipe"])
        m = Machine(work, "arm" + ("-permissive" if permissive == "1" else ""), arch)
        try:
            p, worked = Phone(m, open(dex, "rb").read()), 0
            p.connect()
            time.sleep(10)
            m.picture("home")
            say(p.shell("getprop | grep -E 'native.bridge|abilist|isa.arm'; getenforce; ls /proc/sys/fs/binfmt_misc; logcat -d | grep -iE 'berberis|nativebridge|native_bridge' | head -40"))
            say("  a program of ARM alone:", p.shell("/system/bin/arm64/linker64 --help 2>&1 | head -3"))
            for a in apks:
                name = os.path.basename(a)[:-4]
                p.begin()
                p.file(name + ".apk", open(a, "rb").read())
                p.leave()
                p.connect(60)
                pkg = name.rsplit("_", 1)[0]
                p.shell("logcat -c")
                said = p.shell(f"x=$(cmd package resolve-activity --brief -c android.intent.category.LAUNCHER {pkg} | tail -1); am start -W -n $x", 90)
                say(f"== {name}:", re.findall(r"(?:Status|TotalTime|LaunchState|Error).*", said))
                time.sleep(12)
                m.picture(name)
                say("  translated:", p.shell(f"n=$(pidof {pkg}); echo pid $n; cat /proc/$n/maps 2>/dev/null | grep -c memfd:exec; dumpsys activity activities | grep topResumedActivity; run-as {pkg} sh -c 'cat /proc/'$n'/maps' 2>&1 | grep -cE 'memfd:exec|berberis'"))
                bad = p.shell("logcat -d | grep -E 'FATAL|F DEBUG|avc: +denied|UnsatisfiedLink|berberis' | head -40")
                say(bad)
                used, t = m.used(), time.monotonic()
                m.screen.tap(640, 400)
                time.sleep(5)
                say(f"  processors used: {(m.used() - used) / (time.monotonic() - t):.2f}")
                m.picture(name + "-touched")
                worked += f"{pkg}/" in p.shell("dumpsys activity activities | grep topResumedActivity")
                p.shell(f"am force-stop {pkg}")
            say(f"{m.name}: {worked} of {len(apks)} stayed open")
        finally:
            m.picture("last")
            m.stop()
        if worked == len(apks):
            break


def main():
    a = argparse.ArgumentParser()
    a.add_argument("--work", required=True)
    a.add_argument("--arch", default="x86_64")
    a.add_argument("--cores", type=int, default=4)
    a.add_argument("--dex")
    a.add_argument("do", choices=["look", "speed", "phone", "arm"])
    a.add_argument("file")
    a.add_argument("ways", nargs="*")
    a = a.parse_args()
    unpack(a.work, a.file, a.arch)
    if a.do == "look":
        look(a.work, a.arch)
    elif a.do == "phone":
        phone(a.work, a.arch, a.dex, a.ways)
    elif a.do == "arm":
        arm(a.work, a.arch, a.dex, a.ways[0], a.ways[1:])
    else:
        speed(a.work, a.arch, a.ways or list(WAYS), a.cores, a.arch != "x86_64")


if __name__ == "__main__":
    main()
