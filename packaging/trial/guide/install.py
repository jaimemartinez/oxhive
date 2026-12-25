#!/usr/bin/env python3
"""The chapter "Install it" as it is written, in a clean Debian or Ubuntu: its blocks are taken from the file and typed, and its page is
pressed in a browser that is in another computer.

    sudo HOME=$HOME PATH=$PATH python3 packaging/trial/guide/install.py debian-13        # or ubuntu-24.04

Only for a computer that is thrown away: KVM, root, the packages qemu-system-x86, qemu-utils, genisoimage, libnss3-tools and iptables, Node 22,
Chrome and Go. It downloads the image of the system, what the chapter installs, and Pebble, the authority that Let's Encrypt makes for
tests: no public authority is asked. It builds Oxhive inside, so it takes about an hour."""
import argparse, json, os, re, secrets, socket, ssl, subprocess, sys, time, urllib.request
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent))
from chapter import HOST, PROMPT, Chapter, Server, check, finish, run, say

ROOT, NODE, NAMES = HERE.parents[2], "192.0.2.10", ["node.example.com", "vm.example.com"]
SOURCE = "https://github.com/jaimemartinez/oxhive.git"
ROUTER = ("OUTPUT", "-p", "tcp", "-d", NODE, "--dport", "443", "-j", "DNAT", "--to-destination", f"{NODE}:8443")


def main():
    a = argparse.ArgumentParser()
    a.add_argument("system")
    a.add_argument("--work", default="/var/tmp/trial")
    a = a.parse_args()
    book, work = Chapter(ROOT / "docs/guide/01-install.md"), Path(a.work)
    shots = work / "shots"
    shots.mkdir(parents=True, exist_ok=True)
    with Server("node", a.system, NODE, work=work, memory=11000) as node:
        # The chapter downloads what is published. What is tried is this copy, under that same address.
        run("rm", "-rf", work / "source.git")
        run("git", "-c", "safe.directory=*", "clone", "-q", "--bare", ROOT, work / "source.git")
        node.send(work / "source.git", "/home/ana/.source.git")
        t = node.terminal()
        t.line(f"printf '[url \"/home/ana/.source.git\"]\\n\\tinsteadOf = {SOURCE}\\n' >~/.gitconfig")
        blocks = lambda title, language="sh": book.blocks(language, title)

        t.block(blocks("What computer you need")[0])
        first = time.time()
        for b in blocks("Make the package and install it"):
            out = t.block(b, 5400)
        say(f"from nothing to installed: {(time.time() - first) / 60:.0f} minutes")
        check("`oxhive status` names the services", "vm" in out[-1], out[-1])
        say("taken by what was built:", t.line("du -sh ~/oxhive/target ~/.cargo ~/.rustup | cat", 120))
        check("the page answers in the node", "200" in t.line("curl -s -o /dev/null -w '%{http_code}\\n' http://127.0.0.1:8080"))
        check("and not from another computer", not reaches(8080))

        edit(t, blocks("Two doors")[0].text, '"serve"', '"serve", "--https", "0.0.0.0:8443"')
        check("the settings are as the chapter shows", blocks("Two doors", "toml")[0].text in t.line("cat /etc/oxhive/oxhive.toml"))
        t.block(blocks("Two doors")[1])
        time.sleep(8)
        log = t.block(blocks("Two doors")[2])[0]
        password, shown = re.search(r"First start\. User: admin  Password: (\S+)", log), re.search(r"SHA-256 ([0-9A-F:]{95})", log)
        if not check("the log says the first password and the fingerprint", password and shown):
            finish()
        for line in blocks("Two doors", "text")[0].text.split("\n"):
            line = line.split("…")[0].rstrip()
            check(f"the log has: {line[:60]}", line in log)
        served = run("bash", "-c", f"openssl s_client -connect {NODE}:8443 </dev/null 2>/dev/null | openssl x509 -noout -fingerprint -sha256 -enddate")
        check("a browser gets the certificate of that fingerprint", shown[1] in served, served)
        say("the certificate:", served.strip().split("\n")[-1])
        check("the port 8443 is seen as the chapter says", ":8443" in t.line("ss -ltn"))

        new, lost = (f"{secrets.token_hex(3)} {x}" for x in ("four or five words", "another one of words"))
        t.secrets += [password[1], new, lost]
        env = {"URL": f"https://{NODE}:8443", "FIRST": password[1], "NEW": new, "STATE": str(work / "state.json"), "SHOTS": str(shots), "SUDO": node.password,
               "RESTART": json.dumps(node.ssh("sudo -S -p '' systemctl restart oxhive"))}
        page("first", env)

        reset = blocks("What goes wrong")[0]
        said = t.line(reset.commands()[1], 30, good=False)
        check("with the service on, the password is not changed", "stop Oxhive first: it is using this data folder" in said, said)
        t.answers.append((r"New password[^\n]*:\n$", lambda: lost + "\n"))
        t.block(reset)
        time.sleep(8)
        page("lost", env | {"NEW": lost})

        authority(t, node, work)
        page("trusted", env | {"NEW": lost, "NAMED": f"https://{NAMES[0]}:8443", "TO": NODE})

        page("wrong", env)
        t.block(blocks("To take it away")[0])
        check("nothing of the data is deleted", "logs" in t.line("sudo ls /var/lib/oxhive"))
        check("the programs are gone", "gone" in t.line("ls /usr/lib/oxhive/oxhive-vm 2>/dev/null || echo gone"))
        t.line("cd ~/oxhive")
        t.block(next(b for b in blocks("Make the package and install it") if "target/deb" in b.text), 600)
        time.sleep(8)
        page("again", env | {"NEW": lost})
        t.line("sudo apt remove -y gcc && sudo apt autoremove -y", 300)
        said = t.line("cd ~ && cargo new -q x && cd x && cargo build", good=False)
        check("without the first step it is `cc` that is missing", "`cc` not found" in said, said)
    finish()


def reaches(port):
    with socket.socket() as s:
        s.settimeout(5)
        return s.connect_ex((NODE, port)) == 0


def edit(t, command, place, text):
    """With the editor, as a person: look for the place, write over it, save and leave."""
    t.raw = ""
    t.write(command + "\r")
    t.wait(r"Exit", 30, answering=True)
    time.sleep(1)
    t.key("Ctrl+W")
    t.write(place + "\r")
    time.sleep(1)
    t.write("\x1b[3~" * len(place))
    t.write(text)
    t.key("Ctrl+O")
    t.wait(r"File Name to Write", 10)
    t.key("Enter")
    time.sleep(1)
    t.raw = ""
    t.key("Ctrl+X")
    t.wait(PROMPT, 15)


def authority(t, node, work):
    """A certificate from Pebble, by the two ways that docs/CERTIFICATES.md has for the package."""
    say("== an authority that gives certificates")
    place = work / "authority"
    place.mkdir(exist_ok=True)
    for program in ("pebble", "pebble-challtestsrv"):
        run("go", "install", f"github.com/letsencrypt/pebble/v2/cmd/{program}@latest", env={**os.environ, "GOBIN": str(place)})
    run("openssl", "req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "2", "-subj", "/CN=Trial authority", "-keyout", place / "ca.key", "-out", place / "ca.pem")
    run("openssl", "req", "-newkey", "rsa:2048", "-nodes", "-subj", "/CN=pebble", "-keyout", place / "p.key", "-out", place / "p.csr")
    (place / "ext").write_text(f"subjectAltName=IP:{HOST}\nextendedKeyUsage=serverAuth\n")
    run("openssl", "x509", "-req", "-days", "2", "-in", place / "p.csr", "-CA", place / "ca.pem", "-CAkey", place / "ca.key", "-CAcreateserial", "-extfile", place / "ext", "-out", place / "p.pem")
    (place / "pebble.json").write_text(json.dumps({"pebble": {"listenAddress": f"{HOST}:14000", "managementListenAddress": f"{HOST}:15000", "certificate": str(place / "p.pem"), "privateKey": str(place / "p.key"),
                                                              "httpPort": 80, "tlsPort": 443, "ocspResponderURL": "", "externalAccountBindingRequired": False}}))
    logs = open(place / "log", "w")
    for cmd in ([place / "pebble-challtestsrv", "-dnsserver", "127.0.0.1:8053", "-management", "127.0.0.1:8055", "-defaultIPv4", NODE, "-defaultIPv6", "", "-http01", "", "-https01", "", "-tlsalpn01", "", "-doh", ""],
                [place / "pebble", "-config", place / "pebble.json", "-dnsserver", "127.0.0.1:8053"]):
        subprocess.Popen(cmd, stdin=subprocess.DEVNULL, stdout=logs, stderr=logs, env={**os.environ, "PEBBLE_VA_NOSLEEP": "1"})
    end, root = time.time() + 60, None
    while not root:
        try:
            root = urllib.request.urlopen(f"https://{HOST}:15000/roots/0", context=ssl.create_default_context(cafile=place / "ca.pem"), timeout=5).read()
        except OSError:
            if time.time() > end:
                raise
            time.sleep(1)
    (place / "root.pem").write_bytes(root)
    node.send(place / "ca.pem", "/tmp/authority.pem")
    t.line("sudo install -m 644 /tmp/authority.pem /etc/oxhive/authority.pem")

    # The port 443 of the name leads to the 8443 of the node, as a router does.
    run("iptables", "-t", "nat", "-A", *ROUTER)
    # What the table of the chapter adds. The authority is one of the house, so its own certificate has to be said too.
    edit(t, "sudo nano /etc/oxhive/oxhive.toml", '"0.0.0.0:8443"', f'"0.0.0.0:8443", "--https-name", "{NAMES[0]}", "--https-acme", "https://{HOST}:14000/dir", "--https-acme-agree", "--https-acme-ca", "/etc/oxhive/authority.pem"')
    t.line("sudo systemctl restart oxhive")
    check("a certificate through the port 443 of the name", got(NAMES[0], place))

    # The other way: systemd opens the port 80. With one more name, so that another certificate is asked for.
    run("iptables", "-t", "nat", "-D", *ROUTER)
    t.line("sudo systemctl enable --now oxhive-acme.socket")
    edit(t, "sudo nano /etc/oxhive/oxhive.toml", f'"{NAMES[0]}"', f'"{",".join(NAMES)}", "--https-acme-http", "/run/oxhive/acme.sock"')
    t.line("sudo systemctl restart oxhive")
    check("another one through the port 80 that systemd opens", got(NAMES[1], place))
    time.sleep(3)
    check("nobody answers there afterwards", not answers(80))
    t.line("sudo grep -i certificate /var/lib/oxhive/logs/vm.log | tail -5")
    trust = Path.home() / ".pki/nssdb"
    trust.mkdir(parents=True, exist_ok=True)
    if not (trust / "cert9.db").exists():
        run("certutil", "-d", f"sql:{trust}", "-N", "--empty-password")
    run("certutil", "-d", f"sql:{trust}", "-A", "-t", "C,,", "-n", "trial", "-i", place / "root.pem")


def got(name, place):
    """Whether that name has a certificate of the authority."""
    for _ in range(90):
        r = subprocess.run(["curl", "-s", "--cacert", place / "root.pem", "--resolve", f"{name}:8443:{NODE}", "-o", "/dev/null", "-w", "%{http_code}", f"https://{name}:8443/"], capture_output=True, text=True)
        if r.stdout == "200":
            return True
        time.sleep(2)
    print((place / "log").read_text()[-3000:])
    return False


def answers(port):
    with socket.socket() as s:
        s.settimeout(5)
        try:
            s.connect((NODE, port))
            s.sendall(b"GET / HTTP/1.0\r\n\r\n")
            return bool(s.recv(10))
        except OSError:
            return False


def page(case, env):
    r = subprocess.run(["node", HERE / "install.mjs", case], env={**os.environ, **env}, timeout=1200)
    check(f"the page, {case}", r.returncode == 0)


if __name__ == "__main__":
    main()
