#!/usr/bin/env python3
"""The second copy in S3-compatible storage, set up from the page by its steps in the guide (docs/guide/32-far-copies.md).

    CI=true python3 packaging/trial/far-page.py target/debug/oxhive-vm [FOLDER FOR THE PICTURES]

The storage is MinIO, installed here with a certificate of its own: a bucket, a key that reads, lists and adds, and another that also deletes.
Everything about the copies is pressed in Chrome, except bringing the machine back. What the page says of each key is compared with what mc
can do with it. Before the good certificate, none is given, and then the one that `openssl req -x509` makes by default is used, which is that
of an authority: what the page says to do each time is done, and in the end it works.
It needs minio and mc in PATH, openssl, Chrome with chromedriver, qemu-img, and the name storage.example.com leading to this computer.
"""
import contextlib, json, os, secrets, shutil, subprocess, sys, time, traceback
from browser import Browser
from failing import ROOT, check, end, failures, run, say, until
from server import Oxhive

NAME, PORT, BUCKET, FOLDER = "storage.example.com", 9443, "copies-of-the-shop", "node-1"
URL = f"https://{NAME}:{PORT}"
SHOTS = sys.argv[2] if len(sys.argv) > 2 else ROOT
AT, CERTS, MC = f"{ROOT}/storage", f"{ROOT}/certs", f"{ROOT}/mc"
admin, adds, deletes = [(name, secrets.token_hex(16)) for name in ("storage-admin", "only-adds", "also-deletes")]
RIGHTS = ["s3:GetObject", "s3:PutObject"]


def mc(*a):
    return run("mc", "--config-dir", MC, *a)


def certificate(*more):
    """One for the storage, and nobody else signs it."""
    run("openssl", "req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "30", "-subj", f"/CN={NAME}", "-addext", f"subjectAltName=DNS:{NAME}", *more,
        "-keyout", f"{CERTS}/private.key", "-out", f"{CERTS}/public.crt")
    shutil.copy(f"{CERTS}/public.crt", f"{MC}/certs/CAs/storage.crt")
    return open(f"{CERTS}/public.crt").read()


class Storage:
    p = None

    def start(self):
        env = {**os.environ, "MINIO_ROOT_USER": admin[0], "MINIO_ROOT_PASSWORD": admin[1], "MINIO_BROWSER": "off"}
        self.p = subprocess.Popen(["minio", "server", "--address", f":{PORT}", "--certs-dir", CERTS, AT], env=env, stdin=subprocess.DEVNULL, stdout=open(f"{ROOT}/minio.log", "a"), stderr=subprocess.STDOUT)
        until("the storage answers", lambda: subprocess.run(["mc", "--config-dir", MC, "alias", "set", "it", URL, *admin], capture_output=True).returncode == 0)

    def stop(self):
        if self.p:
            self.p.terminate()
            self.p.wait(30)


def key(who, rights):
    policy = {"Version": "2012-10-17", "Statement": [
        {"Effect": "Allow", "Action": ["s3:ListBucket", "s3:GetBucketLocation"], "Resource": [f"arn:aws:s3:::{BUCKET}"]},
        {"Effect": "Allow", "Action": rights, "Resource": [f"arn:aws:s3:::{BUCKET}/*"]}]}
    with open(f"{ROOT}/{who[0]}.json", "w") as f:
        json.dump(policy, f)
    mc("admin", "policy", "create", "it", who[0], f"{ROOT}/{who[0]}.json")
    mc("admin", "user", "add", "it", *who)
    mc("admin", "policy", "attach", "it", who[0], "--user", who[0])


def there():
    """The names in the bucket, by the storage and not by Oxhive."""
    return [json.loads(l)["key"] for l in mc("ls", "--recursive", "--json", f"it/{BUCKET}").splitlines()]


def can(who):
    """What that key can do to something that is there already, tried without Oxhive: (delete, write over)."""
    mc("alias", "set", "as-it", URL, *who)
    for name in ("one", "two"):
        with open(f"{ROOT}/{name}", "w") as f:
            f.write(name)
    at = f"{BUCKET}/tried-by-hand"
    mc("cp", f"{ROOT}/one", f"it/{at}")

    def works(*a):
        return subprocess.run(["mc", "--config-dir", MC, *a], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL).returncode == 0

    over = works("cp", f"{ROOT}/two", f"as-it/{at}") and mc("cat", f"it/{at}") == "two"
    gone = works("rm", f"as-it/{at}")
    if not gone:
        mc("rm", f"it/{at}")
    say(f"the key {who[0]}, by hand: {'deletes' if gone else 'does not delete'}, {'writes over' if over else 'does not write over'}")
    return gone, over


def sentence(powers):
    gone, over = powers
    return "This key can delete what is there" if gone else "This key cannot delete, but it can write over what is there" if over else "This key can only add"


def click(b, script, *args):
    """Again if the page took it away meanwhile, which `until` waits for."""
    def one():
        e = b.js(script, *args)
        if e:
            b.ask("POST", f"{b.at}/element/{next(iter(e.values()))}/click", {})
        return bool(e)
    b.until(f"something to press: {args}", one)


def press_in(b, row, text):
    """The button of one row of the page, as there are several with the same words."""
    click(b, """const r = [...document.querySelectorAll("h2")].find((e) => e.innerText.trim() === arguments[0])?.parentElement;
      return [...(r?.querySelectorAll("button, a") ?? [])].find((e) => e.checkVisibility() && !e.disabled && e.innerText.trim() === arguments[1]) ?? null;""", row, text)


def row(b, title="Second copy"):
    return b.js('return [...document.querySelectorAll("h2")].find((e) => e.innerText.trim() === arguments[0])?.parentElement.innerText ?? ""', title)


def shot(b, name):
    b.shot(f"{SHOTS}/{name}.png")


def tried(b, what, words):
    """After Try it and use it, what the dialog says and how long it takes."""
    began = time.time()
    b.press("Try it and use it")
    b.until(f"an answer about {what}", lambda: "It does not work" in b.text(), 120)
    took, said = time.time() - began, next(l for l in b.text().splitlines() if "It does not work" in l)
    say(f"{what}, in {took:.1f} s: {said}")
    shot(b, what.replace(" ", "-"))
    check(f"{what}: it says what to do", all(w in said for w in words), said)
    check(f"{what}: and at once", took < 15, took)


def tasks(o, words):
    return [t for t in o.call("GET", "/tasks")[1] if words in (t.get("message") or "")]


@contextlib.contextmanager
def seen(b):
    """What was on the screen when something did not go on."""
    try:
        yield
    except (Exception, SystemExit):
        shot(b, "where-it-stopped")
        raise


running = []
try:
    os.makedirs(SHOTS, exist_ok=True)
    for d in (AT, CERTS, f"{MC}/certs/CAs"):
        os.makedirs(d)
    s = Storage()
    running.append(s)
    authority = certificate()
    s.start()
    mc("mb", f"it/{BUCKET}")
    key(adds, RIGHTS)
    key(deletes, [*RIGHTS, "s3:DeleteObject"])
    powers = [can(k) for k in (adds, deletes)]
    check("the storage keeps what each key may do: the first does not delete and the second does", [p[0] for p in powers] == [False, True], powers)

    o = Oxhive(os.path.abspath(sys.argv[1]), 8941)
    running.append(o)
    o.prepare(24)
    with Browser(f"{ROOT}/chromedriver.log") as b, seen(b):
        b.enter(f"http://127.0.0.1:{o.port}/", o.secret)
        b.go(f"http://127.0.0.1:{o.port}/#/backups")
        # The page asks again every 2.5 seconds, and the free space changes: a button that says the same has to be the same one.
        mark = """const r = [...document.querySelectorAll("h2")].find((e) => e.innerText.trim() === "Second copy")?.parentElement, x = r?.querySelector("button");
          if (x && arguments[0]) x.marked = true; return !!x?.marked;"""
        b.until("the button is there", lambda: b.js(mark, True))
        kept = []
        for _ in range(4):
            time.sleep(3)
            with open(f"{ROOT}/filler", "ab") as f:
                f.write(bytes(8 << 20))
            kept.append(b.js(mark, False))
        os.remove(f"{ROOT}/filler")
        check("a button is not replaced under the finger because the free space changes", all(kept), kept)
        press_in(b, "Second copy", "Set up…")
        b.press("Far away…")
        b.reads("Copy the backups far away")
        b.choose("kind", "S3-compatible storage")
        for field, value in {"url": URL, "bucket": BUCKET, "folder": FOLDER, "region": "us-east-1", "key": adds[0], "secret": adds[1]}.items():
            b.write(field, value)
        shot(b, "the-fields")
        # The storage has to change its certificate, whether the node was given it or not: that is said first.
        tried(b, "without the certificate, which is that of an authority", ["CA:FALSE"])
        click(b, 'return [...document.querySelectorAll("dialog[open] summary")].find((e) => e.innerText.trim() === arguments[0]) ?? null', "Certificate of its own")
        b.write("ca", authority)
        tried(b, "with that of an authority", ["CA:FALSE"])

        s.stop()
        good = certificate("-addext", "basicConstraints=critical,CA:FALSE")
        s.start()
        tried(b, "with the certificate that it had before", ["not signed by the one that was given", "a new one"])
        b.write("ca", "")
        tried(b, "without its certificate", ["Certificate of its own"])
        b.write("ca", good)
        b.press("Try it and use it")
        b.reads("Create the second repository", 60)
        b.press("Show the recovery key")
        recovery = b.until("the recovery key", lambda: b.js('return document.querySelector("dialog[open] pre.secret")?.innerText ?? ""')).strip()
        check("nothing is created before the key is typed back", not any(k.endswith("format.json") for k in there()), there()[:5])
        b.write("typed", "not that one")
        b.press("Create", exact=True)
        time.sleep(3)
        check("with another key nothing is created either", not any(k.endswith("format.json") for k in there()), b.text()[-300:])
        b.write("typed", recovery)
        b.press("Create", exact=True)
        b.until("the place is ready", lambda: "copied to" in row(b), 90)
        say("the page says:", row(b))
        check("the page says what the key can do, as by hand", sentence(powers[0]) in row(b), row(b))
        shot(b, "the-place")

        press_in(b, "Second copy", "Copy now")
        b.until("the first is copied", lambda: "1 of 1 copied" in row(b), 120)
        names = there()
        check("everything is in the folder of the bucket", names and all(k.startswith(f"{FOLDER}/") for k in names), [k for k in names if not k.startswith(FOLDER)][:5])
        o.do("POST", "/vms/100/backups", {})
        b.until("the next one is copied by itself", lambda: "2 of 2 copied" in row(b), 120)
        check("the list says Copied", b.js('return document.querySelector("main")?.innerText ?? document.body.innerText').count("Copied") >= 2)
        shot(b, "copied")
        # The only thing that went wrong until here is the key that was typed wrong on purpose.
        wrong = [(t["action"], t.get("message")) for t in o.call("GET", "/tasks")[1] if t["state"] == "error"]
        check("nothing else failed", [w[0] for w in wrong] == ["create encrypted backup repository"], wrong)
        # There it has another name: those of the first repository say nothing outside of it.
        made = int(o.backup.split("-")[1])
        copy = next(c["id"] for c in o.do("GET", "/backups/copy")["items"] if c["created"] == made)
        check("the storage has that copy by its name", any(copy in k for k in there()), copy)

        press_in(b, "Second copy", "Open")
        b.reads("Second copy of the backups")
        b.press(f"Actions for {copy}")
        b.press("Verify", exact=True)
        b.until("the copy is read back", lambda: any(t["state"] == "ok" and t["action"] == f"verify second copy {copy}" for t in o.call("GET", "/tasks")[1]), 120)
        before = there()
        b.press(f"Actions for {copy}")
        b.press("Delete…", exact=True)
        b.reads("Delete second copy")
        b.press("Delete", exact=True)
        b.until("it cannot be deleted", lambda: tasks(o, "refuses it with this key"), 60)
        say("deleting with the key that only adds:", tasks(o, "refuses it with this key")[0]["message"])
        check("and nothing is missing there", set(before) <= set(there()), sorted(set(before) - set(there()))[:5])
        shot(b, "not-deleted")
        b.press("Cancel", exact=True)

        b.go(f"http://127.0.0.1:{o.port}/#/backups")
        press_in(b, "Second copy", "Change…")
        b.reads("Copy the backups far away")
        b.write("key", deletes[0])
        b.write("secret", deletes[1])
        b.press("Try it and use it")
        b.until("the page says that this one can delete", lambda: sentence(powers[1]) in row(b), 60)
        press_in(b, "Second copy", "Open")
        b.press(f"Actions for {copy}")
        b.press("Delete…", exact=True)
        b.reads("Delete second copy")
        b.press("Delete", exact=True)
        until("the copy is not there", lambda: not any(copy in k for k in there()))
        check("what is in the other one stays", len(o.do("GET", "/backups/copy")["items"]) == 1)

    # The folder of the first copy is lost.
    left = o.do("GET", "/backups/copy")["items"][0]["id"]
    shutil.rmtree(f"{ROOT}/backups")
    o.do("POST", f"/backups/copy/{left}/restore", {"id": 101})
    same = subprocess.run(["qemu-img", "compare", f"{o.data}/vms/100/disk-0.qcow2", f"{o.data}/vms/101/disk-0.qcow2"], text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    check("without the first copy, the machine comes back from the storage the same", same.returncode == 0, same.stdout)
except (Exception, SystemExit) as e:
    traceback.print_exc()
    check("to the end", False, repr(e))
for x in reversed(running):
    x.stop()
if failures:
    for log in ("oxhive.log", "minio.log"):
        if os.path.exists(f"{ROOT}/{log}"):
            print(f"==== {log}\n{run('tail', '-n', '80', f'{ROOT}/{log}')}")
end()
