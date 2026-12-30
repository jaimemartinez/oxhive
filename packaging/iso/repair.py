"""Repairs a node that does not start. It runs inside the image, in the place of the questions of the installer, with what
install.py knows of drives.

The first look only reads: the mirror is put together so that nothing can be written in it, no copy between its drives begins, and
no journal is written back. Whatever changes something says it before and asks. The drives of others are never opened, but the one
that a person chooses to copy to."""
import contextlib, dataclasses, errno, hashlib, json, os, pty, re, shutil, signal, stat, subprocess, textwrap, time

import install as i
from install import MIB, MIRROR, TARGET, Said, Several, Size, Stop

TOOL = "/usr/lib/oxhive/oxhive-mirror"
VOLUMES = {"system": Said("the system"), "data": Said("the machines and the settings")}
DATA = f"{TARGET}/var/lib/oxhive"
COPIES, MACHINES = "/run/oxhive-copies", "/run/oxhive-machines"
# What Linux writes to, of what people have in a drive to carry things.
WRITABLE = {"ext2": "ext4", "ext3": "ext4", "ext4": "ext4", "xfs": "xfs", "btrfs": "btrfs", "vfat": "vfat", "exfat": "exfat", "ntfs": "ntfs3"}
# As docs/guide/81-disasters.md does it from the node.
NOT_SETTINGS = ("vms", "backups", "iso", "import", "logs", "cluster", "protected", "lost+found")


def tried(*a, stdin=None):
    """How a tool ended and what it said. What it is given is never written to the log. Ctrl+C at the console does not reach it: one
    that is halfway through a repair has to end."""
    began = time.monotonic()
    p = subprocess.run(a, input=stdin, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, errors="replace", env=i.ENV, start_new_session=True)
    i.log("$ " + " ".join(a) + f" -> {p.returncode}, {time.monotonic() - began:.1f} s\n{p.stdout[-4000:]}")
    # The names of files are of whoever made them, and could give orders to the console.
    return p.returncode, "".join(c if c.isprintable() or c == "\n" else " " for c in p.stdout)


def say(text):
    i.log(str(text))
    print(i.t(text), flush=True)


def pages(text, lines=14, width=70):
    """What fits in the screen each time: a text that is moved with the arrows does not go away with Enter."""
    all_ = []
    for l in i.t(text).split("\n"):
        lead = re.match(r"[ -]*", l)[0]
        all_ += textwrap.wrap(l, width, subsequent_indent=" " * len(lead), drop_whitespace=True) or [""]
    out = []
    while all_:
        out.append("\n".join(all_[:lines]).strip("\n"))
        all_ = all_[lines:]
    # A dash at the beginning would be an option for whiptail.
    return [" " + p if p[0] == "-" else p for p in out if p] or [" "]


def tell(text):
    all_ = pages(text)
    for k, p in enumerate(all_):
        i.ask("--msgbox", p if len(all_) == 1 else f"{p}\n\n({k + 1}/{len(all_)})", height=22)


def mark(what, how):
    """For whoever only sees the serial port: how each thing ended."""
    i.show("/dev/ttyS0", f"\nrepair: {what}: {how}\n")


# ---- What there is ----


@dataclasses.dataclass(frozen=True)
class Half:
    part: str
    own: str
    drive: i.Drive


@dataclasses.dataclass(frozen=True)
class Node:
    """An Oxhive that is installed, by its mirror."""
    id: str
    halves: tuple

    def text(self):
        return Several([h.drive.text() for h in self.halves], " + ")


def short(d):
    """For the row of a menu, that is cut at the end: first what is written on its label."""
    return Said("{serial}, {size}", serial=d.serial or d.model or Said("Unknown maker"), size=Size(d.size))


def ours(said):
    """Whether what mdadm says of a partition is of the mirror of a node. The installer gives it this name."""
    return said.get("MD_LEVEL") == "raid1" and said.get("MD_NAME", "").split(":")[-1] == "oxhive" and bool(re.fullmatch(r"[0-9a-f]{8}(:[0-9a-f]{8}){3}", said.get("MD_UUID", "")))


def examine(part):
    code, out = tried("mdadm", "--examine", "--export", part)
    return dict(l.split("=", 1) for l in out.splitlines() if "=" in l) if code == 0 else {}


def nodes(all_, examine=examine):
    found = {}
    for d in all_:
        if d["type"] != "disk":
            continue
        for c in d.get("children") or []:
            if c.get("fstype") == "linux_raid_member" and ours(said := examine(c["path"])):
                found.setdefault(said["MD_UUID"], []).append(Half(c["path"], said.get("MD_DEV_UUID", ""), i.judge(d, set(), True)))
    return [Node(k, tuple(v)) for k, v in sorted(found.items())]


def health(said):
    """What a drive says of itself, from the JSON of smartctl."""
    try:
        v = json.loads(said[said.index("{"):])
    except ValueError:
        v = {}
    number = lambda a: int((re.match(r"\d+", str((a.get("raw") or {}).get("string", ""))) or ["0"])[0])
    # Those that wait to be written again, and those that could not be read when it looked by itself.
    lost = max([number(a) for a in (v.get("ata_smart_attributes") or {}).get("table", []) if a.get("id") in (197, 198)], default=0)
    nvme = v.get("nvme_smart_health_information_log") or {}
    lost = max(lost, nvme.get("media_errors") or 0)
    if (v.get("smart_status") or {}).get("passed") is False or nvme.get("critical_warning"):
        return Said("SMART: it says that it is FAILING. Copy it before anything else")
    if lost:
        return Said("SMART: there are {n} places that it could not read", n=lost)
    if (v.get("smart_status") or {}).get("passed"):
        return Said("SMART: it says that it is well")
    return Said("SMART: it says nothing")


def closed(code, said):
    """How a file system was left, from the header that dumpe2fs reads."""
    if code:
        return Said("its header CANNOT BE READ: check it")
    state = (re.search(r"^Filesystem state:\s*(.*)$", said, re.M) or ["", ""])[1]
    if "error" in state or re.search(r"^FS Error count:\s*[1-9]", said, re.M):
        return Said("it has ERRORS written down: check it")
    if re.search(r"^Filesystem features:.*\bneeds_recovery\b", said, re.M) or state != "clean":
        return Said("it was not closed, as after a power cut. The node corrects that by itself when it starts")
    return Said("it was closed well")


def starts(said):
    """What `oxhive-mirror start` says of each half: {identity: (what is wrong, whether the firmware lacks its entry)}."""
    found = re.findall(r"^([0-9a-f]{8}(?::[0-9a-f]{8}){3}): (.*?)(, without its entry in the firmware)?$", said, re.M)
    return {own: ("" if why == "right" else why, bool(entry)) for own, why, entry in found}


def start_text(found, own):
    if own not in found:
        return Said("It is not known whether the node can start from it")
    why, entry = found[own]
    if why:
        return Said("The node may NOT start from it. What is wrong: {why}", why=why)
    return Said("The node can start from it, but the firmware has no entry for it") if entry else Said("The node can start from it")


def failure(said, code):
    return said.strip()[-300:] or f"({code})"


# ---- Opening it ----


def choice(node):
    """Which halves are good, by the same rule with which the node starts."""
    return json.loads(i.run(TOOL, "halves", node.id))


def running():
    try:
        with open(f"/sys/block/{os.path.basename(MIRROR)}/md/array_state") as f:
            return f.read().strip() != "clear"
    except OSError:
        return False


def sysfs(path, value):
    with open(path, "w") as f:
        f.write(value)


def put_together(parts, write):
    how = [] if write else ["--readonly"]
    i.run("mdadm", "--assemble", "--run", *how, "--config=/dev/null", MIRROR, *parts)
    if write and len(parts) > 1:
        # Making both the same again is for the node: here it would read a drive that may be failing from end to end.
        sysfs(f"/sys/block/{os.path.basename(MIRROR)}/md/sync_action", "frozen")


def close(group):
    if running():
        if group:
            i.put_away(group)
        else:
            i.run("mdadm", "--stop", MIRROR)


@dataclasses.dataclass
class Open:
    choice: dict
    group: str
    write: bool
    # Why the volume of the machines is not in its place.
    lacks: str = ""

    def volume(self, v):
        return f"/dev/{self.group}/{v}"

    @contextlib.contextmanager
    def placed(self):
        """The node in its place, as when it runs, with what its programs need."""
        os.makedirs(TARGET, exist_ok=True)
        try:
            self.place("system", TARGET)
            try:
                self.place("data", DATA)
            except Stop as e:
                self.lacks = e.said
            i.lend(TARGET)
            yield self
        except BaseException:
            with contextlib.suppress(Stop):
                take_away()
            raise
        take_away()

    @contextlib.contextmanager
    def machines(self):
        """Only their volume, that may be well when the system is not."""
        os.makedirs(MACHINES, exist_ok=True)
        self.place("data", MACHINES)
        try:
            yield MACHINES
        finally:
            i.run("umount", MACHINES)

    def place(self, v, at):
        if self.write:
            # As the node does each time that it starts: its journal, and what corrects itself without losing anything.
            code, _ = tried("e2fsck", "-p", self.volume(v))
            if code > 3:
                raise Stop("The file system of {what} has errors that do not correct themselves. Check it first, in this menu", what=VOLUMES[v])
        i.run("mount", "-o", "errors=remount-ro" if self.write else "ro,noload", self.volume(v), at)


def take_away():
    if not os.path.ismount(TARGET):
        return
    os.sync()
    try:
        i.leave(TARGET, [])
    except Stop:
        raise Stop("Something is still using the node, and it could not be closed: {who}. Restart this computer before anything else", who=", ".join(i.called(p) for p in i.within(TARGET)) or Said("something that was not found")) from None


@contextlib.contextmanager
def opened(node, write=False):
    """The mirror and its volumes. Without `write` nothing can be written in them, not even that they were opened."""
    if running():
        raise Stop("The mirror is already open, perhaps from the console. Close it there: vgchange -an, and then mdadm --stop {mirror}", mirror=MIRROR)
    c, group = choice(node), ""
    if not c["with"]:
        raise Stop("None of the drives that are here has all of the node: the only one was still being filled. Connect the other one")
    parts = [f"/dev/{n}" for n in c["with"]]
    try:
        subprocess.run(["modprobe", "raid1"], stderr=subprocess.DEVNULL)
        # So that no copy between both begins before it is told not to.
        sysfs("/sys/module/md_mod/parameters/start_ro", "1")
        try:
            put_together(parts, write)
        except Stop:
            if len(parts) < 2:
                raise
            if running():
                i.run("mdadm", "--stop", MIRROR)
            put_together(parts[:1], write)
        name = i.run("pvs", "--noheadings", "-o", "vg_name", MIRROR).strip()
        if not re.fullmatch(r"oxhive[0-9a-f]{6}", name):
            raise Stop("What is in that mirror is not a node of Oxhive that this image knows. It was not touched")
        group = name
        only = "" if write else f' read_only_volume_list=["{group}"]'
        i.run("vgchange", "-ay", "--config", f"activation {{ auto_activation_volume_list=[]{only} }}", group)
        i.run("udevadm", "settle")
        yield Open(c, group, write)
    except BaseException:
        with contextlib.suppress(Stop):
            close(group)
        raise
    close(group)


# ---- What is offered ----


def alone(c):
    """What has to be known before writing in only some of its drives."""
    out = []
    if c["misses"]:
        out.append(Said("\n\nTHE OTHER DRIVE OF ITS MIRROR IS NOT HERE. If it is only disconnected, connect it first. What changes now is only in this one, and when the other comes back it gets it from this one."))
    if c["apart"]:
        out.append(Said("\n\nIts two drives were used one without the other. Only the one that was used last is opened. The other is left as it is."))
    return Several(out, "")


def agreed(node, text, yes):
    return i.ask("--yesno", Said("{text}{alone}", text=text, alone=alone(choice(node))), first=["--defaultno"], yes=yes, no=Said("Go back"), height=22)[0]


def look(node):
    """What there is, only reading."""
    say(Said("Looking at the drives, without writing anything..."))
    name, found, volumes = "?", {}, []
    with opened(node) as o:
        for v, what in VOLUMES.items():
            volumes.append(Said("{what}: {how}", what=what, how=closed(*tried("dumpe2fs", "-h", o.volume(v)))))
        try:
            with o.placed():
                with contextlib.suppress(OSError, UnicodeDecodeError), open(f"{TARGET}/etc/hostname") as f:
                    name = i.plain("".join(c for c in f.read(64).strip() if c.isprintable())) or "?"
                code, said = tried("chroot", TARGET, TOOL, "start", "--look", "--whole")
                found = starts(said)
                if not found:
                    volumes.append(Said("what starts the node could not be looked at: {why}", why=failure(said, code)))
        except Stop as e:
            volumes.append(Said("the node could not be opened: {why}", why=e.said))
    c = o.choice
    states = {f"/dev/{n}": k for k in ("with", "old", "apart") for n in c[k]}
    said = {"with": Said("It has all of the node"), "old": Said("It was away or it was being filled: it is NOT used"), "apart": Said("It was used without the other one: it is left as it is")}
    drives = []
    for h in node.halves:
        lines = [said.get(states.get(h.part), Said("Its half of the mirror cannot be read")), health(tried("smartctl", "-j", "-H", "-A", h.drive.path)[1])]
        if states.get(h.part) == "with":
            lines.append(start_text(found, h.own))
        drives.append(Said("{drive}\n{lines}", drive=h.drive.text(), lines=Several([Said("  - {what}", what=x) for x in lines], "\n")))
    others = [d.text() for d in others_than(node)]
    how = Said("This computer started with UEFI") if i.has_uefi() else Said("This computer started with BIOS, so what UEFI knows cannot be looked at")
    mark("look", f"with {len(c['with'])}, old {len(c['old'])}, apart {len(c['apart'])}, misses {c['misses']}, wrong {sum(bool(w) for w, _ in found.values()) if found else '?'}")
    tell(Said("Node {name}\n\n{drives}{alone}\n\n{volumes}\n\n{how}.\nNot of this node, and not opened: {others}\n\nNothing was written.", name=name, drives=Several(drives, "\n"), alone=alone(c), volumes=Several(volumes, "\n"), how=how, others=Several(others) if others else Said("none")))


def others_than(node):
    mine = {h.drive.path for h in node.halves}
    return [i.judge(d, set(), True) for d in i.devices() if d["type"] == "disk" and d["size"] and d["path"] not in mine and not re.match(r"/dev/(zram|nbd|ram|fd)", d["path"])]


def check(node):
    """First only looking. What loses nothing is corrected apart from what may."""
    say(Said("Looking for errors, without writing anything. In a large volume it takes some minutes..."))
    with opened(node) as o:
        said = {v: tried("e2fsck", "-fn", o.volume(v)) for v in VOLUMES}
    bad = [v for v, (code, _) in said.items() if code]
    if not bad:
        mark("check", "no errors")
        return tell(Said("No errors were found in the file systems. Nothing was written."))
    mark("check", "errors in " + " ".join(bad))
    tell(Several([Said("{what}:\n{said}", what=VOLUMES[v], said=said[v][1][-3000:]) for v in bad], "\n\n"))
    if not agreed(node, Said("There are errors in: {what}.\n\nAfter a power cut some of this is only what was waiting in the journal, which the node writes by itself when it starts.\n\nNow only what loses nothing is corrected, the journal among it. What is left is asked again. If a drive is failing, or there is no backup, go back and save the machines first.", what=Several(VOLUMES[v] for v in bad)), Said("Correct it")):
        return
    say(Said("Correcting. Do not turn this computer off..."))
    left = {}
    with opened(node, True) as o:
        for v in bad:
            code, out = tried("e2fsck", "-fp", o.volume(v))
            if code > 3:
                left[v] = out
    if left:
        mark("check", "left in " + " ".join(left))
        tell(Several([Said("{what}:\n{said}", what=VOLUMES[v], said=x[-3000:]) for v, x in left.items()], "\n\n"))
        if not agreed(node, Said("There is more in: {what}.\n\nCorrecting this CAN LOSE FILES. What it takes away does not come back; what it finds without a name goes to the folder lost+found. If something here has no backup, go back and save the machines first, or copy the whole drive to another one with ddrescue from the console.",
                what=Several(VOLUMES[v] for v in left)), Said("Correct it all")):
            return
        say(Said("Correcting. Do not turn this computer off..."))
        with opened(node, True) as o:
            for v in left:
                tried("e2fsck", "-fy", o.volume(v))
    with opened(node) as o:
        said = {v: tried("e2fsck", "-fn", o.volume(v)) for v in bad}
    still = [v for v, (code, _) in said.items() if code]
    mark("check", "still wrong" if still else "corrected")
    if still:
        return tell(Said("There are still errors in: {what}. The drive may be failing. Copy it to another one before going on.", what=Several(VOLUMES[v] for v in still)))
    tell(Said("The file systems are right now: they were read again after correcting them."))


def start(node):
    if not agreed(node, Said("What each drive of this node starts with is made again: the loaders for BIOS and for UEFI, the kernels and the menu, from the system that is in the node, and its entry in the firmware.\n\nThe system is opened for writing, so what was waiting in its journal is written. The machines and the settings are not changed."), Said("Make it again")):
        return
    say(Said("Making what the node starts with. Do not turn this computer off..."))
    with opened(node, True) as o, o.placed():
        code, made = tried("chroot", TARGET, TOOL, "start", "--whole")
        _, said = tried("chroot", TARGET, TOOL, "start", "--look", "--whole")
    found = starts(said)
    if not found:
        raise Stop("What starts the node could not be made: {why}", why=failure(made or said, code))
    lines = [Said("{drive}\n{lines}", drive=h.drive.text(), lines=Said("  - {what}", what=start_text(found, h.own))) for h in node.halves if h.own in found]
    mark("start", "wrong" if any(w for w, _ in found.values()) else "right")
    how = "" if i.has_uefi() else Said("\n\nThis computer started with BIOS now. If the node starts with UEFI and does not find it, start this image with UEFI and do this again: only then can its entry be written.")
    tell(Said("{lines}{how}", lines=Several(lines, "\n"), how=how))


def password(node):
    if not agreed(node, Said("The user `admin` of the page gets another password, and its second factor is turned off. Its API tokens stop working. It is written in the audit log of the node.\n\nThat of `root` on the console of the node is another one: to change it, open the console with the node in its place and write `passwd`."), Said("Write another")):
        return
    while True:
        new = i.line(Said("New password of `admin` on the page.\nAt least 10 characters."), check=i.good_password, secret=True)
        if i.line(Said("The same password again"), secret=True) == new:
            break
        tell(Said("They are not the same."))
    with opened(node, True) as o, o.placed():
        if o.lacks:
            raise Stop("The volume with the settings could not be opened: {why}", why=o.lacks)
        code, said = tried("chroot", TARGET, "runuser", "-u", "oxhive", "--", "/usr/lib/oxhive/oxhive-vm", "--data", "/var/lib/oxhive", "passwd", "--user", "admin", "--drop-second-factor", stdin=new + "\n")
        if code:
            raise Stop("The password could not be changed: {why}", why=failure(said, code))
    mark("password", "changed")
    tell(Said("The password was changed, and the second factor is off. Turn it on again on the page."))


# ---- Saving what it has ----


def places(all_, own, started):
    """Where a copy can go: [(partition, its kind, the drive)]. Never to a drive of a node nor to the one of this image."""
    out = []
    for d in all_:
        inside = list(i.tree(d))
        names = {n["path"] for n in inside}
        if d["type"] != "disk" or d.get("ro") or names & started or names & own or any(n.get("label") == "OXHIVE-EFI" for n in inside):
            continue
        for n in inside:
            if n.get("fstype") in WRITABLE and n["type"] in ("disk", "part") and not n.get("ro") and not any(n.get("mountpoints") or []):
                out.append((n, i.judge(d, set(), True)))
    return out


def ask_place():
    while True:
        before = i.connected()
        all_ = i.devices()
        started = i.started_from(all_, *i.sources(), i.medium())
        if started is None:
            raise Stop("It is not known from which drive this image started, so none is written to")
        found = places(all_, {h.drive.path for n in nodes(all_) for h in n.halves}, started)
        rows = [[str(k), Said("{drive}: {what}", drive=short(d), what=i.what(n))] for k, (n, d) in enumerate(found)]
        pick = i.menu(Said("To which drive? Nothing of it is erased: a new folder is made in it. Those of a node are not shown. One that is connected now is seen by itself."), [["again", Said("Look again")], ["back", Said("Go back")], *rows], until=lambda: i.connected() != before)
        if pick == "back":
            return None
        if pick not in ("again", None):
            return found[int(pick)][0]


class Unread(Exception):
    """It is the node that cannot be read, and not the copy that cannot be written."""


def copy(source, to):
    """Copies a file, with its holes, and returns the sum of what was read."""
    h = hashlib.sha256()
    with open(to, "xb") as g:
        try:
            f = open(source, "rb")
        except OSError as e:
            raise Unread(str(e)) from None
        with f:
            size = 0
            while True:
                try:
                    b = f.read(MIB)
                except OSError as e:
                    raise Unread(str(e)) from None
                if not b:
                    break
                h.update(b)
                size += len(b)
                if b.count(0) == len(b):
                    g.seek(size)
                else:
                    g.write(b)
        g.truncate(size)
        g.flush()
        os.fsync(g.fileno())
    return h.hexdigest()


def files_of(source):
    """The files with their sizes, as [(name, bytes, bytes without the holes)], and what could not be read."""
    out, unread = [], []
    for at, folders, files in os.walk(source, onerror=lambda e: unread.append((e.filename or source)[len(source) + 1:] or "/")):
        folders.sort()
        for n in sorted(files):
            p = os.path.join(at, n)
            try:
                s = os.lstat(p)
            except OSError:
                unread.append(p[len(source) + 1:])
                continue
            if stat.S_ISREG(s.st_mode):
                out.append((p[len(source) + 1:], s.st_size, s.st_blocks * 512))
    return out, unread


def copy_all(source, to, step=lambda name, k, of: None, forget=i.forget):
    """Every file, read again from the copy: (how many are right, those that could not be read in the node). It stops if the copy is not the same."""
    sums = {}
    files, unread = files_of(source)
    names = [f[0] for f in files]
    for k, n in enumerate(names):
        step(n, k + 1, len(names))
        os.makedirs(os.path.dirname(f"{to}/{n}"), exist_ok=True)
        try:
            sums[n] = copy(f"{source}/{n}", f"{to}/{n}")
        except Unread as e:
            i.log(f"{n}: {e}")
            os.remove(f"{to}/{n}")
            unread.append(n)
    forget()
    for n, sum_ in sums.items():
        with open(f"{to}/{n}", "rb") as f:
            if hashlib.file_digest(f, "sha256").hexdigest() != sum_:
                raise Stop("The copy is not the same as what was read: {path}. The drive with the copy may be failing", path=n)
    with open(f"{to}/SHA256SUMS", "w") as f:
        f.write("".join(f"{s}  {n}\n" for n, s in sums.items()))
    return len(sums), unread


def fits(source, kind, free):
    """Why the machines do not fit there, before beginning."""
    files, _ = files_of(source)
    # These two write every hole.
    need = sum(size if kind in ("vfat", "exfat") else used for _, size, used in files)
    if kind == "vfat" and any(size >= 4 << 30 for _, size, _ in files):
        raise Stop("That drive has the file system FAT32, that does not take files of 4 GiB or more, and some disk is larger. Use one with ext4, exFAT or NTFS")
    if need > free:
        raise Stop("It does not fit: {need} are needed and there are {free} free", need=Size(need), free=Size(free))


def save(node):
    which = i.menu(Said("What is saved? The node is only read."), [["settings", Said("The settings: users, networks, locations, rules and keys")], ["machines", Said("The disks of the machines that are in the node")], ["back", Said("Go back")]])
    if which == "back" or not (place := ask_place()):
        return
    if which == "settings" and not agreed(node, Said("The copy of the settings has the passphrase of the backups and the key of the node, and it is NOT encrypted. Whoever has it can take the place of the node. Keep it as you keep the recovery key."), Said("Save it")):
        return
    say(Said("Copying. It can take hours..."))
    with opened(node) as o:
        if which == "machines":
            with o.machines() as at:
                to, many, unread = save_to(place, which, lambda to, kind: save_machines(at, to, kind))
        else:
            with o.placed():
                if o.lacks:
                    raise Stop("The volume with the settings could not be opened: {why}", why=o.lacks)
                to, many, unread = save_to(place, which, save_settings)
    mark("save", f"{which}, {many} the same, {len(unread)} not read")
    lost = Said("\n\nTHESE COULD NOT BE READ, and are not in the copy:\n{which}", which="\n".join(unread[:40])) if unread else ""
    tell(Said("Saved in the folder {to}. What was written was read again, and it is the same as in the node: {many} files.{lost}", to=to, many=many, lost=lost))


def save_to(place, which, what):
    """In a new folder of that drive: its name, and what `what` says of the copy."""
    kind = WRITABLE[place["fstype"]]
    os.makedirs(COPIES, exist_ok=True)
    i.run("mount", "-t", kind, "-o", "nosuid,nodev,noexec", place["path"], COPIES)
    old = os.umask(0o077)
    try:
        to = f"{COPIES}/oxhive-{which}-{time.strftime('%Y%m%d-%H%M%S', time.gmtime())}"
        os.mkdir(to)
        return os.path.basename(to), *what(to, kind)
    except OSError as e:
        why = Said("it is full") if e.errno == errno.ENOSPC else e.strerror or str(e)
        raise Stop("The copy could not be written: {why}", why=why) from None
    finally:
        os.umask(old)
        os.sync()
        i.run("umount", COPIES)


def save_settings(to, _):
    file = f"{to}/node-settings.tgz"
    code, said = tried("tar", "-czf", file, "-C", TARGET, *(f"--exclude=var/lib/oxhive/{x}" for x in NOT_SETTINGS), "etc/oxhive", "var/lib/oxhive")
    if code:
        raise Stop("The settings could not be copied whole: {why}", why=failure(said, code))
    i.forget()
    code, said = tried("tar", "-dzf", file, "-C", TARGET)
    if code:
        raise Stop("The copy is not the same as what was read: {path}. The drive with the copy may be failing", path=failure(said, code))
    return 1, []


def save_machines(at, to, kind):
    fits(f"{at}/vms", kind, shutil.disk_usage(COPIES).free)
    return copy_all(f"{at}/vms", to, lambda name, k, of: say(f"{k}/{of} {name}"))


# ---- Consoles ----


def shell(*a):
    """In a terminal of its own, so that Ctrl+C is of what runs there and leaving it does not close this one."""
    size = shutil.get_terminal_size((80, 24))
    pty.spawn(["env", "HISTFILE=/dev/null", "sh", "-c", 'stty rows "$0" cols "$1"; shift; exec "$@"', str(size.lines), str(size.columns), *a])


def inside(node):
    how = i.menu(Said("How is the node opened?"), [["read", Said("Only to read it: nothing can be written in it")], ["write", Said("To change it")], ["back", Said("Go back")]])
    if how == "back" or how == "write" and not agreed(node, Said("The node is opened for writing, and you are root in it. What was waiting in its journal is written. Its services do not run.\n\nAfter changing the kernel or what it starts with, make again what starts the node, in this menu."), Said("Open it")):
        return
    with opened(node, how == "write") as o, o.placed():
        if o.lacks:
            say(Said("WITHOUT the volume of the machines and the settings: {why}", why=o.lacks))
        say(Said("You are in the node, as root. `exit` goes back to the menu."))
        mark("inside", how)
        shell("chroot", TARGET, "/bin/bash", "-l")
    mark("inside", "closed")


def console(node=None):
    say(Said("The console of the image, as root. Nothing of the node is open. What you open, close it before going back. `exit` goes back to the menu."))
    mark("console", "open")
    shell("/bin/bash", "-l")
    mark("console", "closed")


# ---- The conversation ----


ACTIONS = {
    "1": (Said("Look at it again. It writes nothing"), look),
    "2": (Said("Check the file systems, and correct them if you say so"), check),
    "3": (Said("Make again what starts the node"), start),
    "4": (Said("Another password for the page, without second factor"), password),
    "5": (Said("Save the settings or the machines to another drive"), save),
    "6": (Said("A console with the node in its place"), inside),
    "7": (Said("A console that opens nothing"), console),
}


def act(what, node):
    """One that fails says why, and leaves the node closed."""
    try:
        what(node)
    except Stop as e:
        i.log(str(e.said))
        why = e.said
    except Exception as e:
        import traceback
        i.log(traceback.format_exc())
        why = Said("an error of this program: {why}", why=str(e) or type(e).__name__)
    else:
        return
    mark(what.__name__, "stopped")
    tell(Said("It could not be done: {why}\n\nWhat happened is in {log}.", why=why, log=i.LOG))


def which():
    """The node that is meant, or None to end."""
    while True:
        i.run("udevadm", "settle")
        before = i.connected()
        found = nodes(i.devices())
        if len(found) == 1:
            return found[0]
        mark("nodes", len(found))
        text = Said("There is more than one Oxhive. Which one? The others are not touched.") if found else Said("No Oxhive was found in the drives. It may be that its drive is not connected, that it does not answer, or that its table of partitions was lost. Connect it, or look at it from the console: lsblk, dmesg.")
        pick = i.menu(text, [*([str(k), Several([short(h.drive) for h in n.halves], " + ")] for k, n in enumerate(found)), ["again", Said("Look again")], ["console", Said("A console that opens nothing")], ["end", Said("End")]], until=lambda: i.connected() != before)
        if pick == "console":
            act(console, None)
        elif pick == "end":
            return None
        elif pick not in ("again", None):
            return found[int(pick)]


def end():
    """What is told to systemd, or None to go back."""
    pick = i.menu(Said("Take out the image before the computer starts again."), [["reboot", Said("Restart")], ["poweroff", Said("Turn off")], ["back", Said("Go back")]])
    return None if pick == "back" else pick


def talk():
    while True:
        node = which()
        if not node:
            if how := end():
                return how
            continue
        act(look, node)
        while True:
            pick = i.menu(Said("{node}\n\nNothing is changed without asking you before.", node=node.text()), [*([k, text] for k, (text, _) in ACTIONS.items()), ["8", Said("End")]])
            if pick == "8":
                break
            # Its drives may be others now.
            node = next((n for n in nodes(i.devices()) if n.id == node.id), None)
            if not node:
                tell(Said("The drives of that node are no longer there."))
                break
            act(ACTIONS[pick][1], node)
        if how := end():
            return how


def main():
    try:
        i.apart()
        i.TITLE = Said("Repair a node of Oxhive")
        # Ctrl+C is of whoever is running at the console, and does not leave a node half open.
        signal.signal(signal.SIGINT, lambda *_: None)
        i.SERIAL = i.by_serial()
        i.show("/dev/ttyS0", f"The questions are {'here' if i.SERIAL else 'on the screen'}, in text\n")
        i.good_language(i.menu("Language / Idioma", list(map(list, i.LANGUAGES.items()))))
        i.use_keyboard(i.menu(Said("Keyboard"), list(map(list, i.KEYBOARDS.items())), i.USUAL[i.LANG]))
        how = talk()
    except Stop as e:
        i.tell(Said("\nOXHIVE-REPAIR stopped: {why}\n", why=e.said))
        return 1
    except Exception:
        import traceback
        i.tell("\nOXHIVE-REPAIR stopped: an error of this program\n" + traceback.format_exc())
        return 1
    subprocess.run(["systemctl", how])
    return 0
