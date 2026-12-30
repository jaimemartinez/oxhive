#!/usr/bin/env python3
"""The audit log sent to a real rsyslog, with TLS: what arrives, what waits while it is away, and that nothing is missing.

    cargo build -p oxhive-vm
    CI=true python3 crates/oxhive-vm/tests/real/syslog.py target/debug/oxhive-vm

It installs packages with sudo, so it is only for a machine that is thrown away afterwards, and refuses
to run without CI=true. The certificates and the passwords are made here, and gone at the end.
"""
import http.client, json, os, shutil, signal, subprocess, sys, tempfile, time

if os.environ.get("CI") != "true":
    sys.exit("Only for a machine that is thrown away afterwards: it installs packages")

BIN = os.path.abspath(sys.argv[1])
ROOT, DATA = tempfile.mkdtemp(prefix="oxhive-syslog-"), tempfile.mkdtemp(prefix="oxhive-syslog-data-")
GOT, PORT, HTTP = f"{ROOT}/oxhive.log", 16514, 18006
failures, running = [], {}
PASSWORD = "Trial-" + os.urandom(8).hex()


def check(what, good, detail=""):
    print("good  " if good else "FAILED", what, "" if good else detail, flush=True)
    if not good:
        failures.append(what)


def run(*cmd, **more):
    r = subprocess.run(cmd, text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, **more)
    if r.returncode:
        raise SystemExit(f"{' '.join(cmd[:4])}... ended with {r.returncode}:\n{r.stdout[-3000:]}")
    return r.stdout


def until(what, f, limit=60):
    end = time.time() + limit
    while time.time() < end:
        r = f()
        if r:
            return r
        time.sleep(0.2)
    raise SystemExit(f"never: {what}: {call('GET', '/audit/away')}")


def authority(name, host):
    """One of its own, and a certificate for `host`."""
    at = f"{ROOT}/{name}"
    run("openssl", "req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "2", "-subj", f"/CN={name}", "-keyout", f"{at}-ca.key", "-out", f"{at}-ca.pem",
        "-addext", "basicConstraints=critical,CA:TRUE")
    run("openssl", "req", "-newkey", "rsa:2048", "-nodes", "-subj", f"/CN={host}", "-keyout", f"{at}.key", "-out", f"{at}.csr")
    with open(f"{at}.ext", "w") as f:
        f.write(f"subjectAltName=DNS:{host}\nextendedKeyUsage=serverAuth\n")
    run("openssl", "x509", "-req", "-days", "2", "-in", f"{at}.csr", "-CA", f"{at}-ca.pem", "-CAkey", f"{at}-ca.key", "-CAcreateserial", "-extfile", f"{at}.ext", "-out", f"{at}.pem")
    return at


def rsyslog(at):
    """As docs/AUDIT.md says, but for its folders."""
    with open(f"{ROOT}/rsyslog.conf", "w") as f:
        f.write(f"""global(workDirectory="{ROOT}" maxMessageSize="64k" defaultNetstreamDriver="gtls"
  defaultNetstreamDriverCAFile="{at}-ca.pem" defaultNetstreamDriverCertFile="{at}.pem" defaultNetstreamDriverKeyFile="{at}.key")
module(load="imtcp" streamDriver.name="gtls" streamDriver.mode="1" streamDriver.authMode="anon")
template(name="oxhive" type="string" string="%msg%\\n")
input(type="imtcp" port="{PORT}" address="127.0.0.1")
if $app-name == "oxhive" then action(type="omfile" file="{GOT}" template="oxhive")
""")
    log = open(f"{ROOT}/rsyslog.out", "a")
    running["rsyslog"] = subprocess.Popen([f"{ROOT}/rsyslogd", "-n", "-f", f"{ROOT}/rsyslog.conf", "-i", f"{ROOT}/rsyslog.pid"], stdout=log, stderr=log)
    time.sleep(1)
    if running["rsyslog"].poll() is not None:
        raise SystemExit(open(f"{ROOT}/rsyslog.out").read())


def server():
    log = open(f"{ROOT}/oxhive.out", "a")
    running["oxhive"] = subprocess.Popen([BIN, "--data", DATA, "serve", "--listen", f"127.0.0.1:{HTTP}", "--accel", "tcg"], stdout=log, stderr=log)
    end = time.time() + 60
    while time.time() < end:
        try:
            http.client.HTTPConnection("127.0.0.1", HTTP, timeout=5).connect()
            return login()
        except OSError:
            time.sleep(0.2)
    raise SystemExit(open(f"{ROOT}/oxhive.out").read())


def stop(name, how=signal.SIGTERM):
    p = running.pop(name)
    p.send_signal(how)
    p.wait(60)


cookie = ""


def call(method, path, body=None):
    c = http.client.HTTPConnection("127.0.0.1", HTTP, timeout=30)
    c.request(method, f"/api{path}", json.dumps(body) if body is not None else None, {"content-type": "application/json", "x-oxhive": "1", "cookie": cookie})
    r = c.getresponse()
    text = r.read().decode()
    global_cookie = r.getheader("set-cookie")
    try:
        text = json.loads(text)
    except ValueError:
        pass
    return r.status, text, global_cookie


def login():
    global cookie
    status, body, c = call("POST", "/login", {"user": "admin", "password": PASSWORD})
    if status >= 300:
        raise SystemExit(f"it does not log in: {status} {body}")
    cookie = c.split(";")[0]


def act(name):
    """Two changes, two records each."""
    status, body, _ = call("POST", "/users", {"name": name, "password": PASSWORD, "access": {"role": "viewer", "vms": None}})
    assert status < 300, body
    status, body, _ = call("DELETE", f"/users/{name}")
    assert status < 300, body


def received():
    return open(GOT).read() if os.path.exists(GOT) else ""


def away():
    return call("GET", "/audit/away")[1]


def tell(at, host="localhost"):
    status, body, _ = call("PUT", "/audit/away", {"host": host, "port": PORT, "ca": open(f"{at}-ca.pem").read()})
    if status != 204:
        raise SystemExit(f"{status} {body}")


def main():
    run("sudo", "-n", "apt-get", "install", "-y", "-qq", "rsyslog", "rsyslog-gnutls", "openssl")
    print(run("/usr/sbin/rsyslogd", "-v").splitlines()[0])
    # Ubuntu lets the installed one read only its own folders.
    shutil.copy("/usr/sbin/rsyslogd", ROOT)
    subprocess.run([BIN, "--data", DATA, "passwd"], input=PASSWORD + "\n", text=True, check=False)
    good, other = authority("good", "localhost"), authority("other", "logs.example.com")
    rsyslog(good)
    server()
    act("before")

    tell(other)
    why = until("why it is refused", lambda: away()["why"])
    check("a certificate of another authority is refused", "authority this server does not know" in why and not received(), why)
    tell(good)
    until("what there was", lambda: '"before"' in received())
    act("during")
    began = time.time()
    until("the next one", lambda: '"during"' in received())
    check("a record arrives at once", time.time() - began < 3, time.time() - began)

    stop("rsyslog", signal.SIGKILL)
    until("it is noticed", lambda: away()["since"])
    for n in range(20):
        act(f"kept{n}")
    v = away()
    check("it says since when, why, and how many wait", v["since"] and v["why"] and v["waiting"] >= 80, v)
    stop("oxhive")
    server()
    act("later")
    v = away()
    check("it is remembered after a restart of Oxhive", v["since"] and v["waiting"] >= 84, v)
    rsyslog(good)
    until("what waited", lambda: '"later"' in received(), 120)
    until("it says that it arrives", lambda: away()["since"] is None and away()["waiting"] == 0, 120)

    last = call("GET", "/audit?limit=1")[1]["head"]
    until("the last one", lambda: last["hash"] in received())
    out = subprocess.run([BIN, "--data", DATA, "audit", "verify", "--received", GOT, "--head", f"{last['seq']}:{last['hash']}"], text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    print(out.stdout)
    check("what arrived is whole, from the first one to the last", out.returncode == 0 and "from 1 to" in out.stdout, out.stdout)
    check("no password is in it", PASSWORD not in received())
    lines = received().splitlines()
    with open(f"{ROOT}/cut.log", "w") as f:
        f.write("\n".join(l for l in lines if '"kept7"' not in l) + "\n")
    out = subprocess.run([BIN, "--data", DATA, "audit", "verify", "--received", f"{ROOT}/cut.log"], text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    check("one that is missing there is noticed", out.returncode != 0 and "missing" in out.stdout, out.stdout)

    status, body, _ = call("DELETE", "/audit/away", {})
    check("it can be stopped, and that is the last thing that it says", status == 204 and '"audit.here"' in received(), f"{status} {body}")


try:
    main()
finally:
    for name in list(running):
        stop(name)
    if failures:
        print(open(f"{ROOT}/oxhive.out").read()[-3000:], open(f"{ROOT}/rsyslog.out").read()[-3000:])
    shutil.rmtree(ROOT, ignore_errors=True)
    shutil.rmtree(DATA, ignore_errors=True)
print("FAILED: " + ", ".join(failures) if failures else "All good")
sys.exit(bool(failures))
