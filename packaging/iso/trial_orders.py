#!/usr/bin/env python3
"""Types in a node just installed what Oxhive tells people to type, as it is written, and looks at what of the node answers to the network.

    sudo packaging/iso/trial_orders.py --image oxhive.iso --hash-with target/release/oxhive-vm --work DIR CASE...

    page      reads each command in the page of the node, with a real Chrome, types it at its console as root, also in the
              editors that it opens, and looks at what it did and at whose is what it made. Keeps DIR/guide-english-second-factor.png.
    network   from another computer of the same network, by IPv4 and IPv6: no other port than those of OPEN answers. The names are
              found with a server given by DHCP. Then NFS 4 and NFS 3 from a server.

It needs the same as trial.py, chromedriver, dnsmasq, iptables and nfs-kernel-server, and to go out to the Internet. Only for a
computer that is thrown away after."""
import argparse, base64, os, re, select, socket, struct, subprocess, sys, time

sys.dont_write_bytecode = True
import trial as t
from trial import PASSWORD, Machine, check, sh, wait

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(os.path.dirname(HERE))
sys.path.insert(0, f"{ROOT}/packaging/trial")
from browser import Browser

# All that may answer to the network in a node just installed: its page, and the node when it asks for its address. One more here is
# one more door in each node that there is.
OPEN = {("tcp", 8443), ("udp", 68), ("udp", 546)}
WHERE = "In a terminal of the node, as root: at its own screen, or by SSH."
TAP, SERVER, NODE = "oxtap1", "192.0.2.1", "192.0.2.10"
SERVER6 = "2001:db8:0:2::1"


def said(name, m, command, seconds=300):
    # A person answers yes when it asks whether to go on.
    code, text = m.run(f"yes | ( {command} )" if "apt install" in command else command, seconds)
    print("\n".join([f"     $ {command}", *("     | " + l for l in text.splitlines()), f"     -> {code}"]).replace(PASSWORD, "(password)"), flush=True)
    return code, text


def goes(name, m, command, what="", seconds=300):
    code, text = said(name, m, command, seconds)
    return check(code == 0 and what in text, name, command.replace(PASSWORD, "(password)").replace("\n", "; ")[:150])


def listens(m):
    """What answers to more than the node itself: {(protocol, port)}."""
    out = set()
    for l in m.run("ss -H -lntu")[1].splitlines():
        kind, at = l.split()[0], l.split()[4]
        address, port = at.rsplit(":", 1)
        if not (address.startswith("127.") or address.startswith("[::1]") or address.endswith("%lo")):
            out.add((kind, int(port)))
    return out


def only(name, m, more=(), when="just installed"):
    got = listens(m)
    if not check(got <= OPEN | set(more) and ("tcp", 8443) in got, name, when, "nothing listens to the network but what may", sorted(got)):
        said(name, m, "ss -lntup")


# ---- The commands of the page ----

class Hands:
    """Whoever reads the page and types at the console of the node."""

    def __init__(self, m, b):
        self.m, self.b = m, b

    def page(self, path):
        self.b.go("about:blank")
        self.b.go(f"https://127.0.0.1:{self.m.port}/#{path}")
        self.b.until("a page", lambda: self.b.js("return !!document.querySelector('.login, main h1')"))
        if self.b.js("return !!document.querySelector('.login')"):
            self.b.enter(f"https://127.0.0.1:{self.m.port}/#{path}", PASSWORD)

    def blocks(self, title, least=1, seconds=60):
        """The commands of the dialog, or of the page if there is none, which have to say where they are typed."""
        self.b.reads(title, seconds)
        read = lambda: self.b.js("return [...(document.querySelector('dialog[open]:last-of-type') ?? document.querySelector('main')).querySelectorAll('.code pre')].map((p) => p.textContent)")
        self.b.until("commands", lambda: len(read()) >= least)
        got = read()
        self.shots = getattr(self, "shots", 0) + 1
        self.b.shot(f"{t.WORK}/orders-{self.shots:02}.png")
        print(f"     {title}:", *(f"     # {x}" for g in got for x in g.splitlines()), sep="\n", flush=True)
        check(WHERE in self.b.text(), "page", title, "it says where they are typed")
        return got

    def editor(self, command, text, end=False):
        """Writes in the editor that a command opens, keeps it and leaves, with the keys that the guide says."""
        print(f"     $ {command}   (and in the editor)", *(f"     > {x}" for x in text.splitlines()), sep="\n", flush=True)
        for keys, after in ((command + "\r", 4), ("\x1b/" if end else "", 1), (text.replace("\n", "\r") + "\r", 2), ("\x0f", 1), ("\r", 2), ("\x18", 3)):
            self.m.type(keys)
            time.sleep(after)
        check(self.m.run("true", 20)[0] == 0, "page", command, "the editor opens, and is left")

    def follow(self, blocks):
        blocks = list(blocks)
        while blocks:
            c = blocks.pop(0)
            if c == "systemctl edit oxhive":
                self.editor(c, blocks.pop(0))
            elif c == "nano /etc/oxhive/oxhive.toml":
                text = blocks.pop(0)
                if text.startswith("[["):
                    self.editor(c, "\n" + text, end=True)
                else:
                    # At the end of a list that is in the middle: the only thing that is not typed in the editor.
                    self.m.run("cat > /root/more <<'END'\n" + text + "\nEND")
                    goes("page", self.m, """python3 -c "import re; f='/etc/oxhive/oxhive.toml'; t=open(f).read(); m=open('/root/more').read().strip(); open(f,'w').write(re.sub(r'(name = .vm.\\n.*?\\nargs = \\[[^\\]]*)\\]', lambda x: x[1]+', '+m+']', t, count=1, flags=re.S))"; grep -n '^args' /etc/oxhive/oxhive.toml""", text)
            elif c.startswith("nano "):
                self.editor(c, blocks.pop(0))
            elif c.startswith("(umask"):
                self.editor(c, "a-password-of-this-trial")
            elif "/dev/stdin" in c:
                print(f"     $ {c}   (and a line, Enter and Ctrl+D)", flush=True)
                for keys in (c + "\r", "a long sentence only for this trial\r", "\x04"):
                    self.m.type(keys)
                    time.sleep(1.5)
                check(self.m.run("true", 20)[0] == 0, "page", c)
            else:
                goes("page", self.m, c, seconds=600)

    def close(self):
        self.b.js("document.querySelectorAll('dialog[open]').forEach((d) => d.close())")

    def whose(self, path, wanted):
        got = self.m.run(f"stat -c '%U:%G %a' {path}")[1]
        check(got == wanted, "page", path, "is of whom it has to be", got)

    def back(self, what):
        if not check(self.m.login(90), "page", what, "Oxhive is back"):
            said("page", self.m, "journalctl -u oxhive -n 30 --no-pager; tail -n 20 /var/lib/oxhive/logs/vm.log")


def files(source, seen=r'(?:run|Run) \\"(.*?)\\"'):
    """The command that a message of the program has inside."""
    with open(f"{ROOT}/crates/{source}", encoding="utf-8") as f:
        return re.search(seen, f.read())[1]


def page():
    name = "page"
    disks = [(t.disk(name, 100 * 10**9), "DISK1")]
    if not t.installs(name, disks, "uefi", more=t.as_root()):
        return
    m = Machine("page-node", disks, "uefi")
    try:
        if not check(m.login(300) and m.root(), name, "the node answers, and root comes in"):
            return t.tail(m)
        only(name, m)
        check(m.run("command -v sudo sudoedit")[0] != 0, name, "a node has no sudo")
        # With 1, a program of another user could type in the terminal of root when it is called with runuser.
        said(name, m, "sysctl dev.tty.legacy_tiocsti")
        # What the node does by itself every day would have the lock of the packages.
        said(name, m, "systemctl stop apt-daily.timer apt-daily-upgrade.timer apt-daily.service apt-daily-upgrade.service")
        with Browser(f"{t.WORK}/chromedriver.log", ["--ignore-certificate-errors"]) as b:
            commands(m, b, Hands(m, b))
    finally:
        m.cut()


def commands(m, b, hands):
    """Each part by itself: what breaks one does not hide the others."""
    for part in (second_factor, services, alerts, backups, certificate, cluster, messages, another_firewall, whose):
        try:
            part(m, b, hands, "page")
        except (SystemExit, RuntimeError, OSError) as e:
            b.shot(f"{t.WORK}/orders-broke-{part.__name__}.png")
            check(False, "page", part.__name__.replace("_", " "), str(e)[:1500])


def second_factor(m, b, hands, name):
    # The picture of the guide. Nobody turns it on: the key is of a node that is thrown away.
    hands.page("/account")
    b.press("Turn on…")
    b.write("password", PASSWORD)
    b.press("Continue")
    b.reads("point the camera here")
    time.sleep(1)
    e = b.js("return document.querySelector('dialog[open]:last-of-type')")
    with open(f"{t.WORK}/guide-english-second-factor.png", "wb") as f:
        f.write(base64.b64decode(b.ask("GET", f"{b.at}/element/{next(iter(e.values()))}/screenshot")))
    hands.close()


def services(m, b, hands, name):
    # Each service that is off, turned on with what its page says.
    for path, unit in (("/devices", "oxhive-devices.socket"), ("/drives", "oxhive-node.service"), ("/setup", "oxhive-keeper.service"), ("/updates", "oxhive-update.service")):
        m.run(f"systemctl disable --now {unit} {unit.replace('.socket', '.service')}")
        hands.page(path)
        # What it read of the drives a while ago is still shown.
        hands.follow(hands.blocks("To turn it on", seconds=400))
        check(m.run(f"systemctl is-active {unit}; systemctl is-enabled {unit}")[1].split() == ["active", "enabled"], name, unit, "runs, and will after a restart")
        goes(name, m, f"journalctl -u {unit.split('.')[0]} -n 50 --no-pager")
        hands.page(path)
        check(wait(lambda: "To turn it on" not in b.text(), 90), name, path, "the page has it now")
    # This one has a button.
    m.run("systemctl disable --now oxhive-net")
    hands.page("/networks")
    b.press("Turn on…")
    b.press("Turn on", exact=True)
    check(wait(lambda: m.run("systemctl is-active oxhive-net; systemctl is-enabled oxhive-net")[1].split() == ["active", "enabled"], 90), name, "networks are turned on with a button")
    b.reads("Its machines get their address")
    hands.close()


def alerts(m, b, hands, name):
    # Alerts, by the file of the node.
    hands.page("/alerts")
    b.press("Add…")
    b.press("Write it in the file of the node instead…")
    hands.follow(hands.blocks("Send the alerts to somebody", 5))
    hands.back("the alerts")
    for f in ("/etc/oxhive/watch.toml", "/etc/oxhive/admins.secret"):
        hands.whose(f, "root:oxhive 640")
    goes(name, m, "cat /etc/oxhive/admins.secret", "a-password-of-this-trial")
    check(wait(lambda: "admins" in str(m.api("GET", "/alerts")[1]), 60), name, "whom the alerts are sent to is in the page", str(m.api("GET", "/alerts")[1])[:600])


def backups(m, b, hands, name):
    # Backups on another drive, with a key.
    goes(name, m, "truncate -s 4G /var/tmp/drive.img && mkfs.ext4 -q /var/tmp/drive.img && mkdir -p /mnt/backups && echo '/var/tmp/drive.img /mnt/backups ext4 loop,nofail 0 2' >> /etc/fstab && systemctl daemon-reload && mount /mnt/backups && findmnt /mnt/backups")
    hands.page("/backups")
    b.press("Use another drive…")
    first = hands.blocks("Keep the backups on another drive", 5)
    hands.close()
    b.press("Set up…")
    b.reads("Encrypt the backups")
    b.write("folder", "/mnt/backups/own")
    both = hands.blocks("Encrypt the backups", 6)
    check(first[0].startswith("install -d") and both[0].startswith("install -d"), name, "the folder is made first")
    hands.follow(both)
    hands.back("the backups")
    hands.whose("/mnt/backups/own", "oxhive:oxhive 700")
    hands.whose("/etc/oxhive/backups.key", "oxhive:oxhive 400")
    goes(name, m, "cat /etc/systemd/system/oxhive.service.d/override.conf", "ReadWritePaths=-/mnt/backups")
    seen = str(m.api("GET", "/backups")[1])
    check("/mnt/backups/own" in seen and "'state': 'new'" in seen, name, "the page waits to create the repository there", seen[:900])
    hands.page("/backups")
    b.press("Create…")
    b.press("Show the recovery key")
    word = b.until("the recovery key", lambda: b.js("return document.querySelector('dialog[open]:last-of-type pre.secret')?.innerText ?? ''"))
    b.write("typed", word.strip())
    b.press("Create", exact=True)
    check(wait(lambda: "'state': 'ready'" in str(m.api("GET", "/backups")[1]), 60), name, "and it creates it, so it can write there")
    # With --backup-dir already in the list, the other dialog would say it twice. Its commands are the same ones.


def certificate(m, b, hands, name):
    # A certificate: the door for the authority.
    hands.page("/certificate")
    b.press("Use an authority…")
    c = hands.blocks("A certificate from an authority")
    goes(name, m, c[0])
    check(m.run("systemctl is-active oxhive-acme.socket")[1] == "active", name, "the port 80 waits for the authority")
    goes(name, m, "systemctl disable --now oxhive-acme.socket")


def cluster(m, b, hands, name):
    # A cluster, that begins on this node.
    hands.page("/cluster")
    b.press("How to make a cluster…")
    b.write("name", "trial1")
    b.write("address", "192.0.2.10:8700")
    # Its own address, for this.
    goes(name, m, "ip address add 192.0.2.10/32 dev lo")
    first = hands.blocks("Make a cluster", 4)
    b.choose("first", "One that joins")
    joins = hands.blocks("Make a cluster", 5)
    # It asks for the invitation, and what it is given is none.
    print(f"     $ {joins[1]}   (and something that is not an invitation)", flush=True)
    at = len(m.text())
    m.type(joins[1] + "\r")
    time.sleep(3)
    m.type("nothing\r")
    time.sleep(3)
    check(m.run("true", 20)[0] == 0 and "Paste the invitation" in m.text()[at:] and "not found" not in m.text()[at:], name, "the one that joins asks for an invitation", m.text()[at:][:400])
    hands.follow(first)
    hands.back("the cluster")
    check(wait(lambda: m.modules().get("cluster") == "running", 90), name, "the cluster runs", m.modules())
    goes(name, m, joins[0])
    alone = joins[0].removesuffix("invite") + "go-on-alone"
    goes(name, m, "systemctl stop oxhive")
    said(name, m, alone)
    goes(name, m, "systemctl start oxhive")
    hands.back("the cluster that was asked to go on alone")
    check(wait(lambda: m.modules().get("cluster") == "running", 90), name, "and nothing of it changed", m.modules())
    hands.whose("/var/lib/oxhive/cluster", "oxhive:oxhive 700")


def messages(m, b, hands, name):
    # What the messages say.
    goes(name, m, "cp /usr/share/doc/oxhive/folders.example.toml /etc/oxhive/folders.toml && mkdir -p /srv/photos && printf '[[folders]]\\nname = \"photos\"\\npath = \"/srv/photos\"\\n' >> /etc/oxhive/folders.toml")
    goes(name, m, files("oxhive-folders/src/client.rs"), seconds=600)
    goes(name, m, "/usr/lib/oxhive/oxhive-folders check && systemctl is-active oxhive-folders", "active")
    goes(name, m, files("oxhive-box/src/client.rs"), seconds=600)
    goes(name, m, "/usr/lib/oxhive/oxhive-box check && systemctl is-active oxhive-box", "active")
    goes(name, m, "truncate -s 3G /var/tmp/pool.img && d=$(losetup --find --show /var/tmp/pool.img) && vgcreate vg0 $d && lvcreate -L 2G --type thin-pool -n thin vg0 && lvs")
    goes(name, m, "cp /usr/share/doc/oxhive/volumes.example.toml /etc/oxhive/volumes.toml && printf '[[pools]]\\nname = \"fast\"\\nlvm = \"vg0/thin\"\\n' >> /etc/oxhive/volumes.toml")
    goes(name, m, files("oxhive-volumes/src/client.rs"))
    goes(name, m, "/usr/lib/oxhive/oxhive-volumes check && systemctl is-active oxhive-volumes", "active")
    for c in (files("oxhive-keeper/src/things/updates.rs", r"by itself: (apt [^\"]*)\""), files("oxhive-keeper/src/things/runtime.rs", r"by itself: (apt [^.]*)\.").replace("{package}", "runc"), files("oxhive-node/src/seal.rs", r"as root: (apt [^\"]*)\"").replace("{}", "libtss2-rc0t64")):
        goes(name, m, c, seconds=600)


def another_firewall(m, b, hands, name):
    # The lines for another firewall. Their effect is seen in packaging/trial/firewalls.py.
    good, v = m.task("POST", "/containers/images", {"reference": "docker.io/library/alpine:latest"})
    check(good, name, "an image of a container comes", "" if good else v)
    good, v = m.task("POST", "/containers", {"image": m.api("GET", "/containers/images")[1][0]["digest"], "settings": {
        "name": "one", "cpu": 100, "memory_mib": 128, "disk_gib": 1, "command": ["sleep", "3600"], "networks": [{"mode": "nat", "ports": []}]}})
    all_ = m.api("GET", "/containers")[1]
    good = good and all_.get("data") and m.task("POST", f"/containers/{all_['data'][0]['id']}/power/start")[0]
    check(good, name, "a container that goes out by NAT runs", "" if good else (v, all_))
    goes(name, m, "apt update && apt install -y ufw && ufw allow 8443/tcp && ufw --force enable", seconds=600)
    crossing = wait(lambda: (v := m.api("GET", "/networks")[1]) and isinstance(v, dict) and (v.get("data") or v).get("crossing"), 90)
    if check(crossing, name, "it says that ufw is in the way"):
        for c in (*crossing["lines"], crossing["look"]):
            goes(name, m, c)


def whose(m, b, hands, name):
    # Nothing in the folder of Oxhive is of root: its own programs could not change it.
    left = m.run("find /var/lib/oxhive -xdev ! -user oxhive ! -name lost+found -ls | head -20")[1]
    check(not left, name, "nothing in the folder of Oxhive is of another user", left)
    said(name, m, "ls -la /etc/oxhive /var/lib/oxhive /var/lib/oxhive/cluster; systemctl --failed --no-pager")
    goes(name, m, "systemctl restart oxhive")
    hands.back("everything")
    check(wait(lambda: set(m.modules().values()) == {"running"}, 90), name, "and all its modules run", m.modules())


# ---- From the network ----

def answers_tcp(address, ports):
    """Of those ports, the ones that take a connection."""
    out, family = set(), socket.AF_INET6 if ":" in address else socket.AF_INET
    ports = list(ports)
    for n in range(0, len(ports), 500):
        poll, waits = select.poll(), {}
        for p in ports[n:n + 500]:
            s = socket.socket(family, socket.SOCK_STREAM)
            s.setblocking(False)
            s.connect_ex(socket.getaddrinfo(address, p, family, socket.SOCK_STREAM)[0][4])
            poll.register(s, select.POLLOUT)
            waits[s.fileno()] = (s, p)
        end = time.time() + 5
        while waits and time.time() < end:
            for f, _ in poll.poll(500):
                s, p = waits.pop(f)
                poll.unregister(s)
                if s.getsockopt(socket.SOL_SOCKET, socket.SO_ERROR) == 0:
                    out.add(p)
                s.close()
        # Without an answer something hides it, which is not the same as closed.
        out |= {f"{p} says nothing" for s, p in waits.values()}
        for s, _ in waits.values():
            s.close()
    return out


def answers_udp(address, ports):
    """Those that do not say that they are closed. The node has to be let say it as many times as it is asked."""
    left, family = set(ports), socket.AF_INET6 if ":" in address else socket.AF_INET
    for _ in range(4):
        for n in range(0, len(ask := sorted(left)), 400):
            all_ = []
            for p in ask[n:n + 400]:
                s = socket.socket(family, socket.SOCK_DGRAM)
                s.setblocking(False)
                s.connect(socket.getaddrinfo(address, p, family, socket.SOCK_DGRAM)[0][4])
                try:
                    s.send(b"\0" * 12)
                except ConnectionRefusedError:
                    left.discard(p)
                all_.append((s, p))
            time.sleep(0.15)
            for s, p in all_:
                try:
                    s.recv(100)
                except ConnectionRefusedError:
                    left.discard(p)
                except BlockingIOError:
                    pass
                s.close()
    return left


def asks_everybody(names):
    """Asks the whole network for the name of the node, as computers without a server of names do. Whoever answers is a fault."""
    out = []
    question = lambda n, id: struct.pack(">6H", id, 0, 1, 0, 0, 0) + b"".join(bytes([len(x)]) + x.encode() for x in n.split(".")) + b"\0" + struct.pack(">2H", 255, 1)
    card = socket.if_nametoindex(TAP)
    for group, port, tail in (("224.0.0.252", 5355, ""), ("224.0.0.251", 5353, ".local"), ("ff02::1:3", 5355, ""), ("ff02::fb", 5353, ".local")):
        six = ":" in group
        with socket.socket(socket.AF_INET6 if six else socket.AF_INET, socket.SOCK_DGRAM) as s:
            s.settimeout(2)
            if six:
                s.setsockopt(socket.IPPROTO_IPV6, socket.IPV6_MULTICAST_IF, card)
            else:
                s.setsockopt(socket.IPPROTO_IP, socket.IP_MULTICAST_IF, socket.inet_aton(SERVER))
            for n in names:
                s.sendto(question(n + tail, 7), (group, port, 0, card) if six else (group, port))
            try:
                out.append((group, s.recvfrom(1000)[1][0]))
            except TimeoutError:
                pass
    return out


def network():
    name = "network"
    here = lambda c: subprocess.run(["sh", "-c", c], stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True).stdout.strip()
    disks = [(t.disk(name, 40 * 10**9), "DISK1")]
    if not t.installs(name, disks, "uefi", more=t.as_root()):
        return
    here(f"ip link del {TAP} 2>/dev/null")
    sh("ip", "tuntap", "add", TAP, "mode", "tap")
    for a in (f"{SERVER}/24", f"{SERVER6}/64"):
        sh("ip", "address", "add", a, "dev", TAP, *(["nodad"] if ":" in a else []))
    sh("ip", "link", "set", TAP, "up")
    # The way out of the node, through this computer.
    print(here(f"sysctl -w net.ipv4.ip_forward=1; iptables -t nat -A POSTROUTING -s 192.0.2.0/24 ! -d 192.0.2.0/24 -j MASQUERADE; iptables -I FORWARD -i {TAP} -j ACCEPT; iptables -I FORWARD -o {TAP} -j ACCEPT"), flush=True)
    log = open(f"{t.WORK}/dnsmasq.log", "w")
    t.started.append(subprocess.Popen(["dnsmasq", "--keep-in-foreground", "--conf-file=/dev/null", "--no-hosts", f"--interface={TAP}", "--bind-interfaces", "--except-interface=lo", "--dhcp-range=192.0.2.10,192.0.2.20,1h", f"--dhcp-host={t.MAC},{NODE}",
                                      "--enable-ra", "--dhcp-range=2001:db8:0:2::,slaac", "--address=/nas.example.com/192.0.2.1", "--log-dhcp", f"--dhcp-leasefile={t.WORK}/leases", "--log-facility=-"], stdout=log, stderr=log))
    m = Machine("network-node", disks, "uefi", tap=(TAP, NODE))
    try:
        if not check(m.login(300) and m.root(), name, "the node answers at the address of DHCP, and root comes in"):
            print(here(f"tail -30 {t.WORK}/dnsmasq.log"))
            return t.tail(m)
        only(name, m)
        said(name, m, "ss -lntup; ip -brief address; resolvectl status --no-pager; cat /etc/systemd/resolved.conf.d/*")
        # So many answers in a second are not given otherwise.
        said(name, m, "sysctl -w net.ipv4.icmp_ratelimit=0 net.ipv4.icmp_msgs_per_sec=1000000 net.ipv4.icmp_msgs_burst=100000 net.ipv6.icmp.ratelimit=0")
        six = re.findall(r"inet6 (\S+)/\d+ scope (global|link)", re.sub(r"\x1b\[[0-9;]*m", "", m.run("ip -6 address show scope global; ip -6 address show scope link")[1]))
        check({"global", "link"} <= {s for _, s in six}, name, "it has addresses of IPv6", six)
        tcp, udp = ({p for k, p in OPEN if k == kind} for kind in ("tcp", "udp"))
        for address in (NODE, *(a + (f"%{TAP}" if s == "link" else "") for a, s in six)):
            got = answers_tcp(address, range(1, 65536))
            check(got == tcp, name, address, "from another computer, of all the ports of TCP only its page answers", sorted(map(str, got))[:20])
            got = answers_udp(address, range(1, 65536))
            check(got <= udp, name, address, "and of those of UDP, at most the one of its address", sorted(got)[:20])
        got = asks_everybody(["trial1"])
        check(not got, name, "nor does it answer to who asks the whole network for its name", got)

        # The names, with the server that DHCP gave.
        for n in ("nas.example.com", "deb.debian.org"):
            goes(name, m, f"getent ahosts {n} && resolvectl query {n}")
        goes(name, m, "getent hosts trial1 localhost")

        server(name, m, here)
        said(name, m, "systemctl restart systemd-resolved")
        goes(name, m, "getent hosts nas.example.com", SERVER)
    finally:
        m.cut()
        print(here(f"tail -5 {t.WORK}/dnsmasq.log; exportfs -ua; ip link del {TAP}"), flush=True)


def server(name, m, here):
    """The folders of an NFS server, which is this computer, mounted in the node by hand."""
    print(here("mkdir -p /srv/nfs && chmod 777 /srv/nfs && echo hello > /srv/nfs/there && echo '/srv/nfs 192.0.2.0/24(rw,sync,no_subtree_check)' > /etc/exports && systemctl start rpcbind nfs-server rpc-statd && exportfs -ra && exportfs -v; rpcinfo -p | head -30"), flush=True)
    said(name, m, "systemctl stop apt-daily.timer apt-daily-upgrade.timer apt-daily.service apt-daily-upgrade.service")
    goes(name, m, "apt update && apt install -y nfs-common", seconds=600)
    check(m.run("systemctl is-enabled rpcbind.service rpcbind.socket")[1].split() == ["masked"] * 2, name, "with the packages of NFS, rpcbind stays off")
    said(name, m, "dpkg --audit; systemctl --failed --no-pager; ss -lntup")
    only(name, m, when="with nfs-common")

    def shared(what):
        """What the node has locked, the server sees locked."""
        ask = "python3 -c \"import fcntl; fcntl.lockf(open('/srv/nfs/lock', 'r+'), fcntl.LOCK_EX | fcntl.LOCK_NB)\" 2>&1 | tail -1"
        before = here(ask)
        said(name, m, "(flock /mnt/nas/lock sleep 12 >/dev/null 2>&1 &); sleep 3")
        during = here(ask)
        time.sleep(12)
        check(not before and "BlockingIOError" in during and not here(ask), name, "with", what, "the server knows of the lock of the node, and when it ends", before, during)

    works = "flock -n /mnt/nas/lock -c 'echo written > /mnt/nas/lock; cat /mnt/nas/there /mnt/nas/lock'"
    goes(name, m, "mkdir -p /mnt/nas && echo 'nas.example.com:/srv/nfs /mnt/nas nfs4 nofail,_netdev 0 0' >> /etc/fstab && systemctl daemon-reload && mount /mnt/nas && findmnt -no OPTIONS /mnt/nas", "vers=4")
    goes(name, m, works, "written")
    shared("NFS 4")
    only(name, m, when="with a folder of NFS 4 mounted")
    said(name, m, "/usr/lib/oxhive/oxhive-keeper look | grep -A3 -i -e rpc -e resolved -e 'open to the network'")
    goes(name, m, "umount /mnt/nas && sed -i '/ .mnt.nas /d' /etc/fstab && systemctl daemon-reload")
    # By itself NFS 3 has no locks, and it has to say so and not go on without them.
    code, text = said(name, m, "mount -t nfs -o vers=3 nas.example.com:/srv/nfs /mnt/nas")
    check(code, name, "NFS 3 is not mounted without rpcbind, and says why", text[-300:])
    said(name, m, "umount /mnt/nas")
    # What docs/STORAGE.md says.
    goes(name, m, "systemctl unmask rpcbind.socket rpcbind.service && systemctl enable --now rpcbind.socket")
    goes(name, m, "mount -t nfs -o vers=3 nas.example.com:/srv/nfs /mnt/nas && findmnt -no OPTIONS /mnt/nas", "vers=3")
    goes(name, m, works, "written")
    shared("NFS 3")
    print("     what it opens:", sorted(listens(m) - OPEN), flush=True)
    said(name, m, "ss -lntup; rpcinfo -p; /usr/lib/oxhive/oxhive-keeper look | grep -A3 -i rpc")
    goes(name, m, "apt install -y ufw && ufw default allow routed && ufw allow 8443/tcp && ufw allow from 192.0.2.1 && ufw --force enable", seconds=600)
    goes(name, m, "sleep 1; " + works, "written")
    goes(name, m, "umount /mnt/nas")


CASES = {"page": page, "network": network}

if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    for x in ("--image", "--hash-with", "--work"):
        p.add_argument(x, required=True)
    p.add_argument("cases", nargs="+", choices=CASES)
    a = p.parse_args()
    t.prepare(a.image, a.hash_with, a.work)
    t.everything(a.cases, CASES)
