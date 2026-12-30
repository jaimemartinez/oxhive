#!/usr/bin/env python3
"""Linux for ARM with a native kernel (src/guest-arm.sh), from the official image of a distribution to a machine in use.

    python3 fast.py SYSTEM ARCH FOLDER [TIMES]     debian-13, ubuntu-24.04, ubuntu-26.04     arm64, armhf

It needs KVM, qemu-system-x86, qemu-utils, genisoimage, gcc and ssh. It makes the machine, enters by ssh, looks at what a person
would, and measures the same work (uses.sh) in it and in the image as it comes, which is what "native" means here. It says each
thing that fails and goes on, and ends with 1 if one of them did."""
import hashlib, json, os, re, shutil, subprocess, sys, time, urllib.request
import trial

HERE = os.path.dirname(os.path.abspath(__file__))
CLOUD = "https://cloud.debian.org/images/cloud"
UBUNTU = "https://cloud-images.ubuntu.com/releases"
SYSTEMS = {
    "debian-13": (f"{CLOUD}/trixie/latest", "debian-13-generic-amd64.qcow2", "SHA512SUMS"),
    "ubuntu-24.04": (f"{UBUNTU}/24.04/release", "ubuntu-24.04-server-cloudimg-amd64.img", "SHA256SUMS"),
    "ubuntu-26.04": (f"{UBUNTU}/26.04/release", "ubuntu-26.04-server-cloudimg-amd64.img", "SHA256SUMS"),
}
MACHINE = {"arm64": "aarch64", "armhf": "armv7l"}
APT = "sudo DEBIAN_FRONTEND=noninteractive apt-get -o DPkg::Lock::Timeout=300"
BAD = []


def sh(*a, **k):
    return subprocess.run(a, check=True, **k)


def image(system):
    at, name, sums = SYSTEMS[system]
    path = f"{DIR}/{name}"
    sh("curl", "-fsSL", "--retry", "5", "-o", path, f"{at}/{name}")
    said = urllib.request.urlopen(f"{at}/{sums}").read().decode()
    want = next(l.split()[0] for l in said.splitlines() if l.split()[1].lstrip("*") == name)
    with open(path, "rb") as f:
        got = hashlib.file_digest(f, "sha512" if "512" in sums else "sha256").hexdigest()
    if got != want:
        raise SystemExit("FAILED: the sum of the image is not the published one")
    return path


class Machine:
    def __init__(self, name, base, port, arch=None):
        self.name, self.port, self.dir = name, port, f"{DIR}/{name}"
        os.makedirs(f"{self.dir}/seed")
        self.disk = f"{self.dir}/disk.qcow2"
        sh("qemu-img", "create", "-q", "-f", "qcow2", "-F", "qcow2", "-b", base, self.disk, "20G")
        key = open(f"{DIR}/key.pub").read().strip()
        user = {"hostname": name, "users": [{"name": "ana", "sudo": "ALL=(ALL) NOPASSWD:ALL", "shell": "/bin/bash", "ssh_authorized_keys": [key]}]}
        if arch:
            script = open(f"{HERE}/../../../src/guest-arm.sh").read().replace("arm=ARCH", f"arm={arch}").replace("compiler=NO", "compiler=no")
            user["write_files"] = [{"path": "/var/lib/cloud/scripts/per-boot/oxhive-arm", "permissions": "0755", "content": script}]
        for f, t in (("meta-data", json.dumps({"instance-id": name})), ("user-data", "#cloud-config\n" + json.dumps(user))):
            open(f"{self.dir}/seed/{f}", "w").write(t)
        sh("genisoimage", "-quiet", "-J", "-R", "-V", "cidata", "-o", f"{self.dir}/seed.iso", f"{self.dir}/seed")
        self.start()

    def start(self):
        self.began = time.time()
        self.p = subprocess.Popen(self.command())

    def command(self):
        return ["qemu-system-x86_64", "-accel", "kvm", "-cpu", "host", "-smp", "2", "-m", "4G", "-nodefaults", "-display", "none",
                "-serial", f"file:{self.dir}/console-{int(self.began)}", "-device", "virtio-vga", "-device", "virtio-rng-pci",
                "-drive", f"file={self.disk},if=virtio,cache=none,aio=native,discard=unmap", "-drive", f"file={self.dir}/seed.iso,if=virtio,format=raw,readonly=on",
                "-netdev", f"user,id=n,hostfwd=tcp:127.0.0.1:{self.port}-:22", "-device", "virtio-net-pci,netdev=n"]

    def ssh(self, command, limit=600, stdin=None):
        a = ["ssh", "-q", "-i", f"{DIR}/key", "-p", str(self.port), "-o", "StrictHostKeyChecking=no", "-o", "UserKnownHostsFile=/dev/null", "-o", "ConnectTimeout=5", "ana@127.0.0.1", command]
        try:
            r = subprocess.run(a, stdin=stdin or subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, timeout=limit)
            return r.returncode, r.stdout.decode(errors="replace")
        except subprocess.TimeoutExpired as e:
            return 124, (e.stdout or b"").decode(errors="replace") + "\n(too long)"

    def wait(self, command, want, limit):
        while time.time() - self.began < limit and self.p.poll() is None:
            if want in self.ssh(command, 20)[1]:
                return time.time() - self.began
            if self.gave_up():
                self.console()
                raise SystemExit(f"FAILED: {self.name} could not be made for ARM")
            # Entering costs it something, and to be made takes minutes.
            time.sleep(5 if limit > 900 else 0.5)
        self.console()
        raise SystemExit(f"FAILED: {self.name} did not answer {want!r} to {command!r} in {limit} s")

    def gave_up(self):
        files = [f for f in os.listdir(self.dir) if f.startswith("console-")]
        return any(re.search(rb"could not be made \(code|small shell to look at it|You are in emergency mode", open(f"{self.dir}/{f}", "rb").read()) for f in files)

    def console(self):
        for f in sorted(f for f in os.listdir(self.dir) if f.startswith("console-")):
            text = re.sub(r"\x1b\[[0-9;?]*[a-zA-Z]", "", open(f"{self.dir}/{f}", errors="replace").read())
            lines = text.splitlines()
            print(f"--- {self.name}, {f}\n" + "\n".join([l for l in lines[:-150] if re.search("oxhive|cloud-init\\[|Linux version|FAILED", l)] + ["..."] + lines[-150:]), flush=True)

    def stop(self):
        self.ssh("sudo poweroff", 20)
        try:
            self.p.wait(120)
            return True
        except subprocess.TimeoutExpired:
            self.p.kill()
            self.p.wait()
            return False


def look(m, what, command, want=None, limit=600):
    began = time.time()
    code, said = m.ssh(command, limit)
    good = code == 0 and (want is None or re.search(want, said, re.M) is not None)
    print(f"{'ok    ' if good else 'FAILED'} {what} ({time.time() - began:.0f} s, code {code})\n    " + "\n    ".join(said.strip().splitlines()[-90:]), flush=True)
    if not good:
        BAD.append(what)


def project(at):
    """Sixty files of C as those of any program: they read the usual headers, and have some functions each."""
    os.makedirs(at)
    n = range(60)
    with open(f"{at}/all.h", "w") as f:
        f.write("#include <ctype.h>\n#include <errno.h>\n#include <math.h>\n#include <stdio.h>\n#include <stdlib.h>\n#include <string.h>\n#include <time.h>\n#include <unistd.h>\n"
                "struct item { char name[32]; double value; struct item *next; };\n" + "".join(f"int part_{i}(struct item **all, int n);\n" for i in n))
    for i in n:
        with open(f"{at}/part_{i}.c", "w") as f:
            f.write('#include "all.h"\n')
            for k in range(8):
                f.write(f"""static int step_{k}(struct item **all, int n) {{
    int found = 0;
    for (int i = 0; i < n; i++) {{
        struct item *it = malloc(sizeof *it);
        if (!it) return -1;
        snprintf(it->name, sizeof it->name, "p{i}-{k}-%d", i);
        it->value = sqrt(i * {k + 1}.5) + strlen(it->name);
        it->next = *all;
        *all = it;
    }}
    for (struct item *it = *all; it; it = it->next) {{
        if (isdigit((unsigned char)it->name[strlen(it->name) - 1]) && it->value > {i}.0) found++;
        if (strstr(it->name, "-{k}-") && fmod(it->value, {k + 2}.0) < 1.0) found += 2;
    }}
    return found;
}}
""")
            f.write(f"int part_{i}(struct item **all, int n) {{ int t = 0; " + " ".join(f"t += step_{k}(all, n);" for k in range(8)) + " return t; }\n")
    with open(f"{at}/main.c", "w") as f:
        f.write('#include "all.h"\nint main(void) { int t = 0;\n' + "".join(f"{{ struct item *all = NULL; t += part_{i}(&all, 5); }}\n" for i in n) + 'printf("%d\\n", t); return 0; }\n')
    with open(f"{at}/Makefile", "w") as f:
        f.write("objects = main.o " + " ".join(f"part_{i}.o" for i in n) + "\nall: $(objects)\n\tgcc -o $@ $^ -lm\n%.o: %.c all.h\n\tgcc -O2 -Wall -c -o $@ $<\n")


def measure(m, times, out):
    with open(f"{DIR}/uses.tar", "rb") as f:
        m.ssh("rm -rf uses && mkdir uses && tar -x -C uses", stdin=f)
    look(m, "the programs that are measured", f"{APT} install -yq gcc g++ make python3 openssl nginx-light curl >x 2>&1; r=$?; tail -5 x; sudo systemctl disable --now nginx; exit $r", limit=1500)
    for _ in range(times):
        said = m.ssh("sh uses/uses.sh 1 http://10.0.2.2:8088/big", 1200)[1]
        if "FINISHED" not in said:
            BAD.append(f"measuring in the {m.name} one")
        print("\n".join(l for l in said.splitlines() if not l.startswith("R ")), flush=True)
        for name, value, unit in re.findall(r"^R (\S+) ([\d.]+) (.+)$", said, re.M):
            out.setdefault(name, []).append((float(value), unit))


def main():
    global DIR
    system, arch, DIR = sys.argv[1:4]
    DIR, times = os.path.abspath(DIR), int(sys.argv[4]) if len(sys.argv) > 4 else 3
    os.makedirs(f"{DIR}/uses")
    os.makedirs(f"{DIR}/www")
    sh("ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-f", f"{DIR}/key")
    base = image(system)
    for f in ("uses.sh", "work.c"):
        shutil.copy(f"{HERE}/{f}", f"{DIR}/uses/{f}")
    open(f"{DIR}/uses/big.c", "w").write(trial.big_source())
    project(f"{DIR}/uses/project")
    sh("gcc", "-O2", "-static", "-pthread", f"{HERE}/work.c", "-o", f"{DIR}/uses/work-native")
    sh("tar", "-cf", f"{DIR}/uses.tar", "-C", f"{DIR}/uses", ".")
    with open(f"{DIR}/www/big", "wb") as f:
        f.write(os.urandom(1 << 20) * 500)
    web = subprocess.Popen([sys.executable, "-m", "http.server", "8088", "--bind", "127.0.0.1", "-d", f"{DIR}/www"], stderr=subprocess.DEVNULL)
    results = {"native": {}, "fast": {}, "compiler": {}}
    own, name = "dpkg --print-architecture", MACHINE[arch]
    m = Machine("fast", base, 2301, arch)
    n = None
    try:
        print(f"from the image to a system for ARM that answers by ssh: {m.wait(own, arch, 1200):.0f} s", flush=True)
        look(m, "cloud-init ends", "cloud-init status --wait --long", limit=300)
        look(m, "it says that it is ARM", "uname -m", f"^{name}")
        look(m, "its programs are", "file -L /bin/bash /usr/bin/python3 /usr/sbin/sshd", "ARM")
        look(m, "nothing of its services failed", "systemctl --failed --no-legend; for u in $(systemctl --failed --no-legend --plain | cut -d' ' -f1); do sudo journalctl -b -u $u --no-pager | tail -15; done; systemctl is-system-running", "^running")
        look(m, "what it says", "sudo journalctl -b -p warning --no-pager | tail -60; systemd-analyze; systemd-analyze blame | head -12; free -m; df -h /; ip -br a")
        look(m, "who translates", "sudo mount -t binfmt_misc x /proc/sys/fs/binfmt_misc 2>/dev/null; sudo sh -c 'tail -n +1 /proc/sys/fs/binfmt_misc/ox*'", r"flags: [OPF]+\s")
        # Who translates never has the rights of another user: anybody could tell it what to run with them.
        look(m, "nothing for ARM changes user", "cat /proc/sys/fs/binfmt_misc/* 2>/dev/null | grep '^flags.*C' && exit 1; "
             "sudo find / -xdev -type f -perm /6000 -exec file {} + | cut -c1-110; cp /usr/bin/id mine && sudo chown root mine && sudo chmod 4755 mine && ./mine -u; echo; id -u | grep -qx \"$(./mine -u)\" && echo HOLDS", "HOLDS")
        look(m, "su and passwd do", "sudo useradd -m ada && echo ada:one-and-two | sudo chpasswd && echo one-and-two | su ada -c 'id -un' && passwd -S", "ada")
        look(m, "apt brings programs for ARM", f"{APT} install -yq hello >x 2>&1; tail -2 x; hello; file /usr/bin/hello; dpkg -l | awk '$4 == \"amd64\" {{ print $2 }}' | tr '\\n' ' '", "ELF.*ARM")
        if arch == "arm64" and system.startswith("debian"):
            look(m, "programs for ARM of 32 bits beside those of 64", f"sudo dpkg --add-architecture armhf && {APT} update -q >x 2>&1 && {APT} install -yq hello:armhf >x 2>&1; tail -2 x; hello && file /usr/bin/hello", "ELF 32-bit.*ARM")
        look(m, "it can be updated", f"{APT} update 2>&1 | tail -3 && {APT} dist-upgrade -yq 2>&1 | tail -3", limit=900)
        look(m, "a user, sudo and a service of its own", "sudo useradd -m eva && sudo -u eva id && sudo systemd-run --wait --pipe -p User=eva -p PrivateTmp=yes -p ProtectSystem=strict -p SystemCallFilter=@system-service sh -c 'id; uname -m'", name)
        measure(m, times, results["fast"])
        starts = []
        for _ in range(3):
            m.ssh("sync")
            if not m.stop():
                BAD.append("shutting down when asked")
            m.start()
            starts.append((m.wait(own, arch, 300), "s"))
        results["fast"]["start"] = starts
        look(m, "nothing failed after starting again", "systemctl is-system-running --wait; systemctl --failed --no-legend; systemd-analyze; sudo journalctl -b -k -g denied --no-pager | tail -8", "^running")
        look(m, "the kernel can be changed", f"{APT} install -yq --reinstall $(dpkg -l 'linux-image-[0-9]*' | awk '/^ii/ {{ print $2 }}' | head -1) 2>&1 | tail -15; cat /boot/grub/grub.cfg; ls -l /boot", "menuentry")
        images = "docker.io/library/alpine:3"
        compiler = f"{HERE}/../../../src/guest-arm-compiler.sh"
        with open(compiler, "rb") as f:
            m.ssh("sudo tee /usr/bin/oxhive-arm-compiler >/dev/null; sudo chmod 755 /usr/bin/oxhive-arm-compiler", stdin=f)
        look(m, "the compiler of the kernel's own kind", "sudo oxhive-arm-compiler on >x 2>&1; r=$?; tail -5 x; oxhive-arm-compiler status; cd uses; for c in /usr/bin/gcc gcc; do $c -O2 -c big.c -o ~/$(echo $c | tr / _).o; done; "
             "cmp ~/_usr_bin_gcc.o ~/gcc.o; s=$(date +%s%N); gcc -O2 -c big.c -o ~/x.o; e=$(date +%s%N); echo \"R compile-own-kind $(((e - s) / 1000000)) ms\"; exit $r", "^on: ", 900)
        measure(m, times, results["compiler"])
        look(m, "podman", f"{APT} install -yq --no-install-recommends podman netavark aardvark-dns >x 2>&1; tail -3 x; sudo podman run --rm {images} sh -c 'uname -m; wget -qO- http://10.0.2.2:8088/ | head -3' || {{ sudo podman --log-level=debug run --rm {images} true 2>&1 | tail -30; sudo journalctl -k -g denied --no-pager | tail; false; }}", name, 900)
        look(m, "a container is as shut as any", f"sudo podman run --rm {images} sh -c 'grep Seccomp: /proc/self/status; unshare -U true && echo OPEN; mount -t tmpfs x /mnt && echo OPEN; echo end' | tee x; ! grep -q OPEN x && grep -q 'Seccomp:.*2' x")
        look(m, "docker", f"{APT} install -yq --no-install-recommends docker.io:amd64 >x 2>&1; tail -3 x; command -v docker >/dev/null || {APT} install -yq docker-cli:amd64 >x 2>&1; sudo docker run --rm {images} uname -m || {{ sudo journalctl -u docker --no-pager | grep -v level=info | tail -30; false; }}", name, 900)
        look(m, "docker makes an image", f"mkdir -p im && printf 'FROM {images}\nRUN apk add --no-cache file && file -L /bin/busybox\n' >im/Dockerfile && sudo DOCKER_BUILDKIT=0 docker build --no-cache im 2>&1 | tail -15", "ELF.*ARM", 900)
        m.stop()
        n = Machine("native", base, 2302)
        n.wait("cloud-init status", "done", 300)
        n.ssh(f"{APT} update")
        measure(n, times, results["native"])
        n.stop()
        n.start()
        results["native"]["start"] = [(n.wait("uname -m", "x86_64", 300), "s")]
    finally:
        for x in (m, n):
            if x:
                x.console()
                if x.p.poll() is None:
                    x.p.kill()
        web.kill()
    print(trial.table(f"{system} {arch}", times, ["native", "fast", "compiler"], results))
    print("FAILED: " + "; ".join(BAD) if BAD else "everything was as it should")
    return 1 if BAD else 0


if __name__ == "__main__":
    sys.exit(main())
