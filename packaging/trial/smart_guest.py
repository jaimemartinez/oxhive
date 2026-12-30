#!/usr/bin/env python3
"""Runs inside the machine of smart.py, and switches it off at the end."""
import http.client, json, os, re, subprocess, time, traceback


def say(*a):
    with open("/dev/ttyS0", "w") as f:
        f.write("\nTRIAL " + " ".join(str(x) for x in a) + "\n")


def check(good, *what):
    say("ok  " if good else "FAIL", *what)
    return good


def sh(*a):
    return subprocess.run(a, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True).stdout.strip()


def wait(what, seconds=120):
    end = time.time() + seconds
    while True:
        v = what()
        if v or time.time() > end:
            return v
        time.sleep(1)


class Api:
    cookie = None

    def call(self, method, path, body=None):
        c = http.client.HTTPConnection("127.0.0.1", 8080, timeout=200)
        head = {"x-oxhive": "1", "content-type": "application/json"} | ({"cookie": self.cookie} if self.cookie else {})
        try:
            c.request(method, "/api" + path, None if body is None else json.dumps(body), head)
            r = c.getresponse()
            text = r.read().decode()
        except OSError as e:
            return 0, str(e)
        if r.getheader("set-cookie"):
            self.cookie = r.getheader("set-cookie").split(";")[0]
        return r.status, json.loads(text) if text[:1] in ("{", "[") else text


def password():
    try:
        m = re.search(r"Password: (\S+)", open("/var/lib/oxhive/logs/vm.log").read())
    except FileNotFoundError:
        return None
    return m and m.group(1)


def drive(api, serial=None, model=None):
    v = api.call("GET", "/drives")[1]
    for d in (v.get("data") or {}).get("drives", []) if isinstance(v, dict) else []:
        if serial and d["serial"] == serial or model and model in (d["model"] or ""):
            return d


def becomes(api, what, health, words, **which):
    """The page shows it so. Each drive is asked again after two minutes and a half, at the earliest."""
    def so():
        d = drive(api, **which)
        return d and d["health"] == health and any(words in w for w in d["why"] + [""])
    good = wait(so, 420)
    d = drive(api, **which) or {}
    return check(good, what, json.dumps({k: d.get(k) for k in ("name", "model", "kind", "health", "why", "notes", "celsius", "errors")}))


def alert(api, key):
    return key in json.dumps(api.call("GET", "/alerts")[1])


def main():
    env = dict(os.environ, DEBIAN_FRONTEND="noninteractive")
    subprocess.run(["apt-get", "update", "-q"], env=env)
    r = subprocess.run(["apt-get", "install", "-y", "-q", "/mnt/trial/oxhive.deb", "smartmontools", "sdparm"], env=env, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
    if not check(r.returncode == 0, "the package is installed", r.stdout[-1500:] if r.returncode else ""):
        return
    # A SCSI drive in the memory of the kernel, which can say that it is going to fail.
    said = sh("modprobe", "scsi_debug", "dev_size_mb=16")
    check(os.path.isdir("/sys/module/scsi_debug"), "the kernel can imitate a SCSI drive", said)
    say(sh("sh", "-c", "smartctl --version | head -1; uname -r; lsblk -dno NAME,TRAN,VENDOR,MODEL,SERIAL").replace("\n", "; "))
    api = Api()
    known = wait(password)
    if not check(wait(lambda: api.call("POST", "/login", {"user": "admin", "password": known})[0] in range(200, 300)), "the page lets the administrator in"):
        return
    subprocess.run(["systemctl", "restart", "oxhive-node.service"])
    becomes(api, "SATA that is well", "good", "", serial="SATA0001")
    becomes(api, "NVMe of a hypervisor that says that all is well", "unknown", "hypervisor", serial="NVME0001")
    for name, serial in (("SAS", "SAS00001"), ("behind a RAID card", "RAID0001"), ("USB", "USB00001")):
        # They have no counters: it is not known, and why is said.
        becomes(api, name + " without counters is not called good", "unknown", "", serial=serial)
        d = drive(api, serial=serial) or {}
        check(d.get("why"), name, "says why")
        node = "/dev/" + d.get("name", "none")
        say("     smartctl of", name, " ".join(sh("smartctl", "--json", "--all", "--log=devstat", "--nocheck=standby", "--", node).split())[:900])
    d = wait(lambda: drive(api, model="scsi_debug"), 300) or {}
    say("     SCSI at the beginning", json.dumps(d))
    check(d and d["health"] != "failing", "a SCSI drive that says nothing bad is not failing")
    node = "/dev/" + d.get("name", "none")
    # The bit of the standard that asks a drive to say that it is about to fail.
    say("     sdparm", " ".join(sh("sdparm", "--page=ie", "--set=TEST=1", node).split()), " ".join(sh("smartctl", "-H", node).split())[-200:])
    becomes(api, "SCSI that says that it is about to fail", "failing", "says that it is failing", model="scsi_debug")
    check(wait(lambda: alert(api, "drive_failing"), 700), "and there is an alert of it")

    node = "/dev/" + (drive(api, serial="SATA0001") or {}).get("name", "none")
    say("     smartctl", " ".join(sh("smartctl", "--smart=off", node).split())[-200:])
    becomes(api, "SATA with its SMART turned off", "unknown", "turned off", serial="SATA0001")
    sh("smartctl", "--smart=on", node)
    becomes(api, "and turned on again", "good", "", serial="SATA0001")

    key = "NVME0001"
    for bit, health, words in ((2, "worn", "temperature"), (1, "failing", "spare space"), (4, "failing", "no longer reliable"), (8, "failing", "only lets itself be read"), (0, "unknown", "hypervisor")):
        say("ASKS warning", bit)
        becomes(api, f"NVMe that warns with {bit}", health, words, serial=key)
        if bit in (1, 2):
            kind = "drive_failing" if bit == 1 else "drive_worn"
            check(wait(lambda: alert(api, f"{kind}:{key}"), 700), f"and there is an alert, {kind}")
    say("ASKS gone usb")
    check(wait(lambda: drive(api, serial="SATA0001") and not drive(api, serial="USB00001"), 420), "a USB drive that is taken out is no longer there")
    r = subprocess.run(["python3", "/mnt/trial/drives.py", "--throwaway"], stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
    for l in r.stdout.splitlines():
        if l.startswith(("ok", "FAIL")) or r.returncode and "rror" in l:
            say(l)
    check(r.returncode == 0, "smartctl says the same inside the service as outside")
    say("DONE")


try:
    main()
except Exception:
    say("FAIL", traceback.format_exc().replace("\n", " | "))
subprocess.run(["sync"])
subprocess.run(["systemctl", "poweroff"])
