#!/usr/bin/env python3
"""The chapter "The first machine" as it is written, with the real disc of Ubuntu Server: it is uploaded in the page, its installer is answered
on the screen of the machine, and the terminal of the node enters it by SSH.

    sudo apt install ./target/deb/oxhive_*.deb tesseract-ocr openssh-client
    python3 packaging/trial/guide/first-machine.py ubuntu-26.04-live-server-amd64.iso

Only for a computer that is thrown away, with KVM, whose user may use sudo without a password: it downloads the disc from the page of
Ubuntu, and at the end it removes the package and puts it again. It needs Node 22 and Chrome. About half an hour."""
import argparse, hashlib, json, os, re, secrets, socket, subprocess, sys, time, urllib.request
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent))
from chapter import Chapter, Terminal, check, finish, run, say

ROOT = HERE.parents[2]


def disc(name, work):
    place = "https://releases.ubuntu.com/" + re.search(r"ubuntu-(\d+\.\d+)", name)[1] + "/"
    sums = urllib.request.urlopen(place + "SHA256SUMS", timeout=60).read().decode()
    wanted, to = re.search(rf"^(\w+) [ *]{re.escape(name)}$", sums, re.M), work / name
    if not wanted:
        raise SystemExit(f"{place} does not have {name}")
    made = hashlib.sha256()
    say("downloading", place + name)
    with urllib.request.urlopen(place + name, timeout=60) as r, open(to, "wb") as f:
        while piece := r.read(1 << 20):
            f.write(piece)
            made.update(piece)
    if made.hexdigest() != wanted[1]:
        raise SystemExit(f"{name} is not what Ubuntu says")
    say(f"{to.stat().st_size / 2**30:.1f} GiB")
    return to


def machines():
    """The QEMU of each machine that is on."""
    r = subprocess.run(["pgrep", "-f", "^/usr/bin/qemu-system.* -name oxhive-"], capture_output=True, text=True)
    return r.stdout.split()


def main():
    a = argparse.ArgumentParser()
    a.add_argument("disc")
    a.add_argument("--work", default="/var/tmp/trial")
    a = a.parse_args()
    work, book = Path(a.work), Chapter(ROOT / "docs/guide/02-first-machine.md")
    (work / "shots").mkdir(parents=True, exist_ok=True)
    iso = disc(a.disc, work)
    said = run("sudo", "cat", "/var/lib/oxhive/logs/vm.log")
    admin, password = re.search(r"First start\. User: admin  Password: (\S+)", said)[1], secrets.token_hex(8)
    inside = {b.heading: b.commands() for b in book.blocks("sh")}
    env = {**os.environ, "URL": "http://127.0.0.1:8080", "ADMIN": admin, "GUEST": password, "ISO": str(iso), "SHOTS": str(work / "shots"), "LOGIN": json.dumps(inside["Log in"]), "AGENT": json.dumps(inside["Let the machine and Oxhive talk"])}

    def page(case):
        return check(f"the page, {case}", subprocess.run(["node", HERE / "first-machine.mjs", case], env=env, timeout=9000).returncode == 0)

    if not page("install"):
        finish()

    t = Terminal(["bash", "--norc", "-i"], password)
    enter = book.blocks("sh", "Enter over the network")[0].text

    def ssh(*commands):
        t.raw = t.before = ""
        t.write(enter + "\r")
        t.answers.append((r"password: $", lambda: password + "\n"))
        t.wait(r"ana@web:~\$ $", 60, answering=True)
        said = t.before + t.text()
        for c in commands:
            t.raw = ""
            t.write(c + "\r")
            t.wait(r"ana@web:~\$ $", 60)
            said += t.text()
        t.raw = ""
        t.write("exit\r")
        t.wait(r"@@\d+@@ $", 20)
        say(t.public(said))
        return said

    said = ssh("hostname", "(python3 -m http.server 8000 >/dev/null 2>&1 &)")
    check("the first time it asks whether that computer is trusted", "yes/no" in said)
    check("SSH enters the machine", re.search(r"^web$", said.replace("\r", ""), re.M))
    outside = next(x for x in run("hostname", "-I").split() if not x.startswith(("127.", "172.17.")) and ":" not in x)
    with socket.socket() as s:
        s.settimeout(5)
        check("from another computer that port does not answer", s.connect_ex((outside, 2222)))
    page("second port")
    check("a web of the machine is seen at the port of the node", "200" in t.line("curl -s -o /dev/null -w '%{http_code}\\n' http://127.0.0.1:8000"))

    # What the chapter before says of a machine that is on: the service restarts, and the package goes and comes back.
    before = machines()
    t.line("sudo systemctl restart oxhive")
    time.sleep(8)
    check("the machine does not notice a restart of the service", before and machines() == before, f"{before} {machines()}")
    t.line("sudo apt remove -y oxhive", 300)
    check("nor that the package is removed", machines() == before, machines())
    t.line("sudo apt install -y ./target/deb/oxhive_*.deb", 300)
    time.sleep(10)
    check("nor that it is installed again", machines() == before, machines())
    page("off")
    check("the machine is off", not machines(), machines())
    finish()


if __name__ == "__main__":
    main()
