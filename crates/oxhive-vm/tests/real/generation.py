#!/usr/bin/env python3
"""What a real Linux is told when its machine was put back in time, is a copy, or only goes on, also between two versions.

generation.py NEW OLD IMAGE [moves]

NEW and OLD are the programs oxhive-vm of this version and of one from before it told anything. IMAGE is a disk of a cloud
with cloud-init, Python and Linux 5.18 or later, as that of Debian 13. It needs /dev/kvm, cloud-localds and no root.
With `moves`, only the part between the two versions.

The guest says by its network, every second: which start it is (boot_id), the number in its memory where the tables of ACPI
say, how many times its kernel has said that it began its random numbers again for this, and the UUID of its computer: none
if it is all zeros, as in a machine from before it had one.
"""
import glob, http.client, json, os, re, shutil, signal, socket, subprocess, sys, tempfile, threading, time
NEW, OLD, IMAGE = map(os.path.abspath, sys.argv[1:4])
DIR = tempfile.mkdtemp(prefix="oxhive-generation-")
I, bad, heard = 330, 0, []


def check(ok, *what):
    global bad
    bad += not ok
    print("ok  " if ok else "FAIL", *what, flush=True)


def free():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


ear = socket.create_server(("127.0.0.1", 0))


def listen():
    while True:
        c = ear.accept()[0]
        try:
            c.settimeout(5)
            heard.append(json.loads(c.makefile().readline()))
        except (OSError, ValueError):
            pass
        c.close()


threading.Thread(target=listen, daemon=True).start()

GUEST = """#cloud-config
write_files:
 - path: /say.py
   content: |
    import glob,json,mmap,os,socket,struct,subprocess,time,uuid
    def number():
        for t in glob.glob('/sys/firmware/acpi/tables/SSDT*'):
            b=open(t,'rb').read(); i=b.find(b'VGIA')
            if b'VMGENID' in b and i>=0:
                at=struct.unpack('<I',b[i+5:i+9])[0]
                f=os.open('/dev/mem',os.O_RDONLY)
                try: m=mmap.mmap(f,4096,mmap.MAP_SHARED,mmap.PROT_READ,offset=at&~4095)
                finally: os.close(f)
                return str(uuid.UUID(bytes_le=m[40:56]))
    # It is switched off without warning.
    os.sync()
    while True:
        try:
            r=lambda p: open(p).read().strip().lower()
            log=subprocess.run(['dmesg'],capture_output=True,text=True).stdout
            try: n=number()
            except Exception as e: n='error '+str(e)
            says={'boot':r('/proc/sys/kernel/random/boot_id'),'number':n,'again':log.count('reseeded due to virtual machine fork'),'uuid':r('/sys/class/dmi/id/product_uuid') if os.path.exists('/sys/class/dmi/id/product_uuid') else None,'kernel':os.uname().release}
            s=socket.create_connection(('10.0.2.2',PORT),3); s.sendall((json.dumps(says)+'\\n').encode()); s.close()
        except Exception: pass
        time.sleep(1)
 - path: /etc/systemd/system/say.service
   content: |
    [Service]
    ExecStart=/usr/bin/python3 /say.py
    Restart=always
    [Install]
    WantedBy=multi-user.target
runcmd:
 - [systemctl, enable, --now, say.service]
""".replace("PORT", str(ear.getsockname()[1]))


class Node:
    def __init__(s, name, program):
        s.name, s.program, s.port, s.link, s.data, s.password = name, program, free(), free(), f"{DIR}/{name}", None
        s.start()

    def start(s):
        s.cookie = None
        s.log = open(f"{DIR}/{s.name}.log", "a")
        s.p = subprocess.Popen([s.program, "--data", s.data, "serve", "--listen", f"127.0.0.1:{s.port}", "--node-listen", f"127.0.0.1:{s.link}"], stdin=subprocess.DEVNULL, stdout=s.log, stderr=subprocess.STDOUT, start_new_session=True)
        for _ in range(150):
            m = re.search(r"Password: (\S+)", open(s.log.name).read())
            s.password = m[1] if m else s.password
            if s.password and s.call("POST", "/login", {"user": "admin", "password": s.password})[0] == 200:
                return
            time.sleep(0.2)
        sys.exit(open(s.log.name).read())

    def again(s, program):
        """The machines go on."""
        s.p.terminate()
        s.p.wait(30)
        s.program = program
        s.start()

    def call(s, m, p, b=None):
        c = http.client.HTTPConnection("127.0.0.1", s.port, timeout=60)
        try:
            c.request(m, "/api" + p, None if b is None else json.dumps(b), {"x-oxhive": "1", "content-type": "application/json", **({"cookie": s.cookie} if s.cookie else {})})
            r = c.getresponse()
            t = r.read().decode()
        except OSError as e:
            return 0, str(e)
        if r.getheader("set-cookie"):
            s.cookie = r.getheader("set-cookie").split(";")[0]
        return r.status, json.loads(t) if t[:1] and t[:1] in "{[" else t

    def task(s, m, p, b=None):
        c, v = s.call(m, p, b)
        if c != 202:
            return "refused", v
        while True:
            t = s.call("GET", f"/tasks/{v['task']}")
            if t[0] != 200:
                print("    asked again:", t, s.p.poll(), flush=True)
                time.sleep(1)
                assert s.p.poll() is None, "Oxhive ended"
                continue
            t = t[1]
            if t["state"] != "running":
                return t["state"], t["message"]
            time.sleep(0.2)

    def do(s, what, p, b=None, m="POST"):
        r = s.task(m, p, b)
        if r[0] != "ok":
            check(False, what, r)
        return r

    def power(s, i, what):
        return s.do(what, f"/vms/{i}/power/{what}")

    def written(s, i, key):
        return json.load(open(f"{s.data}/vms/{i}/config.json")).get(key)


def says(limit=300):
    """What the guest says from now on."""
    time.sleep(3)
    heard.clear()
    start = time.time()
    while len(heard) < 2 and time.time() - start < limit:
        time.sleep(0.5)
    return heard[-1] if heard else {"boot": None, "number": None, "again": None, "uuid": None}


def goes_on(what, now, before):
    check(now["boot"] and all(now[k] == before[k] for k in ("boot", "number", "again", "uuid")), what + ": the same system, told nothing", now)


def put_back(what, now, before, seen):
    check(now["boot"] == before["boot"] and now["number"] and now["number"] not in seen and now["again"] == before["again"] + 1, what + ": told while it runs, and Linux begins its random numbers again", now)
    seen.add(now["number"])


def started(what, now, n, i, seen, new):
    ok = now["number"] and now["number"] == n.written(i, "generation") and (now["number"] not in seen if new else now["number"] in seen)
    check(ok and now["uuid"] == n.written(i, "uuid"), what + (": another number" if new else ": the same number"), now)
    seen.add(now["number"])


A = Node("a", NEW)
B = None
try:
    print(subprocess.run(["qemu-system-x86_64", "--version"], capture_output=True, text=True).stdout.splitlines()[0], flush=True)
    settings = lambda name: {"name": name, "cores": 2, "memory_mib": 1024, "networks": [{"mode": "user", "forwards": []}]}

    def machine(n, i, name):
        n.do("create", "/vms", {"id": i, "settings": settings(name), "disks": [{"size_gib": 4, "bus": "virtio"}, {"size_gib": 1, "bus": "virtio"}]})
        system, seed = sorted(glob.glob(f"{n.data}/vms/{i}/*.qcow2"))[:2]
        open(f"{DIR}/user", "w").write(GUEST)
        open(f"{DIR}/meta", "w").write("instance-id: generation\n")
        # By any address: a copy has another.
        open(f"{DIR}/net", "w").write("version: 2\nethernets:\n  any:\n    match: {name: 'en*'}\n    dhcp4: true\n")
        for c in (["cloud-localds", "-N", f"{DIR}/net", f"{DIR}/seed", f"{DIR}/user", f"{DIR}/meta"], ["qemu-img", "convert", "-O", "qcow2", IMAGE, system], ["qemu-img", "resize", "-q", system, "4G"],
                  ["qemu-img", "convert", "-O", "qcow2", f"{DIR}/seed", seed], ["qemu-img", "resize", "-q", seed, "1G"]):
            subprocess.run(c, check=True)

    machine(A, I, "told")
    seen = set()
    A.power(I, "start")
    first = says(600)
    started("its first start", first, A, I, seen, True)
    check(first["again"] == 0, "and nothing said of being put back")
    if sys.argv[4:] != ["moves"]:
        A.power(I, "stop"), A.power(I, "start")
        now = says()
        started("started again", now, A, I, seen, False)
        check(now["again"] == 0 and now["boot"] != first["boot"], "a start like any other")
        A.again(NEW)
        goes_on("another server", says(), now)
        A.power(I, "suspend"), A.power(I, "start")
        goes_on("suspended", says(), now)
        A.do("snapshot", f"/vms/{I}/snapshots", {"name": "disks"})
        A.do("snapshot", f"/vms/{I}/snapshots", {"name": "memory", "memory": True})
        goes_on("snapshots", says(), now)
        for what in ("back to its memory", "and once more"):
            A.do(what, f"/vms/{I}/snapshots/memory/rollback?memory=true")
            put_back(what, says(), now, seen)
        A.power(I, "stop")
        A.do("rollback", f"/vms/{I}/snapshots/disks/rollback")
        A.power(I, "start")
        started("back to its disks", says(), A, I, seen, True)
        A.power(I, "stop")
        A.do("copy", f"/vms/{I}/clone", {"id": 331, "name": "copy"})
        A.power(331, "start")
        copy = says()
        started("a copy", copy, A, 331, seen, True)
        check(copy["uuid"] != first["uuid"], "and it is another computer")
        A.power(331, "stop")
        A.do("backup", f"/vms/{I}/backups", {})
        backup = A.call("GET", "/backups")[1]
        backup = backup["items"][0]["id"]
        A.do("put back", f"/backups/{backup}/put-back", {"disks": [], "start": False})
        A.power(I, "start")
        now = says()
        started("a backup restored over it", now, A, I, seen, True)
        check(now["uuid"] == first["uuid"], "and it is the same computer")
        A.power(I, "stop")
        A.do("restore", f"/backups/{backup}/restore", {"id": 332})
        A.power(332, "start")
        now = says()
        started("a backup restored as another", now, A, 332, seen, True)
        check(now["uuid"] != first["uuid"], "and it is another computer")
        A.power(332, "stop")
    else:
        A.power(I, "stop")

    print("== with a node of before", flush=True)
    B = Node("b", OLD)
    fa, fb = (n.call("GET", "/nodes")[1]["fingerprint"] for n in (A, B))
    A.call("POST", "/nodes", {"name": "b", "fingerprint": fb, "address": f"127.0.0.1:{B.link}"})
    B.call("POST", "/nodes", {"name": "a", "fingerprint": fa, "address": f"127.0.0.1:{A.link}"})
    time.sleep(8)
    to = lambda f: {"node": f, "disks": "copy"}
    # Another one to move: a machine with snapshots does not.
    first, I = I, 333
    A.do("copy", f"/vms/{first}/clone", {"id": I, "name": "moves"})
    A.power(I, "start")
    now = says()
    started("another copy", now, A, I, seen, True)
    r = A.call("POST", f"/vms/{I}/migrate/check", to(fb))[1]
    check(any("put back in time" in x and "switch the machine off" in x for x in r["reasons"]), "it does not go there while it runs, and it is said why", r["reasons"])
    r = A.task("POST", f"/vms/{I}/migrate", {**to(fb), "lose": True})
    check(r[0] != "ok", "nor accepting it", r)
    goes_on("refused", says(), now)
    A.power(I, "stop")
    r = A.task("POST", f"/vms/{I}/migrate", to(fb))
    check(r[0] != "ok" and "UUID" in str(r[1]), "off, not without accepting what it loses", r)
    A.do("move off", f"/vms/{I}/migrate", {**to(fb), "lose": True})
    B.power(I, "start")
    there = says()
    check(there["boot"] and there["number"] is None and there["uuid"] is None, "there it starts, without the device nor its identity", there)
    B.power(I, "stop")
    B.do("move back", f"/vms/{I}/migrate", to(fa))
    A.power(I, "start")
    back = says()
    started("it comes back", back, A, I, seen, True)
    check(back["uuid"] == now["uuid"], "and it is the same computer again")
    A.power(I, "stop")
    machine(B, 340, "before")
    B.power(340, "start")
    old = says(600)
    check(old["number"] is None and old["again"] == 0, "one made by the one of before", old)
    B.do("move", "/vms/340/migrate", to(fa))
    goes_on("it comes here while it runs", says(), old)
    A.do("move", "/vms/340/migrate", {**to(fb), "lose": True})
    goes_on("and goes back", says(), old)
    B.do("snapshot", "/vms/340/snapshots", {"name": "old", "memory": True})
    print("== and that node is updated", flush=True)
    B.again(NEW)
    goes_on("its machine", says(), old)
    time.sleep(20)
    B.do("back to a memory of the version of before", "/vms/340/snapshots/old/rollback?memory=true")
    now = says()
    check(now["boot"] == old["boot"] and now["number"] is None, "it goes on from it as it was, without the device", now)
    B.power(340, "stop"), B.power(340, "start")
    now, theirs = says(), set()
    started("from its next start it has it", now, B, 340, theirs, True)
    check(now["uuid"] == old["uuid"], "and the computer is the one that it saw before", now["uuid"])
    B.do("move", "/vms/340/migrate", to(fa))
    goes_on("moved while it runs", says(), now)
    check(A.written(340, "generation") == now["number"], "with its number written there too")
    A.power(340, "stop")
    A.do("move off", "/vms/340/migrate", to(fb))
    B.power(340, "start")
    started("moved off", says(), B, 340, theirs, False)
finally:
    for n in filter(None, (A, B)):
        if n.p.poll() is not None:
            check(False, n.name, "ended by itself", n.p.returncode, *open(n.log.name).read().splitlines()[-25:])
        n.p.terminate()
        n.p.wait(30)
        for d in os.listdir(f"{n.data}/vms"):
            try:
                os.kill(json.load(open(f"{n.data}/vms/{d}/runtime.json"))["pid"], signal.SIGKILL)
            except (OSError, ValueError, KeyError):
                pass
        print(f"== {n.name}", *[l for l in open(n.log.name).read().splitlines() if "arning" in l or "panic" in l][:10], sep="\n    ")
    shutil.rmtree(DIR, ignore_errors=True)
print(bad, "failed")
sys.exit(1 if bad else 0)
