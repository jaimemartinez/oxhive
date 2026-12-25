#!/usr/bin/env python3
"""Certificates from Pebble, the server that Let's Encrypt makes for tests, with an authority of its own.

    cargo build -p oxhive-vm
    CI=true python3 crates/oxhive-vm/tests/real/acme.py target/debug/oxhive-vm

It needs Go, QEMU, openssl and systemd. It downloads Pebble and its server of names, so it is only for a machine that
is thrown away afterwards, and refuses to run without CI=true. The names only exist in that server and
lead to this computer: no public authority is asked, and nobody has an account. It takes a few minutes.
"""
import json, os, secrets, socket, ssl, subprocess, sys, tempfile, time, urllib.error, urllib.request

if os.environ.get("CI") != "true":
    sys.exit("Only for a machine that is thrown away afterwards: it downloads and runs other programs")

BIN = os.path.abspath(sys.argv[1])
ROOT = tempfile.mkdtemp(prefix="oxhive-acme-")
NAMES = ["node.example.com", "vm.example.com"]
DIRECTORY = "https://127.0.0.1:14000/dir"
# How long each certificate lasts, to see one renewed.
LIFE = 90
BEGAN, failures, started = time.time(), [], []


def say(*a):
    print(f"[{time.time() - BEGAN:6.1f}]", *a, flush=True)


def check(what, good, detail=""):
    say("good  " if good else "FAILED", what, "" if good else detail)
    if not good:
        failures.append(what)


def run(*cmd, **more):
    r = subprocess.run(cmd, text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, **more)
    if r.returncode:
        raise SystemExit(f"{' '.join(cmd[:4])}... ended with {r.returncode}:\n{r.stdout[-3000:]}")
    return r.stdout


def start(name, *cmd, **env):
    p = subprocess.Popen(cmd, stdin=subprocess.DEVNULL, stdout=open(f"{ROOT}/{name}.log", "a"), stderr=subprocess.STDOUT, env={**os.environ, **env})
    started.append(p)
    return p


def stop(p):
    p.terminate()
    p.wait(60)


def log(name):
    with open(f"{ROOT}/{name}.log", errors="replace") as f:
        return f.read()


def until(what, f, limit=90):
    end, last = time.time() + limit, None
    while time.time() < end:
        try:
            r = f()
            if r:
                return r
        except OSError as e:
            last = e
        time.sleep(0.5)
    raise SystemExit(f"never: {what} ({last})")


def pebble():
    run("openssl", "req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "2", "-subj", "/CN=Trial authority", "-keyout", f"{ROOT}/ca.key", "-out", f"{ROOT}/ca.pem")
    run("openssl", "req", "-newkey", "rsa:2048", "-nodes", "-subj", "/CN=pebble", "-keyout", f"{ROOT}/pebble.key", "-out", f"{ROOT}/pebble.csr")
    with open(f"{ROOT}/ext", "w") as f:
        f.write("subjectAltName=IP:127.0.0.1\nextendedKeyUsage=serverAuth\n")
    run("openssl", "x509", "-req", "-days", "2", "-in", f"{ROOT}/pebble.csr", "-CA", f"{ROOT}/ca.pem", "-CAkey", f"{ROOT}/ca.key", "-CAcreateserial", "-extfile", f"{ROOT}/ext", "-out", f"{ROOT}/pebble.pem")
    for program in ("pebble", "pebble-challtestsrv"):
        run("go", "install", f"github.com/letsencrypt/pebble/v2/cmd/{program}@latest", env={**os.environ, "GOBIN": ROOT})
    say(next(l for l in run("go", "version", "-m", f"{ROOT}/pebble").splitlines() if "\tmod\t" in l).strip())
    with open(f"{ROOT}/pebble.json", "w") as f:
        json.dump({"pebble": {"listenAddress": "127.0.0.1:14000", "managementListenAddress": "127.0.0.1:15000", "certificate": f"{ROOT}/pebble.pem", "privateKey": f"{ROOT}/pebble.key", "httpPort": 5002, "tlsPort": 5001,
                              "ocspResponderURL": "", "externalAccountBindingRequired": False, "profiles": {"default": {"description": "Short", "validityPeriod": LIFE}}}}, f)
    start("names", f"{ROOT}/pebble-challtestsrv", "-dnsserver", "127.0.0.1:8053", "-management", "127.0.0.1:8055", "-defaultIPv4", "127.0.0.1", "-defaultIPv6", "", "-http01", "", "-https01", "", "-tlsalpn01", "", "-doh", "")
    # It refuses some of its good numbers on purpose, as any authority may.
    start("pebble", f"{ROOT}/pebble", "-config", f"{ROOT}/pebble.json", "-dnsserver", "127.0.0.1:8053", PEBBLE_VA_NOSLEEP="1", PEBBLE_WFE_NONCEREJECT="20")
    ctx = ssl.create_default_context(cafile=f"{ROOT}/ca.pem")
    root = until("Pebble answers", lambda: urllib.request.urlopen("https://127.0.0.1:15000/roots/0", context=ctx, timeout=5).read())
    with open(f"{ROOT}/root.pem", "wb") as f:
        f.write(root)


def oxhive(name, data, *more):
    return start(name, BIN, "--data", f"{ROOT}/{data}", "serve", "--listen", "127.0.0.1:18170", "--accel", "tcg", "--https", "127.0.0.1:5001", "--https-name", ",".join(NAMES),
                 "--https-acme", DIRECTORY, "--https-acme-ca", f"{ROOT}/ca.pem", "--https-acme-mail", "admin@example.com", *more)


def seen(name):
    """The certificate that a browser gets, if it comes from the authority."""
    ctx = ssl.create_default_context(cafile=f"{ROOT}/root.pem")
    try:
        with socket.create_connection(("127.0.0.1", 5001), 5) as tcp, ctx.wrap_socket(tcp, server_hostname=name) as s:
            s.sendall(f"GET / HTTP/1.1\r\nHost: {name}\r\nConnection: close\r\n\r\n".encode())
            return s.recv(12).startswith(b"HTTP/1.1 200") and s.getpeercert()["serialNumber"]
    except ssl.SSLError:
        return None


def call(method, path, body=None, cookie=""):
    r = urllib.request.Request(f"http://127.0.0.1:18170/api{path}", method=method, data=json.dumps(body).encode() if method != "GET" else None, headers={"content-type": "application/json", "x-oxhive": "1", "cookie": cookie})
    try:
        with urllib.request.urlopen(r, timeout=30) as x:
            return x.status, json.loads(x.read() or "null"), (x.headers.get("set-cookie") or "").split(";")[0]
    except urllib.error.HTTPError as e:
        return e.code, e.read().decode(errors="replace"), ""


def main():
    pebble()
    p = oxhive("no-terms", "tls")
    until("it says that the terms have to be accepted", lambda: "--https-acme-agree" in log("no-terms"))
    check("without accepting the terms there is no certificate, and the rest works", not seen(NAMES[0]) and "New HTTPS certificate" not in log("no-terms"))
    stop(p)
    p = oxhive("tls", "tls", "--https-acme-agree")
    first = until("a certificate through the port of HTTPS", lambda: seen(NAMES[0]))
    check("it is good for each name", all(seen(n) == first for n in NAMES))
    # The hour that it leaves between one and the next would be too long for this trial.
    time.sleep(LIFE * 0.7)
    os.remove(f"{ROOT}/tls/tls/acme/plan.json")
    second = until("another one after the first", lambda: next((s for s in [seen(NAMES[0])] if s and s != first), None), 60)
    check("renewed without a restart", second and p.poll() is None)
    stop(p)

    p = oxhive("plain", "plain", "--https-acme-agree", "--https-acme-http", "127.0.0.1:5002")
    until("a certificate through the port without encryption", lambda: seen(NAMES[1]))
    with socket.socket() as s:
        check("that port is closed afterwards", s.connect_ex(("127.0.0.1", 5002)) != 0)
    stop(p)

    # Nobody answers where the authority goes to look.
    secret = secrets.token_hex(12)
    run(BIN, "--data", f"{ROOT}/nobody", "passwd", input=secret + "\n")
    way = f"{ROOT}/acme.sock"
    p = oxhive("nobody", "nobody", "--https-acme-agree", "--https-acme-http", way)
    until("it says why there is none", lambda: "was not proved" in log("nobody"), 330)
    check("a name that cannot be proved leaves the self-signed one", not seen(NAMES[0]))
    say("       it says:", next(l for l in log("nobody").splitlines() if "was not proved" in l))
    admin = call("POST", "/login", {"user": "admin", "password": secret})[2]
    v = call("GET", "/https", cookie=admin)[1]
    check("the page says how far it got", v["by"] == "self" and v["authority"]["due"] and v["authority"]["error"]["step"] == "proof" and v["authority"]["failures"] == 1, v)
    status, body, _ = call("POST", "/https/renew", cookie=admin)
    check("not twice in a minute", status == 409 or time.time() - v["authority"]["tried"] >= 60, (status, body))
    # As in the units of the package: systemd has the port and leads it to a socket.
    server = start("way", "systemd-socket-activate", "-l", "127.0.0.1:5002", "/usr/lib/systemd/systemd-socket-proxyd", "--connections-max=32", way)
    until("it may be asked again", lambda: call("POST", "/https/renew", cookie=admin)[0] == 202)
    until("a certificate because somebody asked", lambda: seen(NAMES[0]))
    v = until("the page shows it", lambda: (lambda v: v["by"] == "authority" and v)(call("GET", "/https", cookie=admin)[1]))
    check("the page shows the new one, without the failure", sorted(v["certificate"]["names"]) == NAMES and not v["authority"]["error"], v)
    until("the socket goes away with the order", lambda: not os.path.exists(way), 10)
    stop(server)
    stop(p)


try:
    main()
except SystemExit as e:
    check("to the end", False, e)
finally:
    for p in reversed(started):
        if p.poll() is None:
            stop(p)
    if failures:
        for f in sorted(os.listdir(ROOT)):
            if f.endswith(".log"):
                # The first start of each data folder writes a password.
                print(f"==== {f}\n" + "\n".join(l for l in log(f[:-4]).splitlines()[-60:] if "Password" not in l))
say("FAILED: " + "; ".join(failures) if failures else "Everything good")
sys.exit(bool(failures))
