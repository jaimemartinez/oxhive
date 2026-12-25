#!/usr/bin/env python3
"""Whether the package works where it has just been installed: its services, its page and a small machine that starts.

    sudo packaging/trial/installed.py --throwaway

Only for a computer that is thrown away after: it leaves nothing, but it makes a machine and deletes it."""
import http.client, json, os, re, subprocess, sys, time

UNITS = ["oxhive.service", "oxhive-node.service", "oxhive-devices.socket", "oxhive-shares.service", "oxhive-update.service", "oxhive-machines.service"]
failed = []
# The most that is waited for anything, in seconds.
most = float("inf")


def check(good, *what):
    print("ok  " if good else "FAIL", *what, flush=True)
    if not good:
        failed.append(what)
    return good


def sh(*a):
    return subprocess.run(a, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True).stdout.strip()


def wait(what, seconds=90):
    end = time.time() + min(seconds, most)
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
