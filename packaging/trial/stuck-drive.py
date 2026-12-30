#!/usr/bin/env python3
"""The second copy of the backups goes to a folder of the network, and the cable is out for a while in the middle of a copy, again and again. A
kernel may leave there a thread that nothing ends; what is tried is that the server goes on all the same.

    packaging/trial/stuck-drive.py --image CLOUD.img --deb OXHIVE.deb --work DIR [--options MORE] [--seconds 90] [--minutes 60] [--cuts 50] (smb | nfs)

Each time: a machine with something new in its disk is backed up, the cable is taken out while that is copied, and put back. Then the new one has to
arrive by itself, one from before is read and restored from that folder, and the service is restarted. It says how many times the kernel left something
hung, and in which function. With `--options` those are added to the line of fstab that the guide gives. See nodes.py for what it needs."""
import argparse, json, os, random, statistics, time

from nodes import Node, check, run_parts, say, show, wait

P = argparse.ArgumentParser()
P.add_argument("--image", required=True)
P.add_argument("--deb", required=True)
P.add_argument("--work", required=True)
P.add_argument("--options", default="", help="with a comma before each one")
P.add_argument("--seconds", type=int, default=90)
P.add_argument("--minutes", type=int, default=60, help="no other cut begins after this")
P.add_argument("--cuts", type=int, default=50)
P.add_argument("--mib", type=int, default=500)
P.add_argument("kind", choices=["smb", "nfs"])
A = P.parse_args()
W = os.path.abspath(A.work)
os.makedirs(W)
AT, KEY, WORD = "/mnt/net", "/etc/oxhive/copy.key", "only-for-this-trial"
random.seed(f"{A.kind}{A.seconds}{A.image}")

# Threads that wait for the kernel and cannot be ended, with where they are.
ASLEEP = r"""
import glob, json
out = []
for s in glob.glob("/proc/[0-9]*/task/[0-9]*/stat"):
    try:
        text = open(s).read()
        if text[text.rindex(")") + 2] != "D":
            continue
        at = s[:-5]
        more = open(at + "/status").read()
        turns = [l.split()[1] for l in more.splitlines() if "ctxt_switches" in l]
        out.append({"pid": int(at.split("/")[2]), "thread": int(at.split("/")[4]), "name": text[text.index("(") + 1:text.rindex(")")], "turns": turns,
                    "of": open("/proc/" + at.split("/")[2] + "/cmdline").read().replace("\0", " ").strip()[:90], "where": [l.split()[-1].split("+")[0] for l in open(at + "/stack")][:14]})
    except OSError:
        pass
print(json.dumps(out))
"""


def asleep(n):
    code, out = n.run(f"sudo python3 - <<'PY'\n{ASLEEP}\nPY", quiet=True, timeout=60)
    try:
        return json.loads(out.splitlines()[-1])
    except (ValueError, IndexError):
        show("it cannot be known what waits:", code, out[-300:])
        return []


def stays(n, seconds):
    """Those that did not move at all in that time."""
    before = {(t["pid"], t["thread"]): t["turns"] for t in asleep(n)}
    time.sleep(seconds)
    return [t for t in asleep(n) if before.get((t["pid"], t["thread"])) == t["turns"]]


def servers():
    shop, office = Node("shop", 1, A.image, W, memory=4096).on(), Node("office", 2, A.image, W, memory=2048, drives={"DATA": 40}).on()
    for n in (shop, office):
        n.run("ip -br address; uname -r")
    if shop.run("ping -c 2 -W 2 10.87.0.2")[0]:
        for n in (shop, office):
            n.ok(f"sudo ip link set lan up; sudo ip address replace {n.ip}/24 dev lan")
        check(shop.run("ping -c 2 -W 2 10.87.0.2")[0] == 0, "one node reaches the other")
    shop.install(A.deb)
    check(shop.login(), "the page lets the administrator in")
    quiet = "sudo apt-get update -q >/dev/null; sudo DEBIAN_FRONTEND=noninteractive apt-get install -qy {} >/tmp/apt.log 2>&1 || {{ tail -20 /tmp/apt.log; exit 1; }}"
    office.ok(quiet.format("nfs-kernel-server samba") + "\nsudo mkfs.ext4 -q /dev/disk/by-id/virtio-DATA && sudo mkdir -p /export && sudo mount /dev/disk/by-id/virtio-DATA /export", timeout=900)
    shop.ok(quiet.format("nfs-common cifs-utils qemu-utils"), timeout=900)
    # So that the console says it soon, and all the times.
    shop.ok("sudo sysctl -w kernel.hung_task_timeout_secs=60 kernel.hung_task_warnings=-1 kernel.sysrq=1", quiet=True)
    return shop, office


def folder(shop, office):
    if A.kind == "nfs":
        uid = shop.ok("id -u oxhive", quiet=True)
        office.ok(f"sudo install -d -o {uid} -g {uid} -m 755 /export/nfs\necho '/export/nfs 10.87.0.0/24(rw,sync,no_subtree_check,no_root_squash)' | sudo tee -a /etc/exports\nsudo exportfs -ra")
        line = f"10.87.0.2:/export/nfs  {AT}  nfs4  nofail,_netdev,soft,timeo=100,retrans=2{A.options}  0  0"
    else:
        office.ok(f"sudo useradd -M -s /usr/sbin/nologin copies\nsudo install -d -o copies -g copies /export/smb\nprintf '{WORD}\\n{WORD}\\n' | sudo smbpasswd -s -a copies\n"
                  "printf '[copies]\\npath = /export/smb\\nread only = no\\nvalid users = copies\\n' | sudo tee -a /etc/samba/smb.conf >/dev/null\nsudo systemctl restart smbd")
        shop.write("/etc/oxhive/smb.credentials", f"username=copies\npassword={WORD}")
        shop.ok("sudo chmod 600 /etc/oxhive/smb.credentials", quiet=True)
        line = f"//10.87.0.2/copies  {AT}  cifs  credentials=/etc/oxhive/smb.credentials,uid=oxhive,gid=oxhive,file_mode=0600,dir_mode=0700,vers=3.1.1,seal,nofail,_netdev{A.options}  0  0"
    shop.ok(f"sudo mkdir -p {AT}\necho '{line}' | sudo tee -a /etc/fstab\nsudo systemctl daemon-reload\nsudo mount {AT}\nfindmnt {AT}")
    shop.ok(f"openssl rand -base64 24 | sudo install -m 600 -o oxhive -g oxhive /dev/stdin {KEY}\n"
            f"sudo mkdir -p /etc/systemd/system/oxhive.service.d\nprintf '[Unit]\\nAfter=mnt-net.mount\\n[Service]\\nReadWritePaths=-{AT}\\n' | sudo tee /etc/systemd/system/oxhive.service.d/copy.conf\nsudo systemctl daemon-reload")
    shop.add_args(f'"--backup-copy-dir", "{AT}/copies", "--backup-copy-key-file", "{KEY}"')
    shop.ok("sudo systemctl restart oxhive")
    check(back(shop, 90) is not None, "Oxhive is back after its restart")
    key = shop.call("POST", "/backups/key/copy", {"again": False, "recovery": ""})[1]["recovery"]
    shop.do("PUT", "/backups/key/copy", {"recovery": key, "again": False})


def back(n, seconds):
    begun = time.time()
    if not wait(lambda: n.call("GET", "/me", timeout=5)[0] in (200, 401), seconds) or not n.login():
        return None
    return time.time() - begun


def the_copy(n):
    s, v = n.call("GET", "/backups", timeout=60)
    return (v["repositories"].get("copy") or {}, v["items"]) if s == 200 else (None, [])


def new_backup(n, at):
    """Something new in the disk, without a system: what counts is that it takes a while to be copied, and no longer each time."""
    disk = n.ok("sudo find /var/lib/oxhive -path '*/vms/100/disk*' -type f", quiet=True).splitlines()[0]
    parts = " ".join(f"-c 'write -q -s /var/tmp/new-{i} {at % 2 * 1000 + 1 + i * 100}M 100M'" for i in range(A.mib // 100))
    n.ok(f"for i in $(seq 0 {A.mib // 100 - 1}); do head -c 100M /dev/urandom > /var/tmp/new-$i; done\nsudo chmod 644 /var/tmp/new-*\nsudo -u oxhive qemu-io -f qcow2 {parts} {disk}", quiet=True)
    had = {b["id"] for b in n.get("/backups")["items"]}
    n.do("POST", "/vms/100/backups")
    return next(b["id"] for b in n.get("/backups")["items"] if b["id"] not in had)


def follow(n, id, seconds, until=lambda c, state: state == "copied"):
    """What the page says of the copy, each time that it changes, and how long the slowest answer took."""
    begun, last, slowest, came = time.time(), None, 0, None
    while time.time() - begun < seconds:
        asked = time.time()
        c, items = the_copy(n)
        slowest = max(slowest, time.time() - asked)
        state = next(((b.get("copy") or {}).get("state") for b in items if b["id"] == id), None)
        now = c and (c["state"], c.get("message"), c.get("error"), bool(c.get("running")), state)
        if now != last:
            show(f"{time.time() - begun:5.0f} s:", *(now or ["the page does not answer"]))
            last = now
        if c is not None and until(c, state):
            came = time.time() - begun
            break
        time.sleep(1)
    return came, slowest


def cut(shop, i, first, seen):
    say(f"cut {i}")
    id = new_backup(shop, i)
    if not wait(lambda: (the_copy(shop)[0] or {}).get("running"), 90, 0.1):
        show("nobody began to copy", the_copy(shop)[0])
    time.sleep(random.uniform(0.2, 3))
    caught = (the_copy(shop)[0] or {}).get("running")
    shop.cable(False)
    show("the cable is out, with the copy at", caught)
    seen["caught"] += bool(caught)
    _, slowest = follow(shop, id, A.seconds, lambda *_: False)
    s = shop.call("GET", "/vms", timeout=30)[0]
    check(s == 200 and slowest < 30, f"without the drive the page of backups answers in {slowest:.1f} s at most, and the list of machines too")
    shop.cable(True)
    say("the cable is back")
    came, slowest = follow(shop, id, 600)
    check(came is not None, "the new one is copied by itself", f"{came:.0f} s after the cable is back" if came else "in 600 s: never")
    if came:
        seen["came"].append(came)
    check(slowest < 30, f"and the page answered in {slowest:.1f} s at most")
    # A minute without moving, long after the cable is back. One that was killed has no command any more, only its name.
    hung = [t for t in stays(shop, 60) if came is None or t["of"] or t["name"] == "exe"]
    if hung:
        seen["hung"].append(i)
        show("THE KERNEL LEFT HUNG:")
        for t in hung:
            show(json.dumps(t))
        shop.run("grep -E 'Dirty|Writeback|MemFree' /proc/meminfo; ps -eo pid,ppid,stat,etimes,args | grep '[o]xhive-vm'; sudo cat /proc/fs/cifs/DebugData 2>/dev/null | head -40")
        shop.run("echo w | sudo tee /proc/sysrq-trigger >/dev/null", quiet=True)
    shop.run("ps -eo pid,ppid,stat,etimes,args | grep '[k]eep-folder'")
    # One from before, whatever happens to the new one.
    shop.do("POST", f"/backups/copy/{first}/verify", seconds=600)
    shop.do("POST", f"/backups/copy/{first}/restore", {"id": 160, "new_address": False, "locations": []}, seconds=600)
    if shop.call("GET", "/vms/160")[0] == 200:
        shop.do("DELETE", "/vms/160")
    elif hung:
        show("where it is:", asleep(shop))
    mine = [b for b in (shop.call("GET", "/backups/copy", timeout=60)[1] or {}).get("items", []) if b["vm"] == 100]
    if came is not None and mine:
        shop.do("POST", f"/backups/copy/{max(mine, key=lambda b: b['created'])['id']}/verify", seconds=600)
    begun = time.time()
    shop.run("sudo systemctl restart oxhive", timeout=120)
    up = back(shop, 120)
    check(up is not None, f"Oxhive can be restarted, in {time.time() - begun:.0f} s")
    if hung or up is None:
        # The next one begins with a kernel that is well.
        show("the server is switched off and on")
        shop.power_cut()
        shop.on()
        shop.ok("sudo sysctl -w kernel.hung_task_timeout_secs=60 kernel.hung_task_warnings=-1 kernel.sysrq=1", quiet=True)
        check(back(shop, 120) is not None, "it is back")
    wait(lambda: (the_copy(shop)[0] or {}).get("state") == "ready", 120)


def part():
    shop, office = servers()
    folder(shop, office)
    shop.do("POST", "/vms", {"id": 100, "settings": {"name": "shop", "cores": 1, "memory_mib": 64, "networks": []}, "disks": [{"size_gib": 10}]})
    say("the first copy, without any cut")
    speeds = []
    for i in range(3):
        new_backup(shop, i)
        wait(lambda: not (the_copy(shop)[0] or {}).get("running") and all((b.get("copy") or {}).get("state") == "copied" for b in the_copy(shop)[1]), 600, 0.2)
        took = [t for t in shop.get("/tasks") if "second repository" in t["action"] and t["state"] == "ok"]
        speeds.append(max(took, key=lambda t: t["started"]))
    show("the copies took, in seconds:", [t["ended"] - t["started"] for t in speeds])
    first = min(shop.get("/backups/copy")["items"], key=lambda b: b["created"])["id"]
    shop.do("POST", f"/backups/copy/{first}/verify")
    seen, begun, i = {"caught": 0, "came": [], "hung": []}, time.time(), 0
    while i < A.cuts and time.time() - begun < A.minutes * 60:
        i += 1
        cut(shop, i, first, seen)
    say("in all")
    print(f"RESULT {A.kind}{A.options} kernel {shop.ok('uname -r', quiet=True)}: {i} cuts of {A.seconds} s, {seen['caught']} in the middle of a copy; the kernel left something hung in {len(seen['hung'])} {seen['hung']}; "
          f"the copy arrived after {[round(x) for x in seen['came']]} s, {round(statistics.median(seen['came'])) if seen['came'] else 'never'} in the middle", flush=True)


run_parts([(f"{A.kind}, {A.seconds} s", part)], W)
