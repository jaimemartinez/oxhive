#!/usr/bin/env python3
"""Inside a node that is thrown away: devices of the node given to a machine, from the API, with the real kernel and QEMU.

    node.py PROGRAMS USER ASK

PROGRAMS has oxhive-devices and oxhive-vm. USER runs the manager. In the folder ASK, whoever is outside plugs and
unplugs: it does what the file `do` says and deletes it. There have to be a drive with the serial OX1234
that starts a machine, another with OX5678, a keyboard, a network card with two functions and an NVMe drive. See run.sh."""
import os, pwd, shutil, resource, subprocess, sys, time

from common import *

BIN, USER, ASK = sys.argv[1:4]
W, RUN, SOCK = "/tmp/devices-trial", "/run/oxhive-devices", "/run/oxhive-devices/vm.sock"
api = Api(8099)
who = pwd.getpwnam(USER)
subprocess.run(["modprobe", "vfio-pci"], check=True)
# Only root can raise it, and the manager inherits it.
resource.setrlimit(resource.RLIMIT_MEMLOCK, (resource.RLIM_INFINITY, resource.RLIM_INFINITY))


def start_helper():
    p = subprocess.Popen([f"{BIN}/oxhive-devices", "serve", "--user", USER], stdout=open(f"{W}/helper.log", "a"), stderr=subprocess.STDOUT)
    assert wait(lambda: os.path.exists(SOCK) and subprocess.run([f"{BIN}/oxhive-devices", "list"], stdout=subprocess.DEVNULL).returncode == 0)
    return p


def start_manager(locked=resource.RLIM_INFINITY):
    p = subprocess.Popen([f"{BIN}/oxhive-vm", "--data", f"{W}/data", "serve", "--listen", "127.0.0.1:8099", "--confinement", "required"], user=who.pw_uid, group=who.pw_gid, extra_groups=[],
        cwd=W, env={"PATH": os.environ["PATH"], "HOME": W}, preexec_fn=lambda: resource.setrlimit(resource.RLIMIT_MEMLOCK, (locked, locked)),
        stdout=open(f"{W}/vm.log", "a"), stderr=subprocess.STDOUT)
    def up():
        try:
            return api.call("GET", "/me")[0]
        except OSError:
            return None
    assert wait(up, 60), open(f"{W}/vm.log").read()
    assert api.login(f"{W}/vm.log")
    return p


def view(id=100):
    return api.call("GET", f"/vms/{id}")[1]


def state(slot=2, id=100):
    return next((s for s in view(id).get("device_states", []) if s["slot"] == slot), {}).get("state")


def listed(serial):
    return next((d for d in api.call("GET", "/devices")[1]["data"] if (d["serial"] or "").endswith(":" + serial)), None)


os.makedirs(f"{W}/data", exist_ok=True)
os.makedirs(RUN, exist_ok=True)
for d in (W, f"{W}/data"):
    os.chown(d, who.pw_uid, who.pw_gid)
os.chmod("/dev/kvm", 0o666)
helper, manager = start_helper(), start_manager()

print("--- what there is")
a, b = listed("OX1234"), listed("OX5678")
check(a and b and a["what"] == "Drive" and a["why"] is None, "the drives are on the list:", a)
kb = next((d for d in api.call("GET", "/devices")[1]["data"] if d["what"] == "Keyboard"), None)
check(kb and kb["notes"], "the keyboard says what is lost:", kb)

print("--- what the node uses")
os.makedirs(f"{W}/mnt")
# The kernel waits a second before it looks at what a drive has.
assert wait(lambda: disk("OX1234") and disk("OX5678")), "the node has no disk of the drives"
subprocess.run(["mkfs.ext4", "-q", "-F", disk("OX5678")], check=True)
subprocess.run(["mount", disk("OX5678"), f"{W}/mnt"], check=True)
settings = {"name": "one", "cores": 1, "memory_mib": 128, "firmware": "bios", "networks": []}
for name in ("one", "two"):
    check(api.task("POST", "/vms", {"settings": settings | {"name": name}}) is None, "machine", name)
e = api.task("POST", "/vms/100/devices", {"device": b["serial"]})
check(e and f"{W}/mnt" in e, "a mounted drive is refused:", e)
check(os.path.ismount(f"{W}/mnt") and driver("OX5678") == "usb-storage", "and it is still mounted")
subprocess.run(["umount", f"{W}/mnt"], check=True)
with open(disk("OX5678")) as f:
    e = api.task("POST", "/vms/100/devices", {"device": b["serial"]})
    check(e and "python3" in e, "one that a program has open, too:", e)

print("--- the machine boots from it")
check(api.task("POST", "/vms/100/devices", {"device": a["serial"]}) is None, "given while it is off")
check(wait(lambda: state() == "ready"), "ready")
check(api.task("POST", "/vms/100/power/start") is None, "it starts")
check(state() == "attached" and view()["confinement"]["level"] == "full", "attached, and QEMU is confined:", view()["confinement"])
check(driver("OX1234") is None and disk("OX1234") is None, "the node does not have it")
pid = int(subprocess.check_output(["pgrep", "-n", "qemu-system"]))
files = [os.readlink(f) for f in glob.glob(f"/proc/{pid}/fd/*")]
check(len({f for f in files if "/dev/bus/usb" in f}) == 1, "QEMU has one device open")
e = api.task("POST", "/vms/101/devices", {"device": a["serial"]})
check(e and "machine 100" in e, "another machine cannot have it:", e)
w, d = wrote("bios", "one"), driver("OX1234")
# usbfs is QEMU, once what started uses the drive.
check(w and d in (None, "usbfs"), "it started from the drive, and wrote in it:", w, d)

print("--- unplugged and plugged in")
outside("device_del one")
check(wait(lambda: state() == "missing"), "it is missing")
t = time.time()
outside("device_add usb-storage,id=one,bus=x.0,port=4,drive=one,serial=OX1234,removable=on")
check(wait(lambda: state() == "attached"), f"it comes back in another port by itself, in {time.time() - t:.1f} s")
check(view()["status"] == "running", "and the machine goes on")

print("--- a second one, while it runs")
check(api.task("POST", "/vms/100/devices", {"device": b["serial"], "optional": True}) is None and state(3) == "attached", "given")
check(api.task("DELETE", "/vms/100/devices/3") is None, "taken away")
check(wait(lambda: driver("OX5678") == "usb-storage", 10), "and the node has it again")
e = api.task("POST", "/vms/100/devices", {"device": kb["port"]})
check(e is None, "the keyboard, by its port:", e)

print("--- the server and the service die")
helper.kill(); manager.kill(); helper.wait(); manager.wait()
check(os.path.exists(f"/proc/{pid}"), "the machine goes on")
manager = start_manager()
check(wait(lambda: state() == "attached" and state(3) == "attached"), "the new server knows what it has:", view().get("device_states"))
helper = start_helper()
time.sleep(5)
check(state() == "attached" and driver("OX1234") is None, "the new service does not take it away")
outside("device_del one")
check(wait(lambda: state() == "missing"), "unplugged again")
outside("device_add usb-storage,id=one,bus=x.0,port=2,drive=one,serial=OX1234,removable=on")
check(wait(lambda: state() == "attached"), "and back")

print("--- QEMU dies while nobody looks")
helper.kill(); helper.wait()
os.kill(pid, 9)
wait(lambda: not os.path.exists(f"/proc/{pid}"))
check(driver("OX1234") is None, "nobody gave it back yet")
helper = start_helper()
check(wait(lambda: driver("OX1234") == "usb-storage", 10) and wait(lambda: disk("OX1234"), 10), "the next service gives it back to the node")

print("--- it is missing at the start")
check(wait(lambda: view()["status"] == "stopped"), "off")
outside("device_del one")
wait(lambda: not usb("OX1234"))
e = api.task("POST", "/vms/100/power/start")
check(e and "not plugged in" in e and view()["status"] == "stopped", "it does not start, and says why:", e)
check(api.task("POST", "/vms/100/power/start-without-devices") is None and view()["status"] == "running" and state() == "missing", "it starts without it if it is told to")
check(state(3) == "attached", "with the one that is there")
outside("device_add usb-storage,id=one,bus=x.0,port=2,drive=one,serial=OX1234,removable=on")
check(wait(lambda: state() == "attached"), "and it gets it when it comes")
for i in range(5):
    e = api.task("POST", "/vms/100/power/stop") or api.task("POST", "/vms/100/power/start")
    if not check(e is None and state() == "attached", "off and on at once", i, e or ""):
        break
check(api.task("POST", "/vms/100/power/stop") is None, "off")
check(wait(lambda: driver("OX1234") == "usb-storage" and driver("OX5678") == "usb-storage", 10), "everything is of the node again")
check(wait(lambda: not os.listdir(f"{RUN}/taken"), 10), "nothing is left written down")

print("--- the same with UEFI")
def with_firmware(id, firmware):
    return with_settings(id, firmware=firmware)
def with_settings(id, **new):
    return api.task("PUT", f"/vms/{id}", view(id)["settings"] | new)
check(with_firmware(100, "uefi") is None and api.task("POST", "/vms/100/power/start") is None and state() == "attached", "it starts")
w, d = wrote("uefi", "one"), driver("OX1234")
# usbfs is QEMU, once what started uses the drive.
check(w and d in (None, "usbfs"), "it started from the drive, and wrote in it:", w, d)
check(api.task("POST", "/vms/100/power/stop") is None and with_firmware(100, "bios") is None, "off")

print("--- with a system in its disk")
NOTE, SAID = b"# GRUB Environment Block\n", b"started=uefi\n"
def note_in(all):
    # As in run.sh: GRUB has the same words in its program.
    return next(at for at in range(0, len(all), 512) if all.startswith(NOTE, at) and all[at:at + 1024].endswith(b"#" * 64))
def marks(all):
    return {how for how, there in (("bios", all[:512] == all[512:1024]), ("uefi", SAID in all[note_in(all):][:1024])) if there}
def as_new():
    """What started from the drive before is taken out of it, by the node, which has it now."""
    assert wait(lambda: driver("OX1234") == "usb-storage" and disk("OX1234")), "the node does not have the drive"
    with open(disk("OX1234"), "r+b") as f:
        at = note_in(f.read(48 << 20))
        f.seek(at)
        all = f.read(1024)
        f.seek(at)
        f.write(all.replace(SAID, b"#" * len(SAID)))
        f.seek(512)
        f.write(bytes(512))
        f.flush()
        os.fsync(f.fileno())
        f.seek(0)
        assert not marks(f.read(48 << 20)), "the drive still says that something started from it"
    # Whoever is outside may have been looking at it.
    time.sleep(2)
    for how in ("bios", "uefi"):
        if os.path.exists(f"{ASK}/{how}-one"):
            os.unlink(f"{ASK}/{how}-one")
    time.sleep(1)
    assert not wrote("bios", "one", seconds=0) and not wrote("uefi", "one", seconds=0), "outside, the drive still says that something started from it"
def own():
    """What has started from the disk of the machine."""
    # Also while QEMU has it open: what is written there has its place in the file since it was imported.
    subprocess.run(["qemu-img", "convert", "-U", "-f", "qcow2", "-O", "raw", f"{W}/data/vms/102/disk-0.qcow2", f"{W}/own.raw"], check=True)
    with open(f"{W}/own.raw", "rb") as f:
        return marks(f.read(48 << 20))
with open(f"{ASK}/own.img", "rb") as f:
    status, said = api.call("PUT", "/imports/own.img", raw=f.read())
assert status < 300, said
e = api.task("POST", "/imports/own.img", {"id": 102, "name": "own", "cores": 1, "memory_mib": 128, "firmware": "bios"})
check(e is None and own() == set(), "a machine with a system in its disk:", e or "")
e = with_settings(102, networks=[], boot="device")
check(e and "none that holds a system" in e, "without a device, it cannot go first:", e)
check(api.task("DELETE", "/vms/100/devices/2") is None and api.task("POST", "/vms/102/devices", {"device": a["serial"]}) is None, "the drive goes to it")
before = set()
for firmware in ("bios", "uefi"):
    as_new()
    e = with_settings(102, networks=[], firmware=firmware, boot="device")
    check(e is None and view(102)["settings"]["boot"] == "device", firmware, "the drive first:", e or "")
    with open(f"{W}/data/vms/102/config.json") as f:
        kept = json.load(f)
    # It refuses settings with something that it does not know, and passes over what is beside them: other things that came later may be there too.
    beside = kept.get("later", {}).get("now", {})
    check(kept["settings"]["boot"] == "disk" and beside.get("given_first") is True and not beside.keys() & kept["settings"].keys(),
          "what an older version reads is the disk first, and nothing that it does not know", kept["settings"], kept.get("later"))
    e = api.task("POST", "/vms/102/power/start")
    check(e is None and wrote(firmware, "one") == "one", firmware, "it started from the drive", e or "")
    check(api.task("POST", "/vms/102/power/stop") is None and own() == before, firmware, "and not from its disk", own())
    as_new()
    check(with_settings(102, boot="disk") is None and api.task("POST", "/vms/102/power/start") is None and state(2, 102) == "attached", firmware, "without the choice, with the drive there")
    before = before | {firmware}
    check(wait(lambda: own() == before, 180), firmware, "it started from its disk", own())
    check(api.task("POST", "/vms/102/power/stop") is None and wrote(firmware, "one", seconds=2) is None, firmware, "and not from the drive")
os.unlink(f"{W}/own.raw")

print("--- cards")
def pci(address):
    d = f"/sys/bus/pci/devices/{address}/driver"
    return os.path.basename(os.path.realpath(d)) if os.path.exists(d) else None
def cards():
    return {d["what"]: d for d in api.call("GET", "/devices")[1]["data"] if d["bus"] == "pci" and "Virtio" not in d["name"]}
for c in cards().values():
    print("    ", c)
net, nvme = cards()["Network card"], cards()["NVMe drive"]
where = {k: [a for a in os.listdir("/sys/bus/pci/devices") if open(f"/sys/bus/pci/devices/{a}/class").read().startswith(c)] for k, c in (("net", "0x0200"), ("nvme", "0x0108"))}
where["net"] = sorted(a for a in where["net"] if pci(a) == "e1000e")
check(len(where["net"]) == 2 and any("With it goes" in n for n in net["notes"]), "the two functions of the network card go together")
nic = os.listdir(f"/sys/bus/pci/devices/{where['net'][0]}/net")[0]
subprocess.run(["ip", "link", "set", nic, "up"], check=True)
e = api.task("POST", "/vms/101/devices", {"device": net["port"]})
check(e and nic in e, "a card of the network that is on is refused:", e)
subprocess.run(["ip", "link", "set", nic, "down"], check=True)
subprocess.run(["mkfs.ext4", "-q", "-F", "/dev/nvme0n1p2"], check=True)
subprocess.run(["mount", "/dev/nvme0n1p2", f"{W}/mnt"], check=True)
e = api.task("POST", "/vms/101/devices", {"device": nvme["port"]})
check(e and f"{W}/mnt" in e, "a mounted drive is refused:", e)
subprocess.run(["umount", f"{W}/mnt"], check=True)
for c in (nvme, net):
    check(api.task("POST", "/vms/101/devices", {"device": c["port"]}) is None, "given:", c["name"])
manager.terminate(); manager.wait()
manager = start_manager(8 << 20)
e = api.task("POST", "/vms/101/power/start")
check(e and "LimitMEMLOCK" in e and pci(where["nvme"][0]) == "nvme", "without leave to keep its memory in its place it does not start:", e)
manager.terminate(); manager.wait()
manager = start_manager()
e = api.task("POST", "/vms/101/power/start")
check(e is None and view(101)["status"] == "running", "it starts with both", e or "")
check(view(101)["confinement"]["level"] == "full" and [state(s, 101) for s in (11, 12)] == ["attached"] * 2, "attached, and QEMU is confined", view(101).get("device_states"))
check({pci(a) for a in where["net"] + where["nvme"]} == {"vfio-pci"}, "the node does not have them")
pid = int(subprocess.check_output(["pgrep", "-n", "qemu-system"]))
check("unlimited" in next(l for l in open(f"/proc/{pid}/limits") if "locked memory" in l), "its memory stays in its place")
check(api.task("DELETE", "/vms/101/devices/11") is not None and api.task("POST", "/vms/101/migrate", {"node": "x"}) is not None, "it is not taken away while it runs, and the machine does not move")
check(wrote("bios", "card"), "it started from the card, and wrote in it")
helper.kill(); helper.wait(); manager.kill(); manager.wait()
helper = start_helper(); manager = start_manager()
time.sleep(5)
check([state(s, 101) for s in (11, 12)] == ["attached"] * 2 and pci(where["nvme"][0]) == "vfio-pci", "after killing the service and the server it still has them")
os.kill(pid, 9)
check(wait(lambda: pci(where["nvme"][0]) == "nvme" and {pci(a) for a in where["net"]} == {"e1000e"}, 15), "QEMU dies, and the node has them again")
check(wait(lambda: os.path.exists("/dev/nvme0n1p2"), 15), "with its disk")
check(wait(lambda: view(101)["status"] == "stopped"), "off")
print("--- what the node keeps")
nvme = next(d["port"] for d in api.call("GET", "/devices")[1]["data"] if d["what"] == "NVMe drive")
def refusal():
    return wait(lambda: next(d["why"] for d in api.call("GET", "/devices")[1]["data"] if d["port"] == nvme), 10)
subprocess.run(["udevadm", "settle"])
# Not by its name: this one is run by a person.
shutil.copy("/usr/bin/sleep", f"{W}/multipath")
with open("/dev/nvme0n1") as f:
    p = subprocess.Popen([f"{W}/multipath", "100"], stdin=f)
e = api.task("POST", "/vms/101/power/start")
check("The program multipath" in (refusal() or "") and e and "The program multipath" in e, "a multipath that a person runs uses it:", e)
p.kill(); p.wait()
subprocess.run(["modprobe", "dm-mod"])
subprocess.run(["dmsetup", "create", "kept", "--table", "0 2048 linear /dev/nvme0n1 0"], check=True)
subprocess.run(["udevadm", "settle"])
e = api.task("POST", "/vms/101/power/start")
check(e and "as part of another disk" in e, "a disk made on it, as LVM and multipath do, keeps it:", e)
subprocess.run(["dmsetup", "remove", "--retry", "kept"], check=True)
print("--- the card with UEFI")
check(with_firmware(101, "uefi") is None and api.task("POST", "/vms/101/power/start") is None, "it starts")
check(wrote("uefi", "card") and pci(where["nvme"][0]) == "vfio-pci", "it started from the card, and wrote in it")
check(api.task("POST", "/vms/101/power/stop") is None, "off")
print("--- restarted at once")
# At once, and udev looks at the drive again and again while it is of the node.
looks = subprocess.Popen(["sh", "-c", "n=0; while [ ! -e $0 ]; do { echo change > /sys/block/nvme0n1/uevent; } 2>/dev/null && n=$((n+1)); sleep 0.02; done; echo $n", f"{W}/enough"], stdout=subprocess.PIPE, text=True)
for firmware in ("uefi", "bios") * 5:
    said = [with_firmware(101, firmware), api.task("POST", "/vms/101/power/start"), time.sleep(3), view(101)["status"], api.task("POST", "/vms/101/power/stop")]
    check(said == [None, None, None, "running", None], "on and off with", firmware, said)
open(f"{W}/enough", "w").close()
print("     udev was sent to look at it", looks.communicate()[0].strip(), "times")
outside("device_del net")
check(wait(lambda: not os.path.exists(f"/sys/bus/pci/devices/{where['net'][0]}"), 20), "the network card is taken out of the node")
e = api.task("POST", "/vms/101/power/start")
check(e and "not in the node" in e and wait(lambda: pci(where["nvme"][0]) == "nvme", 10), "it does not start without it, and the other one is of the node:", e)
manager.terminate(); manager.wait(); helper.kill()
# Its launcher is beside it, as when it is built.
if os.path.exists(f"{BIN}/tried/test"):
    print("--- one device to a QEMU that cannot reach it by its name, from the tests of the crate")
    stick = usb("OX5678")
    file = "/dev/bus/usb/%03d/%03d" % tuple(int(open(f"{stick}/{f}").read()) for f in ("busnum", "devnum"))
    os.chown(file, who.pw_uid, who.pw_gid)
    r = subprocess.run([f"{BIN}/tried/test", "--exact", "--ignored", "--nocapture", "confine::tests::a_device_of_usb_is_handed_over"], user=who.pw_uid, group=who.pw_gid, extra_groups=[], cwd=W,
        env={"PATH": os.environ["PATH"], "HOME": W, "OXHIVE_TEST_USB": file}, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, timeout=120)
    check(r.returncode == 0 and "1 passed" in r.stdout, "handed over:", r.stdout[-3000:])
for f in ("vm.log", "helper.log"):
    print(f"--- {f}", open(f"{W}/{f}").read()[-3000:], sep="\n")
end()
