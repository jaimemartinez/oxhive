#!/usr/bin/env python3
"""Installs a node of Oxhive on an empty drive. It runs inside the image, from which it copies the system.

Nothing is written to a drive before everything is known, checked and accepted. When in doubt it stops.

It asks in text by itself, or through a program that only asks and shows (talk.py). What is decided is here."""
import contextlib, dataclasses, errno, glob, hashlib, ipaddress, json, os, re, secrets, shutil, signal, stat, subprocess, sys, termios, time, tomllib, unicodedata

import zones
from spanish import ES

MEDIUM, ANSWERS, TARGET = "/run/live/medium", "OXHIVE", "/target"
GIB = 1 << 30
SMALLEST = 16 * GIB
MIB = 1 << 20
# Of the partition from which each drive starts: the loaders, and some kernels with what they need. The service of the mirror makes
# the same in a new drive (crates/oxhive-mirror/src/other.rs).
START = 1024
LOG = "/run/oxhive-install.log"
LANGUAGES = {"en": "English", "es": "Español"}
LANG = "en"
# Characters of a password.
LEAST = 10


class Said(str):
    """A text in English that can also be said in other languages. What it carries is never read as a template."""

    def __new__(cls, template, **what):
        o = super().__new__(cls, template.format(**what))
        o.template, o.what = template, what
        return o

    def in_(self, lang):
        t = ES.get(self.template, self.template) if lang == "es" else self.template
        return t.format(**{k: v.in_(lang) if hasattr(v, "in_") else v for k, v in self.what.items()})


class Several(str):
    """Several of them, one after another."""

    def __new__(cls, items, between=", "):
        items = list(items)
        o = super().__new__(cls, between.join(items))
        o.items, o.between = items, between
        return o

    def in_(self, lang):
        return self.between.join(t(x, lang) for x in self.items)


class Size(str):
    def __new__(cls, n):
        return super().__new__(cls, f"{n / 1e12:.1f} TB" if n >= 1e12 else f"{n / 1e9:.0f} GB" if n >= 1e9 else f"{n / 1e6:.0f} MB")

    def in_(self, lang):
        return self.replace(".", ",") if lang == "es" else str(self)


def t(text, lang=None):
    return text.in_(lang or LANG) if hasattr(text, "in_") else text


KEYBOARDS = {"us": Said("English (US)"), "gb": Said("English (UK)"), "es": Said("Spanish"), "latam": Said("Spanish (Latin America)"), "de": Said("German"), "fr": Said("French"), "it": Said("Italian"), "pt": Said("Portuguese"), "br": Said("Portuguese (Brazil)")}
# The one that is chosen at first with each language, until somebody chooses another.
USUAL = {"en": "us", "es": "es"}


class Stop(Exception):
    """It cannot go on, and why, for a person."""

    def __init__(self, template, **what):
        self.said = Said(template, **what)
        super().__init__(str(self.said))


# ---- What there is ----


@dataclasses.dataclass(frozen=True)
class Part:
    size: int
    what: str
    label: str = ""


@dataclasses.dataclass(frozen=True)
class Drive:
    path: str
    size: int
    model: str
    serial: str
    bus: str
    # What was found on it, as a person would say it. Empty if there is nothing.
    holds: tuple
    # Why it cannot be chosen.
    refused: str = ""
    # Of what is on it, in order. What is left is free.
    parts: tuple = ()
    # The installer may have started from it: it is not known from where it did.
    doubt: bool = False
    # Bytes that it writes in one step.
    sector: int = 512
    # The name that its maker gave it, different from any other in the world, if it says it.
    world: str = ""

    def asks_for(self):
        """What a person writes to accept that all is lost, or None if nothing would be."""
        return "whole" if self.doubt else None if not self.holds else "serial" if self.serial else "size"

    def text(self):
        return Said("{model}, {size}, serial number {serial}", model=self.model or Said("Unknown maker"), size=Size(self.size), serial=self.serial or Said("not known"))

    def accepts(self, words):
        """Whether somebody looked at it before accepting that what it has is lost."""
        return words.strip() in {"whole": [self.serial], "serial": [self.serial[-4:]], "size": [Size(self.size), Size(self.size).in_("es")], None: [words.strip()]}[self.asks_for()]


@dataclasses.dataclass(frozen=True)
class Card:
    name: str
    mac: str
    # Maker and model, if they are known.
    maker: str
    cable: bool
    # The address that the network gives it now.
    now: str = ""


ENV = {"PATH": "/usr/sbin:/usr/bin:/sbin:/bin", "LC_ALL": "C.UTF-8", "DEBIAN_FRONTEND": "noninteractive", "LVM_SUPPRESS_FD_WARNINGS": "1"}


def run(*a, stdin=None, quiet=False, watch=None):
    """The text that comes in is never written to the log: it can be a password."""
    began = time.monotonic()
    p = subprocess.Popen(a, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, env=ENV)
    while True:
        try:
            out, err = p.communicate(stdin, timeout=0.5 if watch else None)
            break
        except subprocess.TimeoutExpired:
            stdin = None
            watch()
    log("$ " + " ".join(a) + f" -> {p.returncode}, {time.monotonic() - began:.1f} s\n" + (out[-2000:] + err[-2000:] if not quiet else ""))
    if p.returncode:
        raise Stop("{command} failed: {why}", command=os.path.basename(a[0]), why=(err or out).strip()[-300:])
    return out


def log(text):
    with open(LOG, "a") as f:
        f.write(text + "\n")


def tell(text):
    """To every console, because it is not known which one is being looked at."""
    log(text)
    for c in ("/dev/tty1", "/dev/ttyS0"):
        show(c, t(text) + "\n")


def show(console, text):
    try:
        with open(console, "w") as f:
            f.write(text.replace("\n", "\r\n"))
    except OSError:
        pass


NAMED = {"LVM2_member": Said("part of a group of LVM"), "linux_raid_member": Said("part of a RAID"), "zfs_member": Said("part of a pool of ZFS"), "ceph_bluestore": Said("part of the storage of Ceph"), "crypto_LUKS": Said("an encrypted partition"), "swap": "swap", "ntfs": Said("a file system of Windows"), "BitLocker": Said("an encrypted partition of Windows")}


def what(n):
    """What lsblk recognises in a drive or a part of it, or None."""
    kind, label = n.get("fstype"), n.get("label")
    if not kind:
        return None
    text = NAMED.get(kind) or Said("a file system {kind}", kind=kind)
    return Said("{what} called {label!r}", what=text, label=label) if label else text


def parts(node):
    if what(node):
        return (Part(node["size"], what(node), node.get("label") or ""),)
    return tuple(Part(c["size"], what(c) or Said("not recognised"), c.get("label") or "") for c in node.get("children") or [])


def holds(node, blank):
    """What a drive has on it, from what lsblk says of it and its parts."""
    out = []

    def look(n, whole):
        kind = what(n)
        if kind:
            out.append(kind)
        for m in n.get("mountpoints") or []:
            if m:
                out.append(Said("in use at {at}", at=m))
        if not whole and not kind and not n.get("children"):
            out.append(Said("a partition of {size}", size=Size(n["size"])))
        for c in n.get("children") or []:
            look(c, False)

    look(node, True)
    if node.get("pttype") and not node.get("children"):
        out.append(Said("an empty partition table"))
    if not out and blank is False:
        out.append(Said("something that is not recognised"))
    return tuple(dict.fromkeys(out))


def is_blank(path, size):
    """Whether it has only zeros where something would be, or None if it cannot be read. Data without a header would show in the samples."""
    try:
        with open(path, "rb") as f:
            for i in range(65):
                f.seek(max(0, min(size - (1 << 20), i * (size // 64))) // 4096 * 4096)
                if any(f.read(1 << 20)):
                    return False
        return True
    except OSError:
        return None


def tree(node):
    yield node
    for c in node.get("children") or []:
        yield from tree(c)


def judge(node, started_from, blank, uefi=True):
    """`started_from`: the drives that the installer needs. None if that is not known: then a person has to say which one is meant, by its serial number."""
    names = {n["path"] for n in tree(node)}
    mounted = [m for n in tree(node) for m in n.get("mountpoints") or [] if m]
    why = ""
    doubt = started_from is None
    clean = lambda k: re.sub(r"[^\x20-\x7e]", "", str(node.get(k) or "")).strip()
    if not doubt and names & started_from:
        why = Said("the installer started from it, or it has its image or its answers")
    elif doubt and not clean("serial"):
        why = Said("it is not known from which drive the installer started, and this one has no serial number to tell it apart")
    elif node.get("ro"):
        why = Said("it only lets itself be read")
    elif mounted:
        why = Said("it is in use")
    elif blank is None:
        why = Said("it cannot be read: it is failing, or its controller is")
    elif node["size"] < SMALLEST:
        why = Said("it is too small: {size} are needed", size=Size(SMALLEST))
    elif not uefi and node.get("log-sec", 512) != 512:
        why = Said("its sectors are of {size} bytes, and a computer that starts with BIOS cannot start from it. If yours has UEFI, turn it on", size=node["log-sec"])
    on_it = holds(node, blank)
    if doubt:
        on_it = (Said("perhaps the installer itself: it is not known from which drive it started"), *on_it)
    return Drive(node["path"], node["size"], clean("model"), clean("serial"), clean("tran"), on_it, why, parts(node), doubt, node.get("log-sec") or 512, clean("wwn"))


def spare(drive):
    """What is left empty at the end of it, in bytes: two drives that say to be of the same size are not always so, and the one that takes
    the place of another some years later has to fit."""
    return min(drive.size // 100, 8 * GIB)


def half(drives):
    """The size of the partition of the system in each drive, in MiB."""
    d = min(drives, key=lambda d: d.size)
    return (d.size - spare(d)) // MIB - START - 4


def together(a, b):
    """Why those two cannot be a mirror, or nothing."""
    if a.path == b.path or a.world and a.world == b.world or a.serial and a.serial == b.serial:
        return Said("it is the same drive, seen in another way")
    if "usb" in (a.bus, b.bus):
        return Said("a mirror does not use drives connected by USB, which are let go of now and then")
    if a.sector != b.sector:
        return Said("its sectors are of {b} bytes, and those of the other one of {a}: what one writes in one step, the other does not", a=a.sector, b=b.sector)
    return ""


def alike(a, b):
    """Two that somebody put there to be together."""
    return not (a.refused or b.refused or a.doubt or b.doubt or together(a, b)) and a.bus == b.bus and abs(a.size - b.size) * 100 <= max(a.size, b.size)


def unused(a, b):
    """What the larger one has and the mirror cannot use, if it is worth saying."""
    more = abs(a.size - b.size)
    return Size(more) if more * 100 > max(a.size, b.size) else ""


def has_uefi():
    return os.path.isdir("/sys/firmware/efi")


def sources():
    """The devices from which the installer is read, and its answers. None for the one that is not known."""
    def one(at):
        r = subprocess.run(["findmnt", "-nro", "SOURCE", at], stdout=subprocess.PIPE, text=True)
        return os.path.realpath(r.stdout.split()[0]) if r.returncode == 0 and r.stdout.strip() else None
    return one(MEDIUM), one("/run/oxhive-answers")


def has_image(path, name):
    """Whether a disc or a drive has the image whose folder is called so, whatever it is connected to and however it was mounted."""
    try:
        with open(path, "rb") as f:
            f.seek(32768)
            head = f.read(2048)
            if head[:6] != b"\x01CD001":
                return False
            # Where the list of its first folder is, and how long.
            at, size = (int.from_bytes(head[n:n + 4], "little") for n in (158, 166))
            f.seek(at * 2048)
            return name.encode() in f.read(min(size, 1 << 16))
    except OSError:
        return False


def started_from(all_, mounted, answers, name):
    """The devices that the installer needs, by where it reads and also by what they have. None if neither says it."""
    # What is behind a loop is not known from here.
    real = {n["path"] for d in all_ if d["type"] != "loop" for n in tree(d)}
    same = {p for p in real if has_image(p, name)} | ({mounted} & real)
    return same | {answers} if same else None


def connected():
    """The drives by their name and size, without touching them: to know if one came or went."""
    out = {}
    for name in os.listdir("/sys/block"):
        if not name.startswith(("loop", "ram", "zram", "dm-", "nbd", "sr", "fd")):
            with contextlib.suppress(OSError), open(f"/sys/block/{name}/size") as f:
                out[name] = f.read().strip()
    return out


def devices(*which):
    """What lsblk knows of each drive, with its partitions inside of it: it only does that when NAME is asked for too. Otherwise they come beside it."""
    return json.loads(run("lsblk", "-Jbo", "NAME,PATH,SIZE,MODEL,SERIAL,TRAN,TYPE,RO,FSTYPE,LABEL,PTTYPE,MOUNTPOINTS,LOG-SEC,WWN", *which, quiet=True))["blockdevices"]


def drives():
    run("udevadm", "settle")
    all_ = devices()
    started = started_from(all_, *sources(), medium())
    if started is None:
        log("it is not known from which drive the installer started")
    # Linux gives the names as they answer, each time in another order.
    all_.sort(key=lambda d: tuple(d[k] or "" for k in ("tran", "model", "serial", "path")))
    return [judge(d, started, is_blank(d["path"], d["size"]), has_uefi()) for d in all_ if d["type"] == "disk" and d["size"] and not re.match(r"/dev/(zram|nbd|ram|fd)", d["path"])]


def cards():
    out = []
    for name in sorted(os.listdir("/sys/class/net")):
        at = f"/sys/class/net/{name}"
        if not os.path.exists(f"{at}/device"):
            continue
        read = lambda f: open(f"{at}/{f}").read().strip()
        try:
            subprocess.run(["ip", "link", "set", name, "up"])
            cable = read("carrier") == "1"
        except OSError:
            cable = False
        known = dict(l.split("=", 1) for l in subprocess.run(["udevadm", "info", "-q", "property", at], stdout=subprocess.PIPE, text=True).stdout.splitlines() if "=" in l)
        maker = " ".join(filter(None, (known.get(f"ID_{k}_FROM_DATABASE") for k in ("VENDOR", "MODEL"))))
        try:
            now = [a["local"] for i in json.loads(run("ip", "-j", "-4", "addr", "show", "dev", name, "scope", "global", quiet=True)) for a in i.get("addr_info", [])]
        except (Stop, ValueError):
            now = []
        out.append(Card(name, read("address").lower(), maker, cable, now[0] if now else ""))
    return out


def listen_to_network():
    """Asks the network for an address, only to say which one it gives. It is not kept in the node."""
    os.makedirs("/run/systemd/network", exist_ok=True)
    with open("/run/systemd/network/80-oxhive-install.network", "w") as f:
        f.write("[Match]\nType=ether\n\n[Network]\nDHCP=ipv4\n" + BY_MAC)
    subprocess.run(["networkctl", "reload"], stderr=subprocess.DEVNULL)


# So that the network knows the installer and the node as the same one, and gives them the same address if it can.
BY_MAC = "\n[DHCPv4]\nClientIdentifier=mac\n"


# ---- What is wanted ----


@dataclasses.dataclass
class Plan:
    name: str
    keyboard: str
    zone: str
    # One, or the two of a mirror.
    drives: tuple
    mac: str
    address: str  # "dhcp" or with its prefix
    gateway: str
    dns: list
    password: str = dataclasses.field(default="", repr=False)
    password_hash: str = dataclasses.field(default="", repr=False)
    root_hash: str = dataclasses.field(default="", repr=False)
    reboot: bool = True

    def net(self):
        if self.address == "dhcp":
            return Said("the address that the network gives (DHCP)")
        return Said("{address}, gateway {gateway}, DNS {dns}", address=self.address, gateway=self.gateway or Said("none"), dns=", ".join(self.dns) or Said("none"))

    def place(self):
        name, (_, far) = zones.name(self.zone, LANG), zones.hour(self.zone)
        return "UTC" if self.zone == zones.UTC else f"{name} ({self.zone}, {far})"

    def text(self):
        def one(d):
            on = Several([Said("    - {what}", what=h) for h in d.holds] or [Said("    nothing")], "\n")
            return Said("  {drive}\n  On it now:\n{on}", drive=d.text(), on=on)
        what = dict(name=self.name, keyboard=KEYBOARDS[self.keyboard], zone=plain(self.place()), mac=self.mac, net=self.net(), drives=Several(map(one, self.drives), "\n"))
        if len(self.drives) > 1:
            return Said("Name: {name}\nKeyboard: {keyboard}\nTime zone: {zone}\nNetwork: card {mac}, {net}\n\nThese TWO drives will be ERASED, and both will have the same:\n{drives}\n\nThe other drives are not touched.", **what)
        return Said("Name: {name}\nKeyboard: {keyboard}\nTime zone: {zone}\nNetwork: card {mac}, {net}\n\nThis drive will be ERASED:\n{drives}\n\nThe other drives are not touched.", **what)


def good_name(v):
    if not re.fullmatch(r"[a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?", v):
        raise Stop("{name!r} cannot be the name of a node: lowercase letters, digits and hyphens, up to 63", name=v)
    return v


def good_zone(v):
    if not zones.known(v):
        raise Stop("The time zone {zone!r} is not known: write it like Europe/Madrid, or UTC", zone=v)
    return v


def plain(text):
    """With the signs that the font of a plain console has."""
    def one(c):
        try:
            c.encode("cp437")
            return c
        except UnicodeEncodeError:
            return "".join(x for x in unicodedata.normalize("NFD", c) if x.isascii()) or "?"
    return "".join(map(one, text))


def good_password(v):
    if len(v) < LEAST:
        raise Stop("At least 10 characters")
    # A line more would be another order for whoever reads it.
    if len(v) > 256 or not v.isprintable():
        raise Stop("The password has something that cannot be written with a keyboard, or is too long")
    return v


def good_network(address, gateway, dns):
    def bad(template, **what):
        raise Stop("The network is not right: {why}", why=Said(template, **what))

    def one(v):
        try:
            return ipaddress.ip_address(v)
        except ValueError:
            bad("{value!r} is not an address", value=v)

    if address == "dhcp":
        if gateway or dns:
            bad("with dhcp there is no gateway or DNS to give")
        return
    if "/" not in address:
        one(address)
        bad("the address lacks its prefix, such as /24")
    try:
        own = ipaddress.ip_interface(address)
    except ValueError:
        bad("{value!r} is not an address", value=address)
    if own.network.num_addresses > 2 and own.ip in (own.network.network_address, own.network.broadcast_address):
        bad("{address} is the address of the whole network", address=str(own.ip))
    if gateway and (one(gateway) not in own.network or one(gateway) == own.ip):
        bad("the gateway {gateway} is not in the network of {address}", gateway=gateway, address=address)
    for d in dns:
        one(d)


def from_file(text, drives, cards):
    """Every answer has to be there, be understood, and fit what there is."""
    try:
        a = tomllib.loads(text)
    except tomllib.TOMLDecodeError as e:
        raise Stop("The file of answers is not understood: {why}", why=str(e)) from None

    def take(table, key, kind, *default):
        if key not in table:
            if default:
                return default[0]
            raise Stop("The file of answers lacks {key!r}", key=key)
        v = table.pop(key)
        if type(v) is not kind:
            raise Stop("{key!r} has to be a {kind}", key=key, kind={str: Said("text"), bool: Said("yes or no (true, false)"), list: Said("list"), dict: Said("table")}[kind])
        return v

    net = take(a, "network", dict)
    name, keyboard = good_name(take(a, "name", str)), take(a, "keyboard", str, "us")
    language, zone = take(a, "language", str, "en"), take(a, "timezone", str)
    hash_, wanted, erase = take(a, "password_hash", str), take(a, "drives", list), take(a, "erase", bool, False)
    after, root = take(a, "after", str, "reboot"), take(a, "root_password_hash", str, "")
    mac, address = take(net, "mac", str, "").lower(), take(net, "address", str)
    gateway, dns = take(net, "gateway", str, ""), take(net, "dns", list, [])
    if a or net:
        raise Stop("The file of answers has something that is not known: {what}", what=", ".join([*a, *(f"network.{k}" for k in net)]))
    good_language(language)
    if not re.fullmatch(r"\$argon2id\$v=19\$m=\d+,t=\d+,p=\d+\$[A-Za-z0-9+/]+\$[A-Za-z0-9+/]+", hash_):
        raise Stop("password_hash is not the hash of a password: make it with `oxhive-vm hash-password`")
    if root and not re.fullmatch(r"\$(y|6)\$[!-9;-~]+\$[./0-9A-Za-z]{43,}", root):
        raise Stop("root_password_hash is not the hash of a password: make it with `mkpasswd`")
    if keyboard not in KEYBOARDS:
        raise Stop("The keyboard {keyboard!r} is not known: {known}", keyboard=keyboard, known=", ".join(KEYBOARDS))
    good_zone(zone)
    if after not in ("reboot", "poweroff"):
        raise Stop("'after' is reboot or poweroff")
    if not all(isinstance(d, str) for d in dns):
        raise Stop("'dns' is a list of addresses")
    good_network(address, gateway, dns)
    if not mac:
        with_cable = [c for c in cards if c.cable] or cards
        if len(with_cable) != 1:
            raise Stop("There is not exactly one network card with a cable: say which one with network.mac")
        mac = with_cable[0].mac
    elif mac not in [c.mac for c in cards]:
        raise Stop("There is no network card {mac}. There are: {known}", mac=mac, known=", ".join(c.mac for c in cards) or Said("none"))
    if len(wanted) not in (1, 2) or not all(isinstance(w, str) and w for w in wanted):
        raise Stop("'drives' has to have the serial number of one drive, or of two for a mirror")
    if len(set(wanted)) != len(wanted):
        raise Stop("'drives' says the same drive twice")
    return Plan(name, keyboard, zone, pair([chosen(drives, w, erase) for w in wanted]), mac, address, gateway, dns, password_hash=hash_, root_hash=root, reboot=after == "reboot")


def good_language(v):
    global LANG
    if v not in LANGUAGES:
        raise Stop("The language {language!r} is not known: {known}", language=v, known=", ".join(LANGUAGES))
    LANG = v


def named(text, look, patience=60):
    """The drives, once the one that the answers name is there: the controllers of servers look for theirs while the system goes on."""
    try:
        wanted = set(map(str, tomllib.loads(text).get("drives", [])))
    except (tomllib.TOMLDecodeError, TypeError):
        wanted = set()
    end = time.monotonic() + patience
    while True:
        found = look()
        if wanted <= {d.serial for d in found} or time.monotonic() > end:
            return found
        time.sleep(2)


def pair(drives):
    """One drive, or two that can be a mirror."""
    if len(drives) > 1 and (why := together(*drives)):
        raise Stop("The drives {a} and {b} cannot be a mirror: {why}", a=drives[0].serial or drives[0].path, b=drives[1].serial or drives[1].path, why=why)
    return tuple(drives)


def chosen(drives, serial, erase):
    same = [d for d in drives if d.serial == serial]
    if not same:
        raise Stop("There is no drive with the serial number {serial}. There are: {known}", serial=serial, known=Several(d.serial or Said("(not known)") for d in drives) if drives else Said("none"))
    if len(same) > 1:
        raise Stop("There are {n} drives with the serial number {serial}, and it is not known which one is meant", n=len(same), serial=serial)
    d = same[0]
    if d.refused:
        raise Stop("The drive {serial} cannot be used: {why}", serial=serial, why=d.refused)
    if d.holds and not erase:
        raise Stop("The drive {serial} is not empty: it has {what}. `erase = true` accepts losing it", serial=serial, what=Several(d.holds))
    return d


# ---- Questions, in text ----


# Whether the questions themselves go by the first serial port.
SERIAL = False
# Of each question that does not say another one. repair.py has its own.
TITLE = Said("Install Oxhive")


def asks(what):
    """Whoever looks by the serial port knows which question is on the screen. Only the question, never an answer."""
    if not SERIAL:
        show("/dev/ttyS0", f"asks: {what}\n")


def ask(kind, text, *more, title=None, height=20, width=76, first=(), yes=Said("Ok"), no=Said("Cancel"), until=None):
    """`until` takes the question away when it is true, and then there is no answer: None."""
    asks(t(text).split("\n")[0])
    buttons = ["--yes-button", t(yes), "--no-button", t(no)] if kind == "--yesno" else ["--ok-button", t(yes), "--cancel-button", t(no)]
    # Taken away, it does not leave the console as it was.
    before = termios.tcgetattr(0) if until and os.isatty(0) else None
    p = subprocess.Popen(["whiptail", "--title", t(title or TITLE), "--backtitle", "Oxhive", *buttons, *first, kind, t(text), str(height), str(width), *more], stderr=subprocess.PIPE, text=True)
    while True:
        try:
            said = p.communicate(timeout=2 if until else None)[1]
            return p.returncode == 0, said.strip()
        except subprocess.TimeoutExpired:
            if until():
                break
    p.terminate()
    p.communicate()
    if before:
        termios.tcsetattr(0, termios.TCSAFLUSH, before)
    return None, ""


def menu(text, rows, first=None, until=None):
    """None if it was taken away."""
    while True:
        ok, v = ask("--menu", text, str(min(9, len(rows))), *[t(x) for r in rows for x in r], first=["--nocancel", *(["--default-item", first] if first else [])], until=until)
        if ok is None:
            return None
        if ok:
            return v


def line(text, value="", check=lambda v: v, secret=False):
    while True:
        ok, v = ask("--passwordbox" if secret else "--inputbox", text, value, first=["--nocancel"])
        if not ok:
            continue
        try:
            return check(v)
        except Stop as e:
            ask("--msgbox", e.said, height=10)
            value = "" if secret else v


def accepted(d):
    """Whether a person accepts that what it has is lost."""
    if not d.holds:
        return True
    sizes = [Said("  - {what}", what=h) for h in d.holds[:8]]
    ok, v = ask("--inputbox", Said("{drive}\n\nIt is NOT empty. On it now:\n{what}\n\nAll of it will be lost. To accept, write {key}:", drive=d.text(), what=Several(sizes, "\n"), key={"whole": Said("all of its serial number"), "serial": Said("the last four characters of its serial number"), "size": Said("its size, as above")}[d.asks_for()]), "")
    if ok and d.accepts(v):
        return True
    ask("--msgbox", Said("That is not it. Nothing was erased."), height=8)
    return False


def row(d):
    return Said("{drive} [NOT EMPTY]", drive=d.text()) if d.holds else d.text()


def ask_drives():
    while True:
        # Before looking at them: one that comes meanwhile is a change too.
        before = connected()
        changed = lambda: connected() != before
        all_ = drives()
        can = [d for d in all_ if not d.refused]
        cannot = Several([Said("\nCannot be used: {drive}: {why}", drive=d.text(), why=d.refused) for d in all_ if d.refused], "")
        if not can:
            ask("--msgbox", Said("There is no drive where Oxhive can be installed.{cannot}\n\nConnect one and go on to look again.", cannot=cannot), until=changed)
            continue
        two = Said("\nWith two alike a mirror is recommended: the second one is asked for next.") if any(alike(a, b) for a in can for b in can if a is not b) else ""
        pick = menu(Said("Which drive? It will be erased. None is chosen for you.{two}{cannot}", two=two, cannot=cannot), [["again", Said("Look again")], *([str(i), row(d)] for i, d in enumerate(can))], until=changed)
        if pick in ("again", None):
            continue
        d = can[int(pick)]
        if not accepted(d):
            continue
        others = [o for o in can if o is not d]
        if not others:
            return (d,)
        why = Several([Said("\nCannot go with it: {drive}: {why}", drive=o.text(), why=together(d, o)) for o in others if together(d, o)], "")

        def said(o):
            if alike(d, o):
                return Said("{drive} (recommended)", drive=row(o))
            if more := unused(d, o):
                return Said("{drive} ({more} of the larger one are not used)", drive=row(o), more=more)
            return row(o)
        pick = menu(Said("A second drive, as a mirror? Both have the same, so the node goes on if one of them fails. It will be erased too.{why}", why=why),
            [["again", Said("Look again")], ["one", Said("No: only one drive. If it fails, the node is lost")], *([str(i), said(o)] for i, o in enumerate(others) if not together(d, o))], until=changed)
        if pick == "one":
            return (d,)
        if pick in ("again", None):
            continue
        if accepted(others[int(pick)]):
            return (d, others[int(pick)])


def use_keyboard(keyboard):
    if keyboard not in KEYBOARDS:
        raise Stop("The keyboard {keyboard!r} is not known: {known}", keyboard=keyboard, known=", ".join(KEYBOARDS))
    # Debian has no list of keyboards for `loadkeys`: they are made from the ones that the node will use, in the same way.
    made = subprocess.run(["ckbcomp", "-model", "pc105", "-layout", keyboard], stdout=subprocess.PIPE, stderr=subprocess.DEVNULL).stdout
    put = subprocess.run(["loadkeys"], input=made, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)
    if put.returncode or not made:
        log(f"the keyboard {keyboard} was not put: {put.stderr.decode(errors='replace').strip()[-300:]}")


def ask_zone(keyboard):
    """The likely places, and any other by its name. The menu begins at one only if there is no doubt."""
    rows = lambda found: [[z, " ".join((plain(shown), *zones.hour(z)[:1 if z == zones.UTC else 2]))] for z, shown in found]
    found, sure = zones.likely(keyboard, LANG), zones.ONLY.get(keyboard)
    while True:
        v = menu(Said("Time zone. The automatic backups begin at their hour in this place."), [["other", Said("Another place: write a city or a country")], *rows(found)], sure or "other")
        if v != "other":
            return good_zone(v)
        found = zones.find(line(Said("City or country")), LANG)
        sure = found[0][0] if len(found) == 1 else None
        if not found:
            ask("--msgbox", NOT_FOUND, height=8)
            found = zones.likely(keyboard, LANG)


NOT_FOUND = Said("Not found. Try a larger city nearby, or the country")


def network_cards():
    found = sorted(cards(), key=lambda c: not c.cable)
    if not found:
        raise Stop("There is no network card that this system knows. Some need firmware that is not in this image")
    return found


def from_person():
    good_language(menu("Language / Idioma", list(map(list, LANGUAGES.items()))))
    keyboard = menu(Said("Keyboard"), list(map(list, KEYBOARDS.items())), USUAL[LANG])
    use_keyboard(keyboard)
    zone = ask_zone(keyboard)
    while True:
        chosen_ = ask_drives()
        found = network_cards()
        mac = menu(Said("Network card"), [[c.mac, t(Said("{card}, with a cable", card=c.name) if c.cable else Said("{card}, WITHOUT a cable", card=c.name)) + (f": {c.maker[:32]}" if c.maker else "")] for c in found])
        now = next(c.now for c in found if c.mac == mac)
        address, gateway, dns = "dhcp", "", []
        if menu(Said("Address of the node"), [["dhcp", Said("The one that the network gives (DHCP), now {address}", address=now) if now else Said("The one that the network gives (DHCP)")], ["fixed", Said("A fixed one")]]) == "fixed":
            def net(v):
                p = v.split()
                if len(p) < 2:
                    raise Stop("Write the address with its prefix, the gateway and the DNS servers, with spaces between them")
                good_network(p[0], p[1], p[2:])
                return p
            address, gateway, *dns = line(Said("Address with its prefix, gateway and DNS servers, with spaces between them.\nFor example: 192.0.2.10/24 192.0.2.1 192.0.2.53"), check=net)
        name = line(Said("Name of the node"), proposed(mac), good_name)
        while True:
            password = line(Said("Password of the administrator: `admin` on the page, and `root` on this console.\nAt least 10 characters."), check=good_password, secret=True)
            if line(Said("The same password again"), secret=True) == password:
                break
            ask("--msgbox", Said("They are not the same."), height=8)
        plan = Plan(name, keyboard, zone, chosen_, mac, address, gateway, dns, password=password)
        if ask("--yesno", plan.text(), title=Said("Nothing has been written yet"), first=["--defaultno"], yes=Said("Erase and install"), no=Said("Start again"), height=24)[0]:
            return plan


def proposed(mac):
    return "oxhive-" + mac.replace(":", "")[-4:]


# ---- Installing ----


def part(drive, n):
    return f"{drive}p{n}" if drive[-1].isdigit() else f"{drive}{n}"


def write(path, text, mode=0o644):
    path = TARGET + path
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "w") as f:
        os.fchmod(f.fileno(), mode)
        f.write(text)


def inside(*a, **k):
    return run("chroot", TARGET, *a, **k)


def network(plan):
    out = f"[Match]\nPermanentMACAddress={plan.mac}\nType=ether\n\n[Network]\n"
    if plan.address == "dhcp":
        return out + "DHCP=yes\n" + BY_MAC
    return out + f"Address={plan.address}\n" + (f"Gateway={plan.gateway}\n" if plan.gateway else "") + "".join(f"DNS={d}\n" for d in plan.dns)


STEPS = {"prepare": Said("Erasing and preparing the drive"), "copy": Said("Copying the system"), "check": Said("Checking what was written"), "setup": Said("Setting it up"), "start": Said("Making it able to start")}


def in_text():
    """Shows the steps on the consoles, and how far each one is on that of the screen."""
    last = [None, -1]

    def step(name, done=None, of=None):
        if name != last[0]:
            last[:] = name, -1
            tell(STEPS[name])
        if of and done * 20 // of > last[1]:
            last[1] = done * 20 // of
            show("/dev/tty1", t(Said("  {done} of {of} MB", done=done >> 20, of=of >> 20)) + "\r" + ("\n" if done >= of else ""))
    return step


def apart():
    """What is mounted from here on is only of the installer. If not, every service with a view of its own of the file systems, as
    udevd has, gets a copy of it that is still there when this one is taken away: the drive would be in use until that service ends."""
    os.unshare(os.CLONE_NEWNS)
    run("mount", "--make-rslave", "/")


def lend(target):
    """What the programs of the new system need of this one."""
    for m in ("dev", "proc", "sys", "run"):
        run("mount", "--rbind", f"/{m}", f"{target}/{m}")
        run("mount", "--make-rslave", f"{target}/{m}")


def processes():
    for p in sorted((int(p) for p in os.listdir("/proc") if p.isdigit()), key=int):
        if p != os.getpid():
            yield p, f"/proc/{p}"


def called(p):
    try:
        with open(f"/proc/{p}/comm") as f:
            return f"{f.read().strip()} ({p})"
    except OSError:
        return str(p)


def link(path):
    try:
        return os.readlink(path)
    except OSError:
        return ""


def within(target):
    """The processes that are inside: {pid: whether it is one of those that were started there}."""
    out, under = {}, lambda x: x == target or x.startswith(target + "/")
    for p, at in processes():
        if under(link(f"{at}/root")):
            out[p] = True
            continue
        try:
            files = os.listdir(f"{at}/fd")
        except OSError:
            files = []
        if any(under(link(f"{at}/{x}")) for x in ("cwd", "exe", *(f"fd/{n}" for n in files))):
            out[p] = False
    return out


def holding(device):
    """Who still has that device mounted, one for each view of the file systems."""
    n, seen, out = os.stat(device).st_rdev, set(), []
    number = f"{os.major(n)}:{os.minor(n)}"
    for p, at in processes():
        view = link(f"{at}/ns/mnt")
        if not view or view in seen:
            continue
        seen.add(view)
        try:
            with open(f"{at}/mountinfo") as f:
                if any(l.split()[2] == number for l in f):
                    out.append(called(p))
        except OSError:
            pass
    return out


def in_use(device, who):
    return Stop("What was written to the drive could not be read again to check it, because {who} still had {device} in use. It is a fault of this installer, not of the drive: this node may not start, so install it again", who=", ".join(who) or Said("something that was not found"), device=device)


def leave(target, devices):
    """Takes the new system away, whole, so that it can be read again from the drive. What was started inside ends."""
    end = time.time() + 5
    for how in (signal.SIGTERM, signal.SIGKILL):
        while ours := [p for p, inside_ in within(target).items() if inside_]:
            for p in ours:
                log(f"it was left running: {called(p)}")
                with contextlib.suppress(ProcessLookupError):
                    os.kill(p, how)
            time.sleep(0.2)
            if time.time() > end:
                break
        end = time.time() + 5
    who = [called(p) for p in within(target)]
    try:
        run("umount", "-R", target)
    except Stop:
        raise in_use(target, who) from None
    for d in devices:
        if who := holding(d):
            raise in_use(d, who)


def used(path):
    v = os.statvfs(path)
    return (v.f_blocks - v.f_bfree) * v.f_frsize


def forget():
    """What is in memory, so that it is read from the drive."""
    os.sync()
    with open("/proc/sys/vm/drop_caches", "w") as f:
        f.write("3")


def attributes(path):
    """What a file has besides its content, such as the capabilities of a program."""
    try:
        return {n: os.getxattr(path, n, follow_symlinks=False) for n in os.listxattr(path, follow_symlinks=False)}
    except OSError as e:
        # An image where no file has any says that it does not know what they are.
        if e.errno != errno.ENOTSUP:
            raise
        return {}


def compare(source, target, step, forget=forget):
    """Everything that was copied, read again from the drive and not from the memory."""
    forget()

    def of(root, path, what, *a):
        """Which of the two could not be read is not the same for whoever has to change one."""
        try:
            return what(*a)
        except OSError as e:
            if root == source:
                raise Stop("What this installer started from cannot be read: {path}: {why}. It may be damaged, so this drive was left without a system", path=path, why=str(e)) from None
            raise Stop("The drive did not keep what was written to it: {path}: {why}", path=path, why=str(e)) from None

    def unread(e):
        of(source, (e.filename or source)[len(source):], raising, e)

    def raising(e):
        raise e

    all_ = []
    for at, folders, files in os.walk(source, onerror=unread):
        for n in folders + files:
            path = os.path.join(at, n)[len(source):]
            all_.append((path, of(source, path, os.lstat, source + path)))
    total, done = sum(s.st_size for _, s in all_ if stat.S_ISREG(s.st_mode)), 0
    step("check", 0, total)
    for path, a in all_:
        ours, its = source + path, target + path

        def bad():
            raise Stop("The drive did not keep what was written to it: {path} is not the same. It may be failing", path=path)

        def both(what):
            return of(source, path, what, ours), of(target, path, what, its)

        b = of(target, path, os.lstat, its)
        if (a.st_mode, a.st_uid, a.st_gid) != (b.st_mode, b.st_uid, b.st_gid):
            bad()
        if stat.S_ISLNK(a.st_mode):
            x, y = both(os.readlink)
            if x != y:
                bad()
        if stat.S_ISREG(a.st_mode):
            x, y = both(attributes)
            if x != y:
                bad()
            f, g = both(lambda p: open(p, "rb"))
            with f, g:
                while True:
                    x, y = of(source, path, f.read, 1 << 20), of(target, path, g.read, 1 << 20)
                    if x != y:
                        bad()
                    if not x:
                        break
                    done += len(x)
                    step("check", done, total)


def keeps(path, size, forget=forget):
    """Some drives say that they are larger than they are, and lose what is written beyond, or put it over what was before.
    A mark of its own in many places, and all of them read when the last one is written."""
    block, own = 4096, secrets.token_bytes(16)
    mark = lambda at: hashlib.sha512(own + at.to_bytes(8, "big")).digest() * (block // 64)
    # What they really have is usually a power of two.
    places = sorted({at // block * block for at in [k * (size // 64) for k in range(64)] + [1 << k for k in range(26, 63)] + [size - block] if at <= size - block})
    at = 0
    try:
        with open(path, "r+b", buffering=0) as f:
            for at in places:
                f.seek(at)
                f.write(mark(at))
            os.fsync(f.fileno())
        forget()
        with open(path, "rb", buffering=0) as f:
            for at in places:
                f.seek(at)
                if f.read(block) != mark(at):
                    raise Stop("The drive says that it has {size}, but it did not keep what was written {at} from its beginning. It is failing, or it is smaller than it says", size=Size(size), at=Size(at))
    except OSError as e:
        raise Stop("The drive cannot be written or read {at} from its beginning: {why}", at=Size(at), why=e.strerror) from None


# What is made in the drive after comparing what was copied.
MADE = ("boot", "etc", "var/lib/dpkg", "var/lib/oxhive")


def digests(root, folders=MADE):
    """What each file is, by its path."""
    out = {}

    def raising(e):
        raise e

    for folder in folders:
        for at, _, files in os.walk(f"{root}/{folder}", onerror=raising):
            for n in files:
                p = os.path.join(at, n)
                if os.path.islink(p):
                    out[p[len(root):]] = os.readlink(p)
                elif os.path.isfile(p):
                    with open(p, "rb") as f:
                        out[p[len(root):]] = hashlib.file_digest(f, "sha256").hexdigest()
    return out


def same_as(before, now):
    """`now()` reads it again from the drive."""
    try:
        after = now()
    except OSError as e:
        raise Stop("The drive did not keep what was written to it: {path}: {why}", path=e.filename or "?", why=e.strerror or str(e)) from None
    for p in sorted(before.keys() | after.keys()):
        if before.get(p) != after.get(p):
            raise Stop("The drive did not keep what was written to it: {path} is not the same. It may be failing", path=p)


def kernel(source, target, forget=forget):
    """It is in the image only once, outside of the system, with what it starts with."""
    try:
        names = sorted(os.listdir(source))
        if [n.split("-")[0] for n in names] != ["initrd.img", "vmlinuz"]:
            raise OSError(errno.ENOENT, os.strerror(errno.ENOENT))
        for n in names:
            with open(f"{source}/{n}", "rb") as f:
                what, mode = f.read(), stat.S_IMODE(os.fstat(f.fileno()).st_mode)
            its = f"{target}/{n}"
            try:
                with open(its, "wb") as f:
                    f.write(what)
                # As it is in the image, only to compare it.
                os.chmod(its, mode)
            except OSError as e:
                raise Stop("The drive did not keep what was written to it: {path}: {why}", path=its, why=str(e)) from None
    except OSError as e:
        raise Stop("What this installer started from cannot be read: {path}: {why}. It may be damaged, so this drive was left without a system", path=source, why=str(e)) from None
    compare(source, target, lambda *_: None, forget)
    for n in names:
        os.chmod(f"{target}/{n}", 0o644)


MIRROR = "/dev/md0"


def make_mirror(halves):
    """Puts the system on a mirror, also with one drive: then it has one half, and the second can come later without moving anything.
    Returns its identity."""
    two = len(halves) > 1
    run("mdadm", "--create", MIRROR, "--run", "--level=1", f"--raid-devices={len(halves)}", "--metadata=1.2", "--homehost=any", "--name=oxhive",
        # With the map of what is being written, after a power cut only that is compared, and not everything.
        *(["--bitmap=internal"] if two else ["--bitmap=none", "--force"]), *halves)
    if two:
        # Making both halves the same takes hours, and would fight with the installation for the drives. It begins in the node.
        with open(f"/sys/block/{os.path.basename(MIRROR)}/md/sync_action", "w") as f:
            f.write("frozen")
    said = dict(l.split("=", 1) for l in run("mdadm", "--detail", "--export", MIRROR).splitlines() if "=" in l)
    return said["MD_UUID"]


def let_go(d):
    """The mirror of an installation before this one, if something put it together. The partitions stay in use while it runs."""
    disk = os.path.basename(d.path)
    for at in glob.glob(f"/sys/block/{disk}/holders/md*") + glob.glob(f"/sys/block/{disk}/{disk}*/holders/md*"):
        name = "/dev/" + os.path.basename(at)
        if os.path.exists(f"/sys/class/block/{os.path.basename(at)}/md"):
            log(f"{name} was running on {d.path}")
            run("mdadm", "--stop", name)


def put_away(group):
    """What was made is closed, so that nobody has it open when it is read again."""
    subprocess.run(["vgchange", "-an", group], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    end = time.monotonic() + 20
    while True:
        try:
            return run("mdadm", "--stop", MIRROR)
        except Stop:
            if time.monotonic() > end:
                raise
            time.sleep(1)


def install(plan, step):
    """`step(name, done, of)` hears how it goes, in bytes when they are known."""
    # It is looked at again: between the question and now, somebody can have changed a cable.
    now = drives()
    if any(d not in now for d in plan.drives):
        raise Stop("The drive that was chosen is not the same as before, or what is on it has changed. Nothing was erased")
    pair(plan.drives)
    image = f"{MEDIUM}/{medium()}"
    # What the packages run after a change of the kernel has nothing to do yet.
    open("/run/oxhive-installing", "w").close()
    log(plan.text())
    step("prepare")
    for d in plan.drives:
        let_go(d)
        for p in sorted((x["path"] for x in tree(devices(d.path)[0]) if x["path"].startswith(d.path)), reverse=True):
            run("wipefs", "-af", p)
        run("sgdisk", "--zap-all", d.path)
        keeps(d.path, d.size)
    size = half(plan.drives)
    for d in plan.drives:
        # Both ways of starting, so that the drive can go to another computer.
        run("sgdisk", "-n1:0:+1M", "-t1:ef02", f"-n2:0:+{START}M", "-t2:ef00", f"-n3:0:+{size}M", "-t3:fd00", d.path)
        run("partprobe", d.path)
    run("udevadm", "settle")
    halves = [part(d.path, 3) for d in plan.drives]
    for d in plan.drives:
        for n in (2, 3):
            run("wipefs", "-af", part(d.path, n))
        run("mkfs.vfat", "-F32", "-n", "OXHIVE-EFI", part(d.path, 2))
    mirror = make_mirror(halves)
    # Of its own, or it would clash with the one of another drive that was installed so.
    group = "oxhive" + secrets.token_hex(3)
    run("pvcreate", "-ffy", MIRROR)
    run("vgcreate", group, MIRROR)
    system = min(32 * GIB, size * MIB // 3)
    run("lvcreate", "-y", "-Wy", "-n", "system", "-L", f"{system >> 20}M", group)
    run("lvcreate", "-y", "-Wy", "-n", "data", "-l", "100%FREE", group)
    for v in ("system", "data"):
        run("mkfs.ext4", "-qF", "-L", f"oxhive-{v}", f"/dev/{group}/{v}")
    os.makedirs(TARGET, exist_ok=True)
    run("mount", f"/dev/{group}/system", TARGET)
    with open(f"{image}/size") as f:
        whole = int(f.read())
    before = used(TARGET)
    # What the file system takes for itself is not known before: it never says more than there is.
    copied = lambda: step("copy", min(max(used(TARGET) - before, 0), whole), whole)
    copied()
    run("unsquashfs", "-f", "-n", "-d", TARGET, f"{image}/filesystem.squashfs", quiet=True, watch=copied)
    step("copy", whole, whole)
    source = "/run/oxhive-image"
    os.makedirs(source, exist_ok=True)
    run("mount", "-t", "squashfs", "-o", "ro,loop", f"{image}/filesystem.squashfs", source)
    compare(source, TARGET, step)
    run("umount", source)
    kernel(f"{image}/boot", f"{TARGET}/boot")
    data = f"{TARGET}/var/lib/oxhive"
    os.makedirs(data, exist_ok=True)
    # If one day the volume is not there, the node starts without it, and nobody, not even root, writes below.
    run("chattr", "+i", data)
    run("mount", f"/dev/{group}/data", data)
    inside("chown", "oxhive:oxhive", "/var/lib/oxhive")
    os.chmod(data, 0o700)
    shutil.rmtree(f"{data}/lost+found", ignore_errors=True)
    lend(TARGET)

    step("setup")
    uuid = lambda dev: run("blkid", "-s", "UUID", "-o", "value", dev).strip()
    write("/etc/fstab", f"UUID={uuid(f'/dev/{group}/system')} / ext4 errors=remount-ro 0 1\nUUID={uuid(f'/dev/{group}/data')} /var/lib/oxhive ext4 defaults,nofail 0 2\n")
    # The usual tools would start with the first half that they see, and it can be the old one.
    # And any other mirror only if it is written there: the disk of a machine can be half of one of its own, and it is not for the node to start it.
    write("/etc/mdadm/mdadm.conf", f"# The mirror of the system is put together by oxhive-mirror, which looks first at which half is the good one.\nARRAY <ignore> UUID={mirror}\n"
          "# No other starts by itself, because the disks of the machines can have mirrors of their own. One of the node goes below,\n# with the line that this writes: mdadm --detail --brief /dev/md/NAME\nAUTO -all\n")
    write("/etc/oxhive/mirror.json", json.dumps({"mirror": mirror}) + "\n")
    write("/etc/hostname", plan.name + "\n")
    write("/etc/hosts", f"127.0.0.1 localhost\n127.0.1.1 {plan.name}\n::1 localhost ip6-localhost ip6-loopback\n")
    write("/etc/systemd/network/10-oxhive.network", network(plan))
    write("/etc/default/keyboard", f'XKBMODEL="pc105"\nXKBLAYOUT="{plan.keyboard}"\nXKBVARIANT=""\nXKBOPTIONS=""\nBACKSPACE="guess"\n')
    # As systemd leaves it. The hours of the backups are read from this link.
    at = f"{TARGET}/etc/localtime"
    if os.path.lexists(at):
        os.remove(at)
    os.symlink("/usr/share/zoneinfo/" + ("Etc/UTC" if plan.zone == zones.UTC else plan.zone), at)
    write("/etc/timezone", ("Etc/UTC" if plan.zone == zones.UTC else plan.zone) + "\n")
    write("/etc/systemd/system/oxhive.service.d/https.conf", "# The page, on the network, only with HTTPS.\n[Service]\nEnvironment=OXHIVE_HTTPS=[::]:8443\n")
    # Only of the installer: it did not want to touch the other drives.
    for f in ("/etc/lvm/lvmlocal.conf", "/etc/systemd/system/oxhive-install.service", "/etc/systemd/system/multi-user.target.wants/oxhive-install.service"):
        if os.path.lexists(TARGET + f):
            os.remove(TARGET + f)
    shutil.rmtree(f"{TARGET}/usr/lib/oxhive-install", ignore_errors=True)
    inside("systemctl", "enable", "oxhive-screen.service")
    # What makes this node different from any other of the same image.
    write("/etc/machine-id", secrets.token_hex(16) + "\n", 0o444)
    inside("ssh-keygen", "-A")
    if plan.password:
        inside("chpasswd", stdin=f"root:{plan.password}\n")
        first, more = plan.password, []
    else:
        # Without one, nobody comes in as root by the console.
        if plan.root_hash:
            inside("chpasswd", "-e", stdin=f"root:{plan.root_hash}\n")
        first, more = plan.password_hash, ["--hashed"]
    inside("runuser", "-u", "oxhive", "--", "sh", "-c", 'umask 077; exec /usr/lib/oxhive/oxhive-vm --data /var/lib/oxhive passwd "$@"', "sh", *more, stdin=first + "\n")

    # The page has to know that somebody chose it, above all if it is UTC, which is also how it would be if nobody had.
    inside("runuser", "-u", "oxhive", "--", "sh", "-c", "umask 077; cat >/var/lib/oxhive/setup.json", stdin=json.dumps({"zone": plan.zone}) + "\n")

    inside("dpkg", "--purge", "live-boot", "live-boot-initramfs-tools")
    write("/etc/kernel-img.conf", "do_symlinks = no\n")
    inside("update-initramfs", "-u", "-k", "all")
    step("start")
    # The same that the node does after each update, in each drive: the loaders for BIOS and for UEFI, the kernel, and the entry of the firmware.
    inside("/usr/lib/oxhive/oxhive-mirror", "start", "--whole")
    # Again, only looking, from the drives and not from the memory.
    inside("/usr/lib/oxhive/oxhive-mirror", "start", "--look", "--whole")
    shutil.copy(LOG, f"{TARGET}/var/log/oxhive-install.log")
    os.sync()
    # Each half of a mirror is looked at alone, and only one of them was compared before.
    folders = MADE if len(halves) == 1 else [e.name for e in os.scandir(TARGET) if e.is_dir(follow_symlinks=False) and e.name not in ("dev", "proc", "sys", "run")]
    began = time.monotonic()
    made = digests(TARGET, folders)
    log(f"# what was made is known, {time.monotonic() - began:.1f} s")
    places = ((f"/dev/{group}/system", TARGET), (f"/dev/{group}/data", data))
    leave(TARGET, [dev for dev, _ in places])
    os.sync()
    put_away(group)
    for d, one in zip(plan.drives, halves):
        forget()
        run("blockdev", "--flushbufs", d.path)
        # Only to be read: a half that is written alone is no longer the same as the other.
        run("mdadm", "--assemble", "--run", "--readonly", "--config=/dev/null", MIRROR, one)
        run("vgchange", "-ay", "--config", f'activation {{ auto_activation_volume_list=[] read_only_volume_list=["{group}"] }}', group)
        run("udevadm", "settle")
        began = time.monotonic()
        read_again(d.path, group, places, made, folders)
        log(f"# {d.path} has all of it, {time.monotonic() - began:.1f} s")
        put_away(group)


def read_again(d, group, places, made, folders):
    """What was made after comparing, or all of it, from the drive too."""
    for v in ("system", "data"):
        run("e2fsck", "-fn", f"/dev/{group}/{v}")
    # They were left closed. One that is open lost the last that it was given, and mounting it would hide it: its journal repairs it.
    for v in ("system", "data"):
        if re.search(r"^Filesystem features:.*\bneeds_recovery\b", run("dumpe2fs", "-h", f"/dev/{group}/{v}", quiet=True), re.M):
            raise Stop("The drive did not keep what was written to it: {path}: {why}", path=d, why=f"{v}: needs_recovery")
    try:
        for dev, at in places:
            run("mount", "-o", "ro", dev, at)
    except Stop as e:
        if "busy" in str(e):
            raise in_use(dev, holding(dev)) from None
        raise Stop("The drive did not keep what was written to it: {path}: {why}", path=d, why=e.said) from None
    same_as(made, lambda: digests(TARGET, folders))
    for _, at in reversed(places):
        run("umount", at)


def medium():
    """The folder of this very image: another drive could have the one of an earlier image."""
    m = re.search(r"live-media-path=(\S+)", open("/proc/cmdline").read())
    if not m:
        raise Stop("The installer did not start from its image")
    return m.group(1).strip("/")


def answers():
    """The text of the file, or None if there is no drive with that label."""
    r = subprocess.run(["blkid", "-t", f"LABEL={ANSWERS}", "-o", "device"], stdout=subprocess.PIPE, text=True)
    found = r.stdout.split()
    if not found:
        return None
    if len(found) > 1:
        raise Stop("There is more than one drive called {label}: {which}", label=ANSWERS, which=", ".join(found))
    os.makedirs("/run/oxhive-answers", exist_ok=True)
    run("mount", "-o", "ro", found[0], "/run/oxhive-answers")
    try:
        with open("/run/oxhive-answers/oxhive.toml") as f:
            return f.read()
    except (OSError, UnicodeDecodeError) as e:
        raise Stop("The drive {label} has no oxhive.toml that can be read: {why}", label=ANSWERS, why=str(e)) from None


def by_serial():
    """The questions go by the first serial port, if that was chosen in the menu. True if so."""
    with open("/proc/cmdline") as f:
        if "oxhive.serial" not in f.read().split():
            return False
    # Whoever asks for a name and a password there would take half of the keys.
    subprocess.run(["systemctl", "stop", "serial-getty@ttyS0.service"], stderr=subprocess.DEVNULL)
    port = os.open("/dev/ttyS0", os.O_RDWR | os.O_NOCTTY)
    for n in (0, 1, 2):
        os.dup2(port, n)
    subprocess.run(["stty", "sane", "rows", "24", "cols", "80"])
    os.environ["TERM"] = "vt220"
    return True


def main():
    global SERIAL
    # Another entry of the menu of the image: nothing is installed, and no answers are read.
    with open("/proc/cmdline") as f:
        if "oxhive.repair" in f.read().split():
            import repair
            return repair.main()
    alone = shown = False
    try:
        apart()
        run("udevadm", "settle")
        text = answers()
        alone = text is not None
        if alone:
            plan = from_file(text, named(text, drives), cards())
            install(plan, in_text())
        else:
            listen_to_network()
            import talk
            serial = SERIAL = by_serial()
            # If it does not start, or ends before anything is written, the questions are asked in text.
            shown = not serial and talk.with_screen()
            if not shown:
                show("/dev/ttyS0", f"The questions are {'here' if serial else 'on the screen'}, in text\n")
                plan = from_person()
                install(plan, in_text())
    except Stop as e:
        tell(Said("\nOXHIVE-INSTALL stopped: {why}\n", why=e.said))
        if not alone:
            ask("--msgbox", Said("It could not be installed: {why}\n\nWhat happened is in {log}. A console opens.", why=e.said, log=LOG))
        return 1
    except Exception:
        import traceback
        tell("\nOXHIVE-INSTALL stopped: an error of the installer\n" + traceback.format_exc())
        return 1
    tell("\nOXHIVE-INSTALL done\n")
    if shown:
        how = shown
    elif alone:
        how = "reboot" if plan.reboot else "poweroff"
    else:
        how = "reboot"
        ask("--msgbox", Said("Oxhive is installed. Take out the image from which this started.\n\nAfter restarting, this screen shows the address of its page."))
    subprocess.run(["systemctl", how])
    return 0


if __name__ == "__main__":
    sys.exit(main())
