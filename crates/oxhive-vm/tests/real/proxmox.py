#!/usr/bin/env python3
"""Machines brought from a real Proxmox VE, which is installed for the trial inside a machine of its own.

    python3 crates/oxhive-vm/tests/real/proxmox.py target/debug/oxhive-vm OUTPUT_FOLDER

It downloads Debian 13 and, over it, the packages of Proxmox VE, as its documentation says for a Debian that is
already installed. There a Linux writes in a database without stopping. It is brought twice: while it goes on
running there, with a backup that is opened, and after shutting it down, from the page in a browser. What
it had is checked inside, here. Then the file of a backup is uploaded as it is, and what comes out is compared
with what the program of Proxmox VE takes out of it; and one with UEFI that only its firmware knows how to start.

It needs KVM, sudo, a browser (CHROME) and node. It makes a network with sudo: only for a machine that is
thrown away afterwards, and it refuses to run without CI=true.

It ends with 1 if Oxhive did not do what it should (FAIL), and with 2 if the trial could not get to see it (BROKE).
"""
import hashlib, http.client, json, os, re, secrets, shlex, shutil, socket, subprocess, sys, tempfile, time, traceback

if os.environ.get("CI") != "true":
    sys.exit("it changes the network with sudo: only for a machine that is thrown away afterwards")
BIN, OUT = map(os.path.abspath, sys.argv[1:3])
HERE = os.path.dirname(os.path.abspath(__file__))
os.makedirs(OUT, exist_ok=True)
ROOT = tempfile.mkdtemp(prefix="oxhive-proxmox-")
DATA, KEY, BEGAN, failures, broken = f"{ROOT}/data", f"{ROOT}/key", time.time(), [], []
PVE, GATE, SHOP, DOOR = "10.87.0.2", "10.87.0.1", "10.88.0.2", "10.88.0.3"
IMAGES = "https://cloud.debian.org/images/cloud/trixie/latest"
IMAGE = "debian-13-generic-amd64.qcow2"
# As https://pve.proxmox.com/wiki/Install_Proxmox_VE_on_Debian_13_Trixie says.
RING = "136673be77aba35dcce385b28737689ad64fd785a797e57897589aed08db6e45"


class Fail(Exception):
    """Oxhive did not do it."""


class Broke(Exception):
    """The trial did not get to see whether it does it."""


def free_port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


PORT = free_port()


def say(*a):
    print(f"[{time.time() - BEGAN:6.1f}]", *a, flush=True)


def check(what, good, detail=""):
    say("good " if good else "FAIL ", what, detail if not good else "")
    if not good:
        failures.append(what)
    return good


def part(name, f):
    """What goes wrong in it is of this part, and the others go on."""
    say("--", name)
    try:
        f()
        return True
    except Fail as e:
        check(name, False, str(e)[-2500:])
    except Exception as e:
        why = str(e) if isinstance(e, (Broke, subprocess.TimeoutExpired)) else traceback.format_exc()
        say("BROKE", name, why[-4000:])
        last = [l for l in why.strip().splitlines() if l.strip()] or ["without a word"]
        errors = [l for l in last if re.search(r"^(E:|dpkg: error|error|fatal|curl:)", l.strip(), re.I)]
        broken.append(f"{name}: {last[0][:160]} ... {(errors or last)[-1][:300]}")
    return False


def run(*cmd, ok=False, text=None, secs=900):
    r = subprocess.run(cmd, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, input=text, timeout=secs)
    if r.returncode and not ok:
        raise Broke(f"{' '.join(cmd)[-300:]} ended with {r.returncode}:\n{r.stdout[-3000:]}")
    return r.stdout.strip()


def sudo(*cmd, **more):
    return run("sudo", "-n", *cmd, **more)


def until(what, f, secs=120, pause=0.5, fault=Broke):
    end = time.time() + secs
    while time.time() < end:
        try:
            r = f()
            if r:
                return r
        except (OSError, Broke, Fail, subprocess.TimeoutExpired):
            pass
        time.sleep(pause)
    raise fault(f"never, in {secs} s: {what}")


# ---- By SSH ----

QUIET = ["-i", KEY, "-o", "StrictHostKeyChecking=no", "-o", "UserKnownHostsFile=/dev/null", "-o", "LogLevel=ERROR", "-o", "ConnectTimeout=8", "-o", "BatchMode=yes"]


def pve(line, ok=False, secs=1200):
    """In the server of Proxmox VE."""
    return run("ssh", *QUIET, f"root@{PVE}", line, ok=ok, secs=secs)


def there(line, ok=False, secs=300, host=SHOP):
    """In the Linux that it has, through it."""
    way = "ssh " + " ".join(QUIET) + f" -W %h:%p root@{PVE}"
    return run("ssh", *QUIET, "-o", f"ProxyCommand={way}", f"root@{host}", line, ok=ok, secs=secs)


def here(port, line, ok=False, secs=300):
    """In that same Linux, once it is of Oxhive: if it does not answer, the fault is ours."""
    try:
        return run("ssh", *QUIET, "-p", str(port), "root@127.0.0.1", line, ok=ok, secs=secs)
    except (Broke, subprocess.TimeoutExpired) as e:
        raise Fail(str(e))


def write_there(path, text, mode="644"):
    run("ssh", *QUIET, f"root@{PVE}", f"cat > {path} && chmod {mode} {path}", text=text)


# ---- Oxhive ----

cookie = ""


def ask(method, path, body=None, file=None):
    c = http.client.HTTPConnection("127.0.0.1", PORT, timeout=600)
    c.request(method, f"/api{path}", file if file else None if body is None else json.dumps(body), {"content-type": "application/octet-stream" if file else "application/json", "x-oxhive": "1", "cookie": cookie, **({"content-length": str(os.fstat(file.fileno()).st_size)} if file else {})})
    r = c.getresponse()
    t = r.read().decode(errors="replace")
    return r, (json.loads(t) if t.startswith(("{", "[")) else t)


def call(method, path, body=None, file=None):
    r, v = ask(method, path, body, file)
    if r.status >= 300:
        raise Fail(f"{method} {path}: {r.status} {v}")
    return v


def do(method, path, body=None):
    task = call(method, path, body)["task"]
    t = until(f"task {task}", lambda: (lambda t: t["state"] != "running" and t)(call("GET", f"/tasks/{task}")), 1200, fault=Fail)
    if t["state"] != "ok":
        raise Fail(f"{method} {path}: {t.get('message')}")
    return t.get("message") or ""


def machine(id):
    return next(v for v in call("GET", "/vms") if v["id"] == id)


# ---- The server of Proxmox VE ----


def network():
    sudo("ip", "tuntap", "add", "dev", "pvetap", "mode", "tap", "user", str(os.getuid()))
    sudo("ip", "addr", "add", f"{GATE}/24", "dev", "pvetap")
    sudo("ip", "link", "set", "pvetap", "up")
    sudo("sysctl", "-qw", "net.ipv4.ip_forward=1")
    for rule in (["-t", "nat", "-A", "POSTROUTING", "-s", "10.87.0.0/24", "!", "-o", "pvetap", "-j", "MASQUERADE"], ["-I", "FORWARD", "-i", "pvetap", "-j", "ACCEPT"], ["-I", "FORWARD", "-o", "pvetap", "-j", "ACCEPT"]):
        sudo("iptables", *rule)


def image():
    file = f"{ROOT}/{IMAGE}"
    run("curl", "-sSfL", "--retry", "3", "-o", file, f"{IMAGES}/{IMAGE}")
    sums = run("curl", "-sSfL", "--retry", "3", f"{IMAGES}/SHA512SUMS")
    wanted = next(l.split()[0] for l in sums.splitlines() if l.endswith(f" {IMAGE}"))
    if hashlib.file_digest(open(file, "rb"), "sha512").hexdigest() != wanted:
        raise Broke("the image of Debian is not the one that Debian says")
    return file


def install(base):
    run("ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-f", KEY)
    public = open(f"{KEY}.pub").read().strip()
    names = re.findall(r"^nameserver (\S+)", open("/run/systemd/resolve/resolv.conf").read(), re.M)
    os.mkdir(f"{ROOT}/seed")
    for name, text in {
        "meta-data": "instance-id: pve\nlocal-hostname: pve\n",
        "user-data": f"#cloud-config\ndisable_root: false\nmanage_etc_hosts: false\nssh_pwauth: false\nusers:\n  - name: root\n    ssh_authorized_keys: ['{public}']\ngrowpart: {{mode: auto, devices: ['/']}}\n",
        "network-config": json.dumps({"version": 2, "ethernets": {"one": {"match": {"macaddress": "52:54:00:77:00:02"}, "addresses": [f"{PVE}/24"], "routes": [{"to": "default", "via": GATE}], "nameservers": {"addresses": names}}}}),
    }.items():
        open(f"{ROOT}/seed/{name}", "w").write(text)
    run("genisoimage", "-quiet", "-V", "cidata", "-J", "-R", "-o", f"{ROOT}/seed.iso", f"{ROOT}/seed")
    run("qemu-img", "create", "-q", "-f", "qcow2", "-b", base, "-F", "qcow2", f"{ROOT}/pve.qcow2", "40G")
    server = subprocess.Popen(["qemu-system-x86_64", "-name", "pve", "-accel", "kvm", "-cpu", "host", "-smp", "4", "-m", "7G", "-display", "none", "-serial", f"file:{OUT}/pve-console.log",
        "-drive", f"file={ROOT}/pve.qcow2,if=virtio,cache=unsafe,discard=unmap", "-drive", f"file={ROOT}/seed.iso,format=raw,if=virtio,readonly=on",
        "-netdev", "tap,id=n,ifname=pvetap,script=no,downscript=no", "-device", "virtio-net-pci,netdev=n,mac=52:54:00:77:00:02"])
    try:
        until("Debian answers", lambda: pve("cloud-init status --wait >/dev/null; echo yes") == "yes", 400, 3)
        say("the server runs", pve(". /etc/os-release; echo $PRETTY_NAME; uname -r").replace("\n", ", "))
        write_there("/etc/hosts", f"127.0.0.1 localhost\n{PVE} pve.example.com pve\n::1 localhost ip6-localhost ip6-loopback\n")
        write_there("/etc/apt/sources.list.d/pve-install-repo.sources", "Types: deb\nURIs: http://download.proxmox.com/debian/pve\nSuites: trixie\nComponents: pve-no-subscription\nSigned-By: /usr/share/keyrings/proxmox-archive-keyring.gpg\n")
        pve(f"curl -sSfL --retry 3 -o /usr/share/keyrings/proxmox-archive-keyring.gpg https://enterprise.proxmox.com/debian/proxmox-archive-keyring-trixie.gpg && echo '{RING}  /usr/share/keyrings/proxmox-archive-keyring.gpg' | sha256sum -c")
        apt = "DEBIAN_FRONTEND=noninteractive apt-get -yq -o Dpkg::Options::=--force-confold -o DPkg::Lock::Timeout=300"
        pve(f"echo 'postfix postfix/main_mailer_type select Local only' | debconf-set-selections; apt-get update -q && {apt} full-upgrade", secs=1500)
        # Its loader takes the place of the one of the image, and asks where to install itself: in the drive that it
        # starts from or, with UEFI, in none. Without an answer it does not install.
        pve("""set -e
if [ -d /sys/firmware/efi ]; then echo 'grub-pc grub-pc/install_devices_empty boolean true'
else echo "grub-pc grub-pc/install_devices multiselect /dev/$(lsblk -no PKNAME "$(findmnt -no SOURCE /)")"; fi | tee /root/loader | debconf-set-selections""")
        say("the loader is told:", pve("cat /root/loader"))
        pve(f"{apt} install proxmox-default-kernel", secs=1500)
        say("it will start with:", pve("dpkg --audit; test -e /boot/grub/grub.cfg; grep -m1 -o 'vmlinuz-[^ ]*' /boot/grub/grub.cfg"))
        pve("systemctl reboot", ok=True)
        time.sleep(15)
        until("it starts with the kernel of Proxmox VE", lambda: "pve" in pve("uname -r"), 400, 3)
        pve(f"{apt} install proxmox-ve postfix open-iscsi chrony", secs=2400)
        until("Proxmox VE answers", lambda: pve("curl -sk https://127.0.0.1:8006/ | grep -c -i proxmox") != "0", 300, 3)
        say("installed:", pve("pveversion"), "kernel", pve("uname -r"))
        # A bridge of its own, without a cable: what it has inside needs no other network.
        pve("ip link add vmbr0 type bridge; ip addr add 10.88.0.1/24 dev vmbr0; ip link set vmbr0 up; pvesm set local --content images,iso,vztmpl,import,rootdir,backup")
    except BaseException:
        server.kill()
        raise
    return server


# ---- What it has inside ----

# It writes without stopping, each line with its sum, and knows how many it has said that are saved.
WRITER = '''import hashlib, os, sqlite3, time
db = sqlite3.connect("/srv/data/shop.db")
db.execute("PRAGMA journal_mode=WAL"); db.execute("PRAGMA synchronous=FULL")
db.execute("CREATE TABLE IF NOT EXISTS sale(n INTEGER PRIMARY KEY, what BLOB, sum TEXT)")
n = db.execute("SELECT coalesce(max(n), 0) FROM sale").fetchone()[0]
while True:
    n += 1
    what = os.urandom(3000)
    db.execute("INSERT INTO sale VALUES(?, ?, ?)", (n, what, hashlib.sha256(what).hexdigest()))
    db.commit()
    open("/run/saved", "w").write(str(n))
    time.sleep(0.02)
'''
READER = '''import hashlib, sqlite3
db = sqlite3.connect("/srv/data/shop.db")
whole = db.execute("PRAGMA integrity_check").fetchone()[0]
rows = db.execute("SELECT n, what, sum FROM sale ORDER BY n").fetchall()
good = all(n == i + 1 and hashlib.sha256(w).hexdigest() == s for i, (n, w, s) in enumerate(rows))
print(whole, good, len(rows))
'''
# If the network does not come up by itself with the other card it says so, and it is set by DHCP to look inside.
LIFE = '''#!/bin/sh
for i in $(seq 60); do ip -4 route show default | grep -q 10.0.2.2 && { echo by itself > /root/network; exit; }; ping -c1 -W1 10.88.0.1 >/dev/null 2>&1 && exit; sleep 1; done
{ echo it had to be set; ip -br link; ls /etc/netplan /run/systemd/network; } > /root/network 2>&1
printf '[Match]\\nName=e*\\n[Network]\\nDHCP=yes\\n' > /run/systemd/network/00-life.network
systemctl restart systemd-networkd
'''


def shop(base):
    """Two disks on SCSI, which here will be SATA."""
    run("scp", *QUIET, base, f"root@{PVE}:/root/debian.qcow2", secs=600)
    run("scp", *QUIET, f"{KEY}.pub", f"root@{PVE}:/root/key.pub")
    pve("qm create 100 --name shop --memory 1024 --cores 2 --ostype l26 --scsihw virtio-scsi-single --scsi0 local:0,import-from=/root/debian.qcow2,format=qcow2,discard=on --scsi1 local:2,format=qcow2 "
        f"--ide2 local:cloudinit --boot order=scsi0 --net0 virtio,bridge=vmbr0 --serial0 socket --ciuser root --sshkeys /root/key.pub --ipconfig0 ip={SHOP}/24,gw=10.88.0.1")
    pve("qm start 100", ok=True)
    ready = lambda: there("cloud-init status --wait >/dev/null; echo yes") == "yes"
    try:
        until("the Linux answers with KVM inside KVM", ready, 200, 3)
        say("the machine of Proxmox VE runs with KVM")
    except Broke:
        # A machine in a machine in the machine of the runner: not every processor gives that.
        say("it does not run with KVM inside KVM: without it, which is slower and the same for this", pve("qm status 100", ok=True))
        pve("qm stop 100; qm set 100 --kvm 0 --cpu qemu64 && qm start 100")
        until("the Linux answers", ready, 900, 5)
    for name, text in {"writer.py": WRITER, "reader.py": READER, "life.sh": LIFE}.items():
        run("ssh", *QUIET, "-o", "ProxyCommand=ssh " + " ".join(QUIET) + f" -W %h:%p root@{PVE}", f"root@{SHOP}", f"cat > /root/{name}", text=text)
    there("""set -e
mkfs.ext4 -q /dev/sdb && mkdir -p /srv/data && echo "UUID=$(blkid -s UUID -o value /dev/sdb) /srv/data ext4 defaults 0 2" >> /etc/fstab && mount /srv/data
for i in $(seq 200); do head -c $((RANDOM * 40 + 1)) /dev/urandom > /srv/data/f$i; done
mkdir /root/files && for i in $(seq 40); do head -c 2000000 /dev/urandom > /root/files/f$i; done
sha256sum /srv/data/f* /root/files/* > /root/sums
printf '[Unit]\\nRequiresMountsFor=/srv/data\\n[Service]\\nExecStart=/usr/bin/python3 /root/writer.py\\n[Install]\\nWantedBy=multi-user.target\\n' > /etc/systemd/system/writer.service
printf '[Service]\\nType=simple\\nExecStart=/bin/sh /root/life.sh\\n[Install]\\nWantedBy=multi-user.target\\n' > /etc/systemd/system/life.service
systemctl daemon-reload && systemctl enable -q --now writer && systemctl enable -q life && sync""", secs=900)
    say("inside:", there("hostname; uname -r; findmnt -no SOURCE,FSTYPE / /srv/data; wc -l < /root/sums").replace("\n", ", "))


def others():
    """Of these only the definition matters."""
    pve("qm create 101 --name office --memory 2048 --sockets 2 --cores 2 --ostype win11 --bios ovmf --machine q35 --efidisk0 local:1,efitype=4m,pre-enrolled-keys=1,format=qcow2 --tpmstate0 local:1,version=v2.0 "
        "--virtio0 local:1,format=qcow2 --sata3 local:2,format=raw --boot order='sata3;virtio0' --net0 e1000e,bridge=vmbr0 --net1 virtio,bridge=vmbr0,tag=30 --args '-no-user-config' --description 'of the office'")
    pve("mkdir -p /root/box/bin /root/box/etc && tar -C /root/box -czf /var/lib/vz/template/cache/empty.tar.gz . && pct create 102 local:vztmpl/empty.tar.gz --ostype unmanaged --unprivileged 1 --hostname box --rootfs local:1", ok=True)


# ---- The trial ----


def accounts():
    """Two that only read, and one that can do everything."""
    word = secrets.token_hex(12)
    pve(f"pveum user add reader@pve --password {word} && pveum acl modify / --users reader@pve --roles PVEAuditor")
    token = json.loads(pve("pveum user token add reader@pve oxhive --privsep 0 --output-format json"))["value"]
    pve("pveum user add boss@pve --password " + word + " && pveum acl modify / --users boss@pve --roles Administrator")
    return word, token


def connect(user, password, mark=None):
    return ask("POST", "/origins", {"kind": "proxmox", "address": PVE, "user": user, "password": password, "fingerprint": mark})


def doors(word, token):
    mark = pve("openssl x509 -in /etc/pve/local/pve-ssl.pem -noout -fingerprint -sha256").split("=")[1]
    r, v = connect("reader@pve!oxhive", token)
    check("without knowing its certificate it only says which one it is, and it is the one that the server says", r.status == 200 and v.get("certificate", {}).get("sha256") == mark, (r.status, v, mark))
    wrong = mark[:-2] + ("00" if mark[-2:] != "00" else "01")
    r, v = connect("reader@pve!oxhive", token, wrong)
    check("with another fingerprint it does not connect", "machines" not in v, v)
    say("it says:", v)
    log = pve("cat /var/log/pveproxy/access.log")
    check("and until then nothing was asked there", GATE not in log, log[-600:])
    for what, user, secret in (("a wrong password", "reader@pve", "not-this-one"), ("a wrong secret", "reader@pve!oxhive", "00000000-0000-0000-0000-000000000000")):
        r, v = connect(user, secret, mark)
        check(f"{what} is refused", r.status == 400 and "machines" not in v, (r.status, v))
        say("it says:", v)
    r, v = connect("boss@pve", word, mark)
    check("an account that can do more is told", r.status == 200 and v["more"], v)
    call("DELETE", f"/origins/{v['id']}")
    r, v = connect("reader@pve", word, mark)
    check("one that only reads, with its password", r.status == 200 and v["more"] == [] and v["name"].startswith("Proxmox VE 9"), v)
    call("DELETE", f"/origins/{v['id']}")
    r, v = connect("reader@pve!oxhive", token, mark)
    check("and with a token", r.status == 200 and v["more"] == [], v)
    return mark, v


def looks(o):
    say("the list:", json.dumps(o["machines"]))
    all = {m["key"]: m for m in o["machines"]}
    check("it sees what there is", all["100"]["running"] and not all["101"]["running"] and all["101"]["memory_mib"] == 2048, all)
    if check("the container is there too", "102" in all, all):
        check("and it cannot come", all["102"]["why_not"], all["102"])
    d = call("GET", f"/origins/{o['id']}/machines/100")
    say("the machine:", json.dumps(d))
    check("its definition", (d["cores"], d["memory_mib"], d["uefi"], [x["name"] for x in d["disks"]], d["disks"][1]["size"], d["cards"][0]["network"]) == (2, 1024, False, ["scsi0", "scsi1"], 2 << 30, "vmbr0"), d)
    check("it says that it may start without network, before it is brought", any("starts without network" in c for c in d["changes"]), d["changes"])
    check("it says that its cloud-init stays there", any("cloud-init" in t for t in d["left"]), d["left"])
    r, v = ask("POST", f"/origins/{o['id']}/machines/100", {})
    if r.status == 202:
        t = until("it ends", lambda: (lambda t: t["state"] != "running" and t)(call("GET", f"/tasks/{v['task']}")), fault=Fail)
        check("without files it does not come, and it says why", t["state"] == "error" and "export its disks" in t["message"].lower(), t)
    return d


def hard(o):
    """UEFI, Secure Boot, TPM, two kinds of disk and its order."""
    d = call("GET", f"/origins/{o['id']}/machines/101")
    say("the other one:", json.dumps(d))
    check("its definition", (d["cores"], d["memory_mib"], d["uefi"], d["secure_boot"], d["tpm"], d["windows"], [x["name"] for x in d["disks"]], len(d["cards"])) == (4, 2048, True, True, True, True, ["sata3", "virtio0"], 2), d)
    check("it says that the options by hand stay there", any("by hand" in t for t in d["left"]), d["left"])
    out = export_off(101, ["sata3", "virtio0"], "office")
    names = send(out)
    # The other way round they have other sizes.
    r, v = ask("POST", f"/origins/{o['id']}/machines/101", {"id": 111, "name": "swapped", "images": names[::-1]})
    t = until("it ends", lambda: (lambda t: t["state"] != "running" and t)(call("GET", f"/tasks/{v['task']}")), fault=Fail) if r.status == 202 else {"state": "error", "message": str(v)}
    check("two disks in the wrong order are refused", t["state"] == "error" and not any(v["id"] == 111 for v in call("GET", "/vms")), t)
    say("it says:", t["message"])
    do("POST", f"/origins/{o['id']}/machines/101", {"id": 111, "name": "office", "images": names})
    m = machine(111)
    say("here:", json.dumps(m["settings"]))
    check("it is here as it was there", (m["settings"]["cores"], m["settings"]["memory_mib"], [d["size_gib"] for d in m["disks"]], m["status"]) == (4, 2048, [2, 1], "stopped"), m)
    check("with its firmware and its TPM", "uefi" in json.dumps(m["settings"]).lower() and m["settings"].get("tpm"), m["settings"])


def export_off(id, disks, name):
    """As a person does it there: one file for each disk."""
    out = []
    for i, d in enumerate(disks):
        volume = pve(f"qm config {id} | sed -n 's/^{d}: \\([^,]*\\).*/\\1/p'")
        pve(f"mkdir -p /root/out && qemu-img convert -O qcow2 $(pvesm path {shlex.quote(volume)}) /root/out/{name}-{i}.qcow2", secs=900)
        out.append(fetch(f"/root/out/{name}-{i}.qcow2"))
    return out


def fetch(path):
    to = f"{ROOT}/files"
    os.makedirs(to, exist_ok=True)
    run("scp", *QUIET, f"root@{PVE}:{path}", to, secs=900)
    pve(f"rm {path}")
    return f"{to}/{os.path.basename(path)}"


def send(files):
    for f in files:
        with open(f, "rb") as x:
            call("PUT", f"/imports/{os.path.basename(f)}", file=x)
    return [os.path.basename(f) for f in files]


# What any Linux writes of its own log when its power was cut, which is what a copy of one that runs is like. It is of
# no drive and of no file system.
CUT = re.compile(r"^\w+ +\d+ [\d:]+ \S+ systemd-journald\[\d+\]: File /var/log/journal/[0-9a-f]{32}/system\.journal corrupted or uncleanly shut down, renaming and replacing\.$")


def inside(id, least, ran=False):
    """Its first start here, and what it has. `ran`: whether it was running when it was copied."""
    port = free_port()
    s = machine(id)["settings"]
    s["networks"] = [{**(s["networks"][0] if s.get("networks") else {"mode": "user"}), "mode": "user", "forwards": [{"host": port, "guest": 22}]}]
    change(id, s)
    began = time.time()
    do("POST", f"/vms/{id}/power/start")
    until("the Linux answers here", lambda: here(port, "echo yes") == "yes", 420, 3, Fail)
    say(f"it answers {time.time() - began:.0f} s after starting; network:", here(port, "cat /root/network", ok=True).replace("\n", "; "))
    until("it has started whole", lambda: here(port, "systemctl is-system-running", ok=True) in ("running", "degraded"), 300, 3, Fail)
    say("inside:", here(port, "hostname; uname -r; findmnt -no SOURCE,FSTYPE / /srv/data; systemctl --failed --no-legend", ok=True).replace("\n", ", "))
    here(port, "systemctl stop writer")
    bad = here(port, "sha256sum -c --quiet /root/sums", ok=True)
    check("every file of its two disks is as it was", bad == "", bad)
    got = here(port, "python3 /root/reader.py").split()
    check("its database is whole, without a gap", got[:2] == ["ok", "True"], got)
    check("and it has all that was saved when it was exported", int(got[2]) >= least, (got[2], least))
    say(f"rows: {got[2]}, of which {least} were surely saved before exporting")
    errors = here(port, "journalctl -k -b --no-pager | grep -iE 'EXT4-fs (error|warning)|JBD2.*(error|fail|abort)|aborted journal|I/O error|corrupt' ", ok=True).splitlines()
    cut = [l for l in errors if ran and CUT.match(l)]
    if cut:
        say("as after a power cut, its log began a new file:", cut)
    errors = [l for l in errors if l not in cut]
    check("and its kernel complains of no disk", not errors, errors)
    do("POST", f"/vms/{id}/power/stop")


def change(id, settings):
    r, v = ask("PUT", f"/vms/{id}", settings)
    if r.status == 202:
        until("changed", lambda: call("GET", f"/tasks/{v['task']}")["state"] != "running", fault=Fail)
    elif r.status >= 300:
        raise Fail(f"the settings: {r.status} {v}")


def while_it_runs(o):
    """A backup of Proxmox VE is of one moment for all its disks, and the machine goes on."""
    least = int(there("cat /run/saved"))
    began = time.time()
    pve("rm -rf /root/dump /root/open && mkdir -p /root/dump && vzdump 100 --mode snapshot --compress 0 --dumpdir /root/dump", secs=1200)
    pve("vma extract /root/dump/*.vma /root/open && rm /root/dump/*.vma", secs=900)
    say(f"exported in {time.time() - began:.0f} s:", pve("ls /root/open").replace("\n", " "))
    files = []
    for i, d in enumerate(("scsi0", "scsi1")):
        pve(f"mkdir -p /root/out && qemu-img convert -f raw -O qcow2 /root/open/disk-drive-{d}.raw /root/out/live-{i}.qcow2 && rm /root/open/disk-drive-{d}.raw", secs=900)
        files.append(fetch(f"/root/out/live-{i}.qcow2"))
    check("the machine went on writing there", int(there("cat /run/saved")) > least and pve("qm status 100") == "status: running")
    do("POST", f"/origins/{o['id']}/machines/100", {"id": 110, "name": "shop-live", "images": send(files)})
    check("it is not started by itself", machine(110)["status"] == "stopped")
    inside(110, least, ran=True)
    do("DELETE", "/vms/110")
    for f in files:
        os.remove(f)


def when_it_is_off(token, mark):
    least = int(there("systemctl stop writer; cat /run/saved"))
    pve("qm shutdown 100 --timeout 240", secs=300)
    files = export_off(100, ["scsi0", "scsi1"], "shop")
    how = {"url": f"http://127.0.0.1:{PORT}", "cookie": cookie, "address": PVE, "user": "reader@pve!oxhive", "secret": token, "fingerprint": mark, "machine": "shop", "files": files, "name": "shop-off", "out": OUT}
    r = subprocess.run(["node", f"{HERE}/proxmox-page.mjs"], input=json.dumps(how), text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, timeout=1200)
    say("the page:\n" + r.stdout.replace(token, "<secret>"))
    if not check("the page brings it, pressed as a person does", r.returncode == 0):
        return
    m = next(v for v in call("GET", "/vms") if v["settings"]["name"] == "shop-off")
    inside(m["id"], least)


def backup(id, how):
    """As a person does it there, and what its own program takes out of it."""
    pve(f"rm -rf /root/dump /root/open && mkdir -p /root/dump && vzdump {id} --mode snapshot --compress {how} --dumpdir /root/dump", secs=1800)
    file = pve("ls /root/dump/*.vma*")
    cat = {"zstd": "zstd -dcq", "gzip": "zcat", "0": "cat"}[how]
    pve(f"{cat} {file} | vma extract - /root/open", secs=1200)
    sums = {l.split("/")[-1]: l.split() for l in pve("cd /root/open && for f in *.raw; do echo $(sha256sum < $f | cut -d' ' -f1) $(stat -c %s $f) /$f; done", secs=900).splitlines()}
    pve("rm -r /root/open")
    return fetch(file), {n: (v[0], int(v[1])) for n, v in sums.items()}


def by_its_backup(id, how, checked):
    """One file, without any account."""
    file, sums = backup(100, how)
    name = os.path.basename(file)
    say(f"{name}, of {os.path.getsize(file) >> 20} MiB, has", ", ".join(sums))
    began, folder = time.time(), f"{DATA}/import"
    with open(file, "rb") as x, open(f"{ROOT}/start", "wb") as y:
        y.write(x.read(2 << 20))
    with open(f"{ROOT}/start", "rb") as x:
        look = call("POST", "/imports/look", file=x)
    say("from its beginning:", json.dumps(look))
    if how == "0":
        # The description does not say the order of the two bytes of each length; `vma.rs` accepts both until this is seen.
        with open(f"{ROOT}/start", "rb") as x:
            head = x.read(65536)
        at = int.from_bytes(head[48:52], "big")
        say("the first lengths and names of its header:", head[at:at + 48].hex(" "))
    check("its beginning says how large its disks are", look["name"] == "shop" and look["disks"] == [sums[f"disk-drive-{d}.raw"][1] for d in ("scsi0", "scsi1")], (look, sums))
    with open(file, "rb") as x:
        call("PUT", f"/imports/{name}", file=x)
    seen = next(i for i in call("GET", "/imports") if i["name"] == name)
    say(f"opened while it arrived in {time.time() - began:.0f} s:", json.dumps(seen))
    b = seen["backup"]
    check("it says what is in it", (b["name"], b["cores"], b["memory_mib"], b["uefi"], len(b["disks"])) == ("shop", 2, 1024, False, 2), b)
    check("and whether its data has a sum", b["checked"] == checked, b)
    check("the file itself is not kept besides", not os.path.isfile(f"{folder}/{name}"), os.listdir(folder))
    do("POST", f"/imports/{name}", {"id": id, "name": f"by-{how}"})
    check("nothing of it stays behind", not os.path.exists(f"{folder}/{name}"), os.listdir(folder))
    m = machine(id)
    check("it is here as it was there, and off", (m["settings"]["cores"], m["settings"]["memory_mib"], len(m["disks"]), m["status"]) == (2, 1024, 2, "stopped"), m)
    for i, d in enumerate(("scsi0", "scsi1")):
        want, size = sums[f"disk-drive-{d}.raw"]
        disk, raw = f"{DATA}/vms/{id}/disk-{i}.qcow2", f"{ROOT}/raw"
        r = subprocess.run(["qemu-img", "check", "-f", "qcow2", disk], capture_output=True, text=True)
        check(f"QEMU finds nothing wrong in its disk {d}", r.returncode == 0, r.stdout + r.stderr)
        run("qemu-img", "convert", "-f", "qcow2", "-O", "raw", disk, raw)
        os.truncate(raw, size)
        got = hashlib.file_digest(open(raw, "rb"), "sha256").hexdigest()
        os.remove(raw)
        check(f"its disk {d} is byte by byte the one that vma extract gives", got == want, (got, want))
    os.remove(file)


def backup_while_it_runs():
    least = int(there("cat /run/saved"))
    by_its_backup(112, "zstd", True)
    check("the machine went on there", pve("qm status 100") == "status: running")
    inside(112, least, ran=True)
    do("DELETE", "/vms/112")


def backup_when_it_is_off():
    for id, how, checked in ((113, "gzip", True), (114, "0", False)):
        by_its_backup(id, how, checked)
        do("DELETE", f"/vms/{id}")
    file, _ = backup(100, "zstd")
    whole = open(file, "rb").read()
    for what, now in (("half of it", whole[:len(whole) // 2]), ("with a byte changed", whole[:len(whole) // 2] + bytes([whole[len(whole) // 2] ^ 1]) + whole[len(whole) // 2 + 1:])):
        with open(f"{ROOT}/bad.vma.zst", "wb") as x:
            x.write(now)
        with open(f"{ROOT}/bad.vma.zst", "rb") as x:
            try:
                r, v = ask("PUT", "/imports/bad.vma.zst", file=x)
                check(f"{what}: it is refused", r.status == 400, (r.status, v))
                say("it says:", v)
            except OSError as e:
                say(f"{what}: it stopped listening:", e)
        check(f"{what}: nothing stays", not [n for n in os.listdir(f"{DATA}/import") if n.startswith("bad")], os.listdir(f"{DATA}/import"))


def answers(id, secs):
    port = free_port()
    s = machine(id)["settings"]
    s["networks"] = [{**(s["networks"][0] if s.get("networks") else {"mode": "user"}), "mode": "user", "forwards": [{"host": port, "guest": 22}]}]
    change(id, s)
    do("POST", f"/vms/{id}/power/start")
    try:
        until("it answers", lambda: here(port, "echo yes") == "yes", secs, 3)
        return port
    except Broke:
        return None


def what_it_starts_from():
    """Its loader is only where the memory of its firmware says, and not where any firmware looks."""
    plain = pve("qm config 100 | grep -q '^kvm: 0' && echo '--kvm 0 --cpu qemu64' || true")
    pve("qm create 103 --name door --memory 1024 --cores 2 --ostype l26 --bios ovmf --machine q35 --efidisk0 local:1,efitype=4m,pre-enrolled-keys=1,format=qcow2 --scsihw virtio-scsi-single "
        f"--scsi0 local:0,import-from=/root/debian.qcow2,format=qcow2 --ide2 local:cloudinit --boot order=scsi0 --net0 virtio,bridge=vmbr0 --serial0 socket --ciuser root --sshkeys /root/key.pub --ipconfig0 ip={DOOR}/24,gw=10.88.0.1 {plain}")
    pve("qm start 103")
    inner = lambda line, **more: there(line, host=DOOR, **more)
    until("the one with UEFI answers there", lambda: inner("cloud-init status --wait >/dev/null; echo yes") == "yes", 900, 5)
    way = "ssh " + " ".join(QUIET) + f" -W %h:%p root@{PVE}"
    if inner("command -v efibootmgr", ok=True) == "":
        pve("cd /root && apt-get download efibootmgr libefiboot1t64 libefivar1t64 2>/dev/null || apt-get download efibootmgr libefiboot1 libefivar1; tar -cf efi.tar *.deb")
        packages = fetch("/root/efi.tar")
        run("scp", *QUIET, "-o", f"ProxyCommand={way}", packages, f"root@{DOOR}:/root/")
        inner("cd /root && tar -xf efi.tar && dpkg -i *.deb")
    run("ssh", *QUIET, "-o", f"ProxyCommand={way}", f"root@{DOOR}", "cat > /root/life.sh", text=LIFE)
    say("its firmware there:", inner("""set -e
printf '[Service]\nType=simple\nExecStart=/bin/sh /root/life.sh\n[Install]\nWantedBy=multi-user.target\n' > /etc/systemd/system/life.service
systemctl daemon-reload; systemctl enable -q life
part=$(findmnt -no SOURCE /boot/efi); n=$(cat /sys/class/block/$(basename $part)/partition); disk=/dev/$(lsblk -no PKNAME $part)
test -e /boot/efi/EFI/debian/shimx64.efi
efibootmgr -q -c -d $disk -p $n -L debian-only-here -l '\EFI\debian\shimx64.efi'
rm -r /boot/efi/EFI/BOOT; sync; efibootmgr; ls /boot/efi/EFI"""))
    pve("qm shutdown 103 --timeout 240 && qm start 103", secs=400)
    time.sleep(10)
    until("it starts there without the usual loader", lambda: "debian-only-here" in inner("efibootmgr"), 600, 5)
    pve("qm shutdown 103 --timeout 240", secs=300)
    disk = export_off(103, ["scsi0"], "door")
    file, _ = backup(103, "zstd")
    with open(file, "rb") as x:
        call("PUT", f"/imports/{os.path.basename(file)}", file=x)
    say("the backup:", json.dumps(next(i for i in call("GET", "/imports") if i["name"] == os.path.basename(file))))
    do("POST", f"/imports/{os.path.basename(file)}", {"id": 115, "name": "door"})
    s = machine(115)["settings"]
    check("with UEFI and Secure Boot, as there", s["firmware"] == "uefi" and s["secure_boot"], s)
    port = answers(115, 420)
    if check("it starts here, from what its firmware knew", port):
        say("its firmware here:", here(port, "efibootmgr -v 2>/dev/null || efibootmgr"))
        state = here(port, "od -An -tu1 -j4 /sys/firmware/efi/efivars/SecureBoot-8be4df61-93ca-11d2-aa0d-00e098032b8c", ok=True)
        check("and Secure Boot is on inside", state.strip() == "1", state)
    do("POST", "/vms/115/power/stop")
    # The same without that memory: if it starts too, what was seen before proves nothing.
    names = send(disk)
    do("POST", f"/imports/{names[0]}", {"id": 116, "name": "door-alone", "firmware": "uefi"})
    alone = answers(116, 180)
    do("POST", "/vms/116/power/stop")
    if alone:
        raise Broke("with its disk alone it starts too, so it did not need the memory of its firmware")
    say("with its disk alone it does not answer in 3 minutes: it needed that memory")


def untouched(before):
    after = pve("for i in 100 101; do qm config $i; qm listsnapshot $i; done; pct config 102", ok=True)
    check("nothing changed there", after == before, (before, after))
    lines = [l for l in pve("cat /var/log/pveproxy/access.log").splitlines() if GATE in l]
    odd = [l for l in lines if '"GET ' not in l and "/access/ticket" not in l]
    check("of all that was asked, only signing in was not a GET", lines and not odd, odd)
    say(f"{len(lines)} questions in its log")
    word = open(f"{ROOT}/log").read()
    return word


def trial():
    global cookie
    network()
    base = image()
    server = install(base)
    ox = None
    global prepared
    try:
        shop(base)
        others()
        before = pve("for i in 100 101; do qm config $i; qm listsnapshot $i; done; pct config 102", ok=True)
        word, token = accounts()
        secret = secrets.token_hex(12)
        run(BIN, "--data", DATA, "passwd", text=secret + "\n")
        log = open(f"{ROOT}/log", "w")
        ox = subprocess.Popen([BIN, "--data", DATA, "serve", "--listen", f"127.0.0.1:{PORT}"], stdout=log, stderr=log)
        until("Oxhive answers", lambda: ask("GET", "/login/directory")[0].status == 200, fault=Fail)
        r, _ = ask("POST", "/login", {"user": "admin", "password": secret})
        cookie = r.getheader("set-cookie").split(";")[0]
        prepared = True
        mark, o = doors(word, token)
        looks(o)
        for name, f in (("the hard one", lambda: hard(o)), ("while it runs", lambda: while_it_runs(o)), ("its backup, while it runs", backup_while_it_runs),
                        ("when it is off", lambda: when_it_is_off(token, mark)), ("its backup, when it is off", backup_when_it_is_off), ("what it starts from", what_it_starts_from)):
            part(name, f)
        said = untouched(before)
        kept = [w for w in (word, token) if w in said or subprocess.run(["grep", "-rqF", w, DATA, "--exclude-dir=vms", "--exclude-dir=import"]).returncode == 0]
        check("neither the password nor the secret is kept here", not kept, len(kept))
    finally:
        if ox:
            try:
                for v in call("GET", "/vms"):
                    if v["status"] != "stopped":
                        do("POST", f"/vms/{v['id']}/power/stop")
            except (Fail, OSError, http.client.HTTPException) as e:
                check("its machines are switched off at the end", False, e)
            ox.terminate()
            ox.wait(60)
            if failures or broken or sys.exc_info()[0]:
                say(open(f"{ROOT}/log").read()[-5000:])
        server.kill()
        server.wait(30)


prepared = False
try:
    part("the trial", trial)
finally:
    shutil.rmtree(ROOT, ignore_errors=True)
if not prepared and not failures:
    say("It did not get to begin: this says nothing of Oxhive")
say(f"FAIL: {len(failures)}, BROKE: {len(broken)}")
for kind, all in (("FAIL", failures), ("BROKE", broken)):
    for what in all:
        say(kind, what)
sys.exit(1 if failures else 2 if broken else 0)
