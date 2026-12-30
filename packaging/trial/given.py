#!/usr/bin/env python3
"""Cards of a server given to a machine, by a person who uses the page, with everything real but the hardware: a server that
is a virtual one with a kernel, a disk and an IOMMU of its own, which QEMU emulates; in a slot of it a network card and in
another an NVMe drive; the package installed; and in the machine an Ubuntu that uses both.

    sudo packaging/trial/given.py --throwaway --deb DEB --newer DEB --image DEBIAN --inside UBUNTU --work DIR

The machine has no other network than the card that it is given, so whatever it says arrives by it. It writes in the drive
and says what it wrote, and all of that has to be there after each fault: Oxhive killed, the machine ended by force, the
power of the server cut, and a newer version installed while it runs. Needs KVM, also inside of the server, and Chrome with
chromedriver. This is not the same as a real card: those that do not start afresh, or do it badly, are not seen here."""
import argparse, hashlib, http.server, json, os, sys, threading

sys.dont_write_bytecode = True
from pressed import Page
from inside import image, machine, must, task
from installed import check, failed, wait
from servers import Servers

HOST, INSIDE, SERIAL = "198.51.100.2", "198.51.100.15", "GIVEN1"
BLOB = os.urandom(32 << 20)
said, asked = [], []

# Inside of the machine, at each start.
GUEST = r"""#!/usr/bin/python3
import glob, hashlib, json, os, subprocess, time, urllib.request
def sh(*a):
    return subprocess.run(a, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True).stdout.strip()
def until(what):
    while not (v := what()):
        time.sleep(1)
    return v
def nets():
    return {os.path.basename(p): os.path.basename(os.path.realpath(p + "/device/driver")) if os.path.exists(p + "/device/driver") else "" for p in glob.glob("/sys/class/net/*")}
card = until(lambda: next((n for n, d in nets().items() if d == "e1000e"), None))
sh("ip", "link", "set", card, "up")
sh("ip", "addr", "add", "@INSIDE/24", "dev", card)
boot = open("/proc/sys/kernel/random/boot_id").read().strip()
def tell(**v):
    r = urllib.request.Request("http://@HOST:@PORT/said", json.dumps({"boot": boot, **v}).encode())
    urllib.request.urlopen(r, timeout=5).read()
def hard(f):
    f.flush(); os.fsync(f.fileno())
drive = until(lambda: next((p for p in glob.glob("/sys/class/nvme/*") if open(p + "/serial").read().strip() == "@SERIAL"), None))
dev = "/dev/" + os.path.basename(drive) + "n1"
until(lambda: os.path.exists(dev))
new = not sh("blkid", dev)
if new:
    sh("mkfs.ext4", "-q", dev)
os.makedirs("/mnt/given", exist_ok=True)
mounted = sh("mount", dev, "/mnt/given")
big, sums, count = ("/mnt/given/" + n for n in ("big", "sum", "count"))
if not os.path.exists(sums):
    data = os.urandom(128 << 20)
    with open(big, "wb") as f:
        f.write(data); hard(f)
    with open(sums, "w") as f:
        f.write(hashlib.sha256(data).hexdigest()); hard(f)
    os.sync()
got = urllib.request.urlopen("http://@HOST:@PORT/blob", timeout=60).read()
have = [int(l) for l in open(count).read().split()] if os.path.exists(count) else []
tell(first=True, new=new, mounted=mounted, nets=nets(), blob=hashlib.sha256(got).hexdigest(), good=hashlib.sha256(open(big, "rb").read()).hexdigest() == open(sums).read(), have=len(have), whole=have == list(range(1, len(have) + 1)))
n = len(have)
with open(count, "a") as f:
    while True:
        n += 1
        f.write("%d\n" % n); hard(f)
        try:
            tell(n=n)
        except OSError:
            pass
        time.sleep(0.5)
"""

class Hears(http.server.BaseHTTPRequestHandler):
    def answer(self, body=b""):
        self.send_response(200)
        self.send_header("content-length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self):
        asked.append(self.path)
        self.answer(BLOB)

    def do_POST(self):
        said.append(json.loads(self.rfile.read(int(self.headers["content-length"]))))
        self.answer()

    def log_message(self, *_):
        pass


def last():
    return max((x["n"] for x in list(said) if "n" in x), default=0)


def goes_on(what):
    n = last()
    check(wait(lambda: last() > n + 5, 60), what, "from", n, "to", last())


def main():
    hears = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Hears)
    threading.Thread(target=hears.serve_forever, daemon=True).start()
    os.makedirs(A.work, exist_ok=True)
    drive = f"{A.work}/given.img"
    with open(drive, "wb") as f:
        f.truncate(1 << 30)
    slots = ["-device", "intel-iommu,intremap=on,caching-mode=on",
        "-netdev", f"user,id=given,net=198.51.100.0/24,host={HOST}", "-device", "pcie-root-port,id=slot1,chassis=11,slot=11", "-device", "e1000e,bus=slot1,netdev=given",
        "-drive", f"file={drive},format=raw,if=none,id=given1", "-device", "pcie-root-port,id=slot2,chassis=12,slot=12", "-device", f"nvme,bus=slot2,drive=given1,serial={SERIAL}"]
    # The other one is only there to be told no.
    with Servers(["a", "other"], image=A.image, memory={"a": 5120, "other": 1536}, cpus={"a": 3, "other": 1}, qemu={"a": slots}, machine={"a": "q35,kernel-irqchip=split"}) as s:
        with_server(s, s["a"], hears.server_address[1])
    print("asked by the card:", len(asked), "said by the card:", len(said))


def with_server(s, a, port):
    s.install(A.deb)
    s.pair(a, s["other"])
    print(a.sh(". /etc/os-release; echo $PRETTY_NAME; uname -r; qemu-system-x86_64 --version | head -1; ls /sys/kernel/iommu_groups | wc -l; ls -l /dev/kvm"))
    look = lambda kind: a.sh(f"for d in /sys/bus/pci/devices/*; do case $(cat $d/class) in {kind}*) if [ -e $d/driver ]; then basename $(readlink $d/driver); else echo none; fi;; esac; done").split()
    nvme = lambda: look("0x0108")
    nic = lambda: [d for d in look("0x0200") if not d.startswith("virtio")]
    ours = lambda want: wait(lambda: nvme() == [want[0]] and nic() == [want[1]], 40)
    check(ours(("nvme", "e1000e")), "the server uses both:", nvme(), nic())
    # One of the network that is on is not given.
    a.sh("for n in /sys/class/net/*; do if [ \"$(basename $(readlink $n/device/driver || echo none))\" = e1000e ]; then ip link set $(basename $n) down; fi; done")

    image(a, A.inside, GUEST.replace("@INSIDE", INSIDE).replace("@HOST", HOST).replace("@PORT", str(port)).replace("@SERIAL", SERIAL), A.work)
    machine(a, 100, "given", [], memory=1024)
    vm = lambda: a.api("GET", "/vms/100")[1]
    attached = lambda: [d["state"] for d in vm().get("device_states", [])] == ["attached"] * 2

    print("--- given in the page")
    panel = "//section[.//h2[.='Devices']]"
    with Page(A.work) as page:
        page.enter(a.page(), "admin", a.first_password())
        for kind in ("NVMe drive", "Network card"):
            page.go(a.page().rstrip("/") + "/#/vm/100")
            page.press(f"{panel}//button[contains(.,'Give')]")
            page.press(f"//dialog//label[contains(.,'{kind}, ')]//input[not(@disabled)]")
            page.picture(kind.split()[0])
            page.press("//dialog//button[normalize-space(.)='Give']")
            check(page.find(f"{panel}//li[contains(.,'{kind}')]"), "the page has it:", kind)
        page.picture("given")
    check(len(vm()["devices"]) == 2, "and the machine too")

    print("--- used")
    must(task(a, "POST", "/vms/100/power/start"))
    check(ours(("vfio-pci", "vfio-pci")), "the server does not have them:", nvme(), nic())
    boots = set()

    def began(what, new=False):
        x = wait(lambda: next((x for x in list(said) if x.get("first") and x["boot"] not in boots), None), 600)
        if not check(x, what, "and speaks by the card that it was given"):
            print(json.dumps(vm(), indent=1), a.run("journalctl -u oxhive-devices -u oxhive --no-pager -n 60; tail -n 40 /var/lib/oxhive/logs/vm.log")[1])
            raise SystemExit("it cannot go on")
        boots.add(x["boot"])
        check(sorted(x["nets"].values()) == ["", "e1000e"], "it has no other card:", x["nets"])
        check(x["blob"] == hashlib.sha256(BLOB).hexdigest(), "32 MiB arrive whole by it")
        check(x["new"] == new and x["good"] and x["whole"], "the drive has what was written:", {k: x[k] for k in ("new", "mounted", "good", "have", "whole")})
        return x
    began("a Linux starts", new=True)
    goes_on("it writes and speaks,")
    check(attached(), "and Oxhive says it:", vm()["device_states"])

    print("--- what is refused")
    to = {"node": s["other"].api("GET", "/nodes")[1]["fingerprint"]}
    v = a.api("POST", "/vms/100/migrate/check", to)
    check(v[0] == 200 and "devices of this node" in json.dumps(v[1]), "it is said before trying that it does not move:", v)
    e = task(a, "POST", "/vms/100/migrate", to)
    check(e and "devices of this node" in e, "it does not move:", e)
    e = task(a, "POST", "/vms/100/power/suspend")
    check(e and "together with a device" in e, "nor is suspended:", e)
    for d in vm()["devices"]:
        e = task(a, "DELETE", f"/vms/100/devices/{d['slot']}")
        check(e, "nor is it taken away while it runs:", e)
    goes_on("and it goes on as if nothing,")

    print("--- Oxhive is killed, and starts again")
    pid = a.sh("pgrep -n qemu-system").strip()
    a.sh("systemctl kill -s KILL oxhive-devices.service; kill -9 $(pgrep -x oxhive-vm) $(systemctl show -p MainPID --value oxhive.service) || true")
    check(wait(lambda: a.api("GET", "/vms/100")[0] == 200, 90), "Oxhive is back by itself")
    check(a.sh("pgrep -n qemu-system").strip() == pid and wait(attached, 60), "the machine is the same process, and it is known what it has")
    goes_on("it goes on,")

    print("--- a newer version is installed while it runs")
    a.put(A.newer, "/root/newer.deb")
    old = a.sh("dpkg-query -Wf '${Version}' oxhive")
    a.run("DEBIAN_FRONTEND=noninteractive apt-get install -y /root/newer.deb", limit=600)
    now = a.sh("dpkg-query -Wf '${Version}' oxhive")
    check(old != now and wait(lambda: a.api("GET", "/vms/100")[0] == 200, 90) and a.sh("pgrep -n qemu-system").strip() == pid, "the machine does not notice:", old, "to", now)
    check(wait(attached, 60), "it is known what it has")
    goes_on("it goes on,")

    def back(what):
        check(ours(("nvme", "e1000e")), what, "both are of the server again:", nvme(), nic())
        a.sh(f"udevadm settle; mkdir -p /root/m; mount /dev/$(basename $(dirname $(grep -l {SERIAL} /sys/class/nvme/*/serial)))n1 /root/m")
        sums = a.sh("sha256sum /root/m/big | cut -d' ' -f1; cat /root/m/sum; echo; wc -l </root/m/count").split()
        check(sums[0] == sums[1] and int(sums[2]) >= last(), "the server reads in the drive what the machine wrote:", sums[2], "of", last())
        a.sh("umount /root/m")

    print("--- the machine is ended by force")
    a.sh(f"kill -9 {pid}")
    check(wait(lambda: vm()["status"] == "stopped", 60), "it is off")
    back("without anybody asking,")
    n = last()
    must(task(a, "POST", "/vms/100/power/start"))
    x = began("given again by the newer version, it starts")
    check(x["have"] >= n, "nothing that it said is missing:", x["have"], "of", n)

    print("--- the power of the server is cut")
    goes_on("before,")
    a.cut_power()
    n = last()
    a.start()
    x = began("the server comes back and starts the machine by itself")
    check(x["have"] >= n, "nothing that it said is missing:", x["have"], "of", n)

    print("--- taken away")
    must(task(a, "POST", "/vms/100/power/stop"))
    back("switched off,")
    for d in vm()["devices"]:
        must(task(a, "DELETE", f"/vms/100/devices/{d['slot']}"))
    check(not vm().get("devices"), "it has none")


if __name__ == "__main__":
    p = argparse.ArgumentParser()
    p.add_argument("--throwaway", action="store_true", required=True)
    for n in ("deb", "newer", "image", "inside", "work"):
        p.add_argument(f"--{n}", required=True)
    A = p.parse_args()
    main()
    sys.exit(bool(failed))
