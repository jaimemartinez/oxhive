#!/usr/bin/env python3
"""The memory that a guest gives back, with a real Linux inside that then wants more than what it has left.

sudo unshare -m memory.py PROGRAM IMAGE USER [QEMU]

PROGRAM is oxhive-vm. IMAGE is a disk of a cloud, with cloud-init, Python and an SSH server, as those of Ubuntu and
Debian. USER runs the machine and has to be able to open /dev/kvm. QEMU is the folder of its programs, if they are not
the ones of the computer. It needs cloud-localds, 8 GiB of memory and about 30 minutes. The node only looks short to the
program: what the rest of the computer has is not touched.
"""
import glob, http.client, json, os, pwd, re, shutil, signal, socket, subprocess, sys, tempfile, time

PROGRAM, IMAGE, USER = os.path.abspath(sys.argv[1]), os.path.abspath(sys.argv[2]), sys.argv[3]
if os.readlink("/proc/self/ns/mnt") == os.readlink("/proc/1/ns/mnt"):
    sys.exit("Only with mounts of its own: sudo unshare -m")
if len(sys.argv) > 4:
    os.environ["PATH"] = os.path.abspath(sys.argv[4]) + ":" + os.environ["PATH"]
who = pwd.getpwnam(USER)
DIR = tempfile.mkdtemp(prefix="oxhive-memory-")
os.chmod(DIR, 0o755)
DATA, SEED, INFO = f"{DIR}/data", f"{DIR}/seed", f"{DIR}/meminfo"
os.mkdir(DATA, 0o700), os.mkdir(SEED)
os.chown(DATA, who.pw_uid, who.pw_gid)
I, MIB, bad = 320, 3072, 0
begun = time.time()
real = open("/proc/meminfo").read()
total = int(re.search(r"MemTotal:\s+(\d+)", real)[1])


def node(share):
    """What the program sees as available, as a part of all of it."""
    with open(INFO, "r+" if os.path.exists(INFO) else "w") as f:
        f.write(re.sub(r"(MemAvailable:\s+)\d+", lambda m: m[1] + str(int(total * share)), real))
        f.truncate()


node(0.5)
subprocess.run(["mount", "--bind", INFO, "/proc/meminfo"], check=True)


def check(ok, *what):
    global bad
    bad += not ok
    print("ok  " if ok else "FAIL", *what, flush=True)


def sh(command):
    r = subprocess.run(command, shell=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
    if r.returncode:
        raise SystemExit(f"{command}: {r.stdout}")
    return r.stdout.strip()


class Oxhive:
    cookie = process = password = None

    def start(self):
        with socket.socket() as s:
            s.bind(("127.0.0.1", 0))
            self.port = s.getsockname()[1]
        self.cookie = None
        self.process = subprocess.Popen(["setpriv", "--reuid", str(who.pw_uid), "--regid", str(who.pw_gid), "--init-groups", "env", f"HOME={DIR}", "OXHIVE_NET=/nowhere",
                                         PROGRAM, "--data", DATA, "serve", "--listen", f"127.0.0.1:{self.port}"], stdin=subprocess.DEVNULL, stdout=open(f"{DIR}/log", "a"), stderr=subprocess.STDOUT)
        for _ in range(150):
            found = re.search(r"Password: (\S+)", open(f"{DIR}/log").read())
            self.password = found[1] if found else None
            if self.password and self.call("POST", "/login", {"user": "admin", "password": self.password})[0] == 200:
                return
            time.sleep(0.2)
        raise SystemExit("it did not start")

    def stop(self):
        """The machine goes on."""
        self.process.terminate()
        self.process.wait(30)

    def again(self):
        if self.process.poll() is None:
            self.stop()
        self.start()

    def call(self, method, path, body=None):
        c = http.client.HTTPConnection("127.0.0.1", self.port, timeout=60)
        try:
            c.request(method, "/api" + path, body and json.dumps(body), {"x-oxhive": "1", "content-type": "application/json", **({"cookie": self.cookie} if self.cookie else {})})
            r = c.getresponse()
            text = r.read().decode()
        except OSError as e:
            return 0, str(e)
        self.cookie = (r.getheader("set-cookie") or self.cookie or "").split(";")[0]
        return r.status, json.loads(text) if text[:1] in ("{", "[") else text

    def task(self, method, path, body=None):
        s, v = self.call(method, path, body)
        if s != 202:
            raise SystemExit(f"{method} {path}: {s} {v}")
        while True:
            t = self.call("GET", f"/tasks/{v['task']}")[1]
            if t["state"] != "running":
                if t["state"] != "ok":
                    raise SystemExit(f"{method} {path}: {t}")
                return
            time.sleep(0.1)

    def vm(self):
        s, v = self.call("GET", f"/vms/{I}")
        if s != 200:
            raise SystemExit(f"the machine is not there: {s} {v}")
        return v


USER_DATA = """#cloud-config
write_files:
 - path: /hog.py
   content: |
    import mmap,sys,time
    n=int(sys.argv[1])<<20; m=mmap.mmap(-1,n,flags=mmap.MAP_PRIVATE|mmap.MAP_ANONYMOUS|0x8000)
    for at in range(0,n,4096): m[at]=1
    time.sleep(3); sys.exit(0 if all(m[at]==1 for at in range(0,n,4096)) else 7)
 - path: /w.py
   content: |
    import time,os,subprocess,sys,threading
    lines=[]
    def d(): return dict((l.split(':')[0],int(l.split()[1])>>10) for l in open('/proc/meminfo'))
    def oom(): return [int(l.split()[1]) for l in open('/proc/vmstat') if l.startswith('oom_kill ')][0]
    def say(*a):
        m=d(); lines.append(' '.join(map(str,a))+' oom %d free %d available %d cached %d'%(oom(),m['MemFree'],m['MemAvailable'],m['Cached']))
        b=('\\n'.join(lines)+'\\nEND').encode(); f=os.open('/dev/vdb',os.O_RDWR|os.O_SYNC); os.pwrite(f,b.ljust(65536,b'\\0'),512<<20); os.close(f)
    def clock(c):
        t=time.time(); r=subprocess.run(c,shell=True,capture_output=True).returncode; return time.time()-t if r==0 else 999
    LS='ls -l /usr/bin'; SSH='ssh -i /k -o StrictHostKeyChecking=no -o BatchMode=yes root@127.0.0.1 true'
    os.system("ssh-keygen -q -t ed25519 -N '' -f /k; mkdir -p /root/.ssh; cat /k.pub > /root/.ssh/authorized_keys; systemctl start ssh"); clock(SSH)
    def hog(n,each):
        t=time.time(); ps=[subprocess.Popen([sys.executable,'/hog.py',str(n//each)]) for _ in range(each)]; low=9999; slow={LS:[],SSH:[]}
        def watch(c):
            while any(p.poll() is None for p in ps): slow[c].append(clock(c)); time.sleep(.5)
        ws=[threading.Thread(target=watch,args=(c,)) for c in slow]; [w.start() for w in ws]
        while any(p.poll() is None for p in ps): low=min(low,d()['MemAvailable']); time.sleep(.1)
        took=time.time()-t-3; [w.join() for w in ws]
        return 'took %d in %.1fs with %d, results %s, least available %d, ls worst %.1fs of %d, ssh worst %.1fs of %d,'%(n,took,each,[p.returncode for p in ps],low,max(slow[LS]),len(slow[LS]),max(slow[SSH]),len(slow[SSH]))
    def cache(): os.system('dd if=/dev/zero of=/big bs=1M count=1300 2>/dev/null; sync')
    cache(); say('plain',hog(2200,2)); cache(); say('cached')
    for name,each in (('one',1),('two',2),('alone',2)):
        while d()['MemAvailable']>1250: time.sleep(1)
        say(name,'low'); time.sleep(20); r=hog(d()['MemAvailable']+1200,each); say(name,r)
        while d()['MemAvailable']<2000: time.sleep(1)
        if name!='alone': say(name+'-again',hog(2200,each))
        cache(); say(name,'rested')
    time.sleep(270); say('plain2',hog(2200,2)); time.sleep(5); say('control',hog(4400,2))
    while True: time.sleep(5); say('now')
runcmd:
 - [sh,-c,"python3 /w.py &"]
"""


def process():
    return json.load(open(f"{DATA}/vms/{I}/runtime.json"))["pid"]


def look():
    """What it is without, what its system has available and what its process has, in MiB."""
    share = oxhive.vm()["share"]
    gone, available = (None if share.get(k) is None else share[k] >> 20 for k in ("memory_returned", "memory_available"))
    rss = int(re.search(r"VmRSS:\s+(\d+)", open(f"/proc/{process()}/status").read())[1]) >> 10
    print(f"  {time.time() - begun:5.0f} s: without {gone}, available {available}, its process {rss}", flush=True)
    return gone, available, rss


def rests(what):
    """What Oxhive and the process of the machine use while nobody asks for anything, as a part of one processor."""
    def used(pid):
        # The name may have spaces.
        f = open(f"/proc/{pid}/stat").read().rsplit(")", 1)[1].split()
        return (int(f[11]) + int(f[12])) / os.sysconf("SC_CLK_TCK")
    all_, start = (oxhive.process.pid, process()), time.time()
    before = [used(p) for p in all_]
    time.sleep(60)
    parts = [100 * (used(p) - b) / (time.time() - start) for p, b in zip(all_, before)]
    print(f"at rest, {what}: Oxhive {parts[0]:.2f} % of a processor, the machine {parts[1]:.2f} %", flush=True)


def until(what, test, limit, every=3):
    start = time.time()
    while True:
        r = look()
        if test(r):
            check(True, what, f"{time.time() - start:.0f} s")
            return r
        if time.time() - start > limit:
            check(False, what, "not in", limit, "s", r)
            return r
        time.sleep(every)


def disks():
    return sorted(d for d in glob.glob(f"{DATA}/vms/{I}/*") if d.endswith((".qcow2", ".raw", ".img")))


def lines():
    """What the guest wrote in its second disk."""
    sh(f"qemu-img convert -U -O raw {disks()[1]} {SEED}/written")
    with open(f"{SEED}/written", "rb") as f:
        f.seek(512 << 20)
        return f.read(65536).split(b"END")[0].decode(errors="replace").splitlines()


def wrote(name, limit=240):
    start = time.time()
    while time.time() - start < limit:
        found = [l for l in lines() if l.startswith(name)]
        if found:
            return found[-1]
        time.sleep(3)
    return "nothing"


oxhive = Oxhive()
try:
    print(sh("qemu-system-x86_64 --version | head -1"), flush=True)
    oxhive.start()
    settings = {"name": "memory", "cores": 2, "memory_mib": MIB, "networks": [{"mode": "user", "forwards": []}], "resources": {"importance": "background"}}
    oxhive.task("POST", "/vms", {"id": I, "settings": settings, "disks": [{"size_gib": 6, "bus": "virtio"}, {"size_gib": 1, "bus": "virtio"}]})
    check(oxhive.vm()["settings"].get("give_back") is True, "a new machine gives its memory back")
    open(f"{SEED}/user", "w").write(USER_DATA)
    open(f"{SEED}/meta", "w").write("instance-id: memory\n")
    system, seed = disks()
    sh(f"cd {SEED}; cloud-localds seed user meta; qemu-img convert -O qcow2 {IMAGE} {system}; qemu-img resize -q {system} 6G; qemu-img convert -O qcow2 seed {seed}; qemu-img resize -q {seed} 1G")
    oxhive.task("POST", f"/vms/{I}/power/start")
    start = time.time()
    while time.time() - start < 15 and not oxhive.vm()["share"].get("memory_silent"):
        time.sleep(1)
    check(oxhive.vm()["share"].get("memory_silent"), "before its system starts it is said that it does not answer")
    until("its system answers", lambda r: r[1] is not None, 180)
    print(wrote("cached", 600), flush=True)
    time.sleep(10)
    rests("with nothing taken")
    for name in ("one", "two", "alone"):
        print("==", name, flush=True)
        node(0.5)
        # One that was short is left alone for 10 minutes, or until Oxhive starts again.
        oxhive.again()
        time.sleep(8)
        before = look()
        node(0.05)
        r = until("half of it is asked for", lambda r: r[0] >= 1500, 150)
        check(r[0] <= MIB // 2, "and no more than half", r[0])
        time.sleep(3)
        r = look()
        check(r[2] <= MIB // 2 + 150 and r[2] <= before[2], "its process has no more than what it was left with", before[2], "->", r[2])
        if name == "alone":
            oxhive.stop()
            print("Oxhive is stopped", flush=True)
            text = wrote("alone took", 400)
            oxhive.again()
        else:
            until("all of it is back", lambda r: r[0] == 0, 200, 0.5)
            text = wrote(f"{name} took", 400)
        check("results [0]," in text or "results [0, 0]," in text, "the program had all that it wanted:", text)
        check(" oom 0 " in text, "and Linux ended nothing")
        if name == "one":
            worst, start = 0, time.time()
            while time.time() - start < 60:
                worst = max(worst, look()[0])
                time.sleep(6)
            check(worst == 0, "it is left alone although the node is short", worst)
            text = wrote(f"{name}-again took", 400)
            check(" oom 0 " in text and ("results [0]," in text or "results [0, 0]," in text), "and once more as soon as it has it back:", text)
        node(0.5)
        print(wrote(f"{name} rested"), flush=True)
    print("== with 2560 MiB guaranteed", flush=True)
    oxhive.task("PUT", f"/vms/{I}", {**oxhive.vm()["settings"], "resources": {"importance": "normal", "memory_guaranteed": 2560}})
    node(0.05)
    oxhive.again()
    until("it is asked down to what was guaranteed", lambda r: r[0] >= 500, 120)
    time.sleep(20)
    r = look()
    check(500 <= r[0] <= MIB - 2560, "and never below", r[0])
    oxhive.again()
    time.sleep(8)
    r = look()
    check(r[0] >= 500, "what it was without is known after Oxhive starts again", r[0])
    time.sleep(10)
    rests("with 512 MiB taken")
    r = look()
    check(r[0] >= 500, "and it is still without them", r[0])
    node(0.5)
    until("when the node has enough, it has all of it back", lambda r: r[0] == 0, 120)
    text = wrote("control", 900)
    check(text != "nothing" and " oom 0 " not in text, "one that wants more than the whole machine is ended, and it is seen:", text)
    print("== what its system wrote", *lines(), sep="\n    ", flush=True)
finally:
    try:
        os.kill(process(), signal.SIGKILL)
    except (OSError, ValueError):
        pass
    if oxhive.process and oxhive.process.poll() is None:
        oxhive.stop()
    log = [l for l in open(f"{DIR}/log").read().splitlines() if "arning" in l or "panic" in l] if os.path.exists(f"{DIR}/log") else []
    print("== said by Oxhive", *log[:10], sep="\n    ")
    subprocess.run(["umount", "/proc/meminfo"])
    shutil.rmtree(DIR, ignore_errors=True)
print(bad, "failed")
sys.exit(1 if bad else 0)
