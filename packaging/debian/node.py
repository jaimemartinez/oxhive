#!/usr/bin/env python3
"""The node with Debian 13 where the trials run, in a virtual machine of the computer that GitHub gives: see README.md, beside this file.

    node.py up BASE [--memory MIB]   starts it, from what base.sh made
    node.py up --shallow             a container instead, with the kernel of the computer: only to measure times one level less deep
    node.py run SCRIPT               runs a step inside, in this same folder. It is the `shell` of a job

The folder of the job is the same one inside and outside. What a step writes in other places stays inside, but for what TAKE_OUT says: patterns
of files that are copied to the same place outside when each step ends."""
import argparse, base64, glob, json, os, re, secrets, signal, socket, subprocess, sys, time

AT = "/var/tmp/trial-node"
SHARED = "/home/runner/work"
TAKEN = f"{SHARED}/_taken"
# With the versions of node that a job asks for, which are the same programs in any Linux.
TOOLS = "/opt/hostedtoolcache"
# Of the computer outside, and not of the job.
SHALLOW = "trial-shallow"
OWN = {"PATH", "HOME", "USER", "LOGNAME", "SHELL", "LANG", "PWD", "OLDPWD", "SHLVL", "_", "TERM", "MAIL", "INVOCATION_ID", "JOURNAL_STREAM", "CHROMEWEBDRIVER", "DEBIAN_FRONTEND", "TAKE_OUT"}


def fail(text):
    print(f"::error::{text}", flush=True)
    print("---- the last that the console of the node said", flush=True)
    try:
        with open(f"{AT}/console", "rb") as f:
            f.seek(max(0, os.path.getsize(f.name) - 6000))
            print(re.sub(r"\x1b\[[0-9;?]*[A-Za-z]", "", f.read().decode(errors="replace").replace("\r", "")), flush=True)
    except OSError as e:
        print(e)
    sys.exit(2)


def on():
    try:
        with open(f"{AT}/pid") as f:
            pid = int(f.read())
        with open(f"/proc/{pid}/stat") as f:
            return f.read().rsplit(")", 1)[1].split()[0] != "Z"
    except (OSError, ValueError):
        return False


def step(text, env, cwd, take=(), silence=300):
    """Runs it and tells what it says. Ends with its code; and never waits for a node that is not there or does not answer for `silence` seconds."""
    if not on():
        fail("the node is off")
    s = socket.socket(socket.AF_UNIX)
    s.connect(f"{AT}/port")
    name = secrets.token_hex(8)
    s.sendall(json.dumps({"id": name, "text": text, "env": env, "cwd": cwd, "take": list(take)}).encode() + b"\n")
    s.settimeout(5)
    rest, heard = b"", time.monotonic()
    while True:
        try:
            got = s.recv(1 << 20)
        except socket.timeout:
            if time.monotonic() - heard > silence:
                fail(f"the node has not answered for {silence} seconds")
            if not on():
                fail("the node went off in the middle of the step")
            continue
        if not got:
            fail("the node went off in the middle of the step")
        *lines, rest = (rest + got).split(b"\n")
        for line in lines:
            who, _, line = line.partition(b" ")
            if who != name.encode():
                continue
            heard = time.monotonic()
            kind, _, line = line.partition(b" ")
            if kind == b"o":
                sys.stdout.buffer.write(base64.b64decode(line))
                sys.stdout.buffer.flush()
            elif kind == b"e":
                return int(line)


def shallow(text, env, cwd, take):
    """The same in the container."""
    script = f"{SHARED}/_step-{secrets.token_hex(4)}.sh"
    with open(script, "w") as f:
        f.write(text)
    said = [x for k, v in ({"DEBIAN_FRONTEND": "noninteractive", "HOME": "/home/runner", "USER": "runner", "LANG": "C.UTF-8"} | env).items() for x in ("--env", f"{k}={v}")]
    code = subprocess.run(["docker", "exec", "--user", "runner", "--workdir", cwd, *said, SHALLOW, "bash", "-e", script], stdin=subprocess.DEVNULL).returncode
    os.remove(script)
    if take:
        subprocess.run(["docker", "exec", SHALLOW, "sh", "-c", f"mkdir -p {TAKEN}; cp -r --parents {' '.join(take)} {TAKEN} 2>/dev/null; true"], check=True)
    return code


def outside():
    """The names that every computer of GitHub has in its environment: they say where things are in that one."""
    try:
        with open("/etc/environment") as f:
            return {l.split("=", 1)[0] for l in f if "=" in l}
    except OSError:
        return set()


def run(script):
    skip = OWN | outside()
    env = {k: v for k, v in os.environ.items() if k not in skip}
    # What a step before added, or an action that gives a program.
    more = [p for p in os.environ["PATH"].split(":") if p.startswith((TOOLS + "/", SHARED + "/"))]
    env["PATH"] = ":".join([*more, "/home/runner/.cargo/bin", "/usr/local/sbin", "/usr/local/bin", "/usr/sbin", "/usr/bin", "/sbin", "/bin"])
    with open(script) as f:
        text = f.read()
    how = shallow if os.path.exists(f"{AT}/{SHALLOW}") else step
    code = how(text, env, os.getcwd(), os.environ.get("TAKE_OUT", "").split())
    if os.path.isdir(TAKEN):
        subprocess.run(["sudo", "cp", "-r", f"{TAKEN}/.", "/"], check=True)
        subprocess.run(["sudo", "rm", "-rf", TAKEN], check=True)
    return code


def up(base, memory):
    began = time.monotonic()
    sums = subprocess.run(["sha256sum", "--check", "--strict", "SHA256SUMS"], cwd=base)
    if sums.returncode:
        sys.exit("::error::the drive of the node is not the one that was made")
    if not glob.glob("/sys/module/kvm_*/parameters/nested") or not os.path.exists("/dev/kvm"):
        sys.exit("::error::this computer has no KVM")
    print("a machine inside of a machine:", *(open(f).read().strip() for f in glob.glob("/sys/module/kvm_*/parameters/nested")), flush=True)
    # A server of packages that stops answering once held a whole job for its 90 minutes. Only what downloads is cut, never what installs.
    subprocess.run("""set -e
        need="qemu-system-x86 qemu-utils virtiofsd"
        for i in 1 2 3; do
            sudo timeout -k 10 120 apt-get update -q >/dev/null &&
                sudo timeout -k 10 240 apt-get install -yq --no-install-recommends --download-only $need >/dev/null && break
            [ $i != 3 ] || { echo "::error::the packages for the node could not be downloaded"; exit 1; }
            echo "the packages for the node did not arrive: once more"
            sleep 5
        done
        sudo DEBIAN_FRONTEND=noninteractive apt-get install -yq --no-install-recommends $need >/dev/null </dev/null
        sudo chmod 666 /dev/kvm""", shell=True, check=True)
    os.makedirs(AT)
    whole = os.sysconf("SC_PHYS_PAGES") * os.sysconf("SC_PAGE_SIZE") >> 20
    # What stays outside is for QEMU, for what serves the folder and for the programs of GitHub.
    memory = memory or whole - 3072
    subprocess.run(["qemu-img", "create", "-q", "-f", "qcow2", "-F", "qcow2", "-b", os.path.abspath(f"{base}/node.qcow2"), f"{AT}/disk"], check=True)
    # With the halves of the cores as here, because most servers have them.
    cores, halves = os.cpu_count(), open("/sys/devices/system/cpu/cpu0/topology/thread_siblings_list").read().strip() != "0"
    smp = f"{cores},cores={cores // 2},threads=2" if halves and cores % 2 == 0 else str(cores)
    shares = {"work": SHARED} | ({"tools": TOOLS} if os.path.isdir(TOOLS) else {})
    a = ["qemu-system-x86_64", "-machine", "q35,accel=kvm,memory-backend=ram", "-cpu", "host", "-smp", smp, "-m", str(memory), "-object", f"memory-backend-memfd,id=ram,size={memory}M,share=on",
         "-display", "none", "-vga", "none", "-no-reboot", "-serial", f"file:{AT}/console", "-pidfile", f"{AT}/pid", "-daemonize",
         "-kernel", f"{base}/vmlinuz", "-initrd", f"{base}/initrd", "-append", "root=/dev/vda ro console=ttyS0,115200 panic=1",
         "-object", "iothread,id=io", "-drive", f"file={AT}/disk,if=none,id=d,cache=unsafe,discard=unmap,detect-zeroes=unmap", "-device", "virtio-blk-pci,drive=d,iothread=io",
         "-nic", "user,model=virtio-net-pci", "-device", "virtio-rng-pci",
         "-device", "virtio-serial-pci", "-chardev", f"socket,id=p,path={AT}/port,server=on,wait=off", "-device", "virtserialport,chardev=p,name=trial"]
    for tag, folder in shares.items():
        sock = f"{AT}/{tag}.sock"
        with open(f"{AT}/{tag}.log", "w") as log:
            subprocess.Popen(["sudo", "/usr/libexec/virtiofsd", f"--socket-path={sock}", f"--shared-dir={folder}", "--socket-group", "runner", "--announce-submounts"], stdin=subprocess.DEVNULL, stdout=log, stderr=log, start_new_session=True)
        end = time.monotonic() + 20
        while not os.path.exists(sock):
            if time.monotonic() > end:
                sys.exit(f"::error::{folder} cannot be shared: " + open(f"{AT}/{tag}.log").read())
            time.sleep(0.1)
        a += ["-chardev", f"socket,id={tag},path={sock}", "-device", f"vhost-user-fs-pci,chardev={tag},tag={tag},queue-size=1024"]
    subprocess.run(a, check=True)
    # A Debian 13 reaches its login inside of this node in 86 s with an Intel, and in more than 300 with an AMD (EPYC 9V74 and 9V45). Alone in the computer, in
    # some 30. The waits of the trials look at this: none of what is measured does.
    slow = 5 if "AuthenticAMD" in open("/proc/cpuinfo").read(4000) else 2
    mounts = "; ".join(f"sudo mkdir -p {f} && sudo mount -t virtiofs {t} {f}" for t, f in shares.items())
    first = f"""{mounts}
        echo {slow} | sudo tee /run/trial-slow
        state=$(systemctl is-system-running --wait || true)
        echo "$(. /etc/os-release; echo "$PRETTY_NAME"), kernel $(uname -r), $(systemd --version | head -1), $(qemu-system-x86_64 --version | head -1)"
        nproc; free -m; df -h /; ls -l /dev/kvm; cat /sys/kernel/security/lsm; echo
        [ "$state" = running ] || {{ echo "the system is $state"; systemctl --no-pager --failed; [ "$state" = degraded ]; }}"""
    code = step(first, {}, "/", silence=180)
    if code:
        fail("the node does not start well")
    print(f"the node was ready in {time.monotonic() - began:.0f} s")


def up_shallow():
    tools = [x for x in (TOOLS,) if os.path.isdir(x)]
    os.makedirs(f"{AT}/var-tmp")
    os.chmod(f"{AT}/var-tmp", 0o1777)
    folders = [x for at in ([SHARED, SHARED], *([t, t] for t in tools), ["/dev", "/dev"], [f"{AT}/var-tmp", "/var/tmp"]) for x in ("-v", ":".join(at))]
    subprocess.run(["docker", "run", "-d", "--init", "--privileged", "--network", "host", "--name", SHALLOW, *folders, "debian:13", "sleep", "infinity"], check=True, stdout=subprocess.DEVNULL)
    ready = """set -e; export DEBIAN_FRONTEND=noninteractive
        apt-get update -q >/dev/null
        apt-get install -qy --no-install-recommends sudo git curl ca-certificates gcc libc6-dev make rustup dpkg-dev file xz-utils jq psmisc procps kmod iproute2 python3 busybox-static cpio qemu-system-x86 qemu-utils >/dev/null
        groupadd -g 1001 runner; useradd -M -u 1001 -g 1001 -s /bin/bash runner; chown runner: /home/runner; echo 'runner ALL=(ALL) NOPASSWD:ALL' >/etc/sudoers.d/runner
        chmod 666 /dev/kvm
        echo "$(. /etc/os-release; echo "$PRETTY_NAME") in a container, kernel $(uname -r), of the computer, $(qemu-system-x86_64 --version | head -1)" """
    subprocess.run(["docker", "exec", SHALLOW, "bash", "-c", ready], check=True)
    open(f"{AT}/{SHALLOW}", "w").close()


def main():
    p = argparse.ArgumentParser()
    s = p.add_subparsers(dest="what", required=True)
    u = s.add_parser("up")
    u.add_argument("base", nargs="?")
    u.add_argument("--shallow", action="store_true")
    u.add_argument("--memory", type=int)
    s.add_parser("run").add_argument("script")
    a = p.parse_args()
    if a.what == "up" and a.shallow:
        up_shallow()
        return 0
    if a.what == "up":
        up(os.path.abspath(a.base), a.memory)
        return 0
    signal.signal(signal.SIGTERM, lambda *_: sys.exit(143))
    return run(os.path.abspath(a.script))


if __name__ == "__main__":
    sys.exit(main())
