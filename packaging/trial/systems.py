#!/usr/bin/env python3
"""Whether the systems that people install work in a machine of the package installed here, each from where its author publishes it.

    sudo packaging/trial/systems.py --throwaway --work DIR [--list] NAME...

Of a cloud image: Oxhive downloads it with its sum, gives it its first configuration, and it is used. Processors, memory and a disk
while it runs, a backup at rest, suspended and on again, switched off from the page, and started with BIOS and with Secure Boot.
What an image does not have is not asked of it, and is said here beside its name.
Of an installer: it starts with BIOS, with UEFI and with Secure Boot, and it goes on. What it has on its screen stays in DIR/screens, and whether it
is the installer is for a person to see: here it is only known that the screen has something and that the machine goes on.

Needs KVM, root, xz, unzip, python3-pil and a way to the Internet. Only for a computer that is thrown away after."""
import argparse, hashlib, io, json, os, re, subprocess, sys, time, traceback, urllib.parse, urllib.request

sys.dont_write_bytecode = True
import cards, installed as t
from agent import Inside
from installed import check, sh, wait
from machines import NAT, Node, number, title
from PIL import Image

FEDORA = "https://dl.fedoraproject.org/pub/fedora/linux/releases"
SUSE = "https://download.opensuse.org"
ALPINE = "https://dl-cdn.alpinelinux.org/alpine/latest-stable/releases"
BSD = "https://download.freebsd.org/releases"
GENTOO = "https://distfiles.gentoo.org/releases/amd64/autobuilds"

# Name: folder, file as an expression, and the list of sums if it is not where Oxhive looks. The newest that fits is taken.
CLOUD = {
    "ubuntu-22.04": ("https://cloud-images.ubuntu.com/releases/22.04/release/", r"ubuntu-22\.04-server-cloudimg-amd64\.img"),
    "ubuntu-24.04": ("https://cloud-images.ubuntu.com/releases/24.04/release/", r"ubuntu-24\.04-server-cloudimg-amd64\.img"),
    "ubuntu-26.04": ("https://cloud-images.ubuntu.com/releases/26.04/release/", r"ubuntu-26\.04-server-cloudimg-amd64\.img"),
    "debian-11": ("https://cloud.debian.org/images/cloud/bullseye/latest/", r"debian-11-generic-amd64\.qcow2"),
    "debian-12": ("https://cloud.debian.org/images/cloud/bookworm/latest/", r"debian-12-generic-amd64\.qcow2"),
    "debian-13": ("https://cloud.debian.org/images/cloud/trixie/latest/", r"debian-13-generic-amd64\.qcow2"),
    "fedora-44": (f"{FEDORA}/44/Cloud/x86_64/images/", r"Fedora-Cloud-Base-Generic-44-[0-9.]+\.x86_64\.qcow2"),
    "fedora-45": (f"{FEDORA}/45/Cloud/x86_64/images/", r"Fedora-Cloud-Base-Generic-45-[0-9.]+\.x86_64\.qcow2"),
    "rocky-8": ("https://dl.rockylinux.org/pub/rocky/8/images/x86_64/", r"Rocky-8-GenericCloud-Base\.latest\.x86_64\.qcow2"),
    "rocky-9": ("https://dl.rockylinux.org/pub/rocky/9/images/x86_64/", r"Rocky-9-GenericCloud-Base\.latest\.x86_64\.qcow2"),
    "rocky-10": ("https://dl.rockylinux.org/pub/rocky/10/images/x86_64/", r"Rocky-10-GenericCloud-Base\.latest\.x86_64\.qcow2"),
    "alma-8": ("https://repo.almalinux.org/almalinux/8/cloud/x86_64/images/", r"AlmaLinux-8-GenericCloud-latest\.x86_64\.qcow2"),
    "alma-9": ("https://repo.almalinux.org/almalinux/9/cloud/x86_64/images/", r"AlmaLinux-9-GenericCloud-latest\.x86_64\.qcow2"),
    "alma-10": ("https://repo.almalinux.org/almalinux/10/cloud/x86_64/images/", r"AlmaLinux-10-GenericCloud-latest\.x86_64\.qcow2"),
    "centos-9": ("https://cloud.centos.org/centos/9-stream/x86_64/images/", r"CentOS-Stream-GenericCloud-9-latest\.x86_64\.qcow2"),
    "centos-10": ("https://cloud.centos.org/centos/10-stream/x86_64/images/", r"CentOS-Stream-GenericCloud-10-latest\.x86_64\.qcow2"),
    "leap-16.0": (f"{SUSE}/distribution/leap/16.0/appliances/", r"Leap-16\.0-Minimal-VM\.x86_64-Cloud\.qcow2"),
    "leap-16.1": (f"{SUSE}/distribution/leap/16.1/appliances/", r"Leap-16\.1-Minimal-VM\.x86_64-Cloud\.qcow2"),
    "tumbleweed": (f"{SUSE}/tumbleweed/appliances/", r"openSUSE-Tumbleweed-Minimal-VM\.x86_64-Cloud\.qcow2"),
    "arch": ("https://geo.mirror.pkgbuild.com/images/latest/", r"Arch-Linux-x86_64-cloudimg\.qcow2"),
    "gentoo": (f"{GENTOO}/current-di-amd64-cloudinit/", r"di-amd64-cloudinit-[0-9TZ]+\.qcow2"),
    "freebsd-cloud": (f"{BSD}/VM-IMAGES/15.2-RELEASE/amd64/Latest/", r"FreeBSD-15\.2-RELEASE-amd64-BASIC-CLOUDINIT-ufs\.qcow2\.xz", r"CHECKSUM\.SHA256"),
}
# Its author makes it only for UEFI: there is nothing where a BIOS looks, neither in the first sector nor in a partition for it.
NO_BIOS = ("gentoo",)
# The makers of these sign what starts them, with a key that the usual firmware knows.
SIGNED = ("ubuntu", "debian", "fedora", "rocky", "alma", "centos", "leap", "tumbleweed")
# Not here: ReactOS 0.4.15, whose disc has no driver for the SATA controller of these machines. It only shows a black screen, and says on its
# serial port that it stops with 0x69, as it cannot read its own disc. And DragonFly BSD is not in .github/workflows/systems.yml: the computers of GitHub
# offer its kernel a protection of the processor (STIBP) that they then refuse, and it stops. Without that it starts there.
DISCS = {
    "debian-installer": ("https://cdimage.debian.org/debian-cd/current/amd64/iso-cd/", r"debian-1[0-9.]+-amd64-netinst\.iso"),
    "ubuntu-server": ("https://releases.ubuntu.com/26.04/", r"ubuntu-26\.04[.0-9]*-live-server-amd64\.iso"),
    "ubuntu-desktop": ("https://releases.ubuntu.com/26.04/", r"ubuntu-26\.04[.0-9]*-desktop-amd64\.iso"),
    "fedora-desktop": (f"{FEDORA}/44/Workstation/x86_64/iso/", r"Fedora-Workstation-Live-44-[0-9.]+\.x86_64\.iso"),
    "mint": ("https://mirrors.edge.kernel.org/linuxmint/stable/22.3/", r"linuxmint-22\.3-cinnamon-64bit\.iso"),
    "leap-installer": (f"{SUSE}/distribution/leap/16.0/offline/", r"Leap-16\.0-online-installer-x86_64\.install\.iso"),
    "alma-installer": ("https://repo.almalinux.org/almalinux/9/isos/x86_64/", r"AlmaLinux-9-latest-x86_64-boot\.iso"),
    "arch-installer": ("https://geo.mirror.pkgbuild.com/iso/latest/", r"archlinux-x86_64\.iso"),
    "alpine": (f"{ALPINE}/x86_64/", r"alpine-standard-[0-9.]+-x86_64\.iso"),
    "kali": ("https://cdimage.kali.org/current/", r"kali-linux-20[0-9.]+[a-z]?-installer-netinst-amd64\.iso"),
    "nixos": ("https://channels.nixos.org/nixos-26.05/", "latest-nixos-minimal-x86_64-linux.iso"),
    "void": ("https://repo-default.voidlinux.org/live/current/", r"void-live-x86_64-[0-9]+-base\.iso"),
    "devuan": ("https://files.devuan.org/devuan_excalibur/installer-iso/", r"devuan_excalibur_[0-9.]+_amd64_netinstall\.iso"),
    "gentoo-installer": (f"{GENTOO}/current-install-amd64-minimal/", r"install-amd64-minimal-[0-9TZ]+\.iso"),
    "slackware": ("https://mirrors.slackware.com/slackware/slackware-iso/slackware64-15.0-iso/", r"slackware64-15\.0-install-dvd\.iso"),
    "proxmox": ("https://enterprise.proxmox.com/iso/", r"proxmox-ve_[0-9.-]+\.iso"),
    "freebsd": (f"{BSD}/ISO-IMAGES/15.2/", r"FreeBSD-15\.2-RELEASE-amd64-bootonly\.iso"),
    # Of 32 bits.
    "debian-32": ("https://cdimage.debian.org/cdimage/archive/latest-oldstable/i386/iso-cd/", r"debian-12[0-9.]+-i386-netinst\.iso"),
    "alpine-32": (f"{ALPINE}/x86/", r"alpine-standard-[0-9.]+-x86\.iso"),
    "freebsd-32": (f"{BSD}/ISO-IMAGES/14.5/", r"FreeBSD-14\.5-RELEASE-i386-disc1\.iso"),
    "openbsd-32": ("https://cdn.openbsd.org/pub/OpenBSD/8.0/i386/", r"install80\.iso", "SHA256"),
    "netbsd-32": ("https://cdn.netbsd.org/pub/NetBSD/images/11.1/", r"NetBSD-11\.1-i386\.iso", "SHA512"),
    "openbsd": ("https://cdn.openbsd.org/pub/OpenBSD/8.0/amd64/", r"install80\.iso", "SHA256"),
    "netbsd": ("https://cdn.netbsd.org/pub/NetBSD/images/11.1/", r"NetBSD-11\.1-amd64\.iso"),
    "dragonfly": ("https://mirror-master.dragonflybsd.org/iso-images/", r"dfly-x86_64-[0-9.]+_REL\.iso"),
    "ghostbsd": ("https://download.ghostbsd.org/releases/amd64/latest/", r"GhostBSD-[0-9A-Za-z.]+-XFCE\.iso"),
    "omnios": ("https://downloads.omnios.org/media/stable/", r"omnios-r[0-9a-z]+\.iso"),
    "freedos": ("https://www.ibiblio.org/pub/micro/pc-stuff/freedos/files/distributions/1.4/", r"FD14-LiveCD\.zip", "verify.txt"),
}
# What is old, or not Linux: disks and cards that any system knows, and nothing said if Secure Boot does not let it start.
OTHERS = ("freebsd", "openbsd", "netbsd", "dragonfly", "ghostbsd", "omnios", "freedos", "freebsd-32", "openbsd-32", "netbsd-32")
SIGNED_DISCS = ("debian-installer", "ubuntu-server", "ubuntu-desktop", "fedora-desktop", "mint", "leap-installer", "alma-installer", "proxmox")
# In MiB. This one stops in its screen of rescue with less than 4 GiB for itself.
MEMORY = {"ghostbsd": 6144}
# The first line of its menu is to start from the drive, which has nothing, and there it stays.
SECOND = ("leap-installer",)
# What the page gives to a Linux. The menu of this one, with UEFI, leaves the standard card of QEMU with a screen that nobody can read.
CARD = {"gentoo-installer": "virtio"}
ID = 9300


def newest(folder, file):
    """The address of the file, looked for in the list of its folder."""
    if file.startswith("https://"):
        return file
    if "\\" not in file and "[" not in file:
        return folder + file
    r = urllib.request.Request(folder, headers={"user-agent": "trial"})
    with urllib.request.urlopen(r, timeout=60) as a:
        names = {urllib.parse.unquote(n) for n in re.findall(rf"(?<![A-Za-z0-9._-])({file})(?![A-Za-z0-9._-])", a.read().decode(errors="replace"))}
    if not names:
        raise SystemExit(f"nothing called {file} in {folder}")
    return folder + max(names, key=lambda n: [int(x) if x.isdigit() else x for x in re.split(r"(\d+)", n)])


def bring(api, name, folder, file, sums=None):
    """Brings it as a person would, from its address, and gives the name that it has here."""
    url = newest(folder, file)
    there = url.rsplit("/", 1)[1]
    s, seen = api.call("POST", "/downloads/look", {"url": url})
    print(f"    {url}\n    what is seen before: {s} {json.dumps(seen)}", flush=True)
    if re.search(r"\.(xz|zip)$", there):
        return packed(api, name, url, there, sums and newest(folder, sums))
    kind = there.rsplit(".", 1)[1]
    local, body = f"{name}.{kind}", {"url": url}
    found = isinstance(seen, dict) and (seen.get("sum") or seen.get("sums"))
    if sums:
        body["sums"] = newest(folder, sums)
    elif found:
        body |= {"sums": seen["sums"]} if isinstance(seen.get("sums"), str) else {"sum": seen["sum"] if isinstance(seen["sum"], str) else seen["sum"]["sum"]}
    else:
        body["unchecked"] = True
    print(f"    SUM {name}: {'given by the trial' if sums else 'found by Oxhive' if found else 'NOT FOUND'}", flush=True)
    s, v = api.call("POST", "/downloads", body | {"name": local})
    if s != 202:
        raise SystemExit(f"it is not downloaded: {s} {v}")
    end = lambda: (lambda x: x if x.get("state") in ("ok", "error") else None)(api.call("GET", f"/tasks/{v['task']}")[1])
    done = wait(end, 1500) or {}
    if not check(done.get("state") == "ok", "Oxhive downloads it and it is whole", done.get("message") or ""):
        raise SystemExit("without it there is nothing to try")
    return local


def packed(api, name, url, there, sums=None):
    """Oxhive does not open these: a person does it, and uploads what is inside."""
    at = f"{WORK}/{name}"
    os.makedirs(at)
    cards.must("curl", "-fsSL", "--retry", "3", "-A", "trial", "-o", f"{at}/{there}", url)
    if sums:
        with urllib.request.urlopen(urllib.request.Request(sums, headers={"user-agent": "trial"}), timeout=60) as a, open(f"{at}/{there}", "rb") as f:
            it, one = hashlib.file_digest(f, "sha256").hexdigest(), re.escape(there)
            # The BSDs write "SHA256 (file) = sum", and the others "sum  file".
            good = re.search(rf"^(?:{it}\s+\*?{one}|SHA256 \({one}\) = {it})\s*$", a.read().decode(errors="replace"), re.M)
        if not check(good, "it is what its author published, by its sum"):
            raise SystemExit("nobody uses what is not whole")
    if there.endswith(".xz"):
        cards.must("xz", "-d", f"{at}/{there}")
        local = f"{name}.qcow2"
        api.upload(local, f"{at}/{there[:-3]}")
        return local
    cards.must("unzip", "-q", f"{at}/{there}", "-d", at)
    iso = next(os.path.join(d, f) for d, _, files in os.walk(at) for f in files if f.lower().endswith(".iso"))
    local = f"{name}.iso"
    import http.client
    c = http.client.HTTPConnection("127.0.0.1", 8080, timeout=600)
    with open(iso, "rb") as f:
        c.request("PUT", f"/api/isos/{local}", f, {"x-oxhive": "1", "cookie": api.cookie, "content-length": str(os.path.getsize(iso))})
        r = c.getresponse()
        if not check(r.status < 300, "the disc is taken", r.status, r.read()[:200]):
            raise SystemExit("without it there is nothing to try")
    return local


def picture(api, id, to=None):
    """What it has on its screen: how much of it is not of one colour, and the image if it is asked for."""
    r = urllib.request.Request(f"http://127.0.0.1:8080/api/vms/{id}/screen", headers={"x-oxhive": "1", "cookie": api.cookie})
    try:
        with urllib.request.urlopen(r, timeout=30) as a:
            png = a.read()
        i = Image.open(io.BytesIO(png)).convert("RGB")
    except OSError as e:
        print(f"    no screen: {e}")
        return 0
    if to:
        i.save(f"{WORK}/screens/{to}.png")
    colours = i.getcolors(1 << 24)
    return 1 - max(n for n, _ in colours) / (i.width * i.height)


def lost(api, id, name):
    """What there is to look at of one that nobody can go into."""
    picture(api, id, f"{name}-lost")
    print("   ", json.dumps(api.vm(id))[:900])
    print(sh("sh", "-c", f"tail -c 3000 /var/lib/oxhive/vms/{id}/*serial* 2>/dev/null; ls /var/lib/oxhive/vms/{id}"))


def off(api, id, seconds=180):
    began = time.monotonic()
    s = api.said("POST", f"/vms/{id}/power/shutdown")
    good = s[0] == "ok" and wait(lambda: api.vm(id)["status"] == "stopped", seconds)
    check(good, f"it shuts down when the page asks, in {time.monotonic() - began:.0f} s", s)
    if not good:
        api.said("POST", f"/vms/{id}/power/stop")
    return good


def starts(api, id, ssh, change, what, name, seconds=420, secure=None):
    """Switched off, changed, and on again. `secure`: with Secure Boot or without it, which is changed apart."""
    s = api.vm(id)["settings"]
    change(s)
    how, why = api.said("PUT", f"/vms/{id}", s)
    if how != "ok":
        return check(False, what, "it is not accepted:", why)
    if secure is not None:
        api.do("PUT", f"/vms/{id}/security", {"secure_boot": secure, "tpm": False})
    api.turn(id, "start")
    good = wait(lambda: ssh("true")[0] == 0, seconds)
    check(good, what)
    if not good:
        lost(api, id, f"{name}-{'secure' if s.get('secure_boot') else s['firmware']}")
        api.said("POST", f"/vms/{id}/power/stop")
    return good


def asleep(api, ssh, after):
    """Suspended and back. Each change that was made while it ran has its turn: the next QEMU starts with it, instead of being given it."""
    # Nothing of it may keep what is written here, or whoever asked would wait for it.
    ssh("echo alive | sudo tee /dev/shm/trial; (pgrep -x sleep || exec nohup sleep 9999) </dev/null >/dev/null 2>&1 &")
    said = api.said("POST", f"/vms/{ID}/power/suspend")
    if not check(said[0] == "ok" and api.vm(ID).get("suspended"), "it is suspended,", after, said):
        return
    time.sleep(5)
    said = api.said("POST", f"/vms/{ID}/power/start")
    if not check(said[0] == "ok", "it comes back,", after, said):
        # From its disks, for what comes next.
        print("    ", api.call("DELETE", f"/vms/{ID}/memory"))
        api.turn(ID, "start")
        wait(lambda: ssh("true")[0] == 0, 420)
        return
    check(wait(lambda: ssh("cat /dev/shm/trial; pgrep -x sleep >/dev/null && echo works")[1].split() == ["alive", "works"], 60), "it goes on where it was,", after)
    clock = lambda: abs(number(ssh("date +%s")[1]) - time.time())
    check(wait(lambda: clock() < 3, 60), "and its clock is right within a minute", f"{clock():.0f} s")


def memory(api, ssh, total, before, state, text):
    """It was given 512 MiB more. It uses them, also after it starts again by itself, gives them back, and takes them again."""
    more = lambda: total() - before
    said = lambda: (api.vm(ID).get("unsettled") or {}).get("memory_mib")
    check(state == "ok" and wait(lambda: more() > 400_000, 30), "so is the memory that it is given", text, before, total())
    check(wait(lambda: said() is None, 30), "and the page does not say otherwise", said())
    asleep(api, ssh, "with memory given while it runs")
    def boot():
        # A connection that was open when it went off hears nothing more.
        try:
            return ssh("cat /proc/sys/kernel/random/boot_id", 15)[1]
        except subprocess.TimeoutExpired:
            return ""
    this = boot()
    ssh("sudo systemctl reboot")
    again = wait(lambda: re.fullmatch(r"[0-9a-f-]{36}", now := boot()) and now != this, 300)
    check(again and wait(lambda: more() > 400_000, 120), "after its system starts again by itself, it uses it too", before, total())
    check(wait(lambda: said() is None, 30), "and the page agrees", said())
    _, state, text = api.ask(ID, lambda s: s.update(memory_mib=2048))
    # Linux may not be able to empty a block, and then the page has to say it. That of Red Hat 8 empties none, and then nothing changes.
    if state != "ok" and "does not give it back" in text:
        check(more() > 400_000 and api.vm(ID)["settings"]["memory_mib"] == 2560, "it gives nothing back, and it is said and counted so", before, total(), api.vm(ID)["settings"]["memory_mib"])
        print("   ", ssh("cat /sys/devices/system/memory/auto_online_blocks; grep -h memory /usr/lib/udev/rules.d/*.rules; lsmem -o RANGE,SIZE,STATE,ZONES | tail -12")[1])
    else:
        back = wait(lambda: more() < 100_000, 60)
        check(state == "ok" and (back or said()), "it gives it back, or the page says how much it still has", text, before, total(), said())
        print(f"    GIVEN BACK: the page says {said() or 'all'}, and inside there are {more()} KiB more than at first")
    _, state, text = api.ask(ID, lambda s: s.update(memory_mib=2560))
    check(state == "ok" and wait(lambda: more() > 400_000, 30), "and takes it again", text, before, total())


def cloud(api, name, key):
    bsd = name.startswith("freebsd")
    local = bring(api, name, *CLOUD[name])
    title("the machine")
    with open(key + ".pub") as f:
        guest = {"hostname": "trial-host", "user": "trial", "agent": True, "ssh_keys": [f.read().strip()], "network": {"mode": "dhcp"}}
    api.do("POST", f"/imports/{local}", {"id": ID, "name": name, "cores": 1, "memory_mib": 2048, "bus": "virtio", "firmware": "uefi", "guest": guest})
    api.settings(ID, lambda s: s.update(networks=[NAT]))
    size = api.vm(ID)["disks"][0]["size_gib"]
    grown = max(size + 4, 20)
    api.do("POST", f"/vms/{ID}/disks/0/resize", {"size_gib": grown})
    ssh, began = Inside(2201, key), time.monotonic()
    api.turn(ID, "start")
    if not wait(lambda: ssh("true")[0] == 0, 420):
        check(False, "somebody can log in with the key of the first configuration")
        lost(api, ID, name)
        api.said("POST", f"/vms/{ID}/power/stop")
        return
    print(f"    SECONDS until somebody can log in: {time.monotonic() - began:.0f}")
    picture(api, ID, name)
    print("   ", ssh("uname -sr; . /etc/os-release && echo $PRETTY_NAME")[1])
    # Not every system has `hostname`, as Arch.
    check(ssh("uname -n")[1].split(".")[0] == "trial-host", "it has its name", ssh("uname -n")[1])
    if bsd:
        check(wait(lambda: ssh("sudo -n true")[0] == 0, 300), "its user can administer it", ssh("id; sudo -n true"))
        check(ssh("id freebsd")[0] != 0, "there is no other user with a password that everybody knows", ssh("id freebsd"))
        check(wait(lambda: (api.vm(ID).get("agent") or {}).get("state") == "up", 300), "its guest agent answers", api.vm(ID).get("agent"))
        print("   ", ssh("df -h /; service qemu-guest-agent status; tail -40 /var/log/messages")[1])
        if off(api, ID) and starts(api, ID, ssh, lambda s: s.update(firmware="bios"), "the same disk starts with BIOS", name):
            check(wait(lambda: (api.vm(ID).get("agent") or {}).get("state") == "up", 120), "and its guest agent too", api.vm(ID).get("agent"))
            off(api, ID)
        return
    print("   ", ssh("cloud-init --version 2>&1; cloud-init status --wait --long", 900)[1])
    check(ssh("sudo -n true")[0] == 0, "its user can administer it")
    root = number(ssh("df --output=size -BG / | tail -1")[1])
    check(root >= grown - 5, "its file system took the whole disk", root, "of", grown)
    answers = lambda: (api.vm(ID).get("agent") or {}).get("state") == "up"
    up = wait(answers, 300)
    if not up and name == "debian-11":
        # Its archive of security names a package that it no longer has. The one of the usual archive is there.
        print("    NOT INSTALLED by itself:", ssh("sudo grep -A1 '^Err:' /var/log/cloud-init-output.log | tail -4")[1])
        print("   ", ssh("sudo apt-get install -y --allow-downgrades qemu-guest-agent=$(apt-cache madison qemu-guest-agent | awk '/bullseye\\/main/ {print $3; exit}') 2>&1 | tail -5; sudo systemctl start qemu-guest-agent", 300)[1])
        up = wait(answers, 120)
    check(up, "its guest agent answers", api.vm(ID).get("agent"))
    called = (api.vm(ID).get("agent") or {}).get("os") or ""
    check(not up or called and called == called.strip("'\" "), "and says the name of its system", called)
    if not up:
        print(ssh("systemctl status qemu-guest-agent 2>&1 | tail -15; sudo journalctl -b --no-pager 2>/dev/null | grep -i guest-agent | tail -15; sudo tail -25 /var/log/cloud-init-output.log; getenforce 2>/dev/null")[1])

    title("while it runs")
    asleep(api, ssh, "with nothing changed")
    _, state, text = api.ask(ID, lambda s: s.update(cores=2))
    check(state == "ok" and wait(lambda: ssh("nproc")[1] == "2", 30), "one more processor is in use at once", text, ssh("nproc; cat /sys/devices/system/cpu/online")[1].split())
    asleep(api, ssh, "with one more processor")
    total = lambda: number(ssh("grep MemTotal /proc/meminfo")[1])
    before = total()
    _, state, text = api.ask(ID, lambda s: s.update(memory_mib=2560))
    if state != "ok" and ssh("modinfo virtio_mem || sudo modprobe virtio_mem")[0] != 0:
        print("    NO MEMORY while it runs: its system has no driver for it:", text)
    else:
        memory(api, ssh, total, before, state, text)
    asleep(api, ssh, "with more memory")
    api.do("POST", f"/vms/{ID}/disks", {"size_gib": 2, "bus": "virtio"})
    disk = "/dev/disk/by-id/virtio-disk1"
    check(wait(lambda: ssh(f"test -e {disk}")[0] == 0, 30), "a new disk is there, with the name that the page gives", ssh("ls /dev/disk/by-id")[1].split())
    made = ssh(f"sudo mkfs.ext4 -q {disk} && sudo mkdir -p /srv/more && sudo mount {disk} /srv/more && echo kept | sudo tee /srv/more/a && sync")
    check(made[0] == 0, "and it is used", made)
    if up:
        said = api.said("POST", f"/vms/{ID}/disks/1/detach", {"sure": False})
        check(said[0] == "error" and "/srv/more" in said[1], "in use, it is not let go", said)
    asleep(api, ssh, "with one more disk")
    ssh("sudo umount /srv/more")
    said = api.said("POST", f"/vms/{ID}/disks/1/detach", {"sure": False})
    check(said[0] == "ok" and wait(lambda: ssh(f"test -e {disk}")[0] != 0, 20), "and it is taken out", said)

    asleep(api, ssh, "with a disk that was taken out")

    title("a backup")
    said = api.said("POST", f"/vms/{ID}/backups")
    items = [b for b in api.call("GET", "/backups")[1]["items"] if b.get("vm") == ID or b.get("vm_id") == ID or str(ID) in str(b.get("id"))]
    check(said[0] == "ok" and items, "it is backed up while it runs", said)
    print("    BACKUP", json.dumps(items[:1])[:700])
    asleep(api, ssh, "after a backup")

    if up:
        title("the power is cut")
        api.said("POST", f"/vms/{ID}/power/stop")
        api.turn(ID, "start")
        good = wait(lambda: ssh("true")[0] == 0, 420) and wait(lambda: (api.vm(ID).get("agent") or {}).get("state") == "up", 120)
        if not check(good, "it comes back, and its guest agent answers", api.vm(ID).get("agent")):
            print(ssh("systemctl status qemu-guest-agent 2>&1 | tail -15; ls -l /dev/virtio-ports; sudo journalctl -b --no-pager 2>/dev/null | grep -i guest.agent | tail -15; ls -l /usr/sbin/qemu-ga /usr/bin/qemu-ga 2>/dev/null")[1])

    title("off, and on in other ways")
    if not off(api, ID):
        print(ssh("true")[1])
    if name not in NO_BIOS and starts(api, ID, ssh, lambda s: s.update(firmware="bios"), "the same disk starts with BIOS", name):
        off(api, ID)
    signed = name.startswith(SIGNED)
    if signed and starts(api, ID, ssh, lambda s: s.update(firmware="uefi"), "and with Secure Boot", name, secure=True):
        on = ssh("od -An -t u1 /sys/firmware/efi/efivars/SecureBoot-*")[1].split()
        check(on[-1:] == ["1"], "and its system says so", on)
        off(api, ID)


def disc(api, name, key):
    local = bring(api, name, *DISCS[name])
    known = name not in OTHERS
    ways = [("bios", False), ("uefi", False)] + ([("uefi", True)] if name in SIGNED_DISCS else [])
    if name == "freedos" or name.endswith("-32"):
        ways = [("bios", False)]
    for firmware, secure in ways:
        way = "secure" if secure else firmware
        title(f"{name} with {way}")
        settings = {"name": f"{name}-{way}", "cores": 2, "memory_mib": MEMORY.get(name, 4096 if known else 2048), "firmware": firmware, "secure_boot": secure, "iso": local, "networks": [{"mode": "user"}], "screen": {"card": CARD.get(name, "standard")}}
        api.do("POST", "/vms", {"id": ID, "settings": settings, "disks": [{"size_gib": 20, "bus": "virtio" if known else "sata"}]})
        api.turn(ID, "start")
        began, most, last = time.monotonic(), 0, 0
        # A menu without a countdown waits for somebody.
        while (now := time.monotonic() - began) < 150:
            time.sleep(10)
            if 20 < now < 32:
                for code in [*(["down"] if name in SECOND and firmware == "bios" else []), "ret"]:
                    for down in (True, False):
                        api.do("POST", f"/vms/{ID}/input", [{"type": "key", "code": code, "down": down}])
            last = picture(api, ID)
            most = max(most, last)
        last = picture(api, ID, f"{name}-{way}")
        v = api.vm(ID)
        check(v["status"] == "running" and most > 0.001, f"{name} with {way}: it goes on, with something on its screen", v["status"], v.get("problem"), f"{most:.3f} at most, {last:.3f} at the end")
        api.said("POST", f"/vms/{ID}/power/stop")
        api.do("DELETE", f"/vms/{ID}")


def main(a):
    os.makedirs(f"{a.work}/screens", exist_ok=True)
    key = f"{a.work}/key"
    cards.must("ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-f", key)
    api = Node()
    api.login()
    for name in a.names:
        print(f"== {name}", flush=True)
        (cloud if name in CLOUD else disc)(api, name, key)


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--throwaway", action="store_true")
    p.add_argument("--work", default="/var/tmp/trial")
    p.add_argument("--list", action="store_true", help="only look for the addresses")
    p.add_argument("names", nargs="*", metavar="NAME")
    a = p.parse_args()
    WORK = a.work
    if a.list:
        for n in a.names or [*CLOUD, *DISCS]:
            try:
                x = CLOUD.get(n) or DISCS[n]
                print(n, newest(*x[:2]), newest(x[0], x[2]) if x[2:] else "")
            except (SystemExit, OSError) as e:
                print(n, "NOTHING", e)
        sys.exit()
    if os.geteuid() != 0 or not a.throwaway or not a.names:
        sys.exit(__doc__)
    try:
        main(a)
    except (SystemExit, LookupError, TypeError, ValueError, OSError, subprocess.TimeoutExpired) as e:
        traceback.print_exc()
        check(False, type(e).__name__, e)
    if t.failed:
        print(sh("sh", "-c", "grep -v Password: /var/lib/oxhive/logs/vm.log | tail -40; dmesg | tail -15"))
    print(f"{len(t.failed)} failed", *(" ".join(map(str, f))[:200] for f in t.failed), sep="\n  ")
    sys.exit(bool(t.failed))
