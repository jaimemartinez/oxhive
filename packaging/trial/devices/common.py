"""What node.py and units.py share."""
import glob, http.client, json, os, re, subprocess, sys, time

ASK = sys.argv[3]
failed = []


def check(good, *what):
    print("ok  " if good else "FAIL", *what, flush=True)
    if not good:
        failed.append(what)
    return good


def wait(what, seconds=30):
    end = time.time() + seconds
    while True:
        v = what()
        if v or time.time() > end:
            return v
        time.sleep(0.2)


def outside(order):
    with open(f"{ASK}/do.new", "w") as f:
        f.write(order)
    os.rename(f"{ASK}/do.new", f"{ASK}/do")
    assert wait(lambda: not os.path.exists(f"{ASK}/do")), "nobody is outside"


def usb(serial):
    for d in glob.glob("/sys/bus/usb/devices/*/serial"):
        if open(d).read().strip() == serial:
            return os.path.dirname(d)


def driver(serial):
    d = usb(serial)
    l = glob.glob(f"{d}/*:1.0/driver") if d else []
    return os.path.basename(os.path.realpath(l[0])) if l else None


def disk(serial):
    d = usb(serial)
    l = glob.glob(f"{d}/*:1.0/host*/target*/*/block/*") if d else []
    return "/dev/" + os.path.basename(l[0]) if l else None


def wrote(how, *names, seconds=180):
    """Whether what started from one of those drives wrote in it. It is seen from outside, in the image."""
    return wait(lambda: next((n for n in names if os.path.exists(f"{ASK}/{how}-{n}")), None), seconds)


def sh(*a):
    return subprocess.run(a, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True).stdout.strip()


class Api:
    cookie = None

    def __init__(self, port):
        self.port = port

    def login(self, log):
        """With the first password, which is written there."""
        word = re.search(r"[Pp]assword[^:]*: *(\S+)", open(log).read()).group(1)
        try:
            return self.call("POST", "/login", {"user": "admin", "password": word})[0] < 300
        except OSError:
            return False

    def call(self, method, path, body=None, raw=None):
        c = http.client.HTTPConnection("127.0.0.1", self.port, timeout=60)
        c.request(method, "/api" + path, raw if body is None else json.dumps(body), {"x-oxhive": "1", "content-type": "application/json" if raw is None else "application/octet-stream"} | ({"cookie": self.cookie} if self.cookie else {}))
        r = c.getresponse()
        text = r.read().decode()
        if r.getheader("set-cookie"):
            self.cookie = r.getheader("set-cookie").split(";")[0]
        return r.status, json.loads(text) if text[:1] in ("{", "[") else text

    def task(self, method, path, body=None):
        """What went wrong, or nothing."""
        status, v = self.call(method, path, body)
        if status != 202:
            return None if status < 300 else str(v)
        t = wait(lambda: (lambda t: t if t["state"] != "running" else None)(self.call("GET", f"/tasks/{v['task']}")[1]), 90)
        return t.get("message") or "failed" if t["state"] == "error" else None


def end():
    print("FAILED: %d" % len(failed) if failed else "ALL GOOD")
    sys.exit(bool(failed))
