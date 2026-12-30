#!/usr/bin/env python3
"""Whether the package works where it has just been installed: its services, its page and a small machine that starts.

    sudo packaging/trial/installed.py --throwaway

Only for a computer that is thrown away after: it leaves nothing, but it makes a machine and deletes it."""
import http.client, json, os, re, subprocess, sys, time

UNITS = ["oxhive.service", "oxhive-keeper.service", "oxhive-node.service", "oxhive-seal.service", "oxhive-devices.socket", "oxhive-shares.service", "oxhive-trace.socket", "oxhive-update.service", "oxhive-machines.service"]
failed = []
# The most that is waited for anything, in seconds.
most = float("inf")
# How many times longer a system takes to start here than in a computer of its own: packaging/debian/node.py says it, and it is 1 anywhere else.
slow = float(open("/run/trial-slow").read()) if os.path.exists("/run/trial-slow") else 1


def check(good, *what):
    print("ok  " if good else "FAIL", *what, flush=True)
    if not good:
        failed.append(what)
    return good


def sh(*a):
    return subprocess.run(a, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True).stdout.strip()


def wait(what, seconds=90):
    # What takes less than that is not a system that starts.
    end = time.time() + min(seconds, most) * (slow if seconds >= 60 else 1)
    while True:
        v = what()
        if v or time.time() > end:
            return v
        time.sleep(1)


class Api:
    cookie = None

    def call(self, method, path, body=None):
        c = http.client.HTTPConnection("127.0.0.1", 8080, timeout=60)
        head = {"x-oxhive": "1", "content-type": "application/json"} | ({"cookie": self.cookie} if self.cookie else {})
        try:
            c.request(method, "/api" + path, None if body is None else json.dumps(body, default=lambda _: None), head)
            r = c.getresponse()
            text = r.read().decode()
        except OSError as e:
            return 0, str(e)
        if r.getheader("set-cookie"):
            self.cookie = r.getheader("set-cookie").split(";")[0]
        return r.status, json.loads(text) if text[:1] in ("{", "[") else text

    def task(self, method, path, body=None):
        status, v = self.call(method, path, body)
        if status != 202:
            return status, v
        def ended():
            t = self.call("GET", f"/tasks/{v['task']}")[1]
            return t if isinstance(t, dict) and t.get("state") in ("ok", "error") else None
        return status, wait(ended, 120)


def password():
    try:
        m = re.search(r"Password: (\S+)", open("/var/lib/oxhive/logs/vm.log").read())
    except FileNotFoundError:
        return None
    return m and m.group(1)


def hours(api):
    """The backups that begin at an hour need the zone of the node and the list of zones, which another package brings."""
    night = {"every_hours": 1, "hours": {"from": "22:00", "until": "06:00"}}
    ask = lambda: api.call("POST", "/backups/hours/preview", night)
    def again():
        """A new server knows no session of the one before."""
        sh("systemctl", "restart", "oxhive.service")
        wait(lambda: api.call("POST", "/login", {"user": "admin", "password": password()})[0] == 200)
        return api.call("GET", "/backups")
    zone, there, aside = "/etc/localtime", "/usr/share/zoneinfo", "/usr/share/zoneinfo.aside"
    was = os.readlink(zone) if os.path.islink(zone) else None
    status = sh("dpkg-query", "-W", "-f", "${db:Status-Status}", "tzdata")
    check(status == "installed", "the list of time zones came with the package", status)
    s, v = ask()
    check(s == 200 and v and v["longest_wait_hours"] == 17 and not v["error"], "the hours of the backups, in the zone of a new node", s, v)
    try:
        for name in ("America/Santiago", "Australia/Lord_Howe"):
            sh("ln", "-sfn", f"{there}/{name}", zone)
            s, v = ask()
            check(s == 200 and v and v["zone"] == name and v["next"].endswith("at 22:00"), "the hours follow the zone of the node", s, v)
        s, v = api.task("PUT", "/backups/policy", {"every_hours": 24, "keep": 7, "hours": night["hours"]})
        check(v and s == 202 and v["state"] == "ok", "hours for the backups are saved", s, v)
        os.rename(there, aside)
        s, v = again()
        check(s == 200 and "tzdata" in ((v.get("hours") or {}).get("error") or ""), "without the list of zones the page says so", s, json.dumps(v)[:600])
        s, v = api.task("PUT", "/backups/policy", {"every_hours": 24, "keep": 7, "hours": {"from": "21:00"}})
        check(s != 202 or v and v["state"] == "error", "and it accepts no new hours", s, v)
    finally:
        if os.path.exists(aside):
            os.rename(aside, there)
        sh("ln", "-sfn", was, zone) if was else os.path.lexists(zone) and os.remove(zone)
    s, v = again()
    check(s == 200 and v["hours"] and not v["hours"]["error"], "with it back, the hours are followed again", s, json.dumps(v.get("hours")))
    s, v = api.task("PUT", "/backups/policy", {"every_hours": None, "keep": 7, "hours": {}})
    check(v and s == 202 and v["state"] == "ok", "and they are taken away", s, v)


def main():
    print(sh("sh", "-c", ". /etc/os-release; echo $PRETTY_NAME; uname -r; qemu-system-x86_64 --version | head -1; systemctl --version | head -1; dpkg-query -W -f '${Package} ${Version}\\n' oxhive ovmf swtpm nftables smartmontools apparmor 2>/dev/null"))
    for u in UNITS:
        check(wait(lambda: sh("systemctl", "is-active", u) == "active", 30), u, sh("systemctl", "is-active", u))
    first = wait(password)
    if not check(first, "the first password is written"):
        return
    api = Api()
    s, v = wait(lambda: (lambda r: r if r[0] == 200 else None)(api.call("POST", "/login", {"user": "admin", "password": first}))) or (0, "")
    if not check(s == 200, "the page lets the administrator in", s):
        return
    s, v = api.call("GET", "/modules")
    print(json.dumps(v)[:1500])
    s, v = api.call("GET", "/drives")
    check(s == 200 and v["state"] in ("ok", "waiting"), "the drives", json.dumps(v)[:600])
    s, v = api.call("GET", "/updates")
    check(s == 200 and v["state"] == "ok", "the updates", json.dumps(v)[:300])
    s, v = api.call("GET", "/logs?limit=1000")
    check(s == 200 and not v["missing"], "the logs of all parts are read", v if s != 200 else v["missing"])
    hours(api)
    # The second one needs the firmware and the TPM of the distribution, where they are and as they are confined.
    for name, more in (("bios", {}), ("uefi", {"firmware": "uefi", "secure_boot": True, "tpm": True})):
        settings = {"name": f"trial-{name}", "cores": 1, "memory_mib": 256, **more}
        s, v = api.task("POST", "/vms", {"id": 9001, "settings": settings, "disks": [{"size_gib": 1}]})
        if not check(v and s == 202 and v["state"] == "ok", name, "a machine is made", s, v):
            continue
        s, v = api.task("POST", "/vms/9001/power/start")
        check(v and s == 202 and v["state"] == "ok", name, "it starts", s, v)
        time.sleep(5)
        s, v = api.call("GET", "/vms/9001")
        check(s == 200 and "running" in json.dumps(v), name, "it is running", json.dumps(v)[:400])
        s, _ = api.task("POST", "/vms/9001/power/stop")
        s, v = api.task("DELETE", "/vms/9001")
        check(v and s == 202 and v["state"] == "ok", name, "it is deleted", s, v)


if __name__ == "__main__":
    if sys.argv[1:] != ["--throwaway"] or os.geteuid() != 0:
        sys.exit(__doc__)
    main()
    if failed:
        print(sh("journalctl", "--no-pager", "-n", "150", *(x for u in UNITS for x in ("-u", u))).replace(password() or "\0", "(hidden)"))
        print(sh("sh", "-c", "grep -v Password: /var/lib/oxhive/logs/vm.log | tail -60; journalctl --no-pager -k | grep -i denied | tail -20"))
    print(f"{len(failed)} failed")
    sys.exit(bool(failed))
