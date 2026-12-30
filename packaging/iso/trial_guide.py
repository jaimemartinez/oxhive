#!/usr/bin/env python3
"""Does what chapter 01 of the guide says, with the image, and takes its pictures. Then it runs in the installed node the commands that
the guide gives for a node, and shows what each one answers.

    sudo packaging/iso/trial_guide.py --image oxhive.iso --hash-with target/release/oxhive-vm --work DIR CASE...

    english, spanish   installs with graphics, in that language, from a USB stick, and keeps DIR/guide-LANGUAGE-NAME.ppm.
                       The first one goes on with the commands.
    alone              without a screen: a USB stick called OXHIVE, with hashes made by `argon2` and `openssl`.

It needs the same as trial.py, and ntfs-3g, argon2 and openssh-client. Only for a computer that is thrown away after."""
import argparse, os, re, subprocess, sys, time

sys.dont_write_bytecode = True
import trial as t
from trial import GIB, PASSWORD, Machine, check, sh, wait
from trial_orders import only

NET = ",net=192.0.2.0/24,host=192.0.2.1,dns=192.0.2.53,dhcpstart=192.0.2.10"


def used(name):
    """A drive that was in a computer with Windows."""
    p = t.disk(name, 1000 * 10**9)
    sh("sfdisk", "-q", p, input="label: gpt\nsize=100M, type=U\nsize=16M, type=E3C9E316-0B5C-4DB8-817D-F92DF00215AE\nsize=600G, type=EBD0A0A2-B9E5-4433-87C0-68B6B72699C7\ntype=EBD0A0A2-B9E5-4433-87C0-68B6B72699C7\n")
    loop = sh("losetup", "--find", "--show", "-P", p)
    try:
        sh("udevadm", "settle")
        sh("mkfs.vfat", "-F32", "-n", "SYSTEM", f"{loop}p1")
        for n, label in ((3, "Windows"), (4, "Photos")):
            sh("mkfs.ntfs", "-q", "-Q", "-L", label, f"{loop}p{n}")
    finally:
        sh("losetup", "-d", loop)
    return p


class Seat:
    """Whoever is in front of the computer, with its keyboard."""

    def __init__(self, m, name):
        self.m, self.name, self.last = m, name, None

    def screen(self):
        self.m.qmp("screendump", filename=f"{t.WORK}/screen.ppm")
        with open(f"{t.WORK}/screen.ppm", "rb") as f:
            return f.read()

    def keep(self, what, b=None):
        with open(f"{t.WORK}/guide-{self.name}-{what}.ppm", "wb") as f:
            f.write(b or self.screen())

    def keys(self, *all_):
        for c in all_:
            # Where each sign is on the keyboard that was chosen: the English one, or the Spanish one.
            where = {"-": ["slash"], "/": ["shift", "7"], ".": ["dot"]} if self.name.endswith("spanish") else {"-": ["minus"], "/": ["slash"], ".": ["dot"]}
            self.m.qmp("send-key", keys=[{"type": "qcode", "data": k} for k in where.get(c, [c])])
            time.sleep(0.12)

    def settled(self, what, seconds=60):
        """Waits for another screen that does not change, and keeps it. The cursor blinks: few bytes."""
        apart = lambda a, b: a is None or len(a) != len(b) or sum(x != y for x, y in zip(a[::97], b[::97])) > 40
        end = time.time() + seconds
        while time.time() < end:
            a = self.screen()
            time.sleep(1.5)
            b = self.screen()
            if apart(self.last, b) and not apart(a, b):
                self.last = b
                break
        else:
            check(False, self.name, what, "the screen did not change")
        self.keep(what, b)

    def asked(self, page):
        if not check(self.m.until([f"asks: {page}\n"], 60), self.name, "it asks", page):
            t.tail(self.m)
            raise t.Broke(f"{page} is not asked")


def by_hand(language):
    empty, old = t.disk(language, 480 * 10**9), used(language + "-old")
    disks = [(empty, "SN20480A7F2,model=Example SSD 480"), (old, "WX11A83B4C9D,model=Example HDD 1000")]
    ssh = t.free_port()
    net = NET + f",hostfwd=tcp:127.0.0.1:{ssh}-:22"
    m = Machine(language, disks, "secure", image=t.IMAGE, stick=True, net=net)
    s = Seat(m, language)
    try:
        if not check(m.until(["Install Oxhive"], 90), language, "the menu is there"):
            return t.tail(m)
        time.sleep(1)
        s.keep("menu")
        s.keys("ret")
        if not check(m.until(["on the screen, with graphics"], 200), language, "the questions are with graphics"):
            return t.tail(m)
        s.asked("Language")
        time.sleep(2)
        if language == "spanish":
            s.keys("down")
            time.sleep(1.5)
        s.keys("tab", "tab", *"madrid")
        time.sleep(1.5)
        s.keys("ret")
        s.settled("language")
        s.keys("tab", "tab", "ret")
        s.asked("Drive")
        s.settled("drives")
        # The old one goes first, by its name.
        s.keys("down", "ret")
        s.asked("NotEmpty")
        s.settled("not-empty")
        s.keys("esc")
        time.sleep(1.5)
        s.keys("down")
        s.settled("chosen")
        s.keys("ret")
        s.asked("Second")
        s.settled("second")
        s.keys("down", "ret")
        s.asked("Network")
        s.settled("network")
        s.keys("tab", "down", "tab", *"192.0.2.10/24", "tab", *"192.0.2.1", "tab", *"192.0.2.53")
        s.settled("fixed")
        s.keys("ret")
        s.asked("Access")
        time.sleep(1.5)
        s.keys(*["backspace"] * 14, *"node1", "tab", *PASSWORD, "tab", *PASSWORD)
        s.settled("access")
        s.keys("ret")
        s.asked("Review")
        s.settled("review")
        if not check("Erasing" not in m.text(), language, "nothing was written before accepting it"):
            return
        began = time.time()
        s.keys("right", "ret")
        check(m.until(["Checking what was written", "Comprobando lo que se ha escrito", "OXHIVE-INSTALL"], 900), language, "it copies and checks")
        time.sleep(0.4)
        s.keep("progress")
        r = m.until(["OXHIVE-INSTALL done", "OXHIVE-INSTALL stopped"], 1200)
        if not check(r == "OXHIVE-INSTALL done", language, "it installs", r, f"{time.time() - began:.0f} s"):
            return t.tail(m)
        s.last = None
        s.settled("done")
        s.keys("ret")
        check(m.ended(90), language, "it restarts when it is told")
    finally:
        m.cut()
    if language == "spanish":
        m = Machine("node-spanish", disks, "secure", net=NET)
        try:
            check(m.login(300), language, "the password that was typed opens the page")
            check(m.root(), language, "and the console")
            r = m.run("dumpkeys -C /dev/tty1 | grep -E '^keycode +53 '")
            # Where the English one has the slash, this one has the minus.
            check(re.search(r"(?m)^keycode +53 = (minus|U\+002d)", r[1]), language, "the console of the node has the Spanish keyboard", r[1])
        finally:
            m.cut()
    if language == "english":
        node(disks, net, ssh)
        moved(disks)


def mirror(language):
    """Two drives that are alike, until the last question. Nothing is accepted, so nothing is erased."""
    name = "mirror" if language == "english" else f"mirror-{language}"
    new = [t.disk(f"mirror-{n}", 480 * 10**9) for n in range(2)]
    disks = [(new[0], "SN20480A7F2,model=Example SSD 480"), (new[1], "SN20480B1C9,model=Example SSD 480"), (used("mirror-old"), "WX11A83B4C9D,model=Example HDD 1000")]
    m = Machine(name, disks, "secure", image=t.IMAGE, stick=True, net=NET)
    s = Seat(m, name)
    try:
        if not check(m.until(["Install Oxhive"], 90), name, "the menu is there"):
            return t.tail(m)
        time.sleep(1)
        s.keys("ret")
        s.asked("Language")
        time.sleep(2)
        if language == "spanish":
            s.keys("down")
            time.sleep(1.5)
        s.keys("tab", "tab", *"madrid")
        time.sleep(1.5)
        s.keys("ret")
        time.sleep(1.5)
        s.keys("tab", "tab", "ret")
        s.asked("Drive")
        # The old one goes first, by its name.
        s.keys("down", "down", "ret")
        s.asked("Second")
        s.settled("second")
        for _ in range(2):
            s.keys("down", "down")
            s.settled("chosen")
            s.keys("ret")
            r = m.until(["asks: Network\n", "asks: SecondNotEmpty\n"], 60)
            if r != "asks: SecondNotEmpty\n":
                break
            s.keys("esc")
            time.sleep(1.5)
            s.keys("up")
        if not check(r == "asks: Network\n", name, "the one that is like the first is chosen", r):
            return
        time.sleep(2)
        s.keys("ret")
        s.asked("Access")
        time.sleep(1.5)
        s.keys(*["backspace"] * 14, *"node1", "tab", *PASSWORD, "tab", *PASSWORD, "ret")
        s.asked("Review")
        s.settled("review")
        check("Erasing" not in m.text(), name, "nothing was written")
    finally:
        m.cut()


# What the guide says that a node has and does not have.
HAS = "nano less ip ss ping nft runc xz dmsetup ssh scp ssh-keygen openssl python3 tar qemu-img smartctl lsblk blkid findmnt journalctl systemctl timedatectl hostnamectl resolvectl networkctl runuser install lvextend mkfs.ext4 sysctl whiptail oxhive e2fsck fstrim".split()
LACKS = "sudo sudoedit curl wget ufw netplan tcpdump jq iscsiadm mount.nfs zpool virtiofsd git gcc crontab man lsusb needrestart mkpasswd argon2".split()
# What is looked at only to write it down.
LOOK = """cat /etc/os-release | head -3
id; echo $HOME; getent passwd | awk -F: '$3 >= 1000 || $3 == 0'
ls -l /dev/kvm
oxhive status
ip -brief address
ss -ltnup
lsblk
df -h / /var/lib/oxhive
cat /etc/systemd/network/10-oxhive.network
cat /etc/systemd/system/oxhive.service.d/https.conf
ls -la /etc/oxhive /var/lib/oxhive /var/lib/oxhive/logs
cat /var/lib/oxhive/logs/vm.log | tail -n 12
journalctl --no-pager -u oxhive -n 5
systemctl is-enabled ssh oxhive oxhive-net oxhive-box oxhive-node oxhive-devices.socket oxhive-folders oxhive-volumes oxhive-update oxhive-keeper oxhive-shares oxhive-screen unattended-upgrades apt-daily-upgrade.timer
timedatectl
hostnamectl --static
apt-config dump | grep Periodic
cat /etc/apt/sources.list
nft list ruleset
dpkg-query -W oxhive
/usr/lib/oxhive/oxhive-keeper look
/usr/lib/oxhive/oxhive-node drives
sshd -T | grep -E '^(passwordauthentication|permitrootlogin)'
cat /etc/motd
swapon --show; free -m"""


def node(disks, net, ssh):
    name = "node"
    m = Machine(name, disks, "secure", net=net)
    s = Seat(m, "english")

    def says(c, seconds=60):
        code, text = m.run(c, seconds)
        print("\n".join([f"     $ {c}", *("     | " + l for l in text.splitlines()), f"     -> {code}"]).replace(PASSWORD, "(password)"), flush=True)
        return code, text

    def goes(c, seconds=300, what=""):
        r = says(c, seconds)
        return check(r[0] == 0 and what in r[1], name, c.replace(PASSWORD, "(password)")[:110])

    try:
        began = time.time()
        if not check(m.login(300), name, "the page lets admin in with the password of the installer", f"{time.time() - began:.0f} s"):
            return t.tail(m)
        shown = m.fingerprint()
        check(wait(lambda: shown in re.sub(r"\n\s*", "", m.text()), 60), name, "the console shows its fingerprint")
        time.sleep(3)
        s.keep("console")
        if not check(m.root(), name, "root comes in by the console with the same password"):
            return t.tail(m)
        only(name, m)
        # With a server of names that somebody wrote.
        goes("getent hosts deb.debian.org && resolvectl query deb.debian.org")
        for c in LOOK.splitlines():
            says(c)
        for all_, there in ((HAS, True), (LACKS, False)):
            wrong = [c for c in all_ if (m.run(f"command -v {c}")[0] == 0) is not there]
            check(not wrong, name, "it has these programs" if there else "it does not have these", wrong)

        goes("for k in us gb es latam de fr it pt br; do ckbcomp -model pc105 -layout $k >/tmp/k && [ -s /tmp/k ] && loadkeys --parse /tmp/k || exit_=$k; done; [ -z \"$exit_\" ]")

        # SSH, as the chapter says: off, on for a key, and closed to passwords.
        key, way = f"{t.WORK}/key", ["-p", str(ssh), "-o", "StrictHostKeyChecking=no", "-o", "UserKnownHostsFile=/dev/null", "-o", "ConnectTimeout=20"]
        for f in (key, key + ".pub"):
            if os.path.exists(f):
                os.remove(f)
        sh("ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-f", key)
        with open(f"{t.WORK}/ask", "w") as f:
            f.write(f"#!/bin/sh\necho '{PASSWORD}'\n")
        os.chmod(f"{t.WORK}/ask", 0o700)
        env = os.environ | {"SSH_ASKPASS": f"{t.WORK}/ask", "SSH_ASKPASS_REQUIRE": "force"}
        said = lambda *a: subprocess.run(a, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, env=env, stdin=subprocess.DEVNULL, timeout=90)
        by_key, by_password = (["ssh", *way, "-o", f"PreferredAuthentications={x}", "-i", key, "root@127.0.0.1", "hostname"] for x in ("publickey", "password"))
        goes("systemctl enable --now ssh")
        time.sleep(2)
        r = said(*by_password)
        check(r.returncode, name, "as it comes, SSH does not take the password of root", r.stdout[-200:])
        goes("echo 'PermitRootLogin yes' > /etc/ssh/sshd_config.d/first-key.conf && systemctl reload ssh")
        time.sleep(1)
        r = said("ssh-copy-id", *way, "-i", key + ".pub", "root@127.0.0.1")
        check(r.returncode == 0, name, "a key is copied with the password", r.stdout[-600:])
        goes("rm /etc/ssh/sshd_config.d/first-key.conf && systemctl reload ssh")
        time.sleep(1)
        # As from Windows, that has no ssh-copy-id.
        goes("rm /root/.ssh/authorized_keys")
        with open(key + ".pub") as f:
            r = subprocess.run(["ssh", *way, "root@127.0.0.1", "mkdir -p .ssh && cat >> .ssh/authorized_keys"], stdin=f, env=env, capture_output=True, text=True, timeout=90)
        check(r.returncode, name, "nor in this way when it is closed", r.stderr[-200:])
        goes("echo 'PermitRootLogin yes' > /etc/ssh/sshd_config.d/first-key.conf && systemctl reload ssh")
        time.sleep(1)
        with open(key + ".pub") as f:
            r = subprocess.run(["ssh", *way, "root@127.0.0.1", "mkdir -p .ssh && cat >> .ssh/authorized_keys"], stdin=f, env=env, capture_output=True, text=True, timeout=90)
        check(r.returncode == 0, name, "and in this way when it is open", r.stderr[-300:])
        goes("rm /etc/ssh/sshd_config.d/first-key.conf && systemctl reload ssh")
        time.sleep(1)
        r = said(*by_password)
        check(r.returncode, name, "then the password is refused again", r.stdout[-200:])
        r = said(*by_key)
        check(r.returncode == 0 and "node1" in r.stdout, name, "and the key comes in", r.stdout[-200:])
        goes("printf 'PasswordAuthentication no\\nPermitRootLogin prohibit-password\\n' > /etc/ssh/sshd_config.d/10-keys.conf")
        goes("sshd -t && systemctl reload ssh")
        goes("sshd -T | grep -E '^(passwordauthentication|permitrootlogin)'", what="passwordauthentication no")
        r = said(*by_key)
        check(r.returncode == 0, name, "with only keys, the key still comes in", r.stdout[-200:])

        # The settings of the module, beside HTTPS that the image turns on.
        goes("sed -i '0,/^args = .\"serve\".$/s//args = [\"serve\", \"--confinement\", \"required\"]/' /etc/oxhive/oxhive.toml && grep -n confinement /etc/oxhive/oxhive.toml", what="required")
        goes("systemctl restart oxhive")
        check(m.login(60), name, "with other settings, the page is still at 8443")
        says("oxhive status")
        # A name for the certificate: the file that turns HTTPS on is enough for its options.
        goes("sed -i 's/\"required\"/\"required\", \"--https-name\", \"node.example.com\"/' /etc/oxhive/oxhive.toml && systemctl restart oxhive")
        check(m.login(60), name, "and with a name for its certificate")
        # Another port, and back.
        goes("sed -i s/8443/9443/ /etc/systemd/system/oxhive.service.d/https.conf && systemctl daemon-reload && systemctl restart oxhive && sleep 5 && ss -ltn", what=":9443")
        goes("sed -i s/9443/8443/ /etc/systemd/system/oxhive.service.d/https.conf && systemctl daemon-reload && systemctl restart oxhive")
        check(m.login(60), name, "the port is changed in its file, and back")
        goes("""python3 -c "import urllib.request as u; print(u.urlopen('http://127.0.0.1:8080/healthz').read().decode())\"""", what="ok")
        # The settings of the node, kept and put back.
        # In the shell that people have, which opens the list between braces.
        goes("systemctl stop oxhive; bash -c '(umask 077; tar czf /root/node-settings.tgz -C / --exclude=var/lib/oxhive/{vms,backups,iso,import,logs,cluster,protected,lost+found} etc/oxhive var/lib/oxhive)'; e=$?; systemctl start oxhive; (exit $e)")
        goes("tar tzf /root/node-settings.tgz | head -40; stat -c %a /root/node-settings.tgz", what="600")
        goes("systemctl stop oxhive; tar xzpf /root/node-settings.tgz -C / && chown -R oxhive:oxhive /var/lib/oxhive; e=$?; systemctl start oxhive; (exit $e)")
        check(m.login(60), name, "the settings of the node go back to their place")
        # The lost password.
        goes(f"systemctl stop oxhive; echo '{PASSWORD}' | runuser -u oxhive -- /usr/lib/oxhive/oxhive-vm --data /var/lib/oxhive passwd --user admin --drop-second-factor; e=$?; systemctl start oxhive; (exit $e)")
        check(m.login(60), name, "the password that root wrote opens the page")
        # Another place for the backups, and the services that come off.
        goes("install -d -o oxhive -g oxhive -m 700 /mnt/backups && runuser -u oxhive -- touch /mnt/backups/x")
        goes("systemctl enable --now oxhive-net && sleep 3 && systemctl is-active oxhive-net", what="active")
        says("nft list tables")
        # What the node does by itself every day would have the lock.
        says("systemctl stop apt-daily.timer apt-daily-upgrade.timer apt-daily.service apt-daily-upgrade.service", 300)
        for c in ("apt update", "apt install -y curl", "systemctl enable --now oxhive-box", "/usr/lib/oxhive/oxhive-box check", "apt install -y virtiofsd", "/usr/lib/oxhive/oxhive-folders check || true", "apt install -y open-iscsi", "apt install -y tcpdump", "apt install -y nfs-common cifs-utils", "modprobe nvme_tcp"):
            goes(c)
        goes("curl -sS http://127.0.0.1:8080/healthz")
        says("curl -vk --max-time 5 https://127.0.0.1:8445")
        for c in ("apt install -y ufw", "ufw default allow routed", "ufw allow from 192.0.2.0/24 to any port 22,8443 proto tcp", "ufw --force enable", "ufw status verbose"):
            goes(c)
        check(m.login(30), name, "with ufw, the page answers to its network")
        says("systemctl status --no-pager --failed")
        says("cat /var/run/reboot-required; ls /var/log/unattended-upgrades")
        only(name, m, [("tcp", 22)], "with all that the guide installs")
        says("/usr/lib/oxhive/oxhive-keeper look")
        goes("apt -y upgrade", 900)
        check(m.login(60), name, "and after an upgrade")
        m.type("systemctl poweroff\r")
        check(m.ended(180), name, "it turns off in order")
    finally:
        m.cut()


def moved(disks):
    """The drive of the node in another computer: its card is another one."""
    name = "moved"
    os.remove(disks[0][0] + ".vars")
    m = Machine(name, disks, "secure", net=NET, mac="52:54:00:0a:0b:0c")
    try:
        if not check(m.root(300), name, "it starts in another computer"):
            return t.tail(m)
        for c in ("ip link", "ip -brief address", "cat /etc/systemd/network/10-oxhive.network"):
            print(m.run(c)[1], flush=True)
        check(m.run("sed -i s/^PermanentMACAddress=.*/PermanentMACAddress=52:54:00:0a:0b:0c/ /etc/systemd/network/10-oxhive.network && systemctl restart systemd-networkd")[0] == 0, name, "its card is written")
        check(m.login(60), name, "and the page answers, without restarting")
        m.type("systemctl poweroff\r")
        m.ended(180)
    finally:
        m.cut()


def alone():
    """Nobody in front: the answers on a USB stick made as people make them, with a partition and FAT."""
    d, stick = t.disk("alone", 40 * 10**9), t.disk("alone-stick", 2 * GIB)
    sh("sfdisk", "-q", stick, input="label: dos\ntype=c\n")
    first = subprocess.run(["sh", "-c", 'argon2 "$(openssl rand -hex 8)" -id -t 2 -m 16 -p 1 -e'], input=PASSWORD, stdout=subprocess.PIPE, text=True, check=True).stdout.strip()
    root = sh("openssl", "passwd", "-6", "-stdin", input=PASSWORD + "\n")
    print("     the hash:", re.sub(r"\$[^$]+\$[^$]+$", "$…$…", first), flush=True)
    text = f"""language = "en"
keyboard = "us"
timezone = "Europe/Madrid"
name = "node2"
password_hash = '{first}'
root_password_hash = '{root}'
drives = ["SN20480A7F2"]

[network]
address = "192.0.2.10/24"
gateway = "192.0.2.1"
dns = ["192.0.2.53"]
"""
    loop, at = sh("losetup", "--find", "--show", "-P", stick), f"{t.WORK}/stick"
    try:
        sh("udevadm", "settle")
        sh("mkfs.vfat", "-n", "OXHIVE", f"{loop}p1")
        os.makedirs(at, exist_ok=True)
        sh("mount", f"{loop}p1", at)
        with open(f"{at}/oxhive.toml", "w") as f:
            f.write(text)
        sh("umount", at)
    finally:
        sh("losetup", "-d", loop)
    disks = [(d, "SN20480A7F2"), (stick, "KEY", "usb")]
    m = Machine("alone", disks, "uefi", image=t.IMAGE, net=NET)
    try:
        r = m.until(["OXHIVE-INSTALL done", "OXHIVE-INSTALL stopped"], 900)
        if not check(r == "OXHIVE-INSTALL done", "alone", "it installs by itself", r):
            return t.tail(m)
        check(m.ended(90), "alone", "and restarts")
    finally:
        m.cut()
    old = f"{t.WORK}/english.img" if os.path.exists(f"{t.WORK}/english.img") else None
    m = Machine("alone-node", [disks[0], *([(old, "OLD")] if old else [])], "uefi", net=NET)
    try:
        check(m.login(300), "alone", "the password of that hash opens the page") or t.tail(m)
        check(m.root(), "alone", "and that of the other one, the console")
        if old:
            # The data of the other node, in this one. The names of the groups are never the same.
            before = m.fingerprint()
            check(not m.run("lsblk -rno NAME /dev/disk/by-id/ata-*OLD* | grep data")[1].strip(), "alone", "nothing of the other drive starts by itself")
            r = m.run("mdadm --examine --brief /dev/disk/by-id/ata-*OLD*-part3 | sed s,md/oxhive,md/old, >>/etc/mdadm/mdadm.conf && mdadm --assemble --scan; sleep 3", 60)
            check(r[0] == 0, "alone", "its mirror starts when it is asked", r[1][-300:])
            for c in ("lsblk -f", "vgs; blkid"):
                print(m.run(c)[1], flush=True)
            uuid = m.run("lsblk -rno NAME,UUID /dev/disk/by-id/ata-*OLD* | awk '/data/ {print $2}'")[1].strip().splitlines()[-1:]
            check(uuid, "alone", "the volume of the data of the old drive is there", uuid)
            for c in ("systemctl stop oxhive", "umount /var/lib/oxhive", "sed -i '/ .var.lib.oxhive /d' /etc/fstab", f"echo 'UUID={''.join(uuid)} /var/lib/oxhive ext4 defaults,nofail 0 2' >> /etc/fstab",
                      "systemctl daemon-reload", "mount /var/lib/oxhive", "chown -R oxhive:oxhive /var/lib/oxhive", "systemctl start oxhive"):
                r = m.run(c, 120)
                check(r[0] == 0, "alone", c[:80], r[1][-300:])
            check(m.login(60) and m.fingerprint() != before, "alone", "and it is the old node: its users, and its certificate")
    finally:
        m.cut()


CASES = {"english": lambda: by_hand("english"), "spanish": lambda: by_hand("spanish"), "alone": alone, "mirror": lambda: mirror("english"), "mirror-spanish": lambda: mirror("spanish")}

if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    for x in ("--image", "--hash-with", "--work"):
        p.add_argument(x, required=True)
    p.add_argument("cases", nargs="+", choices=CASES)
    a = p.parse_args()
    t.prepare(a.image, a.hash_with, a.work)
    t.everything(a.cases, CASES)
