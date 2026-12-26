#!/usr/bin/env python3
"""Whether the real services can hand a card of the node over, as the package leaves them. There is no QEMU here: what it
would do with the card is done by this, with its user and inside the service of Oxhive, whose limits are the ones that forbid things.

    sudo packaging/trial/handed.py --throwaway [SERIAL]

Needs the package installed. Only for a computer that is thrown away after. The first part needs the driver vfio-pci; the
second one, an IOMMU too and an NVMe drive with that serial number that nobody uses. What cannot be tried here is
told as UNPROVED, with what it lacks, and never as good."""
import errno, fcntl, glob, json, os, pwd, socket, stat, struct, subprocess, sys, time

SOCKET, UNIT, SOCKET_UNIT = "/run/oxhive-devices/vm.sock", "oxhive.service", "oxhive-devices.socket"
DRIVER = "/sys/bus/pci/drivers/vfio-pci"
failed = []


def check(good, *what):
    print("ok  " if good else "FAIL", *what, flush=True)
    if not good:
        failed.append(what)
    return good


def unproved(*what):
    print("UNPROVED", *what, flush=True)


def wait(what, seconds=30):
    end = time.time() + seconds
    while not (v := what()) and time.time() < end:
        time.sleep(0.5)
    return v


def show(unit, *names):
    r = subprocess.run(["systemctl", "show", unit, *(f"-p{n}" for n in names)], capture_output=True, text=True, check=True)
    return dict(l.split("=", 1) for l in r.stdout.splitlines())


def inside(work, user=None):
    """What `work` returns in a process of the service, whose devices are only those that it is let use."""
    pid = show(UNIT, "MainPID")["MainPID"]
    group = "/sys/fs/cgroup" + open(f"/proc/{pid}/cgroup").read().split("::")[1].strip()
    r, w = os.pipe()
    if not (child := os.fork()):
        try:
            with open(f"{group}/cgroup.procs", "w") as f:
                f.write(str(os.getpid()))
            if user:
                os.setgroups([])
                os.setgid(user.pw_gid)
                os.setuid(user.pw_uid)
            said = work()
        except BaseException as e:
            said = f"{type(e).__name__}: {e}"
        os.write(w, json.dumps(said).encode())
        os._exit(0)
    os.close(w)
    with os.fdopen(r) as f:
        said = f.read()
    os.waitpid(child, 0)
    return json.loads(said)


def lets(major, minor):
    """If the service may use a device with that number, whether there is one or not."""
    node = "/dev/oxhive-trial"
    os.mknod(node, 0o600 | stat.S_IFCHR, os.makedev(major, minor))

    def work():
        try:
            os.close(os.open(node, os.O_RDWR | os.O_NONBLOCK))
        except OSError as e:
            return e.errno not in (errno.EPERM, errno.EACCES)
        return True
    try:
        return inside(work)
    finally:
        os.unlink(node)


def ask(question):
    """As the VM manager. The answer, and what has to stay open."""
    with socket.socket(socket.AF_UNIX) as s:
        s.settimeout(60)
        s.connect(SOCKET)
        s.sendall(json.dumps(question).encode() + b"\n")
        text, held = b"", []
        while True:
            data, fds, _, _ = socket.recv_fds(s, 65536, 4)
            held += fds
            if not data:
                return json.loads(text), held
            text += data


def use(group, address):
    """What QEMU does to take a card."""
    g, box = os.open(f"/dev/vfio/{group}", os.O_RDWR), os.open("/dev/vfio/vfio", os.O_RDWR)
    status = bytearray(struct.pack("II", 8, 0))
    fcntl.ioctl(g, 0x3B67, status)
    if not struct.unpack("II", status)[1] & 1:
        return "the group is not free of the node"
    fcntl.ioctl(g, 0x3B68, struct.pack("i", box))
    fcntl.ioctl(box, 0x3B66, 1)
    os.close(fcntl.ioctl(g, 0x3B6A, bytearray(address.encode() + b"\0")))
    return "open"


def driver(address):
    d = f"/sys/bus/pci/devices/{address}/driver"
    return os.path.basename(os.path.realpath(d)) if os.path.exists(d) else None


def loaded():
    if show(SOCKET_UNIT, "LoadState")["LoadState"] != "loaded":
        return print("     this version does not give cards", flush=True)
    if subprocess.run(["modinfo", "vfio-pci"], capture_output=True).returncode and not os.path.exists(DRIVER):
        return unproved("vfio-pci is there before Oxhive, and a card is handed over: this kernel does not have it")
    check(os.path.exists(DRIVER), "vfio-pci is loaded")
    s, o = show(SOCKET_UNIT, "Before", "ActiveState", "ActiveEnterTimestampMonotonic"), show(UNIT, "ExecMainStartTimestampMonotonic", "ActiveState")
    check("oxhive.service" in s["Before"].split() and s["ActiveState"] == o["ActiveState"] == "active", "its socket goes before Oxhive", s, o)
    at = [int(x) / 1e6 for x in (s["ActiveEnterTimestampMonotonic"], o["ExecMainStartTimestampMonotonic"])]
    check(0 < at[0] <= at[1], "and it did, this time: %.2f s and %.2f s" % tuple(at))
    # What counts is what the service that runs now may use. systemd looks up the number of the driver when it starts it.
    major = next((int(l.split()[0]) for l in open("/proc/devices") if l.split()[1:] == ["vfio"]), None)
    if check(major is not None, "the driver has a number"):
        # The second one is the log of the kernel, which root can open anywhere else.
        said = [lets(major, 0xFFFFE), lets(1, 11)]
        check(said == [True, False], "Oxhive may use the cards, and not what it has nothing to do with:", said)
    return True


def given(serial):
    if not glob.glob("/sys/kernel/iommu_groups/*") or not os.path.exists(DRIVER):
        return unproved("a card is handed over and comes back: there is no", "IOMMU" if os.path.exists(DRIVER) else "vfio-pci")
    found = [os.path.dirname(f) for f in glob.glob("/sys/class/nvme/*/serial") if open(f).read().strip() == serial]
    if not check(found, "the drive", serial, "is there"):
        return
    address = os.path.basename(os.path.realpath(f"{found[0]}/device"))
    user = pwd.getpwnam("oxhive")

    def take():
        # The drives of the node are looked at now and then, and one that is being read is refused.
        for _ in range(20):
            answer, _ = ask({"op": "list"})
            card = next((d for d in answer["Ok"] if d.get("bus") == "pci" and d["number"] == address), None)
            if not card:
                return f"{address} is not on the list"
            answer, held = ask({"op": "give", "id": card["port"]})
            if "Ok" in answer:
                a = answer["Ok"]
                return [a["parts"], driver(address), use(a["group"], address), len(held)]
            time.sleep(1)
        return answer
    said = inside(take, user)
    check(said == [[address], "vfio-pci", "open", 1], f"{address} is handed over, and opens as QEMU does, with its user and inside of Oxhive:", said)
    check(wait(lambda: driver(address) == "nvme", 20), "and it is of the node again after:", driver(address))
    check(wait(lambda: any(open(f).read().strip() == serial for f in glob.glob("/sys/class/nvme/*/serial")), 20), "with its drive")


if __name__ == "__main__":
    if sys.argv[1:2] != ["--throwaway"] or os.geteuid():
        raise SystemExit(__doc__)
    if loaded():
        given(sys.argv[2] if len(sys.argv) > 2 else "TRIAL1")
    sys.exit(bool(failed))
