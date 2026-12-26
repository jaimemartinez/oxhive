#!/usr/bin/env python3
"""Runs inside the machine of tpm.py, at each start, and switches it off when it has done its part."""
import http.client, json, os, re, subprocess, time, traceback

STATE = "/var/lib/trial.json"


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

    def task(self, method, path, body=None):
        s, v = self.call(method, path, body)
        if s != 202:
            return False, v
        def ended():
            t = self.call("GET", f"/tasks/{v['task']}")[1]
            return t if isinstance(t, dict) and t.get("state") in ("ok", "error") else None
        t = wait(ended, 200)
        return bool(t) and t["state"] == "ok", t


def password():
    try:
        m = re.search(r"Password: (\S+)", open("/var/lib/oxhive/logs/vm.log").read())
    except FileNotFoundError:
        return None
    return m and m.group(1)


def starts(api, good, what):
    ok, v = api.task("POST", "/vms/9001/power/start")
    check(ok == good, what, v)
    if ok:
        time.sleep(3)
        api.task("POST", "/vms/9001/power/stop")
    return v


def main():
    known = json.load(open(STATE)) if os.path.exists(STATE) else {"part": 0}
    part = known["part"]
    if part == 0:
        env = dict(os.environ, DEBIAN_FRONTEND="noninteractive")
        subprocess.run(["apt-get", "update", "-q"], env=env)
        # With what it recommends: the libraries of the TPM are there.
        r = subprocess.run(["apt-get", "install", "-y", "-q", "/mnt/trial/oxhive.deb"], env=env, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
        if not check(r.returncode == 0, "the package is installed", r.stdout[-1500:] if r.returncode else ""):
            return
        say(sh("sh", "-c", "systemd-creds has-tpm2; systemctl --version | head -1; dpkg-query -W 'libtss2*' | tr '\\n' ' '"))
    api = Api()
    known.setdefault("password", wait(password))
    entered = wait(lambda: api.call("POST", "/login", {"user": "admin", "password": known["password"]})[0] in range(200, 300))
    if not check(entered, "the page lets the administrator in"):
        return
    state = lambda: api.call("GET", "/encryption")[1]
    opened = lambda seconds: wait(lambda: state().get("state") == "open", seconds)
    if part == 0:
        check(wait(lambda: state().get("no_tpm", "") is None, 60), "it has a TPM", state())
        s, v = api.call("POST", "/encryption/recovery")
        if not check(s == 200, "it shows a recovery key", s):
            return
        known["paper"] = v["recovery"]
        s, v = api.call("POST", "/encryption", {"recovery": known["paper"], "opens": {"by": "tpm"}})
        if not check(s == 204, "it is opened by the TPM", s, v):
            return
        settings = {"name": "locked", "cores": 1, "memory_mib": 128, "networks": []}
        ok, v = api.task("POST", "/vms", {"id": 9001, "settings": settings, "disks": [{"size_gib": 1, "encrypted": True}]})
        check(ok, "an encrypted machine is made", v)
        starts(api, True, "it starts")
        text = sh("sh", "-c", "find /var/lib/oxhive -name node.json -exec cat {} +; journalctl --no-pager -u 'oxhive*'; cat /var/lib/oxhive/logs/*.log")
        check('"sealed"' in text and known["paper"] not in text, "the recovery key is written nowhere")
    elif part in (1, 3):
        check(opened(120), "after a restart it opens alone", state())
        starts(api, True, "and the machine starts")
    else:
        wait(lambda: state().get("why"), 60)
        time.sleep(20)
        v = state()
        check(v["state"] == "closed" and v.get("why"), "with another TPM it does not open, and says why", v)
        starts(api, False, "and the machine does not start")
        s, v = api.call("POST", "/encryption/open", {"secret": known["paper"]})
        check(s == 204, "the recovery key opens it", s, v)
        starts(api, True, "and the machine starts")
        s, v = api.call("PUT", "/encryption/opening", {"by": "tpm"})
        check(s == 204, "the new TPM opens it from now on", s, v)
    known["part"] = part + 1
    with open(STATE, "w") as f:
        os.chmod(STATE, 0o600)
        json.dump(known, f)
    say(("CHOSEN", "ALONE", "RECOVERED", "ALONE-AGAIN")[part])


try:
    main()
except Exception:
    say("FAIL", traceback.format_exc().replace("\n", " | "))
if os.path.exists("/var/lib/oxhive"):
    say(sh("sh", "-c", "journalctl --no-pager -b -n 15 -u oxhive-seal | tr '\\n' '|'"))
subprocess.run(["sync"])
subprocess.run(["systemctl", "poweroff"])
