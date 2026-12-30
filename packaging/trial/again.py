#!/usr/bin/env python3
"""A real Linux that works goes from one QEMU to another of the same computer, hundreds of times and without Oxhive, to know who is to blame when
one is silent after a move.

    sudo packaging/trial/again.py flat IMAGE [SECONDS]     in this computer, with the QEMU of Debian 13 in a container
    again.py run GUEST SECONDS                             here and now, with the QEMU that there is (levels.py does it inside a server)

The Linux is that of moves.py: it sends a packet every 5 ms, changes 50 MiB of memory per second and writes files all the time. After each move it
is listened to for 6 seconds. If it is silent, the end of its console is shown, and another one starts. By turns the machine has only a disk and a
card, or also the devices with which Oxhive gives memory back, and its way of moving.
It ends with 0 if it was always heard, and with 1 if not."""
import collections, json, os, shutil, socket, subprocess, sys, time

HERE = os.path.dirname(os.path.abspath(__file__))
WAYS = {
    "bare": ([], []),
    "as Oxhive": (["-device", "virtio-balloon-pci,free-page-reporting=on,deflate-on-oom=on", "-object", "rng-random,id=r,filename=/dev/urandom", "-device", "virtio-rng-pci,rng=r"], ["pause-before-switchover", "auto-converge"]),
}


class Machine:
    def __init__(self, work, n, more, disk, comes):
        self.at = f"{work}/{n}"
        cpu = "max,vmx=off,svm=off"
        args = ["qemu-system-x86_64", "-machine", "q35", "-accel", "kvm", "-cpu", cpu, "-smp", "2", "-m", "768", "-nodefaults", "-display", "none", "-vga", "std",
                "-drive", f"file={disk},if=none,id=d,format=qcow2", "-device", "virtio-blk-pci,drive=d",
                "-netdev", "user,id=n,net=10.213.78.0/24,host=10.213.78.1,dhcpstart=10.213.78.100", "-device", "virtio-net-pci,netdev=n,romfile=",
                "-chardev", f"file,id=c,path={work}/console,append=on", "-serial", "chardev:c", "-qmp", f"unix:{self.at}.qmp,server=on,wait=off", *more]
        self.p = subprocess.Popen(args + (["-incoming", f"unix:{self.at}.move"] if comes else []), stdout=sys.stdout, stderr=subprocess.STDOUT)
        for _ in range(200):
            try:
                self.s = socket.socket(socket.AF_UNIX)
                self.s.connect(f"{self.at}.qmp")
                break
            except OSError:
                time.sleep(0.05)
        self.f = self.s.makefile("rw")
        self.f.readline()
        self.ask("qmp_capabilities")

    def ask(self, what, **a):
        self.f.write(json.dumps({"execute": what, "arguments": a}) + "\n")
        self.f.flush()
        while line := self.f.readline():
            v = json.loads(line)
            if "error" in v:
                raise RuntimeError(f"{what}: {v}")
            if "return" in v:
                return v["return"]
        raise RuntimeError(f"{what}: QEMU ended")

    def end(self):
        self.p.kill()
        self.p.wait()


def heard(ears, seconds, enough=20):
    """Whether some packets come in that time."""
    end, n = time.monotonic() + seconds, 0
    ears.settimeout(0.5)
    while time.monotonic() < end:
        try:
            ears.recv(500)
            n += 1
        except TimeoutError:
            pass
        if n >= enough:
            return True
    return False


def drain(ears):
    ears.setblocking(False)
    try:
        while True:
            ears.recv(500)
    except BlockingIOError:
        pass


def move(one, two, caps):
    one.ask("migrate-set-capabilities", capabilities=[{"capability": c, "state": True} for c in caps])
    one.ask("migrate-set-parameters", **{"max-bandwidth": 1 << 33, "downtime-limit": 300})
    one.ask("migrate", uri=f"unix:{two.at}.move")
    end, told = time.monotonic() + 120, False
    while (s := one.ask("query-migrate"))["status"] != "completed":
        if s["status"] == "pre-switchover" and not told:
            told = True
            one.ask("migrate-continue", state="pre-switchover")
        if s["status"] == "failed" or time.monotonic() > end:
            raise RuntimeError(f"it did not go: {s}")
        time.sleep(0.02)
    while two.ask("query-status")["status"] != "running":
        time.sleep(0.02)


def run(guest, seconds):
    work = os.path.dirname(os.path.abspath(guest)) + "/again"
    shutil.rmtree(work, ignore_errors=True)
    os.makedirs(work)
    ears = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    ears.setsockopt(socket.SOL_SOCKET, socket.SO_RCVBUF, 1 << 20)
    ears.bind(("127.0.0.1", 7005))
    print(open("/proc/cpuinfo").read().split("model name")[1].split("\n")[0], "|", subprocess.run(["qemu-system-x86_64", "--version"], capture_output=True, text=True).stdout.split("\n")[0], flush=True)
    good, bad, n, end, turn = collections.Counter(), collections.Counter(), 0, time.monotonic() + seconds, 0
    while time.monotonic() < end:
        way = list(WAYS)[turn % len(WAYS)]
        turn += 1
        more, caps = WAYS[way]
        open(f"{work}/console", "w").close()
        disk = f"{work}/disk"
        subprocess.run(["qemu-img", "create", "-q", "-f", "qcow2", "-b", os.path.abspath(guest), "-F", "qcow2", disk], check=True)
        # What the one before sent is not of this one, which would be moved before its system starts.
        drain(ears)
        one = Machine(work, n, more, disk, False)
        if not heard(ears, 600):
            raise SystemExit("the machine never started: " + open(f"{work}/console", errors="replace").read()[-3000:])
        time.sleep(15)
        for _ in range(25):
            n += 1
            two = Machine(work, n, more, disk, True)
            try:
                move(one, two, caps)
            except RuntimeError as e:
                print(way, e, flush=True)
                two.end()
                break
            one.end()
            one = two
            drain(ears)
            if heard(ears, 6):
                good[way] += 1
                time.sleep(1)
                continue
            bad[way] += 1
            time.sleep(5)
            print(f"SILENT after move {n}, {way}: {one.ask('query-status')}\n" + open(f"{work}/console", errors="replace").read()[-6000:], flush=True)
            break
        one.end()
        print("until now, heard:", dict(good), "silent:", dict(bad), flush=True)
    return 1 if bad else 0


if __name__ == "__main__":
    if sys.argv[1] == "run":
        sys.exit(run(sys.argv[2], int(sys.argv[3])))
    seconds, image = (sys.argv[3] if len(sys.argv) > 3 else "3300"), sys.argv[2]
    sys.path.insert(0, HERE)
    import moves
    work = "/var/tmp/again"
    os.makedirs(work, exist_ok=True)
    os.rename(moves.image(image, work, True), f"{work}/guest.qcow2")
    shutil.copy(__file__, work)
    sys.exit(subprocess.run(["docker", "run", "--rm", "--privileged", "--device", "/dev/kvm", "-v", f"{work}:/w", "debian:trixie", "sh", "-c",
        f"apt-get update -qq && DEBIAN_FRONTEND=noninteractive apt-get install -yqq --no-install-recommends python3 qemu-system-x86 qemu-utils >/dev/null 2>&1; python3 /w/again.py run /w/guest.qcow2 {seconds}"]).returncode)
