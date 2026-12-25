#!/usr/bin/env python3
"""Whether the real service can read the drives that there are, confined as the package leaves it.

    sudo packaging/trial/drives.py --throwaway

Needs the package installed, and smartctl. Only for a computer that is thrown away after: for a moment it puts
something else in the place of the service. It writes to no drive. Each drive has to give data or be not known and
say why, and smartctl has to say the same inside the confinement of the service as outside."""
import json, os, pwd, shutil, subprocess, sys, time

UNIT, SOCKET = "oxhive-node.service", "/run/oxhive-node/vm.sock"
DROP = f"/run/systemd/system/{UNIT}.d"
WORK = "/run/oxhive-drives-trial"
ARGS = ["--json", "--all", "--log=devstat", "--nocheck=standby", "--"]
ASK = f"""import socket
s = socket.socket(socket.AF_UNIX); s.settimeout(60); s.connect("{SOCKET}"); s.sendall(b'{{"op":"drives"}}\\n')
while b := s.recv(65536): print(b.decode(), end="")"""
# Runs in the place of the service, so with its confinement and not with a copy of it.
INSIDE = """import json, os, subprocess, sys
out = {}
for name in sys.argv[2:]:
    dev = "/dev/" + name
    try:
        os.close(os.open(dev, os.O_RDWR | os.O_NONBLOCK))
        writes = True
    except OSError:
        writes = False
    r = subprocess.run([sys.argv[1], *%r, dev], stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, env={})
    out[name] = {"writes": writes, "code": r.returncode, "text": r.stdout}
print(json.dumps(out))
""" % ARGS
failed = []


def check(good, *what):
    print("ok  " if good else "FAIL", *what, flush=True)
    if not good:
        failed.append(what)


def systemctl(*a):
    subprocess.run(["systemctl", *a], check=True)


def confined(tool, names):
    os.makedirs(DROP)
    os.makedirs(WORK)
    try:
        with open(f"{WORK}/inside.py", "w") as f:
            f.write(INSIDE)
        with open(f"{DROP}/trial.conf", "w") as f:
            f.write(f"[Service]\nType=oneshot\nRestart=no\nExecStart=\nExecStart=/usr/bin/python3 {WORK}/inside.py {tool} {' '.join(names)}\nStandardOutput=file:{WORK}/out\n")
        systemctl("daemon-reload")
        systemctl("stop", UNIT)
        systemctl("start", UNIT)
        with open(f"{WORK}/out") as f:
            return json.load(f)
    finally:
        shutil.rmtree(DROP)
        shutil.rmtree(WORK)
        systemctl("daemon-reload")
        systemctl("restart", UNIT)


def understood(text):
    try:
        return json.loads(text)
    except ValueError:
        return {}


def gist(code, text):
    """What does not change from one moment to the next."""
    v = understood(text)
    ids = sorted(a["id"] for a in (v.get("ata_smart_attributes") or {}).get("table", []))
    # The first two bits: it was not understood, or the drive did not open.
    return code & 3, (v.get("smart_status") or {}).get("passed"), ids, sorted(k for k in v if k.startswith("scsi_")), [m["string"] for m in v["smartctl"].get("messages", [])] if v.get("smartctl") else text[:300]


def main():
    tool = next((p for p in ("/usr/sbin/smartctl", "/sbin/smartctl", "/usr/bin/smartctl", "/bin/smartctl") if os.path.isfile(p)), None)
    if not tool:
        sys.exit("smartctl is not installed")
    # A made-up SCSI drive in memory, where the kernel has it: one that does not say it comes from a hypervisor.
    if shutil.which("modprobe"):
        subprocess.run(["modprobe", "scsi_debug", "dev_size_mb=16"], stderr=subprocess.DEVNULL)
        time.sleep(2)
    if not os.path.isdir("/sys/module/scsi_debug"):
        print("     not tried: a SCSI drive that is not of a hypervisor, as there is no scsi_debug here")
    systemctl("restart", UNIT)
    for _ in range(50):
        if os.path.exists(SOCKET):
            break
        time.sleep(0.2)
    began = time.time()
    user = pwd.getpwnam("oxhive")
    r = subprocess.run([sys.executable, "-c", ASK], capture_output=True, text=True, user=user.pw_uid, group=user.pw_gid, extra_groups=[])
    answer = understood(r.stdout)
    check("Ok" in answer, "the service answers", "" if "Ok" in answer else (r.stdout[:500], r.stderr[-500:]))
    if "Ok" not in answer:
        return
    drives = answer["Ok"]["drives"]
    print(json.dumps(drives, indent=1))
    check(drives, "there is some drive")
    check(answer["Ok"]["smartctl"], "it sees that smartctl is installed")
    names = [d["name"] for d in drives]
    inside = confined(tool, names)
    for d in drives:
        name, how, why = d["name"], d["health"], d["why"]
        check(not inside[name]["writes"], name, "cannot be opened to write from the service")
        check(how in ("good", "worn", "failing", "unknown"), name, "is", how, why)
        check(bool(why) != (how == "good"), name, "says why, unless it is good")
        check(how == "unknown" or d["read"] and d["read"] >= began - 5, name, "has a state only if it was read now")
        if name.startswith("nvme"):
            # This one is read without smartctl: the kernel must not refuse.
            check(not any("ermission" in w or "not permitted" in w for w in why), name, "is not refused by the confinement")
            continue
        o = subprocess.run([tool, *ARGS, f"/dev/{name}"], stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
        out, ins = gist(o.returncode, o.stdout), gist(inside[name]["code"], inside[name]["text"])
        if out[1] is None and not out[2]:
            # It says nothing outside either: the drive has no such data, and the service may not even open it.
            check(ins[1] is None and not ins[2] and how == "unknown", name, "without data outside, not known inside", ins)
            continue
        check(out == ins, name, "smartctl says the same inside and outside", out, "" if out == ins else ins)
        v = understood(o.stdout)
        passed = (v.get("smart_status") or {}).get("passed")
        check(how != "good" or passed is True and out[0] == 0, name, "is good only if smartctl says that it passes")
        check(how != "failing" or passed is False or '"when_failed": "now"' in o.stdout, name, "is about to fail only if smartctl says so")
        check(passed is not False or how == "failing", name, "is told if smartctl says that it fails")


if __name__ == "__main__":
    if sys.argv[1:] != ["--throwaway"] or os.geteuid() != 0:
        sys.exit(__doc__)
    main()
    print(f"{len(failed)} failed")
    sys.exit(bool(failed))
