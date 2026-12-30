#!/usr/bin/env python3
"""Whether the real keeper can look at the node and repair it, confined as the package leaves it, with the real sshd.

    sudo packaging/trial/setup.py --throwaway

Needs the package installed, openssh-server, nftables and iproute2. Only for a computer that is thrown away after: it changes how
people enter by SSH and what the firewall closes, and it kills the service in the middle of a change."""
import json, os, socket, subprocess, sys, time, traceback

SOCKET, OURS = "/run/oxhive-keeper/vm.sock", "/etc/ssh/sshd_config.d/00-oxhive.conf"
# It waits as the manager does: with the folder there, the keeper is starting. One that was killed leaves its socket, and nobody listens.
ASK = f"""import os, socket, sys, time
end = time.time() + 15
while True:
    s = socket.socket(socket.AF_UNIX); s.settimeout(120)
    try: s.connect("{SOCKET}"); break
    except (FileNotFoundError, ConnectionRefusedError):
        if time.time() > end or not os.path.isdir(os.path.dirname("{SOCKET}")): raise
        time.sleep(0.2)
s.sendall(sys.argv[1].encode() + b"\\n")
while b := s.recv(65536): sys.stdout.buffer.write(b)"""
WANT = {"ntp": [], "dns": [], "ksm": None}
failed = []


def check(good, *what):
    print("ok  " if good else "FAIL", *what, flush=True)
    if not good:
        failed.append(what)
    return good


def sh(*a):
    return subprocess.run(a, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True).stdout.strip()


def ask(op, user="oxhive", **more):
    out = sh("runuser", "-u", user, "--", "python3", "-c", ASK, json.dumps({"op": op, **more}))
    try:
        v = json.loads(out)
    except ValueError:
        return None, out
    return v.get("Ok"), v.get("Err")


def look(want=WANT):
    v, e = ask("look", want=want)
    if not check(v, "it looks", e or ""):
        return {}, None
    return {p["id"]: p for p in v["points"]}, v["pending"]


def sshd(key):
    return next((l.split()[1] for l in sh("/usr/sbin/sshd", "-T").splitlines() if l.startswith(key + " ")), None)


def change(points, seconds=30, want=WANT):
    more = {"thing": points[0].split(".")[0], "points": points, "want": want, "names": []}
    c, e = ask("show", **more)
    if not check(c, "the change is shown", points, e or ""):
        return None
    v, e = ask("make", **more, sum=c["sum"], seconds=seconds, by="trial")
    done = e is None and (all(s["kind"] != "file" or os.path.exists(s["path"]) for s in c["steps"]))
    check(done, "it is made", points, e or "", v or "")
    return v if done else None


def gone(limit):
    end = time.time() + limit
    while time.time() < end:
        if not os.path.exists(OURS):
            return True
        time.sleep(1)
    return False


def reach(port):
    try:
        socket.create_connection((address(), port), 2).close()
        return True
    except OSError:
        return False


def address():
    return sh("hostname", "-I").split()[0]


def outside(port):
    """From another network, joined to the node by a cable: from inside of the node all is open."""
    return sh("ip", "netns", "exec", "trial", "python3", "-c", f"import socket; socket.create_connection(('198.51.100.1', {port}), 2); print('in')") == "in"


def table():
    return sh("nft", "list", "table", "inet", "oxhive_keeper")


def firewall():
    for c in ("ip netns add trial", "ip link add trial0 type veth peer name trial1 netns trial", "ip addr add 198.51.100.1/24 dev trial0", "ip link set trial0 up",
              "ip -n trial addr add 198.51.100.2/24 dev trial1", "ip -n trial link set trial1 up"):
        check(subprocess.run(c.split()).returncode == 0, c)
    web = lambda name, port: sh("systemd-run", f"--unit={name}", "python3", "-m", "http.server", str(port), "-d", "/var/empty" if os.path.isdir("/var/empty") else "/usr/share/doc")
    web("trial-web", 8099)
    web("trial-other", 8098)
    time.sleep(3)
    points, _ = look()
    p = points.get("firewall.trial-web")
    if not check(p and p["fix"], "a program that answers to the network is seen", p, points.get("firewall.open")):
        return
    check(not any("oxhive" in i or "ssh" in i for i in points if i.startswith("firewall.")), "neither Oxhive nor SSH are offered")
    check(outside(8099) and outside(8098), "both are open")
    p = change(["firewall.trial-web"])
    check(not outside(8099) and outside(8098) and outside(22), "only that one is closed", table())
    check(reach(8099), "inside of the node it answers")
    if p:
        time.sleep(35)
        check(outside(8099), "nobody confirmed it, so it is open again")
    p = change(["firewall.trial-web"], 300)
    if not p:
        return
    ask("confirm", id=p["id"], by="trial")
    sh("nft", "flush", "ruleset")
    time.sleep(13)
    check(not outside(8099), "it is back after somebody emptied the rules", table())
    sh("systemctl", "stop", "trial-web")
    web("trial-later", 8099)
    time.sleep(14)
    check(outside(8099), "a program that came later is not closed", table())
    sh("systemctl", "stop", "trial-later")
    web("trial-web", 8099)
    sh("systemctl", "restart", "oxhive-keeper")
    time.sleep(14)
    check(not outside(8099), "and the one of before is", table())
    sh("systemctl", "stop", "oxhive-keeper")
    check(outside(8099), "without the keeper nothing is closed", table())
    sh("systemctl", "start", "oxhive-keeper")
    time.sleep(3)
    check(not outside(8099), "and it is closed again with it", table())
    c, e = ask("showback", thing="firewall")
    check(c and ask("back", thing="firewall", sum=c["sum"], seconds=60, by="trial")[1] is None and outside(8099), "and undone", e or "", table())


def ssh():
    os.makedirs("/etc/ssh/sshd_config.d", exist_ok=True)
    with open("/etc/ssh/sshd_config.d/50-trial.conf", "w") as f:
        f.write("PermitRootLogin yes\nPasswordAuthentication yes\n")
    subprocess.run(["chpasswd"], input="root:only for this trial\n", text=True, check=True)
    subprocess.run(["systemctl", "restart", "ssh"], check=True)
    # If SSH came after the keeper, it has to notice by itself. Here it is not restarted.
    time.sleep(25)
    points, _ = look()
    for p in points.values():
        print("    ", p["id"], "|", p["is"], "|", p["good"], "|", p["unfixed"] or "", flush=True)
        check(p["good"] is not None or p["unfixed"], "what is not known says why", p["id"])
    check(ask("look", user="nobody", want=WANT)[0] is None, "nobody else is answered")
    check(points["ssh.password"]["good"] is False and not points["ssh.password"]["fix"], "without a key passwords are not turned off", points["ssh.password"]["unfixed"])
    # Never used: only its public part counts here.
    subprocess.run(["ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-f", "/tmp/trial-key"], check=True)
    os.makedirs("/root/.ssh", mode=0o700, exist_ok=True)
    with open("/tmp/trial-key.pub") as k, open("/root/.ssh/authorized_keys", "w") as f:
        f.write(k.read())
    os.chmod("/root/.ssh/authorized_keys", 0o600)
    points, _ = look()
    if not check(points["ssh.password"]["fix"], "with a key they can be", points["ssh.password"]["unfixed"]):
        return

    p = change(["ssh.password", "ssh.root"])
    check(p and os.path.exists(OURS) and sshd("passwordauthentication") == "no" and sshd("permitrootlogin") in ("without-password", "prohibit-password"), "sshd says so")
    enter = sh("ssh", "-o", "BatchMode=yes", "-o", "StrictHostKeyChecking=no", "-o", "UserKnownHostsFile=/dev/null", "-i", "/tmp/trial-key", "root@127.0.0.1", "echo", "inside")
    check(enter.endswith("inside"), "the key lets in", enter)
    if p:
        check(gone(45) and sshd("passwordauthentication") == "yes", "nobody confirmed it, so it was undone")

    # The service dies by itself: whoever asks meanwhile waits a little.
    sh("systemctl", "kill", "--kill-whom=main", "-s", "KILL", "oxhive-keeper")
    time.sleep(1)
    check(os.path.isdir(os.path.dirname(SOCKET)) and look()[0], "it answers after falling")
    # The service dies and cannot come back: its helper undoes it. Masked, systemd kills all that is in its unit.
    if change(["ssh.password"]):
        sh("systemctl", "mask", "--runtime", "oxhive-keeper")
        sh("systemctl", "kill", "--kill-whom=main", "-s", "KILL", "oxhive-keeper")
        check(gone(45), "undone without the service")
        sh("systemctl", "unmask", "--runtime", "oxhive-keeper")
        sh("systemctl", "restart", "oxhive-keeper")
        time.sleep(2)
    # Both die, as in a power cut: it is undone when the service is back.
    if waits := change(["ssh.password"], 600):
        sh("systemctl", "stop", "oxhive-keeper")
        check(not os.path.exists(os.path.dirname(SOCKET)), "a service that is stopped is not waited for")
        sh("systemctl", "kill", "-s", "KILL", f"oxhive-keeper-undo-{waits['id']}")
        time.sleep(1)
        check(sh("pgrep", "-f", "oxhive-keeper watch") == "", "and its helper is dead too")
        j = "/var/lib/oxhive-keeper/journal.json"
        with open(j) as f:
            v = json.load(f)
        v["boot"] = "another"
        with open(j, "w") as f:
            json.dump(v, f)
        check(os.path.exists(OURS), "it is still there")
        sh("systemctl", "start", "oxhive-keeper")
        check(gone(15) and sshd("passwordauthentication") == "yes", "undone after the node came back")

    # Restarted while one waits, as an update does: it is neither confirmed nor forgotten.
    p = change(["ssh.password"], 40)
    if p:
        sh("systemctl", "restart", "oxhive-keeper")
        time.sleep(3)
        _, now = look()
        check(now and now["id"] == p["id"] and os.path.exists(OURS), "it still waits after a restart", now)
        check(gone(60) and sshd("passwordauthentication") == "yes", "and it is undone in its time")

    p = change(["ssh.password"], 300)
    if p:
        check(ask("confirm", id=p["id"], by="trial")[1] is None, "it is confirmed")
        c, e = ask("showback", thing="ssh")
        check(c and ask("back", thing="ssh", sum=c["sum"], seconds=60, by="trial")[1] is None and not os.path.exists(OURS), "and undone later", e or "")


def zone():
    """The keeper has no right to write in /etc: it asks the service of the system that does it."""
    now = lambda: os.path.realpath("/etc/localtime").split("zoneinfo/")[-1]
    first, chosen = now(), {**WANT, "zone": "Asia/Kolkata"}
    points, _ = look()
    print("    ", points["time.zone"], first, flush=True)
    if not check(points["time.zone"]["fix"], "a time zone can be chosen", points["time.zone"]["unfixed"]):
        return
    if first in ("Etc/UTC", "UTC"):
        check(points["time.zone"]["is"] == "UTC, chosen by nobody" and points["time.zone"]["good"] is False, "UTC by itself is not a choice")
        change(["time.zone"], want={**WANT, "zone": "UTC"})
        check(look({**WANT, "zone": "UTC"})[0]["time.zone"]["good"], "and it is when somebody chooses it")
    c, e = ask("show", thing="time", points=["time.zone"], want={**WANT, "zone": "America/Nowhere"}, names=[])
    check(c is None and "does not know" in str(e), "one that is not there is refused", e)
    change(["time.zone"], want=chosen)
    check(now() == "Asia/Kolkata" and sh("date", "+%z") == "+0530", "the node has the new hour", now(), sh("date"))
    check(look(chosen)[0]["time.zone"]["good"], "and it is told")
    c, e = ask("showback", thing="time")
    check(c and ask("back", thing="time", sum=c["sum"], seconds=60, by="trial")[1] is None and now() in (first, "Etc/UTC", "UTC"), "and undone", e or "", now())


def updates():
    points, _ = look()
    print("     updates", {k: (v["is"], v["unfixed"]) for k, v in points.items() if k.startswith("updates.")})
    if "updates.only" not in points:
        # Without the program that installs them there is nothing to choose, and it says how to have it.
        check(points["updates.on"]["is"] == "Nobody installs them" and "unattended-upgrades" in (points["updates.on"]["unfixed"] or ""), "nobody installs the updates, and it says with what", points["updates.on"])
        # What it tells to do.
        said = sh("sh", "-c", "apt-get update -q 2>&1 | tail -3; DEBIAN_FRONTEND=noninteractive apt-get install -qy unattended-upgrades 2>&1 | tail -3")
        points, _ = look()
        if not check("updates.only" in points, "with that package it can be chosen", said[-600:]):
            return
        # The package of Debian turns it on by itself.
        wrong = [p for p in ("updates.on", "updates.only") if not points[p]["good"]]
        if wrong:
            change(wrong)
            points, _ = look()
        check(points["updates.on"]["good"], "they install themselves", points["updates.on"]["is"])
    if points["updates.only"]["fix"]:
        change(["updates.only"])
        points, _ = look()
    check(points["updates.only"]["good"], "the fixes of this version of Debian install themselves, and nothing else", points["updates.only"]["is"])
    said = sh("sh", "-c", "unattended-upgrade --dry-run -v 2>&1 | grep -i 'allowed origins'")
    check("codename=trixie,label=Debian" in said and "codename=trixie-security,label=Debian-Security" in said, "and its program understands it", said)


def record():
    log = [json.loads(l) for l in sh("/usr/lib/oxhive/oxhive-keeper", "log").splitlines()]
    check({"begun", "confirmed", "expired", "made"} <= {l["what"] for l in log} and all(l["by"] in ("trial", "") for l in log), "the keeper wrote it down", len(log))
    check(sh("runuser", "-u", "oxhive", "--", "cat", "/var/lib/oxhive-keeper/log.jsonl").endswith("denied"), "and nobody else reads it")
    check(sh("systemctl", "is-active", "oxhive-keeper") == "active", "the service goes on")


if __name__ == "__main__":
    if sys.argv[1:] != ["--throwaway"] or os.geteuid() != 0:
        sys.exit(__doc__)
    # What breaks one does not hide the others.
    for part in (ssh, zone, updates, firewall, record):
        try:
            part()
        except Exception:
            check(False, part.__name__, "was cut:", traceback.format_exc())
    print(f"{len(failed)} failed")
    sys.exit(bool(failed))
