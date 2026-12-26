#!/usr/bin/env python3
"""A real Linux with a database at work is suspended, returned to a snapshot with its memory, exported, imported and started.

    python3 crates/oxhive-vm/tests/real/living.py target/debug/oxhive-vm IMAGE.qcow2 [--uefi]

IMAGE is a cloud image of Debian (generic, amd64). It needs KVM, genisoimage, ssh and Internet, from where the guest
installs PostgreSQL. The database has checksums in its pages, pgbench changes it all the time, and another
program writes numbers in order, each one saved before the next: a missing one is data that was lost.

It ends with 1 if Oxhive did something wrong (FAIL), and with 2 if the trial could not look at something (BROKE).
"""
import datetime, http.client, json, os, re, secrets, shutil, socket, subprocess, sys, tempfile, time, traceback

BIN, IMAGE = map(os.path.abspath, sys.argv[1:3])
FIRMWARE = "uefi" if "--uefi" in sys.argv else "bios"
ROOT, MEMORY, BEGAN, failures = tempfile.mkdtemp(prefix="oxhive-living-", dir="/var/tmp"), 1024, time.time(), []
DATA, cookie, server = f"{ROOT}/data", "", None
# Until the guest works with its database, whatever goes wrong is of the trial.
ready, broke = False, []
SECRET = secrets.token_hex(12)


def free_port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


PORT, SSH = free_port(), {100: free_port(), 101: free_port(), 102: free_port()}


def say(*a):
    print(f"[{time.time() - BEGAN:6.1f}]", *a, flush=True)


def check(what, good, detail=""):
    say("good  " if good else "FAIL  ", what, "" if good else detail)
    if not good:
        (failures if ready else broke).append(f"{what}: {' '.join(str(detail).split())}"[:1500])


class Broke(Exception):
    pass


def provoked(what, good, detail=""):
    """Without this there is nothing to look at."""
    if not good:
        raise Broke(f"it did not happen: {what}: {detail}")


def run(*cmd, **more):
    r = subprocess.run(cmd, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, **more)
    if r.returncode:
        raise SystemExit(f"{' '.join(cmd[:5])} ended with {r.returncode}:\n{r.stdout[-2000:]}")
    return r.stdout


def until(what, f, secs=120):
    end = time.time() + secs
    while time.time() < end:
        try:
            if r := f():
                return r
        except OSError:
            pass
        time.sleep(0.3)
    raise SystemExit(f"never: {what}")


def ask(method, path, body=None, raw=None):
    c = http.client.HTTPConnection("127.0.0.1", PORT, timeout=600)
    head = {"content-type": "application/octet-stream" if raw is not None else "application/json", "x-oxhive": "1", "cookie": cookie}
    if raw is not None:
        head["content-length"] = str(os.fstat(raw.fileno()).st_size)
    c.request(method, f"/api{path}", raw if raw is not None else None if body is None else json.dumps(body), head)
    return c.getresponse()


def call(method, path, body=None, raw=None):
    r = ask(method, path, body, raw)
    t = r.read().decode(errors="replace")
    if r.status >= 300:
        raise SystemExit(f"{method} {path}: {r.status} {t}")
    return json.loads(t) if t else None


def end_of(task):
    t = until(f"task {task}", lambda: (lambda t: t["state"] != "running" and t)(call("GET", f"/tasks/{task}")), 900)
    return t["state"], t.get("message") or ""


def do(method, path, body=None):
    state, message = end_of(call(method, path, body)["task"])
    if state != "ok":
        raise SystemExit(f"{method} {path}: {message}")
    return message


def upload(kind, name, path):
    with open(path, "rb") as f:
        call("PUT", f"/{kind}/{name}", raw=f)


def machine(id=100):
    return next(v for v in call("GET", "/vms") if v["id"] == id)


def serve():
    global server, cookie
    log = open(f"{ROOT}/log", "a")
    server = subprocess.Popen([BIN, "--data", DATA, "serve", "--listen", f"127.0.0.1:{PORT}", "--accel", "kvm"], stdout=log, stderr=log)
    until("it answers", lambda: ask("GET", "/login/directory").status == 200)
    cookie = ask("POST", "/login", {"user": "admin", "password": SECRET}).getheader("set-cookie").split(";")[0]


def ssh(line, id=100, secs=60):
    return subprocess.run(["ssh", "-i", f"{ROOT}/key", "-p", str(SSH[id]), "-o", "StrictHostKeyChecking=no", "-o", "UserKnownHostsFile=/dev/null", "-o", "LogLevel=ERROR", "-o", "ConnectTimeout=5",
                           "-o", "BatchMode=yes", "trial@127.0.0.1", line], stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, timeout=secs)


def guest(line, id=100, secs=600):
    r = ssh(line, id, secs)
    if r.returncode:
        text = f"in guest {id}, {line[:200]}: {r.returncode} {r.stdout[-3000:]}"
        # One that never worked is probably badly written, if the guest and its database do what they already did.
        if ready and line not in worked and r.returncode != 255 and ssh(KNOWN, id).returncode == 0:
            raise Broke(text)
        raise SystemExit(text)
    worked.add(line)
    return r.stdout.strip()


worked, KNOWN = set(), "sudo -u postgres psql -XAtq -v ON_ERROR_STOP=1 trial -c 'select max(n) from ledger'"


def answers(id=100, secs=300):
    def try_it():
        try:
            return ssh("true", id, 15).returncode == 0
        except subprocess.TimeoutExpired:
            return False
    until(f"guest {id} answers", try_it, secs)


def sql(line, id=100):
    return guest(f"sudo -u postgres psql -XAtq -v ON_ERROR_STOP=1 trial -c \"{line}\"", id)


def ledger(id=100):
    """The last number, how many there are and the first."""
    return tuple(map(int, sql("select max(n), count(*), min(n) from ledger", id).split("|")))


def same_life(id=100):
    """What only stays the same if the system never stopped: its start and its programs."""
    return guest("cat /proc/sys/kernel/random/boot_id; systemctl show -P MainPID ledger bench | xargs; sudo sh -c 'head -1 /var/lib/postgresql/*/main/postmaster.pid'", id).split("\n")


def goes_on(what, id=100):
    a = ledger(id)
    time.sleep(3)
    b = ledger(id)
    check(f"{what}: the database goes on writing", b[0] > a[0], (a, b))
    check(f"{what}: no number is missing", b[0] - b[2] + 1 == b[1] and b[2] == 1, b)
    states = guest("systemctl is-active ledger bench; true", id).split()
    check(f"{what}: neither program lost its database", states == ["active"] * 2, states)


# When the trial itself had stopped the database and started it again.
restarted = {}


def before(line, began):
    """One without its time counts as of now."""
    at = re.match(r"(\d{4}-\d\d-\d\d \d\d:\d\d:\d\d\.\d+) UTC ", line)
    return bool(at) and datetime.datetime.fromisoformat(at[1] + "+00:00").timestamp() < began


def clean(what, id=100):
    """What the database and the system say of themselves since this start: a copy also brings what was written before it."""
    # From the journal, because the start that the kernel tells moves with the clock after being suspended.
    began = max(float(guest("sudo journalctl -b -o short-unix --no-pager | grep -m1 -oE '^[0-9]+[.][0-9]+'", id)), restarted.get(id, 0))
    bad = guest("sudo sh -c 'grep -hE \"PANIC|FATAL|ERROR|invalid page\" /var/log/postgresql/*.log | grep -v \"the database system is\"; dmesg | grep -iE \"EXT4-fs error|I/O error|BUG:|hung task\"'; true", id)
    bad, old = [l for l in bad.splitlines() if not before(l, began)], [l for l in bad.splitlines() if before(l, began)]
    if old:
        say(f"{what}: written before it started, at {datetime.datetime.fromtimestamp(began, datetime.timezone.utc)}:", old[-3:])
    check(f"{what}: no complaint of the database nor of the kernel", not bad, "\n".join(bad)[:2000])
    r = ssh("sudo -u postgres sh -c '/usr/lib/postgresql/*/bin/pg_amcheck --install-missing --heapallindexed trial' 2>&1", id, 900)
    check(f"{what}: every table and index is right", r.returncode == 0, r.stdout[-2000:])


def whole(what, id):
    """With the database stopped, each page of its files has its checksum."""
    guest("sudo systemctl stop ledger bench; sudo systemctl stop 'postgresql@*'", id)
    r = ssh("sudo -u postgres sh -c '/usr/lib/postgresql/*/bin/pg_checksums --check -D /var/lib/postgresql/*/main'", id, 900)
    check(f"{what}: every page has its checksum", r.returncode == 0 and re.search(r"Bad checksums:\s+0\b", r.stdout), r.stdout[-1500:])


def suspend(id=100):
    before, last, began = same_life(id), ledger(id), time.time()
    say("suspend:", do("POST", f"/vms/{id}/power/suspend") or "done", f"{time.time() - began:.1f} s")
    v = machine(id)
    check("it is suspended and off", (v.get("suspended") or {}).get("bytes", 0) > 0 and v["status"] == "stopped", (v["status"], v.get("suspended")))
    return before, last


def back(what, before, last, id=100):
    began = time.time()
    said = do("POST", f"/vms/{id}/power/start")
    answers(id)
    say(f"{what}: it answers after {time.time() - began:.1f} s.", said)
    now = same_life(id)
    check(f"{what}: it is the same life", now == before, (before, now))
    check(f"{what}: nothing that was saved is missing", ledger(id)[0] >= last[0], last)
    goes_on(what, id)
    off = lambda: abs(float(guest("date +%s.%N", id)) - time.time())
    try:
        until("the clock is right", lambda: off() < 3, 30)
    except SystemExit:
        pass
    check(f"{what}: its clock is right", off() < 3, f"{off():.1f} s away")


def settings(id):
    s = machine(id)["settings"]
    s.update(iso="seed.iso", networks=[{"mode": "user", "forwards": [{"host": SSH[id], "guest": 22}]}])
    return s


def install():
    run("ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-f", f"{ROOT}/key")
    os.mkdir(f"{ROOT}/seed")
    key = open(f"{ROOT}/key.pub").read().strip()
    # JSON is also YAML. Any card, because an imported machine gets another address.
    files = {
        "meta-data": "instance-id: living\nlocal-hostname: living\n",
        "network-config": json.dumps({"version": 2, "ethernets": {"any": {"match": {"name": "e*"}, "dhcp4": True}}}),
        "user-data": "#cloud-config\n" + json.dumps({
            "users": [{"name": "trial", "sudo": "ALL=(ALL) NOPASSWD:ALL", "shell": "/bin/bash", "ssh_authorized_keys": [key]}],
            "package_update": True, "packages": ["postgresql", "qemu-guest-agent"]}),
    }
    for name, text in files.items():
        with open(f"{ROOT}/seed/{name}", "w") as f:
            f.write(text)
    run("genisoimage", "-quiet", "-output", f"{ROOT}/seed.iso", "-volid", "cidata", "-joliet", "-rock", f"{ROOT}/seed")
    upload("isos", "seed.iso", f"{ROOT}/seed.iso")
    upload("imports", "debian.qcow2", IMAGE)
    do("POST", "/imports/debian.qcow2", {"id": 100, "name": "living", "cores": 2, "memory_mib": MEMORY, "firmware": FIRMWARE, "bus": "virtio"})
    do("POST", "/vms/100/disks/0/resize", {"size_gib": 8})
    do("PUT", "/vms/100", settings(100))
    do("POST", "/vms/100/power/start")
    answers()
    guest("sudo cloud-init status --wait >/dev/null; sudo systemctl start qemu-guest-agent; command -v pg_lsclusters")
    say("the guest:", guest(". /etc/os-release; echo $PRETTY_NAME, $(uname -r), $(psql --version), $(nproc) cores"))
    guest("sudo systemctl stop 'postgresql@*'; sudo -u postgres sh -c '/usr/lib/postgresql/*/bin/pg_checksums --enable -D /var/lib/postgresql/*/main' && sudo systemctl start postgresql && sleep 3 && sudo -u postgres createdb trial")
    guest("sudo -u postgres pgbench -q -i -s 10 trial 2>&1")
    whole("to begin with", 100)
    guest("sudo systemctl start postgresql; sleep 3")
    restarted[100] = float(guest("date +%s.%N"))
    sql("create table ledger (n bigint primary key, at timestamptz default clock_timestamp())")
    begin()


def begin(id=100):
    # psql ends at the first thing that goes wrong, and with it the unit.
    guest("sudo systemd-run -q --unit=bench --uid=postgres pgbench -n -c 4 -j 2 -R 300 -T 100000 trial && "
          "sudo systemd-run -q --unit=ledger --uid=postgres sh -c 'i=$(psql -XAtq trial -c \"select coalesce(max(n), 0) from ledger\"); "
          "while :; do i=$((i+1)); echo \"insert into ledger (n) values ($i);\"; done | psql -Xq -v ON_ERROR_STOP=1 trial'", id)
    time.sleep(5)


def fetch(id=100, **how):
    """The last numbers saved before it was asked for, and the file."""
    before = ledger(id) if machine(id)["status"] == "running" else None
    task = call("POST", f"/vms/{id}/export", how)["task"]
    until("the export is ready", lambda: (machine(id)["export"] or {}).get("stage") == "ready" or call("GET", f"/tasks/{task}")["state"] != "running", 300)
    r = ask("GET", f"/vms/{id}/export/file")
    if r.status != 200:
        raise SystemExit(f"{r.status} {r.read()}")
    path = f"{ROOT}/{id}-{len(how)}.ova"
    with open(path, "wb") as f:
        shutil.copyfileobj(r, f, 1 << 20)
    state, message = end_of(task)
    check(f"{how}: it leaves whole", state == "ok", message)
    say(f"{how}: {os.path.getsize(path) >> 20} MiB;", message)
    return before, path


def comes_back(id, path, **how):
    upload("imports", f"back{id}.ova", path)
    os.remove(path)
    say("import:", do("POST", f"/imports/back{id}.ova", {"id": id, **how}))
    do("PUT", f"/vms/{id}", settings(id))
    do("POST", f"/vms/{id}/power/start")
    answers(id)
    until("its database answers", lambda: ssh("sudo -u postgres psql -XAtqc 'select 1' trial", id).returncode == 0, 120)


def trial():
    run(BIN, "--data", DATA, "passwd", input=SECRET + "\n")
    serve()
    install()
    a = ledger()
    time.sleep(3)
    provoked("the database is at work", ledger()[0] > a[0], a)
    # All that is asked of the guest later, when nothing has happened to it yet.
    life = same_life()
    provoked("its start and three programs are read", len(life) == 3 and all(re.fullmatch(r"[1-9]\d*( [1-9]\d*)?", l) for l in life[1:]) and life == same_life(), life)
    goes_on("to begin with")
    clean("to begin with")
    if broke:
        raise Broke("the guest is not right before anything is done to it")
    global ready
    ready = True

    for turn, wait in enumerate((1, 45, 5), 1):
        life = suspend()
        time.sleep(wait)
        back(f"suspended {turn}, for {wait} s", *life)
    life = suspend()
    server.terminate()
    server.wait(60)
    time.sleep(5)
    serve()
    check("another Oxhive knows that it is suspended", (machine().get("suspended") or {}).get("bytes", 0) > 0, machine().get("suspended"))
    back("suspended, with Oxhive restarted", *life)
    clean("after suspending")

    sql("create table before_it ()")
    life, early = same_life(), ledger()
    say("snapshot:", do("POST", "/vms/100/snapshots", {"name": "alive", "memory": True}))
    sql("create table after_it ()")
    guest("echo it was not here > after-it; sync")
    goes_on("after the snapshot")
    time.sleep(20)
    provoked("something changes after the snapshot", ledger()[0] > early[0] and guest("cat after-it"), early)
    say("return:", do("POST", "/vms/100/snapshots/alive/rollback?memory=true"))
    answers()
    there = sql("select to_regclass('before_it') is not null, to_regclass('after_it') is not null") + guest("test -e after-it && echo and the file; true")
    check("it has what was before the snapshot and nothing of after it", there == "t|f" and ledger()[0] >= early[0], (there, early))
    check("with the same life", same_life() == life, (life, same_life()))
    goes_on("after returning")
    clean("after returning")

    # It leaves while it works: whoever starts it finds what a power cut would leave.
    before, path = fetch(format="ova")
    provoked("the database changes while it leaves", ledger()[0] > before[0], before)
    comes_back(101, path)
    there = ledger(101)
    check("imported: it starts, with all that was saved before it was asked for", there[0] >= before[0] and there[0] - there[2] + 1 == there[1], (before, there))
    check("imported: it is another start of the system", guest("cat /proc/sys/kernel/random/boot_id", 101) != same_life()[0])
    begin(101)
    goes_on("imported", 101)
    clean("imported", 101)
    life = suspend(101)
    back("imported, and suspended", *life, 101)
    whole("imported", 101)
    goes_on("the one that it came from")
    clean("the one that it came from")
    do("POST", "/vms/101/power/shutdown")
    until("101 is off", lambda: machine(101)["status"] == "stopped", 180)
    do("DELETE", "/vms/101")

    # Now switched off as it should, and on another kind of disk.
    whole("the first one", 100)
    count = "sudo -u postgres psql -XAtq trial -c 'select count(*), max(n) from ledger'"
    last = guest(f"sudo systemctl start postgresql; sleep 3; {count}")
    do("POST", "/vms/100/power/shutdown")
    until("100 is off", lambda: machine()["status"] == "stopped", 180)
    _, path = fetch(format="ova", uncompressed=True)
    comes_back(102, path, bus="sata")
    now = guest(count, 102)
    check("imported on SATA after being switched off: exactly the same", now == last, (last, now))
    begin(102)
    goes_on("imported on SATA", 102)
    clean("imported on SATA", 102)


try:
    trial()
except (SystemExit, subprocess.TimeoutExpired) as e:
    # What was asked of Oxhive or of the guest did not come. Once all was ready, that is what is being tried.
    (failures if ready else broke).append(f"it did not get to the end: {e!r}"[:1500])
except BaseException as e:
    traceback.print_exc()
    broke.append(repr(e)[:1500])
finally:
    try:
        for v in call("GET", "/vms"):
            if v["status"] != "stopped":
                do("POST", f"/vms/{v['id']}/power/stop")
    except (SystemExit, OSError) as e:
        say("could not stop a machine:", e)
    if server:
        server.terminate()
        server.wait(60)
    if (failures or broke) and os.path.exists(f"{ROOT}/log"):
        say(open(f"{ROOT}/log").read()[-4000:])
    shutil.rmtree(ROOT, ignore_errors=True)
    for kind, all_of_it in (("FAIL", failures), ("BROKE", broke)):
        for x in all_of_it:
            print(kind, x)
    say(f"{len(failures)} FAIL, {len(broke)} BROKE")
sys.exit(1 if failures else 2 if broke else 0)
