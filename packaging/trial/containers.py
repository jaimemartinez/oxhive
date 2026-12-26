#!/usr/bin/env python3
"""Containers in separate servers: what the guide says of them, their servers without power, and one emptied for maintenance.

    sudo packaging/trial/containers.py --throwaway --deb FILE --image debian-13.qcow2 [--work DIR] [PART]...

The servers are virtual ones with a kernel, a drive and a network of their own (servers.py), and their drives lose in a cut part of what
they were not told to keep (forgetful.py). The page is pressed in a real browser (containers.mjs). It needs what those two need, and psql.

  times    how long it waits before starting again one that falls, and when it forgets it; the orderly end; what of its output is kept;
           a terminal that nobody looks at; a full drive; a container against a machine
  copies   what a snapshot, a copy and a backup have and do not have, and the backup restored in another server
  cuts     the power goes while a database confirms what it keeps, and in the middle of each thing that can be done with a container
  lies     the control of the cuts: with a drive that says that it kept what it was told, and did not, a confirmed order has to be missing
  empty    a server with containers is emptied from its page, restarted, and then lost: nothing of its containers starts elsewhere
Without parts, all of them.

FAIL is something that Oxhive did not do well. BROKE is a fault of the trial itself, or something that did not let it go on: it proves
nothing, neither good nor bad, and it is red too. The last line says whether the kernel ended some program because it had no memory left, so that it is not taken for the work of a cut."""
import argparse, base64, json, os, random, re, subprocess, sys, threading, time, traceback

sys.dont_write_bytecode = True
from servers import NET, Failed, Servers, check, failed, protect, running, say, small_machine, until

HERE = os.path.dirname(os.path.abspath(__file__))
ALPINE, POSTGRES = "alpine:3.21", "postgres:16"
GIB = 1 << 30


# ---- Programs that the kernel ends for memory ----

killed = []


def kills(n):
    """Those since the last time that it was asked. What the kernel says goes to the serial port, which the computer of the trial
    keeps, so those of before a cut are there too."""
    with open(f"{n.dir}/serial.log", "rb") as f:
        f.seek(n.heard)
        new = f.read()
    # A line that is still being written waits for the next time.
    new = new[:new.rfind(b"\n") + 1]
    n.heard += len(new)
    new = new.decode(errors="replace")
    where = {pid: group for group, pid in re.findall(r"oom-kill:.*task_memcg=(\S+?),task=.*?,pid=(\d+)", new)}
    return [f"{n.name}: {name} (process {pid}) of {where.get(pid, 'a group that it did not say')}" for pid, name in re.findall(r"Killed process (\d+) \((.*?)\)", new)]


def count_kills(s, what):
    for n in s:
        for k in kills(n) if hasattr(n, "heard") else []:
            say("ENDED FOR MEMORY", f"{what}:", k)
            killed.append(f"{k}, in {what}")


def counted(n):
    """What the groups of all its containers count since the server started, also of those that are gone."""
    found = re.search(r"^oom_kill (\d+)", n.run("cat /sys/fs/cgroup/oxcbox.slice/memory.events", 20)[1], re.M)
    return int(found[1]) if found else 0


def ready(n):
    """As the guide says to have containers."""
    n.sh("echo 'kernel.printk = 7 4 1 7' >/etc/sysctl.d/90-trial.conf && sysctl -q -p /etc/sysctl.d/90-trial.conf && sync")
    n.heard = os.path.getsize(f"{n.dir}/serial.log")
    n.sh("echo '<3>trial: is this heard' >/dev/kmsg")
    until(f"what the kernel of {n} says is heard", lambda: b"trial: is this heard" in open(f"{n.dir}/serial.log", "rb").read()[n.heard:], 20)
    n.packages("runc", "xz-utils", "dmsetup", "nftables")
    n.sh("systemctl enable --now oxhive-net oxhive-box")
    until(f"the containers of {n}", lambda: n.must("GET", "/containers")["state"] == "ok")
    v = n.must("GET", "/containers/status")
    check(v["problems"] == [], f"{n} can have containers", v["problems"])


def image(n, name):
    n.must("POST", "/containers/images", {"reference": name}, 900)
    return next(i["digest"] for i in n.must("GET", "/containers/images") if name.split(":")[0] in i["name"])


def boxes(n):
    v = n.must("GET", "/containers")
    if v["state"] != "ok":
        raise Failed(f"{n}: {v}")
    return {c["settings"]["name"]: c for c in v["data"]}


def create(n, name, of, start=True, **more):
    n.must("POST", "/containers", {"image": of, "settings": {"name": name, "cpu": 100, "memory_mib": 128, "disk_gib": 1, **more}}, 900)
    if start:
        n.must("POST", f"/containers/{boxes(n)[name]['id']}/power/start")
    return boxes(n)[name]["id"]


def shell(text):
    return ["/bin/sh", "-c", text]


def look(n, id):
    return n.must("GET", f"/containers/{id}")


def output(n, id):
    return base64.b64decode(n.must("GET", f"/containers/{id}/logs")["data"]).decode(errors="replace")


def power(n, id, what):
    return n.must("POST", f"/containers/{id}/power/{what}")


def remove(n, *names):
    for name in names:
        if c := boxes(n).get(name):
            if c["state"] != "stopped" or c["busy"]:
                power(n, c["id"], "stop")
            n.must("DELETE", f"/containers/{c['id']}")


def inside(n, id, command, limit=30):
    """In its terminal, as a person: what it says after the order."""
    t = n.must("POST", f"/containers/{id}/terminal", {"cols": 200, "rows": 40})["term"]
    try:
        # The mark is not in what is written, only in what it answers.
        n.must("POST", f"/containers/{id}/terminal/{t}", {"data": base64.b64encode(f"{command}; r=$?; echo; echo en''ded $r.\n".encode()).decode()})
        said, at, end = b"", 0, time.time() + limit
        while time.time() < end:
            p = n.must("GET", f"/containers/{id}/terminal/{t}?at={at}")
            said, at = said + base64.b64decode(p["data"]), p["next"]
            if m := re.search(r"\nended (\d+)\.", said.decode(errors="replace").replace("\r", "")):
                return int(m[1]), said.decode(errors="replace").replace("\r", "")
        raise Failed(f"{n}, container {id}: {command}: {said[-500:]}")
    finally:
        n.api("DELETE", f"/containers/{id}/terminal/{t}")


def number(said, pattern):
    """The number that is there, or else all that was said."""
    if not (m := re.search(pattern, said)):
        raise Failed(f"there is no {pattern!r} in: {said[-600:]!r}")
    return int(m[1])


# ---- Its times and its limits ----

def falls(n, of):
    """Two that begin now, and are looked at when the rest of this part ends."""
    say_when = "echo at $(date +%s)"
    create(n, "falls", of, restart=True, command=shell(f"{say_when}; exit 1"))
    # Six falls, then ten minutes and some seconds, then another fall.
    create(n, "lasts", of, restart=True, command=shell(f"{say_when}; echo x >>/falls; [ $(wc -l </falls) = 7 ] && sleep 615; echo end $(date +%s); exit 1"))


def fell(n):
    def waits(name, word=r"at"):
        at = [int(t) for t in re.findall(word + r" (\d+)", output(n, boxes(n)[name]["id"]))]
        return [b - a for a, b in zip(at, at[1:])]
    # 1, 2, 4... up to 300, and two more of those.
    w = until("it has waited five minutes twice", lambda: (l := waits("falls")) and len(l) >= 11 and l, 1500, 10)
    say("between one start and the next:", w)
    check(w[0] <= 4 and all(a <= b + 2 for a, b in zip(w, w[1:])), "the first wait is of a second, and they grow", w)
    check(all(295 <= x <= 315 for x in w[-2:]), "they stop growing at five minutes", w[-2:])
    ends = lambda: [int(t) for t in re.findall(r"end (\d+)", output(n, boxes(n)["lasts"]["id"]))]
    starts = lambda: [int(t) for t in re.findall(r"at (\d+)", output(n, boxes(n)["lasts"]["id"]))]
    until("it falls after ten minutes", lambda: len(starts()) >= 8, 900, 5)
    s, e = starts(), ends()
    say("lasts: starts", [x - s[0] for x in s], "ends", [x - s[0] for x in e])
    check(e[6] - s[6] >= 600 and s[7] - e[6] <= 4, "after lasting ten minutes, it waits a second again", s[7] - e[6])
    # "Leave it stopped", while it waits.
    id = boxes(n)["falls"]["id"]
    power(n, id, "stop")
    before = len(waits("falls"))
    time.sleep(20)
    check(look(n, id)["state"] == "stopped" and not look(n, id)["busy"] and len(waits("falls")) == before, "left stopped, nobody starts it")
    remove(n, "falls", "lasts")


def ends(n, of):
    deaf = create(n, "deaf", of, command=shell("trap '' TERM; echo ready; while :; do sleep 1; done"))
    until("it does not listen", lambda: "ready" in output(n, deaf))
    began = time.time()
    power(n, deaf, "shutdown")
    took = time.time() - began
    check(29 <= took <= 40 and look(n, deaf)["state"] == "stopped", f"one that does not want to end is ended after {took:.1f} s")
    power(n, deaf, "start")
    began = time.time()
    power(n, deaf, "stop")
    check(time.time() - began < 10, f"and by force, in {time.time() - began:.1f} s")
    remove(n, "deaf")


def wrote(n, of):
    """The last 8 to 16 MiB of what it writes."""
    id = create(n, "talks", of, command=shell("i=0; while [ $i -lt 600000 ]; do i=$((i+1)); echo \"line $i ........................................................\"; done; echo the last one; sleep 9999"))
    until("it has written 40 MiB", lambda: "the last one" in output(n, id)[-200:], 300, 2)
    kept = int(n.sh(f"du -cb /var/lib/oxhive-box/boxes/{id}/log* | tail -n 1 | cut -f 1"))
    check(8 << 20 <= kept <= 17 << 20, f"of 40 MiB of output, {kept / (1 << 20):.1f} are kept")
    remove(n, "talks")


def terminals(n, of):
    id = create(n, "shell", of, command=shell("sleep 99999"))
    opened = lambda: n.must("POST", f"/containers/{id}/terminal", {"cols": 80, "rows": 24})["term"]
    write = lambda t, text: n.must("POST", f"/containers/{id}/terminal/{t}", {"data": base64.b64encode(text.encode()).decode()})
    came, left = opened(), opened()
    write(came, "echo re''mains\n")
    time.sleep(75)
    p = n.must("GET", f"/containers/{id}/terminal/{came}?at=0")
    check("remains" in base64.b64decode(p["data"]).decode(), "a terminal goes on where it was after 75 seconds without anybody")
    time.sleep(40)
    status, v = n.api("GET", f"/containers/{id}/terminal/{left}?at=0")
    check(status == 404, "one that nobody looked at for 115 seconds was closed", status, v)
    remove(n, "shell")


def full(n, of):
    """The drive of the node with less than 1 GiB: the containers wait, and go on by themselves."""
    id = create(n, "counts", of, command=shell("i=0; while :; do i=$((i+1)); echo $i; sleep 1; done"))
    last = lambda: int(output(n, id).split()[-1])
    until("it counts", lambda: last() > 2)
    free = int(n.sh("df -B1 --output=avail /var/lib/oxhive-box | tail -n 1"))
    n.sh(f"fallocate -l {free - GIB // 2} /var/lib/full")
    try:
        until("it waits for space", lambda: look(n, id)["state"] == "paused", 90)
        at = last()
        time.sleep(8)
        check(last() == at, "with half a GiB free it is held")
    finally:
        n.sh("rm /var/lib/full")
    until("it goes on", lambda: look(n, id)["state"] == "running" and last() > at, 90)
    check(True, "with room again, it goes on by itself from where it was")
    remove(n, "counts")


def greedy(n, of):
    """One that asks for more memory than it may use is ended and says why. It also shows that this trial hears of it."""
    count_kills([n], "what came before")
    # Another one goes on, so that the count of all of them stays.
    create(n, "quiet", of, command=shell("sleep 99999"))
    before = counted(n)
    id = create(n, "greedy", of, memory_mib=64, command=shell("sleep 2; x=0123456789abcdef; while :; do x=$x$x; done"))
    until("it is ended", lambda: look(n, id)["state"] == "stopped", 60)
    ended = look(n, id)["ended"]
    check(ended and ended["out_of_memory"], "the container that ran out of memory says so", ended)
    time.sleep(2)
    heard = kills(n)
    check(len(heard) == 1 and f"oxc-{id}.scope" in heard[0], "the kernel ended its program, and the trial heard it", heard)
    check(counted(n) - before == 1, "the groups of the containers count one too", before, counted(n))
    remove(n, "greedy", "quiet")


def against(n, of):
    """Chapter 19: it starts sooner than a machine, and takes less."""
    id = create(n, "light", of, start=False, command=shell("echo here; sleep 99999"))
    began = time.time()
    power(n, id, "start")
    until("it runs", lambda: "here" in output(n, id), 30, 0.05)
    took = time.time() - began
    used = n.must("GET", f"/containers/{id}/metrics?range=hour")
    say(f"a container with a shell runs its program {took:.2f} s after it is asked. Its use:", json.dumps(used)[:600])
    shows = inside(n, id, "free -m")[1]
    node = int(n.sh("free -m | awk 'NR==2 {print $2}'"))
    check(abs(number(shows, r"Mem:\s+(\d+)") - node) < 50, "`free` inside shows the memory of the node")
    code, said = inside(n, id, "mount -t tmpfs none /mnt")
    check(code != 0 and ("not permitted" in said.lower() or "denied" in said.lower()), "it cannot mount", said[-200:])
    remove(n, "light")


def times(s):
    a = s["a"]
    of = image(a, ALPINE)
    falls(a, of)
    for part in (ends, wrote, terminals, full, greedy, against):
        tried(part, a, of)
    fell(a)


# ---- What each copy has ----

def copies(s):
    a, b = s["a"], s["b"]
    of = image(a, ALPINE)
    a.must("POST", "/containers/volumes", {"name": "orders", "size_gib": 1})
    id = create(a, "shop", of, restart=True, autostart={"order": 0, "delay_secs": 0}, command=shell("sleep 99999"), mounts=[{"volume": "orders", "path": "/orders"}],
                env=[{"name": "KEY", "value": "made-up-for-this", "secret": True}], networks=[{"mode": "nat", "ports": [{"host": 8099, "guest": 80}]}])
    inside(a, id, "echo old >/program; echo one >/orders/list; sync")
    a.must("POST", f"/containers/{id}/snapshots", {"name": "before"})
    inside(a, id, "echo new >/program; echo two >>/orders/list; sync")
    power(a, id, "shutdown")
    a.must("POST", f"/containers/{id}/snapshots/before/rollback")
    check(look(a, id)["state"] == "stopped", "after returning to a snapshot it is stopped")
    power(a, id, "start")
    said = inside(a, id, "cat /program; tr '\\n' , </orders/list")[1]
    check("\nold\n" in said and "one,two," in said, "the disk returned, and its volume was not touched")
    # It is not smaller nor empty: it grows with it running.
    a.must("POST", "/containers/volumes/orders/resize", {"size_gib": 2})
    # Without -P it cuts the line in two after the long name of the device.
    size = number(inside(a, id, "df -P -m /orders | awk 'NR==2 {print \"MiB=\" $2}'")[1], r"\nMiB=(\d+)")
    check(size > 1800, f"the volume has {size} MiB, and it was not stopped")
    a.must("POST", f"/containers/{id}/copy", {"name": "second"})
    c = boxes(a)["second"]["settings"]
    check(not c["mounts"] and not any(x.get("ports") for x in c["networks"]), "a copy has neither volumes nor published ports")
    # The same repository in both servers, as chapter 19 says to go on in another one.
    a.must("POST", f"/containers/{id}/backups")
    kept = until("b sees the backup", lambda: next((x for x in b.must("GET", "/backups")["items"] if x["vm"] == id and x.get("container")), None), 90, 2)
    b.must("POST", f"/backups/{kept['id']}/restore", {}, 900)
    there = boxes(b)["shop"]
    check(there["missing"] == ["KEY"], "in another server it comes back without the value of its secret", there["missing"])
    settings = there["settings"]
    settings["env"] = [{"name": "KEY", "value": "made-up-for-this", "secret": True}]
    b.must("PUT", f"/containers/{there['id']}", settings)
    power(b, there["id"], "start")
    said = inside(b, there["id"], "cat /program; tr '\\n' , </orders/list")[1]
    check("\nold\n" in said and "one,two," in said, "and with its disk and its volume as they were")
    # Where there is no other with its name, it is the same one again, and also starts as it did.
    check((there["settings"].get("autostart") or {}).get("order") == 0, "it keeps how it starts", there["settings"].get("autostart"))
    remove(a, "second", "shop")
    remove(b, "shop")
    for n in (a, b):
        n.must("DELETE", "/containers/volumes/orders")


# ---- Power ----

class Orders:
    """A client in another computer, that writes down what the database confirmed. What it was told is what cannot be lost."""

    def __init__(self, n, password):
        self.at = f"host={n.control} port=5433 user=postgres password={password} connect_timeout=3"
        self.sure, self.on = 0, False

    def ask(self, sql, limit=10):
        r = subprocess.run(["psql", self.at, "-qAtc", sql], stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, timeout=limit)
        if r.returncode:
            raise Failed(r.stdout.strip())
        return r.stdout.strip()

    def _write(self):
        while self.on:
            try:
                self.ask(f"insert into orders values ({self.sure + 1}, repeat('x', 3000))")
                self.sure += 1
            except Failed as e:
                # It was kept, and the answer did not arrive in time. Now it says so.
                self.sure += "duplicate key" in str(e)
                time.sleep(0.05)
            except subprocess.TimeoutExpired:
                pass

    def begin(self):
        self.on, self.t = True, threading.Thread(target=self._write, daemon=True)
        self.t.start()

    def end(self):
        self.on = False
        self.t.join(30)


def back(n, limit=240):
    """Switched on again. How long until its containers are known."""
    n.start()
    until(f"{n} says its containers", lambda: boxes(n), limit, 1)


def database(n):
    password = os.urandom(12).hex()
    n.must("POST", "/containers/volumes", {"name": "db-data", "size_gib": 2})
    id = create(n, "db", image(n, POSTGRES), restart=True, memory_mib=512, disk_gib=4, autostart={"order": 1, "delay_secs": 10},
                mounts=[{"volume": "db-data", "path": "/var/lib/postgresql/data"}], networks=[{"mode": "nat", "ports": [{"host": 5433, "guest": 5432, "open": True}]}],
                env=[{"name": "POSTGRES_PASSWORD", "value": password, "secret": True}, {"name": "PGDATA", "value": "/var/lib/postgresql/data/db"}])
    o = Orders(n, password)
    until("the database answers", lambda: o.ask("select 1") == "1", 120, 1)
    o.ask("create table orders (id bigint primary key, what text)")
    # The second one of the queue, and one that waits for somebody.
    create(n, "after", image(n, ALPINE), autostart={"order": 2, "delay_secs": 0}, command=shell("sleep 99999"))
    create(n, "by-hand", image(n, ALPINE), command=shell("sleep 99999"))
    return id, o


def noise(n):
    """Something that writes in the drive all the time and never asks to keep it. A cut in which nothing was pending proves nothing."""
    n.sh("""cat >/etc/systemd/system/noise.service <<'END'
[Service]
Nice=19
IOSchedulingClass=idle
Restart=always
ExecStart=/bin/sh -c 'i=0; while :; do dd if=/dev/urandom of=/var/lib/noise bs=1M count=4 seek=$$((i * 4)) conv=notrunc oflag=direct status=none; i=$$(((i + 1) %% 16)); sleep 0.02; done'
[Install]
WantedBy=multi-user.target
END
systemctl daemon-reload && systemctl enable --now noise && sync""")
    until("the noise is written", lambda: int(n.sh("stat -c %s /var/lib/noise")) == 64 << 20, 60)


def lost(n):
    """Of the last cut: how many blocks were lost, and how many were not flushed."""
    gone, of = re.findall(r"^power cut: (\d+) blocks lost of (\d+)", n.root.says(), re.M)[-1]
    return int(gone), int(of)


def lies(s):
    """The control. All is made with a good drive and switched off in order. Then the drive lies and keeps nothing: after a cut it is as it was,
    old and whole. So the server starts, the database answers, and what it confirmed since is missing. Only that shows that the cuts can see a loss."""
    a = s["a"]
    _, o = database(a)
    o.begin()
    time.sleep(3)
    o.end()
    kept = o.sure
    a.shut_down()
    d = a.root
    until("the drive has kept all", lambda: "closed with" in d.says(), 60)
    d.close()
    # In the log that the drive looks at when it starts again. Of this one there is no witness: that it loses is what is wanted.
    d.told, d.lies, d.witness = 0, True, False
    # With room for all that a start and some orders write.
    d.p = subprocess.Popen([sys.executable, f"{HERE}/forgetful.py", "--file", d.path, "--socket", f"{a.dir}/{d.name}.sock", "--keeps", "0", "--lies", "--room", "4096"],
                           stdout=open(d.log, "wb"), stderr=subprocess.STDOUT, stdin=subprocess.DEVNULL, start_new_session=True)
    until("the liar is ready", lambda: "ready" in d.says(), 30)
    back(a)
    until("the database answers", lambda: o.ask("select 1") == "1", 180, 1)
    o.begin()
    time.sleep(6)
    a.cut_power()
    o.end()
    if o.sure < kept + 5:
        raise Failed(f"it only confirmed {o.sure - kept} orders with the drive that lies: this is not a control")
    back(a)
    until("the database answers", lambda: o.ask("select 1") == "1", 180, 1)
    there = int(o.ask(f"select count(*) from orders where id <= {o.sure}"))
    say(f"the drive that lies lost {lost(a)[0]} blocks")
    # Not one less nor one more: those of before are there, so what is missing is only what the drive said to have kept.
    if there != kept:
        raise Failed(f"with a drive that lies there are {there} orders, of {kept} before it and {o.sure} confirmed: the trial would not see a loss")
    check(True, f"the control: the server starts, and of {o.sure} orders that were confirmed only the {kept} of before the drive that lies are there")


def after_cut(n, o, what):
    """What every cut has to leave well."""
    c = boxes(n)
    check(o.sure > 0 and until("the database answers", lambda: o.ask("select 1") == "1", 180, 1), f"{what}: the database starts by itself")
    there = int(o.ask("select count(*) from orders where id <= " + str(o.sure)))
    check(there == o.sure, f"{what}: of {o.sure} orders that it confirmed, {there} are there")
    check(o.ask("select count(*) from orders where length(what) <> 3000") == "0", f"{what}: and they are whole")
    until("the second one starts", lambda: boxes(n)["after"]["state"] == "running", 60)
    c = boxes(n)
    check(c["after"]["started"] - c["db"]["started"] >= 9, f"{what}: the second one of the order waits its ten seconds", c["after"]["started"] - c["db"]["started"])
    check(c["by-hand"]["state"] == "stopped", f"{what}: the one started by hand stays off")
    bad = [f"{k}: {x['busy']}" for k, x in c.items() if x["busy"]]
    check(not bad, f"{what}: nothing is left half done", bad)


def cuts(s):
    a = s["a"]
    chance = random.Random(18)
    id, o = database(a)
    noise(a)
    pending = []
    of = image(a, ALPINE)
    a.must("POST", "/containers/volumes", {"name": "grows", "size_gib": 1})
    grower = create(a, "grower", of, command=shell("sleep 99999"), mounts=[{"volume": "grows", "path": "/data"}])
    inside(a, grower, "dd if=/dev/urandom of=/data/a bs=1M count=200 2>/dev/null; sha256sum /data/a >/data/sum; sync", 90)
    inside(a, grower, "echo first >/mark; sync")
    a.must("POST", f"/containers/{grower}/snapshots", {"name": "good"})
    size = [1]

    def grow():
        size[0] += 40
        return "/containers/volumes/grows/resize", {"size_gib": size[0]}
    # Each one with the time in which it usually happens, in seconds.
    doing = {
        "nothing else": (None, 5),
        "a snapshot of the database": (lambda: (f"/containers/{id}/snapshots", {"name": f"s{chance.randrange(1 << 30)}"}), 4),
        "a copy": (lambda: (f"/containers/{id}/copy", {"name": f"copy{chance.randrange(1 << 30)}"}), 6),
        "a volume that grows": (grow, 2),
        "a backup": (lambda: (f"/containers/{id}/backups", None), 6),
        "a new container": (lambda: ("/containers", {"image": of, "settings": {"name": f"new{chance.randrange(1 << 30)}", "cpu": 100, "memory_mib": 64, "disk_gib": 1, "command": shell("sleep 99999")}}), 3),
        "a download": (lambda: ("/containers/images", {"reference": "nginx:1.27"}), 5),
        "a return to a snapshot": (lambda: (f"/containers/{grower}/snapshots/good/rollback", None), 2),
    }
    for what, (order, usual) in doing.items():
        for turn in range(1 if order is None else A.turns):
            name = f"cut during {what} ({turn + 1})"
            had = {k: x["id"] for k, x in boxes(a).items()}
            o.begin()
            time.sleep(chance.uniform(1, 3))
            # Each order that is confirmed makes the drive keep all, also what others did not ask for, and would hide that they did not.
            # So in one of the turns nobody orders.
            if order and turn == 1:
                o.end()
                name += ", without orders"
            if order:
                path, body = order()
                status, v = a.api("POST", path, body)
                check(status == 202, f"{name}: it begins", status, v)
            time.sleep(chance.uniform(0, usual))
            a.cut_power()
            o.end()
            began = time.time()
            back(a)
            pending.append(lost(a))
            say(f"{name}: its containers are known {time.time() - began:.0f} s after switching it on")
            count_kills([a], name)
            after_cut(a, o, name)
            now = boxes(a)
            check(all(now.get(k, {}).get("id") == i for k, i in had.items()), f"{name}: all those that there were are there")
            for extra in set(now) - set(had):
                # One that arrived whole is good. It has to start.
                if now[extra]["state"] != "running":
                    power(a, now[extra]["id"], "start")
                check(look(a, now[extra]["id"])["state"] == "running", f"{name}: {extra} was made before the cut, and it starts")
                remove(a, extra)
            grower = now["grower"]["id"]
            power(a, grower, "start")
            code, said = inside(a, grower, "sha256sum -c /data/sum; cat /mark; df -m /data", 90)
            check("/data/a: OK" in said and "first" in said, f"{name}: the volume that grows has what it had", said[-300:])
            size[0] = next(v["size_gib"] for v in a.must("GET", "/containers/volumes") if v["name"] == "grows")
            power(a, grower, "stop")
            for x in look(a, id)["snapshots"]:
                a.must("DELETE", f"/containers/{id}/snapshots/{x['name']}")
    say("blocks lost in each cut, of those not flushed:", ", ".join(f"{x} of {y}" for x, y in pending))
    # In a drive of 4 KiB each, 64 of them are a quarter of a MiB.
    good = sum(x >= 64 for x, _ in pending)
    if good < len(pending) * 3 // 4:
        broke.append(f"cuts: only {good} of {len(pending)} lost 64 blocks or more, so the others prove little")
        say("BROKE", broke[-1])
    # A whole one after all of them: each thing still works.
    a.must("POST", f"/containers/{id}/backups")
    found = [x for x in a.must("GET", "/backups")["items"] if x["vm"] == id]
    check(any(x["verified"] and not x["verified"]["damaged"] for x in found), "a backup made after the cuts is good")
    # In order: they are shut down, and come back.
    o.begin()
    time.sleep(3)
    a.restart()
    o.end()
    until("its containers", lambda: boxes(a), 240, 1)
    after_cut(a, o, "a restart in order")
    said = output(a, id)
    check("database system is shut down" in said, "in a restart in order the database is asked to end")
    remove(a, "grower")
    return id, o


# ---- Maintenance ----

def pressed(n, step, **more):
    """In the page, as a person. The password goes by its input and not in the order."""
    r = subprocess.run(["node", f"{HERE}/containers.mjs", step], input=json.dumps({"url": n.page(), "password": n.first_password(), **more}), text=True,
                       stdout=subprocess.PIPE, stderr=subprocess.STDOUT, timeout=400, env={**os.environ, "SHOTS": f"{A.work}/pictures"})
    print(r.stdout, flush=True)
    check(r.returncode == 0, f"in the page: {step}")


def by_an_older_one(n, make):
    """What `make` starts there, QEMU gets as the versions before `reserve=off` started it. It goes on running when the server is as it was."""
    at, conf = "/usr/local/lib/older-qemu", "/etc/oxhive/oxhive.toml"

    def again():
        n.sh("systemctl restart oxhive", 180)
        until(f"the page of {n}", lambda: n.api("GET", "/modules")[0] == 200, 120)

    n.sh(f"""mkdir -p {at} && ln -sf /usr/bin/qemu-img /usr/bin/qemu-nbd /usr/bin/qemu-io {at}/
        printf '#!/bin/bash\nexec /usr/bin/qemu-system-x86_64 "${{@//,reserve=off/}}"\n' >{at}/qemu-system-x86_64 && chmod 755 {at}/qemu-system-x86_64
        cp -p {conf} {conf}.before""")
    # Confined, it may not run a program of that folder.
    n.sh(f"""sed -i '0,/^args = /s|^args = \\["serve"|args = ["serve", "--qemu-dir", "{at}", "--confinement", "off"|' {conf} && grep -q older-qemu {conf}""")
    again()
    make()
    n.sh(f"cp -p {conf}.before {conf} && rm {conf}.before")
    again()


def its_qemu(n, id):
    return n.sh(f"pgrep -fa '^[^ ]*qemu-system[^ ]* .*-name oxhive-{id}( |$)'")


def empty(s):
    a, b, c = s
    if "db" not in boxes(a):
        database(a)
    s.cluster(a, b, c)
    s.pair(a, b, c)
    s.nfs(c, on=[a, b, c])
    # The node that it goes to has less memory than its room to grow, and there QEMU is told that it is only a place.
    by_an_older_one(a, lambda: small_machine(a, 100, "one"))
    there = its_qemu(a, 100)
    check("id=more" in there and "reserve=off" not in there, "a machine with room to grow runs as an older version started it", there[:600])
    s.wait_cluster(a, b, c)
    protect(a, 100)
    until("another one could start it", lambda: any(m["id"] == 100 and m["could_start_on"] for m in a.must("GET", "/ha")["ha"]["data"]["machines"]), 180, 2)
    before = {k: (x["state"], x["started"]) for k, x in boxes(a).items()}
    names = [k for k, x in before.items() if x[0] == "running"]
    alone = [k for k in names if k != "by-hand"]
    check(len(alone) >= 2, "there are containers running", names)
    pressed(a, "empty", node=a.name, names=names)
    until("the machine is on another", lambda: running(a, 100) == 0 and sum(running(x, 100) for x in (b, c)) == 1, 60)
    there = its_qemu(next(x for x in (b, c) if running(x, 100)), 100)
    check("reserve=off" in there, "it moved while it ran to a node with less memory than its room to grow", there[:600])
    check({k: (x["state"], x["started"]) for k, x in boxes(a).items()} == before, "emptied, its containers go on running and nobody started them again")
    check(not boxes(b), "none of them went to another server")
    # What the guide says to do before switching it off.
    began = time.time()
    a.shut_down()
    say(f"switched off in order, with its containers, in {time.time() - began:.0f} s")
    a.start()
    until("its containers start with it", lambda: all(boxes(a)[k]["state"] == "running" for k in alone), 240, 1)
    check(boxes(a)["by-hand"]["state"] == "stopped", "and the one started by hand does not")
    s.wait_cluster(a, b, c)
    pressed(a, "end", node=a.name)
    until("the maintenance ends", lambda: a.must("GET", "/ha")["ha"]["data"]["maintenance"] == {}, 60)
    # And now it is lost, with another machine, which does start elsewhere.
    small_machine(a, 101, "two")
    protect(a, 101)
    until("another one could start it", lambda: any(m["id"] == 101 and m["could_start_on"] for m in a.must("GET", "/ha")["ha"]["data"]["machines"]), 180, 2)
    time.sleep(20)
    a.cut_power()
    until("its machine starts on another", lambda: any(running(x, 101) for x in (b, c)), 120, 1)
    check(not boxes(b), "its server without power, its machine starts elsewhere and its containers do not")
    back(a)
    until("they start with their server", lambda: all(boxes(a)[k]["state"] == "running" for k in alone), 240, 1)
    check(True, "and when it is back, they start by themselves")


broke = []


def tried(part, *args):
    """One that breaks does not hide what the others find."""
    began = time.time()
    say(f"==== {part.__name__}")
    try:
        part(*args)
    except Exception as e:
        traceback.print_exc()
        broke.append(f"{part.__name__} did not get to its end: {type(e).__name__}: {e}")
        say("BROKE", broke[-1])
    say(f"==== {part.__name__}: {time.time() - began:.0f} s")


if __name__ == "__main__":
    PARTS = {f.__name__: f for f in (times, copies, lies, cuts, empty)}
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--throwaway", action="store_true", required=True)
    p.add_argument("--image", required=True)
    p.add_argument("--deb", required=True)
    p.add_argument("--work", default="/var/tmp/oxhive-servers")
    p.add_argument("--turns", type=int, default=3, help="how many times the power goes in the middle of each thing")
    p.add_argument("part", nargs="*")
    A = p.parse_args()
    if set(A.part) - set(PARTS):
        p.error(f"the parts are {', '.join(PARTS)}")
    parts = A.part or list(PARTS)
    # Only the last one needs three, and only the cuts a drive that forgets.
    names = ["a", "b", "c"] if "empty" in parts else ["a", "b"]
    try:
        with Servers(names, image=A.image, memory={"a": 5120, None: 3072}, work=A.work, root_size="40G", root_forgets=0.5) as S:
            os.makedirs(f"{A.work}/pictures", exist_ok=True)
            S.install(A.deb)
            if "copies" in parts:
                # Both keep their backups in one place, as `Backups on another drive` says.
                S["b"].packages("nfs-kernel-server")
                S["b"].sh(f"mkdir -p /srv/backups && chown oxhive /srv/backups && echo '/srv/backups {NET}.0/24(rw,sync,no_subtree_check)' >>/etc/exports && exportfs -ra")
                for n in (S["a"], S["b"]):
                    n.packages("nfs-common")
                    # By the network between them: that of the trial lets none reach another.
                    n.sh(f"mkdir -p /mnt/backups && echo '{S['b'].ip}:/srv/backups /mnt/backups nfs rw,hard,nofail 0 0' >>/etc/fstab && mount /mnt/backups && mountpoint /mnt/backups"
                         """ && sed -i '0,/^args = /s|^args = \\["serve"\\]$|args = ["serve", "--backup-dir", "/mnt/backups"]|' /etc/oxhive/oxhive.toml && mkdir -p /etc/systemd/system/oxhive.service.d"""
                         " && printf '[Unit]\\nRequiresMountsFor=/mnt/backups\\n[Service]\\nReadWritePaths=/mnt/backups\\n' >/etc/systemd/system/oxhive.service.d/backups.conf && systemctl daemon-reload && systemctl restart oxhive", 180)
                    until(f"the page of {n}", lambda: n.api("GET", "/modules")[0] == 200, 120)
            for n in S if "empty" in parts else [S["a"], S["b"]]:
                if n.name != "c":
                    ready(n)
            for name in parts:
                tried(PARTS[name], S)
                count_kills(S, f"the rest of {name}")
    except Exception as e:
        # The servers were not as they had to be before the first part, so nothing was looked at.
        traceback.print_exc()
        broke.append(f"the servers could not be prepared: {type(e).__name__} {e}")
    say(f"{len(failed)} failed, {len(broke)} broke")
    for f in failed:
        say("FAIL", *f)
    for f in broke:
        say("BROKE", f)
    # The last thing that is said. None of them had to be ended, so it is a fault even if everything else went well.
    say(f"MEMORY: the kernel ended {len(killed)} programs that it should not: {'; '.join(killed)}" if killed else "MEMORY: the kernel ended no program that had to go on")
    sys.exit(1 if failed or killed else 2 if broke else 0)
