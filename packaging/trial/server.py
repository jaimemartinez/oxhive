"""Oxhive on a drive of failing.py, through its API, for the trials next to this one."""
import http.client, json, os, re, secrets, subprocess
from failing import ROOT, run, until


class Oxhive:
    """A new one, or with `secret`, on the data that another one left."""

    def __init__(self, bin, port, data=f"{ROOT}/data", secret=None, more=(), backups=f"{ROOT}/backups", accel="tcg"):
        self.bin, self.more, self.backups, self.accel = bin, more, backups, accel
        self.port, self.data, self.cookie, self.secret = port, data, "", secret or f"Trial-{secrets.token_hex(8)}"
        if not secret:
            os.makedirs(self.data)
            run(bin, "--data", self.data, "passwd", input=self.secret + "\n")
        self.log = open(f"{ROOT}/oxhive.log", "a")
        self.start()

    def start(self):
        self.cookie = ""
        self.p = subprocess.Popen([self.bin, "--data", self.data, "serve", "--listen", f"127.0.0.1:{self.port}", "--accel", self.accel, "--backup-dir", self.backups, "--supervisor", "127.0.0.1:1", *self.more], stdin=subprocess.DEVNULL, stdout=self.log, stderr=self.log)
        # Whatever it answers: an older one does not know this.
        until("the server answers", lambda: self.call("GET", "/login/company")[0])
        status, _, headers = self.call("POST", "/login", {"user": "admin", "password": self.secret})
        if status != 200:
            raise SystemExit(f"nobody can log in: {status}")
        self.cookie = headers["set-cookie"].split(";")[0]

    def stop(self):
        self.p.terminate()
        self.p.wait(60)

    def call(self, method, path, body=None):
        c = http.client.HTTPConnection("127.0.0.1", self.port, timeout=120)
        try:
            file = hasattr(body, "read")
            c.request(method, f"/api{path}", body if body is None or file else json.dumps(body), {"content-type": "application/octet-stream" if file else "application/json", "x-oxhive": "1", "cookie": self.cookie})
            r = c.getresponse()
            t = r.read().decode(errors="replace")
            return r.status, json.loads(t) if t and r.status < 300 else t, {k.lower(): v for k, v in reversed(r.getheaders())}
        except (OSError, http.client.HTTPException) as e:
            return 0, repr(e), {}
        finally:
            c.close()

    def do(self, method, path, body=None):
        """Until it is done, if it is a task."""
        status, said, _ = self.call(method, path, body)
        if not 200 <= status < 300:
            raise SystemExit(f"{method} {path}: {status} {said}")
        if status == 202:
            task = {}

            def over():
                task.update(self.call("GET", f"/tasks/{said['task']}")[1])
                return task["state"] != "running"

            until(f"{method} {path}", over, 300)
            if task["state"] != "ok":
                raise SystemExit(f"{method} {path}: {task}")
        return said

    def vm(self, id):
        return self.call("GET", f"/vms/{id}")[1]

    def prepare(self, mib):
        """A machine with something in all of its disk, off, and its backup."""
        with open(f"{ROOT}/full.raw", "wb") as f:
            for _ in range(mib):
                f.write(os.urandom(1 << 20))
        with open(f"{ROOT}/full.raw", "rb") as f:
            self.do("PUT", "/imports/full.raw", f)
        self.do("POST", "/imports/full.raw", {"id": 100, "name": "full", "memory_mib": 128, "cores": 1})
        self.do("POST", "/vms/100/backups", {})
        backups = json.dumps(self.do("GET", "/backups"))
        self.backup = re.search(r'"id": "([^"]*100-\d+-[^"]*)"', backups).group(1)
