#!/usr/bin/env python3
"""Trials of the entry of the image that repairs a node. Each one installs a node, breaks it, sees that it does not start, and
repairs it by the serial port as a person would.

    sudo packaging/iso/trial_repair.py --image oxhive.iso --hash-with target/release/oxhive-vm --work DIR CASE...

    look      a node on two drives whose plug was pulled while it wrote, and another one beside: after looking at all of it, also from
              the consoles and on the screen, the three drives are the same byte for byte, and the node starts with what it had. Then
              the plug is pulled again, and it is repaired with both drives there
    loader    with BIOS, the loaders erased, and the password and the phone lost
    gone      with UEFI and Secure Boot, one drive of two gone, and the other one without its loaders nor its entry in the firmware
    files     both file systems damaged. What it has is copied to other drives before

It needs the same as trial.py. Only for a computer that is thrown away after."""
import argparse, base64, contextlib, hashlib, hmac, json, os, re, secrets, struct, subprocess, sys, time

sys.dont_write_bytecode = True
import trial as t
import trial_mirror as tm
from trial import GIB, Broke, check, sh, wait
from trial_mirror import node, writes, has

DOWN = "\x1b[B"
YES = "\t\r"


def plain(text):
    """The words of a screen, without what draws it."""
    return re.sub(r"[\s\u2500-\u257f]+", " ", re.sub(r"\x1b(\[[0-?]*[ -/]*[@-~]|[()].|[=>78])", " ", text))


class Repairer(t.Machine):
    """A computer that started with the entry of the menu that repairs, answered by the serial port."""

    def __init__(self, name, disks, firmware="bios", **more):
        super().__init__(name, disks, firmware, image=t.IMAGE, **more)
        # What is before it was already answered.
        self.at = 0

    def sees(self, pattern, seconds=120):
        """The next time that it is there, or a Broke with what there is."""
        r = wait(lambda: re.compile(pattern, re.M).search(self.text(), self.at) or not self.alive(), seconds, 0.3)
        if not r or r is True:
            t.tail(self)
            raise Broke(f"{self.name}: it was waiting for {pattern!r}")
        self.at = r.end()
        return r

    def answers(self, pattern, keys, seconds=120):
        self.sees(pattern, seconds)
        time.sleep(1.5)
        self.writes(keys)

    def begins(self):
        self.answers("Repair a node that does not start", "\x0e" * 5 + "\r")
        self.sees("are here, in text", 240)
        self.answers("Language", "\r")
        self.answers("Keyboard", "\r")

    def how(self, what, seconds=300):
        """How it says that something ended."""
        return self.sees(rf"^repair: {what}: (.*)$", seconds)[1]

    def reads(self):
        """What a text of one or more pages says, until its end."""
        began = self.at
        while True:
            r = wait(lambda: re.compile(r"\((\d+)/(\d+)\)").search(self.text(), self.at), 6, 0.3)
            if r:
                self.at = r.end()
            time.sleep(1)
            end = len(self.text())
            self.writes("\r")
            if not r or r[1] == r[2]:
                self.at = end
                return plain(self.text()[began:end])

    def picks(self, n):
        self.answers("without asking you before", DOWN * (n - 1) + "\r")

    def looked(self):
        return self.how("look"), self.reads()

    def types(self, command):
        """What a command says in the console that is open."""
        self.turn = getattr(self, "turn", 0) + 1
        self.writes(f"echo be''gin{self.turn}; {command}; echo en''d{self.turn}=$?\r")
        self.sees(rf"begin{self.turn}\n", 60)
        began = self.at
        code = self.sees(rf"end{self.turn}=(\d+)", 120)
        return int(code[1]), self.text()[began:code.start()].strip()

    def ends(self):
        self.picks(8)
        self.answers("Take out the image", DOWN + "\r")
        check(self.ended(120), self.name, "it turns off when it is told")


@contextlib.contextmanager
def repairs(name, disks, firmware="bios", **more):
    m = Repairer(name, disks, firmware, **more)
    try:
        yield m
    finally:
        if t.PASSWORD in m.text() or t.HASH in m.text():
            check(False, name, "a password is on the console")
        m.cut()


@contextlib.contextmanager
def parts(path):
    """A drive with its partitions, to break it."""
    loop = sh("losetup", "--find", "--show", "-P", path)
    try:
        sh("udevadm", "settle")
        yield loop
    finally:
        os.sync()
        sh("losetup", "-d", loop)


@contextlib.contextmanager
def volumes(path):
    """The volumes of a node with one drive, to break them: only while nobody else has it."""
    with parts(path) as loop:
        group = None
        sh("mdadm", "--assemble", "--run", "--config=/dev/null", t.MD, f"{loop}p3", stderr=subprocess.STDOUT)
        try:
            group = sh("pvs", "--noheadings", "-o", "vg_name", t.MD)
            sh("vgchange", "-ay", group)
            sh("udevadm", "settle")
            yield f"/dev/{group}"
        finally:
            os.sync()
            if group:
                sh("vgchange", "-an", group)
            sh("mdadm", "--quiet", "--stop", t.MD)


def zeros(path, at, size):
    with open(path, "r+b") as f:
        f.seek(at)
        f.write(bytes(size))


def no_loaders(path):
    """As a drive that lost what it starts with: the program of its first sector, with its table left, the loader for BIOS, and the partition of UEFI."""
    with parts(path) as loop:
        zeros(loop, 0, 440)
        zeros(f"{loop}p1", 0, 1 << 20)
        zeros(f"{loop}p2", 0, 64 << 20)


def does_not_start(name, disks, firmware="bios", seconds=100, **more):
    m = t.Machine(name, disks, firmware, **more)
    try:
        r = m.login(seconds)
        if not check(not r, name, "broken like this, the node does not start"):
            raise Broke(f"{name}: what was broken is not enough")
    finally:
        m.cut()


def code_now(secret):
    """The number of a phone with that secret."""
    key = base64.b32decode(secret + "=" * (-len(secret) % 8))
    h = hmac.new(key, struct.pack(">Q", int(time.time()) // 30), hashlib.sha1).digest()
    at = h[-1] & 15
    return f"{(int.from_bytes(h[at:at + 4], 'big') & 0x7FFFFFFF) % 1_000_000:06}"


# ---- The cases ----


def look():
    made = tm.pair("look", "bios")
    other = t.disk("look-other")
    if not made or not t.installs("look-other", [(other, "OTHER1")], drive="OTHER1", more=t.as_root()):
        return
    disks, _ = made
    with node("look-writes", disks, "bios", None) as m:
        if not m.comes("it starts"):
            return
        m.until_safe()
        kept = writes(m, "before", 50)
        tm.stream(m)
        time.sleep(8)
        m.cut()
    all_ = [*disks, (other, "OTHER1")]
    before = [t.digest(d[0]) for d in all_]
    with repairs("look-iso", all_) as m:
        m.begins()
        check(m.how("nodes") == "2", m.name, "it finds both nodes")
        r = m.sees(r"more than one Oxhive[\s\S]*?End")
        rows = plain(r[0])
        first = rows.index("DISK1") < rows.index("OTHER1")
        time.sleep(1.5)
        m.writes(("" if first else DOWN) + "\r")
        how, said = m.looked()
        print("    | " + said, flush=True)
        check(how == "with 2, old 0, apart 0, misses False, wrong 0", m.name, "it sees both drives, and that the node can start from them", how)
        check("trial1" in said and "DISK1" in said and "DISK2" in said and "SMART" in said and "OTHER1" in said, m.name, "it says the name of the node and which drives there are")
        check("not closed" in said, m.name, "it says that it was not closed")
        m.picks(2)
        how = m.how("check", 600)
        print(f"     {m.name}: the check says: {how}", flush=True)
        m.reads()
        if how != "no errors":
            # It is only looked at: the answer that is chosen is to go back.
            m.answers("There are errors in", "\r")
        m.picks(6)
        m.answers("How is the node opened", "\r")
        check(m.how("inside") == "read", m.name, "a console with the node, only to read it")
        code, said = m.types("touch /x /var/lib/oxhive/x; cat /etc/hostname; ls /var/lib/oxhive")
        check("trial1" in said and "stream" in said and "Read-only" in said, m.name, "the node is there, and it lets nothing be written", said[-600:])
        check(m.types("dd if=/dev/zero of=/dev/md0 bs=4096 count=1 oflag=direct")[0] != 0, m.name, "nor below its file systems")
        m.writes("exit\r")
        check(m.how("inside") == "closed", m.name, "it is closed")
        m.picks(7)
        check(m.how("console") == "open", m.name, "a console that opens nothing")
        code, said = m.types("grep -c ^md /proc/mdstat; ls /dev/mapper; ip -o addr show scope global; ss -Hltun; command -v ddrescue smartctl")
        check(re.match(r"0\s+control\s", said) and "ddrescue" in said, m.name, "nothing is open in it", said)
        listens = [l for l in said.splitlines() if re.match(r"(tcp|udp)\s", l) and not re.search(r"\s(127\.0\.0\.\d+|\[::1\])[:%]", l) or " inet" in l]
        check(not listens, m.name, "it has no address, and nothing listens on the network", listens)
        m.writes("exit\r")
        m.how("console")
        m.ends()
    check([t.digest(d[0]) for d in all_] == before, "look", "after looking, the three drives are the same byte for byte")
    # On the screen, in Spanish, and the plug pulled with the text there.
    m = t.Machine("look-screen", all_, image=t.IMAGE)
    try:
        check(m.until(["Repair a node that does not start"], 60), m.name, "the menu is there")
        time.sleep(1.5)

        def keys(*all_):
            for k in all_:
                m.qmp("send-key", keys=[{"type": "qcode", "data": k}])
                time.sleep(0.3)
        keys(*["down"] * 4, "ret")
        for question, k in (("Language", ["down", "ret"]), ("Teclado", ["ret"]), ("Hay m", ["ret"])):
            if not check(m.until([f"asks: {question}"], 240), m.name, "it asks on the screen", question):
                return t.tail(m)
            time.sleep(3)
            keys(*k)
        check(m.until(["repair: look: with"], 200), m.name, "it looks")
        time.sleep(3)
        m.qmp("screendump", filename=f"{t.WORK}/asked-repair.ppm")
    finally:
        m.cut()
    check([t.digest(d[0]) for d in all_] == before, "look", "nor does pulling the plug while it looks change them")
    with node("look-after", disks, "bios", None) as m:
        if m.comes("the node starts"):
            check(has(m, "before", kept), m.name, "with what it had")
            tm.stream_is(m, "and what was being written when the plug was pulled")
            m.until_safe()
            tm.stream(m)
            time.sleep(8)
            m.cut()
    # Now writing in it, with both halves there, that may differ in what was on its way.
    other_was = before[2]
    with repairs("look-writes-iso", all_) as m:
        m.begins()
        m.answers("more than one Oxhive[\\s\\S]*?End", ("" if first else DOWN) + "\r")
        m.looked()
        m.picks(2)
        how = m.how("check", 600)
        print(f"     {m.name}: the check says: {how}", flush=True)
        m.reads()
        if how != "no errors":
            m.answers("There are errors in", YES)
            check(m.how("check", 600) == "corrected", m.name, "what the plug left is corrected without asking for more")
            m.reads()
        m.picks(3)
        m.answers("starts with is made again", YES)
        check(m.how("start") == "right", m.name, "what starts the node is made again in both drives")
        m.reads()
        m.picks(6)
        m.answers("How is the node opened", DOWN + "\r")
        m.answers("you are root in it", YES)
        m.how("inside")
        said = m.types("cat /sys/block/md0/md/sync_action /sys/block/md0/md/degraded; echo both >/etc/oxhive-trial")[1]
        check(said.split() == ["frozen", "0"], m.name, "both halves are open, and no copy between them runs", said)
        m.writes("exit\r")
        check(m.how("inside") == "closed", m.name, "it is closed")
        m.ends()
    check(t.digest(other) == other_was, "look", "the drive of the other node is still the same")
    with node("look-repaired", disks, "bios", None) as m:
        if m.comes("the node starts after it was repaired with both"):
            check(has(m, "before", kept) and m.says("cat /etc/oxhive-trial") == "both", m.name, "with what it had and what was written")
            tm.stream_is(m, "and nothing of what the drives had is lost")
            tm.same(m)
            m.off()


def loader():
    d = [(t.disk("loader"), "DISK1")]
    if not t.installs("loader", d, more=t.as_root()):
        return
    with node("loader-before", d, "bios", None) as m:
        if not m.comes("it starts"):
            return
        kept = writes(m, "before", 50)
        s, v = m.api("POST", "/account/totp", {"password": t.PASSWORD})
        if s != 200:
            raise Broke(f"the second factor is not begun: {s} {v}")
        s, v = m.api("PUT", "/account/totp", {"code": code_now(v["secret"])})
        if s != 200:
            raise Broke(f"the second factor is not turned on: {s} {v}")
        m.off()
    no_loaders(d[0][0])
    does_not_start("loader-broken", d)
    new = "another-" + secrets.token_hex(8)
    with repairs("loader-iso", d) as m:
        m.begins()
        how, said = m.looked()
        check(how.endswith("wrong 1") and "may NOT start" in said, m.name, "it sees that the node may not start", how)
        m.picks(3)
        m.answers("starts with is made again", YES)
        check(m.how("start") == "right", m.name, "what starts the node is made again")
        m.reads()
        m.picks(4)
        m.answers("gets another password", YES)
        m.answers("New password of", "short\r")
        m.answers("At least 10 characters", "\r")
        m.answers("New password of", new + "\r")
        m.answers("same password again", new + "x\r")
        m.answers("They are not the same", "\r")
        m.answers("New password of", new + "\r")
        m.answers("same password again", new + "\r")
        check(m.how("password") == "changed", m.name, "the password is changed")
        m.reads()
        m.picks(1)
        how, _ = m.looked()
        check(how.endswith("wrong 0"), m.name, "and now it sees that the node can start", how)
        m.ends()
        check(new not in m.text(), m.name, "the new password is not on the console")
    r = subprocess.run(["grep", "-qaF", "-e", new, d[0][0]]).returncode
    check(r == 1, "loader", "nor anywhere on the drive in clear")
    with node("loader-after", d, "bios", None) as m:
        m.password = new
        if m.comes("it starts, and the new password opens the page without second factor"):
            check(m.api("POST", "/login", {"user": "admin", "password": t.PASSWORD})[0] == 401, m.name, "the old one does not")
            check(has(m, "before", kept), m.name, "it has what it had")
            check(tm.start_is_whole(m)[0], m.name, "what it starts with is whole")
            m.off()


def gone():
    made = tm.pair("gone", "secure")
    if not made:
        return
    disks, vars_ = made
    with node("gone-before", disks, "secure", vars_) as m:
        if not m.comes("it starts with both"):
            return
        m.until_safe()
        kept = writes(m, "before", 50)
        m.off()
    no_loaders(disks[1][0])
    # Another board, that knows nothing of the node.
    vars_ = f"{t.WORK}/gone-board.vars"
    if os.path.exists(vars_):
        os.remove(vars_)
    does_not_start("gone-broken", [disks[1]], "secure", vars_=vars_)
    with repairs("gone-iso", [disks[1]], "secure", vars_=vars_) as m:
        m.begins()
        how, said = m.looked()
        check(how == "with 1, old 0, apart 0, misses True, wrong 1" and "THE OTHER DRIVE" in said, m.name, "it says that the other drive is not there", how)
        m.picks(3)
        m.answers("OTHER DRIVE OF ITS", YES)
        check(m.how("start") == "right", m.name, "what starts the node is made again")
        check("no entry" not in m.reads(), m.name, "with its entry in the firmware")
        m.picks(7)
        m.how("console")
        said = m.types("od -An -tu1 -j4 /sys/firmware/efi/efivars/SecureBoot-*")[1]
        check(said == "1", m.name, "all of it with Secure Boot on", said)
        m.writes("exit\r")
        m.how("console")
        m.ends()
    with node("gone-alone", [disks[1]], "secure", vars_, order=False) as m:
        if not m.comes("it starts with the one that is left"):
            return
        how, _, _ = m.how()
        check(how.get("DISK2") == "good", m.name, "the one that is left is the good one", how)
        said = m.run("efibootmgr")[1]
        check(re.search(r"Oxhive on ISK2", said), m.name, "its entry is in the firmware", said)
        check(re.search(r"secure ?boot( is)? enabled", m.text(), re.I), m.name, "Secure Boot is on")
        check(has(m, "before", kept), m.name, "it has what it had")
        news = writes(m, "alone", 50)
        m.off()
    with node("gone-back", disks, "secure", vars_, order=False) as m:
        if m.comes("it starts with both when the other one comes back"):
            s = m.until_safe()
            check(s["safe"], m.name, "the one that was away is brought up to date", json.dumps(s)[:800])
            check(has(m, "before", kept) and has(m, "alone", news), m.name, "everything is there")
            m.off()


def files():
    d = [(t.disk("files"), "DISK1")]
    copies = [(t.disk("files-ext4", 6 * GIB), "COPY1"), (t.disk("files-fat", 2 * GIB), "COPY2")]
    sh("mkfs.ext4", "-qF", "-L", "copies", copies[0][0])
    sh("mkfs.vfat", "-n", "STICK", copies[1][0])
    if not t.installs("files", d, more=t.as_root()):
        return
    with node("files-before", d, "bios", None) as m:
        if not m.comes("it starts"):
            return
        kept = writes(m, "before", 50)
        good, v = m.task("POST", "/vms", {"id": 101, "settings": {"name": "small", "cores": 1, "memory_mib": 256}, "disks": [{"size_gib": 1}]})
        if not good:
            raise Broke(f"the machine is not made: {v}")
        m.says("cd /var/lib/oxhive && echo lost >counted && sync")
        sums = {p: s for s, p in (l.split(None, 1) for l in m.says("cd /var/lib/oxhive/vms && find . -type f -printf '%P\\0' | xargs -0 sha256sum").splitlines() if re.match(r"[0-9a-f]{64} ", l))}
        m.off()
    with volumes(d[0][0]) as at:
        # The header of the system, and a count of the other one that is not right.
        zeros(f"{at}/system", 0, 4096)
        sh("debugfs", "-w", "-R", "set_inode_field /counted links_count 7", f"{at}/data", stderr=subprocess.STDOUT)
        check(subprocess.run(["e2fsck", "-fn", f"{at}/data"], stdout=subprocess.DEVNULL).returncode == 4, "files", "both are damaged")
    does_not_start("files-broken", d)
    before = t.digest(d[0][0])
    with repairs("files-iso", d + copies) as m:
        m.begins()
        how, said = m.looked()
        check("CANNOT BE READ" in said and "could not be opened" in said, m.name, "it says that the system cannot be read", how)
        m.picks(4)
        m.answers("gets another password", "\r")
        m.picks(5)
        m.answers("What is saved", DOWN + "\r")
        # The drive of the node is not one of those that are offered.
        there = r"To which drive[\s\S]*?COPY[12],[\s\S]*?COPY[12],"
        rows = m.sees(there)[0]
        check("DISK1" not in rows, m.name, "the drive of the node is not offered to copy to")
        time.sleep(1.5)
        first = rows.index("COPY1") < rows.index("COPY2")
        m.writes(DOWN * (2 if first else 3) + "\r")
        how = m.how("save", 600)
        check(how == f"machines, {len(sums)} the same, 0 not read", m.name, "the machines are saved with the system still broken", how)
        m.reads()
        m.picks(2)
        check(m.how("check", 600) == "errors in system data", m.name, "it finds the errors of both")
        m.reads()
        check(t.digest(d[0][0]) == before, m.name, "until here nothing was written to the node")
        m.answers("There are errors in", YES)
        how = m.how("check", 600)
        print(f"     {m.name}: after correcting what loses nothing: {how}", flush=True)
        if how.startswith("left in"):
            m.reads()
            m.answers("CAN LOSE FILES", YES)
            how = m.how("check", 600)
        check(how == "corrected", m.name, "they are corrected", how)
        m.reads()
        m.picks(5)
        m.answers("What is saved", "\r")
        m.sees(there)
        time.sleep(1.5)
        m.writes(DOWN * (3 if first else 2) + "\r")
        m.answers("NOT encrypted", YES)
        how = m.how("save", 600)
        check(how == "settings, 1 the same, 0 not read", m.name, "the settings are saved", how)
        m.reads()
        m.picks(6)
        m.answers("How is the node opened", DOWN + "\r")
        m.answers("you are root in it", YES)
        check(m.how("inside") == "write", m.name, "a console with the node, to change it")
        code, said = m.types("cat /etc/hostname; echo repaired >/etc/oxhive-trial; dpkg -s oxhive | grep ^Status")
        check(code == 0 and "trial1" in said and "installed" in said, m.name, "its own programs work in it", said)
        m.writes("exit\r")
        check(m.how("inside") == "closed", m.name, "it is closed")
        m.ends()
    at = f"{t.WORK}/copies"
    os.makedirs(at, exist_ok=True)
    for (path, _), what in zip(copies, ("machines", "settings")):
        sh("mount", "-o", "ro,loop", path, at)
        try:
            found = [f for f in os.listdir(at) if f.startswith("oxhive-")]
            if check(len(found) == 1 and found[0].startswith(f"oxhive-{what}-"), "files", "the copy is in a folder of its own", found):
                if what == "machines":
                    its = {p: t.digest(f"{at}/{found[0]}/{p}") for p in sums}
                    check(sums and its == sums, "files", "the disks of the machines in the copy are those of the node", list(sums))
                else:
                    names = sh("tar", "tzf", f"{at}/{found[0]}/node-settings.tgz").split("\n")
                    check("etc/oxhive/oxhive.toml" in names and "var/lib/oxhive/users.json" in names and not any(n.startswith("var/lib/oxhive/vms/") for n in names), "files", "the settings are in the copy, and no machine", names[:20])
        finally:
            sh("umount", at)
    with node("files-after", d, "bios", None) as m:
        if m.comes("it starts"):
            check(has(m, "before", kept), m.name, "it has what it had")
            check(m.says("cat /etc/oxhive-trial") == "repaired", m.name, "and what was written from the console")
            good, v = m.task("POST", "/vms/101/power/start")
            check(good, m.name, "its machine starts", "" if good else v)
            m.off()


CASES = {"look": look, "loader": loader, "gone": gone, "files": files}

if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    for x in ("--image", "--hash-with", "--work"):
        p.add_argument(x, required=True)
    p.add_argument("cases", nargs="+", choices=CASES)
    a = p.parse_args()
    t.prepare(a.image, a.hash_with, a.work)
    t.everything(a.cases, CASES)
