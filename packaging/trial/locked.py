#!/usr/bin/env python3
"""Backups that nobody can delete for a time (docs/PROTECTION.md), from start to end.

    CI=true python3 packaging/trial/locked.py storage target/debug/oxhive-vm [FOLDER FOR THE PICTURES]
    CI=true python3 packaging/trial/locked.py server  target/debug/oxhive-vm [FOLDER FOR THE PICTURES]

storage: MinIO with a bucket that has Object Lock and a key that may do everything in it. The lock is chosen in the page. With that same key
and mc, which is not ours, all that can be deleted is deleted and the rest is written over, always just after somebody changed the passphrase.
In the page of the node it is pressed to go back. Then all is deleted again and the node is lost. Another one, installed from nothing, goes back in
its page with the recovery key and the machine is restored whole.
server: two nodes. One keeps the copies of the other, whose key may delete. All that the key can delete is deleted, the clock of the system is put
ten years ahead, and the machine is restored whole in the first one without its own backups.
OLD is the folder with oxhive-backup and oxhive-far of a version that knows nothing of this. Both trials end with somebody who goes back to it.
It needs what far-page.py needs, and oxhive-far and oxhive-backup beside oxhive-vm.
"""
import base64, glob, hashlib, hmac, http.client, json, os, secrets, shutil, ssl, subprocess, sys, time, traceback
from browser import Browser
from failing import ROOT, check, end, failures, run, say, sudo, until
from server import Oxhive

WHICH, BIN = sys.argv[1], os.path.abspath(sys.argv[2])
SHOTS = sys.argv[3] if len(sys.argv) > 3 else ROOT
MC, BUCKET, URL = f"{ROOT}/mc", "copies", "http://127.0.0.1:9200"
who = ("trial-all", secrets.token_hex(16))
OLD, NEW = os.environ["OLD"], os.path.dirname(BIN)
DAY = 86400


def mc(*a, good=True):
    r = subprocess.run(["mc", "--config-dir", MC, *a], text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    if good and r.returncode:
        raise SystemExit(f"mc {' '.join(a)}: {r.stdout[-1500:]}")
    return r.stdout


def names(*more):
    return [json.loads(l) for l in mc("ls", "--recursive", "--json", *more, f"it/{BUCKET}").splitlines()]


def row(b):
    return b.js('return [...document.querySelectorAll("h2")].find((e) => e.innerText.trim() === "Second copy")?.parentElement.innerText ?? ""')


def press_in(b, text):
    def one():
        e = b.js("""const r = [...document.querySelectorAll("h2")].find((e) => e.innerText.trim() === "Second copy")?.parentElement;
          return [...(r?.querySelectorAll("button, a") ?? [])].find((e) => e.checkVisibility() && !e.disabled && e.innerText.trim() === arguments[0]) ?? null;""", text)
        if e:
            b.ask("POST", f"{b.at}/element/{next(iter(e.values()))}/click", {})
        return bool(e)
    b.until(f"{text} in the row of the second copy", one)


def shot(b, name):
    b.shot(f"{SHOTS}/{name}.png")


def is_the_same(o, one, two, what):
    r = subprocess.run(["qemu-img", "compare", one, two], text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    check(what, r.returncode == 0, r.stdout)


def recovery_key(o):
    """The second repository, made as the page does it."""
    key = o.do("POST", "/backups/key/copy", {"again": False})["recovery"]
    o.do("PUT", "/backups/key/copy", {"recovery": key, "again": False})
    return key


def copied(o, n):
    def all_there():
        items = o.call("GET", "/backups")[1]["items"]
        return len(items) == n and all((b.get("copy") or {}).get("state") == "copied" for b in items)
    until(f"{n} backups are copied", all_there, 180)


def signed_delete(place, name):
    """What any program with that key can ask for, signed as S3 wants."""
    at = place["url"].split("//")[1]
    now = time.strftime("%Y%m%dT%H%M%SZ", time.gmtime())
    empty = hashlib.sha256(b"").hexdigest()
    path, names = f"/{place['bucket']}/{name}", "host;x-amz-content-sha256;x-amz-date"
    text = f"DELETE\n{path}\n\nhost:{at}\nx-amz-content-sha256:{empty}\nx-amz-date:{now}\n\n{names}\n{empty}"
    scope = f"{now[:8]}/us-east-1/s3/aws4_request"
    k = f"AWS4{place['secret']}".encode()
    for part in (*scope.split("/"), f"AWS4-HMAC-SHA256\n{now}\n{scope}\n{hashlib.sha256(text.encode()).hexdigest()}"):
        k = hmac.new(k, part.encode(), hashlib.sha256).digest()
    c = http.client.HTTPSConnection(at, timeout=30, context=ssl.create_default_context(cadata=place["ca"]))
    c.request("DELETE", path, headers={"host": at, "x-amz-content-sha256": empty, "x-amz-date": now, "authorization": f"AWS4-HMAC-SHA256 Credential={place['key']}/{scope}, SignedHeaders={names}, Signature={k.hex()}"})
    return c.getresponse().status


def hide_all():
    """What is left to whoever has the complete key, after what is locked could not be deleted."""
    mc("rm", "--recursive", "--force", f"it/{BUCKET}")
    check("nothing is left in its place", not names(), names()[:3])
    with open(f"{ROOT}/rubbish", "w") as f:
        f.write("rubbish")
    mc("cp", f"{ROOT}/rubbish", f"it/{BUCKET}/node-1/format.json")


def new_passphrase(o):
    """Of the second copy, as somebody does it by hand: with the command, and then in the file of the node."""
    [place_key] = glob.glob(f"{o.data}/backup-place-*.key")
    new = f"{ROOT}/new-passphrase"
    with open(new, "w") as f:
        f.write(secrets.token_hex(16))
    os.chmod(new, 0o600)

    def changed():
        r = subprocess.run([f"{NEW}/oxhive-backup", "--repo", f"{o.data}/backup-place.json", "--key-file", place_key, "passphrase", new], text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
        say("a new passphrase:", r.returncode, r.stdout.strip()[-300:])
        return r.returncode == 0
    until("the passphrase is changed", changed)
    shutil.copyfile(new, place_key)


def storage(running):
    os.makedirs(MC)
    env = {**os.environ, "MINIO_ROOT_USER": who[0], "MINIO_ROOT_PASSWORD": who[1], "MINIO_BROWSER": "off"}
    p = subprocess.Popen(["minio", "server", "--address", "127.0.0.1:9200", f"{ROOT}/storage"], env=env, stdin=subprocess.DEVNULL, stdout=open(f"{ROOT}/minio.log", "a"), stderr=subprocess.STDOUT)
    p.stop = lambda: (p.terminate(), p.wait(30))
    running.append(p)
    until("the storage answers", lambda: subprocess.run(["mc", "--config-dir", MC, "alias", "set", "it", URL, *who], capture_output=True).returncode == 0)
    mc("mb", "it/plain")
    mc("mb", "--with-lock", f"it/{BUCKET}")
    o = Oxhive(BIN, 8951)
    running.append(o)
    o.prepare(24)
    with Browser(f"{ROOT}/chromedriver.log") as b:
        b.enter(f"http://127.0.0.1:{o.port}/", o.secret)
        b.go(f"http://127.0.0.1:{o.port}/#/backups")
        press_in(b, "Set up…")
        b.press("Far away…")
        b.reads("Copy the backups far away")
        b.choose("kind", "S3-compatible storage")
        for field, value in {"url": URL, "bucket": "plain", "folder": "node-1", "region": "us-east-1", "key": who[0], "secret": who[1]}.items():
            b.write(field, value)
        b.choose("lock", "30 days (usual)")
        b.until("it says what cannot be taken back", lambda: "cannot be deleted before" in b.text())
        shot(b, "choose-the-days")
        # Without saying that one knows it, it does not go on.
        b.press("Try it and use it")
        time.sleep(2)
        check("the days have to be accepted first", o.do("GET", "/backups")["repositories"]["copy"] is None)
        b.tick("lock-known")
        b.press("Try it and use it")
        b.until("a bucket without a lock is refused", lambda: "Nobody could be kept from deleting there" in b.text())
        say("the page says:", next(l for l in b.text().splitlines() if "Nobody could be kept" in l))
        shot(b, "refused")
        b.write("bucket", BUCKET)
        b.press("Try it and use it")
        b.reads("Create the second repository", 60)
        b.press("Show the recovery key")
        recovery = b.until("the recovery key", lambda: b.js('return document.querySelector("dialog[open] pre.secret")?.innerText ?? ""')).strip()
        b.write("typed", recovery)
        b.press("Create", exact=True)
        copied(o, 1)
        o.do("POST", "/vms/100/backups", {})
        copied(o, 2)
        b.until("the page says it", lambda: "Nobody can delete a copy for 30 days" in row(b))
        say("the page says:", row(b))
        shot(b, "locked")
        items = o.do("GET", "/backups/copy")["items"]
        check("each copy says until when", all(29 * DAY < c["locked_until"] - time.time() < 31 * DAY for c in items), items)
        status, said, _ = o.call("DELETE", f"/backups/copy/{items[0]['id']}")
        if status == 202:
            until("it is refused", lambda: o.call("GET", f"/tasks/{said['task']}")[1]["state"] != "running")
            status, said = 409, o.call("GET", f"/tasks/{said['task']}")[1]
        say("deleting it from the page:", status, said)
        check("the page does not delete it", len(o.do("GET", "/backups/copy")["items"]) == 2 and "cannot be deleted" in json.dumps(said), said)
        press_in(b, "Open")
        b.until("the list says until when", lambda: "Nobody can delete it until" in b.text())
        shot(b, "the-copies")

        # Whoever took over the node has its key, and its backups in their hand.
        kept = f"{ROOT}/kept.qcow2"
        shutil.copy(f"{o.data}/vms/100/disk-0.qcow2", kept)
        # A change that does no harm shortly before must not move the date to go back to.
        new_passphrase(o)
        time.sleep(2)
        # Each one by itself, because mc may stop at the first that it cannot.
        all_of_them = [v for v in names("--versions") if not v.get("isDeleteMarker")]
        locked = [v for v in all_of_them if any(k in v["key"] for k in ("/chunks/", "/backups/", "/format")) and "/try-" not in v["key"]]
        gone = [v["key"] for v in locked if subprocess.run(["mc", "--config-dir", MC, "rm", "--force", "--bypass", "--version-id", v["versionId"], f"it/{BUCKET}/{v['key']}"], capture_output=True).returncode == 0]
        say(f"with the complete key, one by one: {len(gone)} of {len(locked)} could be deleted, of {len(all_of_them)} things in all")
        check("nothing that a backup needs could be deleted", locked and not gone, gone[:5])
        for a in (["rm", "--recursive", "--versions", "--force"], ["rm", "--recursive", "--versions", "--force", "--bypass"], ["rm", "--recursive", "--force"]):
            say("with the complete key: mc", *a, "->", " / ".join(mc(*a, f"it/{BUCKET}", good=False).strip().splitlines()[-1:]))
        hide_all()
        below = names("--versions")
        say(f"{sum(not v.get('isDeleteMarker') for v in below)} things are still below")

        # In the page of the same node, which still has its passphrase.
        b.go(f"http://127.0.0.1:{o.port}/#/backups")
        press_in(b, "Open")
        b.until("the page offers to go back", lambda: "Go back to before that…" in b.text())
        told = [l for l in b.text().splitlines() if "written over" in l or "deleted" in l or "just before" in l]
        say("the page says:", told)
        check("only to when both backups were there", len([l for l in told if "just before" in l]) == 1 and "2 lost backups" in " ".join(told), told)
        shot(b, "deleted")
        b.press("Go back to before that…")
        b.reads("is put back as it was before")
        shot(b, "go-back")
        b.press("Go back", exact=True)
        b.until("the page says what came back", lambda: "What came back" in b.text(), 180)
        say("the page says:", b.text().splitlines())
        check("both came back", "2 backups and" in b.text(), b.text())
        shot(b, "came-back")
        b.press("Close", exact=True)
        items = o.do("GET", "/backups/copy")["items"]
        check("the two backups are listed again", len(items) == 2, items)
        for c in items:
            o.do("POST", f"/backups/copy/{c['id']}/verify", {})
        check("and they are whole", all(c["verified"] and not c["verified"]["damaged"] for c in o.do("GET", "/backups/copy")["items"]), items)
        b.until("nothing is offered any more", lambda: "Go back to before that…" not in b.text())

        # Once more, and now without the node.
        hide_all()
        b.go("about:blank")
        o.stop()
        running.remove(o)
        shutil.rmtree(o.data)
        shutil.rmtree(f"{ROOT}/backups")
        say("the node is lost")

        n = Oxhive(BIN, 8952, data=f"{ROOT}/new-data", backups=f"{ROOT}/new-backups")
        running.append(n)
        place = {"url": URL, "bucket": BUCKET, "folder": "node-1", "region": "us-east-1", "key": who[0], "secret": who[1], "lock_days": 30}
        status, said, _ = n.call("PUT", "/backups/copy/place", {**place, "opens": recovery})
        say("a new node, without going back:", status, said)
        check("it does not begin another one over what there was", status in (400, 409), said)
        mc("rm", f"it/{BUCKET}/node-1/format.json")
        mc("rm", f"it/{BUCKET}/node-1/format.copy.json", good=False)
        status, said, _ = n.call("PUT", "/backups/copy/place", {**place, "opens": recovery})
        say("and with what opens it deleted:", status, said)
        check("it says that there was one, and what to do", status == 409 and "just before" in str(said) and "(2 backups)" in str(said), said)
        status, said, _ = n.call("PUT", "/backups/copy/place", place)
        check("without the key it is asked for", status == 409 and "Give their passphrase or their recovery key" in str(said), said)
        b.enter(f"http://127.0.0.1:{n.port}/", n.secret)
        b.go(f"http://127.0.0.1:{n.port}/#/backups")
        press_in(b, "Set up…")
        b.press("Far away…")
        b.reads("Copy the backups far away")
        b.choose("kind", "S3-compatible storage")
        for field in ("url", "bucket", "folder", "region", "key", "secret"):
            b.write(field, place[field])
        b.choose("lock", "30 days (usual)")
        b.tick("lock-known")
        b.js("[...document.querySelectorAll('dialog[open] summary')].find((e) => e.innerText.startsWith('There are already copies')).click()")
        b.write("opens", recovery)
        b.press("Try it and use it")
        b.until("a button for each date", lambda: ", with 2 backups" in b.text())
        shot(b, "dates")
        date = next(l.strip() for l in b.text().splitlines() if ", with 2 backups" in l)
        say("the page offers:", date)
        b.press(date, exact=True)
        b.press("Try it and use it")
        b.until("the place is accepted", lambda: n.do("GET", "/backups")["repositories"]["copy"] and not b.js("return document.querySelector('dialog[open]')"), 180)
        check("the two backups are there again", len(n.do("GET", "/backups/copy")["items"]) == 2)
        first = n.do("GET", "/backups/copy")["items"][0]["id"]
        n.do("POST", f"/backups/copy/{first}/verify", {})
        n.do("POST", f"/backups/copy/{first}/restore", {"id": 100})
        is_the_same(n, kept, f"{n.data}/vms/100/disk-0.qcow2", "the machine comes back whole from what was left")
        earlier(n, recovery)


def earlier(n, recovery):
    """The version from before goes on there: it adds, and it cleans when both backups were deleted by somebody."""
    there = f"{ROOT}/place"
    os.makedirs(there)
    for f in os.listdir(n.data):
        if f.startswith("backup-place"):
            shutil.copy(f"{n.data}/{f}", there)
    with open(f"{there}/recovery.key", "w") as f:
        f.write(recovery)
    os.chmod(f"{there}/recovery.key", 0o600)
    n.do("DELETE", "/backups/copy/place")
    n.do("POST", "/vms/100/backups", {})

    def tool(bin, *a):
        r = subprocess.run([f"{bin}/oxhive-backup", *a], text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
        say("before" if bin == OLD else "now", *a[2:], "->", r.returncode, " / ".join(r.stdout.strip().splitlines()[-3:])[:300])
        if bin == OLD:
            # That command ends without saying it there, and for half an hour nobody knows. This one waits until it is said.
            mc("rm", "--recursive", "--force", f"it/{BUCKET}/node-1/locks/", good=False)
        return r
    place = ["--repo", f"{there}/backup-place.json", "--key-file", f"{there}/recovery.key"]
    key_of = lambda: {(v["key"], v["versionId"]) for v in names("--versions") if not v.get("isDeleteMarker") and any(k in v["key"] for k in ("/chunks/", "/backups/", "/format")) and "/try-" not in v["key"]}
    before = key_of()
    check("the version from before reads it", tool(OLD, *place, "list").returncode == 0)
    check("and adds to it", tool(OLD, "--repo", n.backups, "sync", "--to", place[1], "--to-key-file", place[3]).returncode == 0)
    records = [v["key"] for v in names() if "/backups/" in v["key"]]
    check("there are three", len(records) == 3, records)
    check("this one reads all of it", tool(NEW, *place, "list").returncode == 0)
    time.sleep(2)
    when = time.strftime("%Y-%m-%dT%H:%M:%S", time.gmtime())
    time.sleep(2)
    for k in records:
        mc("rm", f"it/{BUCKET}/{k}")
    check("the version from before cleans what nobody uses", tool(OLD, *place, "clean").returncode == 0)
    check("nothing that was locked is missing", before <= key_of(), sorted(before - key_of())[:3])
    check("and it comes back", tool(NEW, *place, "--at", when, "go-back").returncode == 0)
    ids = [v["key"].rsplit("/", 1)[1].removesuffix(".json") for v in names() if "/backups/" in v["key"]]
    whole = [i for i in ids if tool(NEW, *place, "verify", i).returncode == 0]
    check("the two that were locked are whole", len(whole) >= 2, ids)


def server(running):
    b = Oxhive(BIN, 8961, data=f"{ROOT}/there", backups=f"{ROOT}/there-backups")
    running.append(b)
    ask = {"name": "office", "address": "127.0.0.1", "port": 8190, "most_gib": None, "deletes": True, "lock_days": 30}
    code = b.do("POST", "/backups/received", ask)["code"]
    far = subprocess.Popen([os.path.join(os.path.dirname(BIN), "oxhive-far"), "--dir", f"{b.data}/received", "serve", "--when-needed"], stdin=subprocess.DEVNULL, stdout=open(f"{ROOT}/far.log", "a"), stderr=subprocess.STDOUT)
    far.stop = lambda: (far.terminate(), far.wait(30))
    running.append(far)
    until("it can receive", lambda: b.do("GET", "/backups/received")["answers"])
    place = json.loads(base64.b64decode(code.split(":", 1)[1]))
    a = Oxhive(BIN, 8962)
    running.append(a)
    a.prepare(24)
    status, said, _ = a.call("PUT", "/backups/copy/place", {**place, "lock_days": 5})
    check("the one that sends does not choose the days", status == 400 and "is chosen there" in str(said), said)
    seen = a.do("PUT", "/backups/copy/place", place)
    say("what it saw:", seen)
    check("it sees that the other one locks", seen["lock"]["ours"] and seen["lock"]["days"] == 30 and seen["deletes"], seen)
    recovery_key(a)
    copied(a, 1)
    a.do("POST", "/vms/100/backups", {})
    copied(a, 2)
    items = a.do("GET", "/backups/copy")["items"]
    check("each copy says until when", all(29 * DAY < (c["locked_until"] or 0) - time.time() < 31 * DAY for c in items), items)
    with Browser(f"{ROOT}/chromedriver.log") as page:
        page.enter(f"http://127.0.0.1:{b.port}/", b.secret)
        page.go(f"http://127.0.0.1:{b.port}/#/backups")
        page.press("Keys…")
        page.reads("Nobody can delete a copy for 30 days after it arrives")
        shot(page, "from-other-servers")
        page.press("How long they are locked…")
        page.reads("Nobody can delete them for")
        shot(page, "change-the-days")

    # The key may delete, and the clock of the system that keeps them goes ten years ahead.
    kept = f"{ROOT}/kept.qcow2"
    shutil.copy(f"{a.data}/vms/100/disk-0.qcow2", kept)
    folder = f"{b.data}/received/office/node"
    files = lambda: sorted(os.path.join(d, f) for d, _, fs in os.walk(folder) for f in fs if any(k in d for k in ("/chunks", "/backups")) or f.startswith("format"))
    before = files()

    def delete_all(when):
        said = {}
        for f in before:
            code = signed_delete(place, f"node/{os.path.relpath(f, folder)}")
            said[code] = said.get(code, 0) + 1
        say(f"{when}, deleting {len(before)} things with the key that may delete:", said)
        check(f"{when}: the server refuses each one", said == {403: len(before)}, said)
        check(f"{when}: nothing is missing", files() == before, sorted(set(before) - set(files()))[:3])

    delete_all("now")
    sudo("timedatectl", "set-ntp", "false")
    real = time.time()
    began = time.monotonic()
    try:
        sudo("date", "-s", "+10 years")
        delete_all("ten years ahead")
        far.stop()
        running.remove(far)
        again = subprocess.Popen(far.args, stdin=subprocess.DEVNULL, stdout=open(f"{ROOT}/far.log", "a"), stderr=subprocess.STDOUT)
        again.stop = lambda: (again.terminate(), again.wait(30))
        running.append(again)
        until("it answers again", lambda: subprocess.run(["bash", "-c", "exec 3<>/dev/tcp/127.0.0.1/8190"], capture_output=True).returncode == 0)
        delete_all("ten years ahead, and started again")
        # The version from before, with the same folder.
        again.stop()
        running.remove(again)
        old = subprocess.Popen([f"{OLD}/oxhive-far", *far.args[1:]], stdin=subprocess.DEVNULL, stdout=open(f"{ROOT}/far.log", "a"), stderr=subprocess.STDOUT)
        old.stop = lambda: (old.terminate(), old.wait(30))
        running.append(old)
        until("the one from before answers", lambda: subprocess.run(["bash", "-c", "exec 3<>/dev/tcp/127.0.0.1/8190"], capture_output=True).returncode == 0)
        delete_all("with the version from before")
        old.stop()
        running.remove(old)
        last = subprocess.Popen(far.args, stdin=subprocess.DEVNULL, stdout=open(f"{ROOT}/far.log", "a"), stderr=subprocess.STDOUT)
        last.stop = lambda: (last.terminate(), last.wait(30))
        running.append(last)
        until("it answers for the last time", lambda: subprocess.run(["bash", "-c", "exec 3<>/dev/tcp/127.0.0.1/8190"], capture_output=True).returncode == 0)
    finally:
        sudo("date", "-s", f"@{int(real + time.monotonic() - began)}")
    shutil.rmtree(f"{ROOT}/backups")
    left = a.do("GET", "/backups/copy")["items"]
    check("the two are still there", len(left) == 2, left)
    a.do("POST", f"/backups/copy/{left[0]['id']}/restore", {"id": 101})
    is_the_same(a, kept, f"{a.data}/vms/101/disk-0.qcow2", "the machine comes back whole from the other node")
    b.do("POST", "/backups/received", {"name": "office", "change": True, "lock_days": 60})
    more = b.do("GET", "/backups/received")["items"][0]
    check("with more days, what is there stays for longer", more["lock_days"] == 60 and more["locked_until"] - time.time() > 59 * DAY, more)
    b.do("POST", "/backups/received", {"name": "office", "change": True, "lock_days": 7})
    less = b.do("GET", "/backups/received")["items"][0]
    check("with fewer, it does not get shorter", less["lock_days"] == 7 and less["locked_until"] - time.time() > 59 * DAY, less)


running = []
try:
    os.makedirs(SHOTS, exist_ok=True)
    {"storage": storage, "server": server}[WHICH](running)
except (Exception, SystemExit) as e:
    traceback.print_exc()
    check("to the end", False, repr(e))
for x in reversed(running):
    x.stop()
if failures:
    for log in ("oxhive.log", "minio.log", "far.log"):
        if os.path.exists(f"{ROOT}/{log}"):
            print(f"==== {log}\n{run('tail', '-n', '80', f'{ROOT}/{log}')}")
end()
