#!/usr/bin/env python3
"""The sign-in rules and an earlier version: whoever goes back to it gets in, and nobody is left outside.

    python3 crates/oxhive-vm/tests/real/older_sign_in.py NEW OLD

NEW and OLD are two programs oxhive-vm. Everything is in a temporary folder.
"""
import http.client, json, os, secrets, subprocess, sys, tempfile, time

NEW, OLD, PORT = os.path.abspath(sys.argv[1]), os.path.abspath(sys.argv[2]), 18011
bad = 0


def say(ok, what, detail=""):
    global bad
    bad += not ok
    print("good  " if ok else "FAILED", what, "" if ok else detail, flush=True)


def call(method, path, body=None, cookie=""):
    c = http.client.HTTPConnection("127.0.0.1", PORT, timeout=20)
    c.request(method, f"/api{path}", body and json.dumps(body), {"content-type": "application/json", "x-oxhive": "1", "cookie": cookie})
    r = c.getresponse()
    text, cookies = r.read().decode(), [v for k, v in r.getheaders() if k.lower() == "set-cookie"]
    return r.status, text, next((v.split(";")[0] for v in cookies if "known" not in v), "")


class Running:
    def __init__(self, program, data):
        self.p = subprocess.Popen([program, "--data", data, "serve", "--listen", f"127.0.0.1:{PORT}", "--accel", "tcg"], stdout=log, stderr=log)

    def __enter__(self):
        for _ in range(100):
            try:
                return call("GET", "/me")
            except OSError:
                time.sleep(0.2)
        raise SystemExit("it does not answer")

    def __exit__(self, *_):
        self.p.terminate()
        self.p.wait(40)


with tempfile.TemporaryDirectory() as root:
    log, data, secret = open(f"{root}/log", "w"), f"{root}/data", secrets.token_urlsafe(18)
    login = {"user": "admin", "password": secret}
    subprocess.run([NEW, "--data", data, "passwd"], input=secret + "\n", text=True, check=True, stdout=log)
    with Running(NEW, data):
        status, text, cookie = call("POST", "/login", login)
        rules = json.loads(call("GET", "/sign-in", cookie=cookie)[1])
        say(status == 200 and rules == {"second_factor": "nobody", "idle_minutes": 60, "longest_hours": 12}, "a new node has the rules of a new node", f"{status} {rules}")
        call("POST", "/login", {**login, "password": "not that one"})
    with open(f"{data}/signing.json", "w") as f:
        json.dump({**rules, "second_factor": "everybody"}, f)
    with Running(NEW, data):
        cookie = call("POST", "/login", login)[2]
        say(call("GET", "/vms", cookie=cookie)[0] == 403, "a required second factor is asked for")
    with Running(OLD, data):
        status, text, cookie = call("POST", "/login", login)
        say(status == 200 and call("GET", "/vms", cookie=cookie)[0] == 200, "the earlier version lets them in and work", f"{status} {text}")
        say(call("GET", "/audit", cookie=cookie)[0] == 200, "and shows the audit log")
    with Running(NEW, data):
        cookie = call("POST", "/login", login)[2]
        say(call("GET", "/vms", cookie=cookie)[0] == 403, "back on this one, what was required is required again")
    subprocess.run([NEW, "--data", data, "passwd", "--drop-sign-in-rules"], input=secret + "\n", text=True, check=True, stdout=log)
    with Running(NEW, data):
        cookie = call("POST", "/login", login)[2]
        say(call("GET", "/vms", cookie=cookie)[0] == 200, "from the console of the node there is a way in")
    # A node from before has no file, and nothing changes for it.
    old = f"{root}/old"
    subprocess.run([OLD, "--data", old, "passwd"], input=secret + "\n", text=True, check=True, stdout=log)
    with Running(NEW, old):
        cookie = call("POST", "/login", login)[2]
        rules = json.loads(call("GET", "/sign-in", cookie=cookie)[1])
        say(rules == {"second_factor": "nobody", "idle_minutes": None, "longest_hours": 12}, "a node from before goes on as it was", rules)
    if bad:
        print(open(f"{root}/log").read()[-4000:])
print("All good" if not bad else f"{bad} wrong")
sys.exit(bool(bad))
