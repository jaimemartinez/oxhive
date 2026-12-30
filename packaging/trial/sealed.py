#!/usr/bin/env python3
"""A Linux with a disk that only its TPM opens, whose node dies: it starts on another one and opens it alone.

    sudo packaging/trial/sealed.py --image debian-13-generic-amd64.qcow2 --deb oxhive.deb [--only PART,...] [--rehearse]

`a`, `b` and `c` are the nodes, each one a server with its own kernel, and `w` serves the shared drive. The machine has UEFI, Secure Boot and a
TPM. Its second disk is encrypted with a key that is sealed in the TPM and in no other place: the first key is taken out of it as soon as the
other one is in. It counts with a counter of the TPM, writes each number in that disk, and only then says it in its console, which is heard from
outside. After each start it has to open the disk without anybody, and neither the counter nor the disk can be behind what was heard.

    folder       its disks are in a shared folder: the power of its node is cut, a live move, and the cable of its node is cut
    copies       the same with the disks in a replicated location

The key is sealed to PCR 7: with another firmware or without Secure Boot it would not open, and neither would it with an empty TPM."""
import http.client, json, os, re, struct, subprocess, sys, threading, time

sys.dont_write_bytecode = True
import cards
import servers as v
from servers import HERE, REHEARSE, Servers, Trial, check, host, say, until

sys.path.insert(0, HERE + "/../../crates/oxhive-vm/tests/real/arm")
STORE_PORT = 14793
INSIDE = r"""#!/bin/bash
# What it says is in one line, and begins and ends with a sign: other things write in the console too.
say() { printf '\n=%s boot=%s=\n' "$*" "$(cut -c1-8 /proc/sys/kernel/random/boot_id)" >/dev/ttyS0; }
trap 'say "BROKE at line $LINENO"' ERR
set -E
d=/dev/disk/by-id/virtio-sealed; [ -e $d ] || d=/dev/vdb
n=0x1500016
count() { tpm2_nvread -C o -s 8 $n | od -An -tu8 --endian=big | tr -d ' '; }
secure=$(od -An -tu1 -j4 -N1 /sys/firmware/efi/efivars/SecureBoot-8be4df61-93ca-11d2-aa0d-00e098032b8c | tr -d ' ')
umask 077
if ! cryptsetup isLuks $d; then
    head -c 32 /dev/urandom >/run/first
    cryptsetup luksFormat -q --pbkdf pbkdf2 --key-file /run/first $d
    systemd-cryptenroll --unlock-key-file=/run/first --tpm2-device=auto --tpm2-pcrs=7 $d
    # The one that is not of the TPM.
    cryptsetup luksKillSlot -q $d 0
    cryptsetup open --test-passphrase --key-file /run/first $d 2>/dev/null && say "BROKE its first key still opens it"
    systemd-cryptsetup attach sealed $d - tpm2-device=auto,headless=true
    mkfs.ext4 -qF /dev/mapper/sealed
    tpm2_nvdefine -Q -C o -s 8 -a 'ownerread|ownerwrite|nt=counter' $n
    tpm2_nvincrement -Q -C o $n
    mkdir -p /sealed; mount /dev/mapper/sealed /sealed
    count >/sealed/count; sync
else
    trap - ERR
    if why=$(systemd-cryptsetup attach sealed $d - tpm2-device=auto,headless=true 2>&1) && mkdir -p /sealed && mount /dev/mapper/sealed /sealed; then :; else
        say "CLOSED $(echo $why | tr -d '=\n' | tail -c 400)"; exit
    fi
    trap 'say "BROKE at line $LINENO"' ERR
fi
keys=$(cryptsetup luksDump --dump-json-metadata $d | python3 -c 'import json, sys; v = json.load(sys.stdin); print(len(v["keyslots"]), *[t["type"] for t in v["tokens"].values()], sep=",")')
say "OPEN secure:$secure keys:$keys disk:$(tail -n 1 /sealed/count) tpm:$(count)"
while tpm2_nvincrement -Q -C o $n; do
    x=$(count)
    echo $x >>/sealed/count; sync /sealed/count
    say "TOLD $x"
    sleep 0.3
done
"""
UNIT = """[Unit]
After=local-fs.target dev-tpmrm0.device
Wants=dev-tpmrm0.device
[Service]
ExecStart=/usr/local/sbin/trial-sealed
[Install]
WantedBy=multi-user.target
"""


def prepare(image, work):
    """The image with what it does, and the programs for it."""
    d = cards.Disk(image, work, write=True)
    with d as root:
        for path, text, mode in (("usr/local/sbin/trial-sealed", INSIDE, 0o755), ("etc/systemd/system/trial-sealed.service", UNIT, 0o644), ("etc/cloud/cloud-init.disabled", "", 0o644), ("usr/sbin/policy-rc.d", "#!/bin/sh\nexit 101\n", 0o755)):
            with open(f"{root}/{path}", "w") as f:
                f.write(text)
            os.chmod(f"{root}/{path}", mode)
        names = f"{root}/etc/resolv.conf"
        os.rename(names, names + ".before")
        open(names, "w").write("".join(f"nameserver {x}\n" for x in Servers._dns()))
        for m in ("proc", "sys", "dev"):
            host("mount", "--bind", f"/{m}", f"{root}/{m}")
        try:
            host("chroot", root, "sh", "-c", "export DEBIAN_FRONTEND=noninteractive; apt-get update -q && apt-get install -qy --no-install-recommends cryptsetup-bin systemd-cryptsetup tpm2-tools libtss2-esys-3.0.2-0t64 libtss2-mu-4.0.1-0t64 libtss2-rc0t64 libtss2-tcti-device0t64 && systemctl enable trial-sealed && systemctl mask serial-getty@ttyS0")
        finally:
            for m in ("dev", "sys", "proc"):
                host("umount", f"{root}/{m}")
        os.remove(f"{root}/usr/sbin/policy-rc.d")
        os.rename(names + ".before", names)
        # If something kept it mounted, what is copied next would not have the last changes.
        host("sync", "-f", root)
        for f in ("multi-user.target.wants/trial-sealed.service", "serial-getty@ttyS0.service"):
            if not os.path.islink(f"{root}/etc/systemd/system/{f}"):
                raise v.Failed(f"the image has no {f}")
    host("qemu-img", "convert", "-O", "qcow2", d.raw, f"{work}/ready.qcow2")
    os.remove(d.raw)
    return f"{work}/ready.qcow2"


class Heard(threading.Thread):
    """What a machine says in its console, whatever node it is in."""

    def __init__(self, id):
        super().__init__(daemon=True)
        self.id, self.most, self.at, self.boots, self.wrong, self.over, self.tail = id, 0, 0, {}, [], False, ""
        self.start()

    def run(self):
        while not self.over:
            for x in NODES:
                try:
                    self.listen(x)
                # The console says with SystemExit that it was closed.
                except (Exception, SystemExit) as e:
                    self.last = f"{x.name}: {type(e).__name__}: {str(e)[:200]}"
            time.sleep(0.3)

    def listen(self, x):
        from product import Text
        code, m = x.api("GET", f"/vms/{self.id}", limit=8) if x.on else (0, None)
        if code != 200 or m["status"] != "running":
            return
        t = Text(x, self.id)
        t.s.settimeout(3)
        quiet = time.time()
        while time.time() < quiet + 10 and not self.over:
            before = len(t.seen)
            t.read()
            if len(t.seen) == before:
                continue
            quiet = time.time()
            text = t.seen.decode(errors="replace")
            self.tail = (self.tail + text[before:])[-6000:]
            # On connecting, what it had said before comes again.
            for w in re.finditer(r"=(OPEN|TOLD|CLOSED|BROKE) ([^=\r\n]*) boot=(\w{8})=\r?\n", text):
                self.judge(w[1], w[2], w[3], x)
            t.seen = text[text.rfind("\n") + 1:].encode()

    def judge(self, kind, what, boot, x):
        if kind == "TOLD":
            if (n := int(what)) > self.most:
                self.most, self.at = n, time.time()
        elif (kind, boot) not in self.boots:
            self.boots[kind, boot] = (time.time(), what)
            say(f"  machine {self.id}, in {x}, says: {kind} {what}")
            if kind != "OPEN":
                self.wrong.append(what)
                return
            is_ = dict(p.split(":", 1) for p in what.split())
            if len([k for k in self.boots if k[0] == "OPEN"]) == 1:
                check(is_["secure"] == "1" and is_["keys"] == "1,systemd-tpm2", "it has Secure Boot, and the only key of its disk is the one in its TPM", is_)
            elif not (int(is_["disk"]) >= self.most and int(is_["tpm"]) >= int(is_["disk"])):
                self.wrong.append(f"it had told {self.most}, and there is {is_}")

    def goes_on(self, since, limit=600):
        try:
            until("it tells something new", lambda: self.wrong or self.at > since, limit, 0.5)
        except v.Failed:
            say(f"the last that its console said:\n{self.tail[-4000:]}\n{getattr(self, 'last', '')}")
            raise
        return not self.wrong

    def starts(self):
        return len({b for k, b in self.boots if k == "OPEN"})


def machine(x, id):
    r = x.api("GET", "/ha", limit=8)[1]["ha"]
    return next((m for m in (r.get("data") or {}).get("machines", []) if m["id"] == id), None)


def ready(id):
    """It has a deadline, and two others could start it."""
    for x in (x for x in NODES if x.on):
        m = machine(x, id)
        if m and m["armed"] and m["running"] is not None and len(m["could_start_on"]) >= 2:
            return m
    raise v.Failed(f"{m}")


def home(id):
    at = [x for x in NODES if x.on and v.running(x, id)]
    if len(at) != 1:
        raise v.Failed(f"it runs in {at}")
    return at[0]


def upload(x, name, path):
    x.api("GET", "/vms")
    c = http.client.HTTPConnection("127.0.0.1", x.port, timeout=900)
    with open(path, "rb") as f:
        c.request("PUT", f"/api/imports/{name}", f, {"x-oxhive": "1", "content-type": "application/octet-stream", "cookie": x.cookie, "content-length": str(os.path.getsize(path))})
        r = c.getresponse()
        if r.status >= 300:
            raise v.Failed(f"the image is not taken: {r.status} {r.read()[:500]}")


def writes(id):
    """The number of the state of its TPM, which goes up with each one that is kept. Read in the server of the shared drive."""
    out = w.sh(f"cd {v.SHARES}/nas && for f in $(find . -name 'sealed{id}-tpm-*.tpm'); do head -c 4096 $f | base64 -w0; echo; done").split()
    if len(out) != 1:
        raise v.Failed(f"{len(out)} volumes")
    import base64
    b = base64.b64decode(out[0])
    size = struct.unpack(">I", b[44:48])[0]
    return json.loads(b[48:48 + size])["turn"]


def trial(id, location):
    a = NODES[0]
    a.must("POST", "/imports/sealed.qcow2", {"id": id, "name": f"sealed{id}", "cores": 1, "memory_mib": 640, "firmware": "uefi", "bus": "virtio", "locations": [location]}, limit=1800)
    a.must("PUT", f"/vms/{id}/security", {"secure_boot": True, "tpm": True})
    a.must("POST", f"/vms/{id}/disks", {"size_gib": 1, "bus": "virtio", "location": location})
    a.must("POST", f"/vms/{id}/power/start")
    began, h = time.time(), Heard(id)
    try:
        check(h.goes_on(began, 1200), "its system starts and seals its disk", h.wrong)
        # Its keys are in its node until it starts again, and then beside its disks: it has to open its disk after that too.
        v.protect(a, id)
        said = until("it is said that it has to start again", lambda: (a.must("GET", "/ha")["here"].get(str(id)) or {}).get("alone"), 60, 1)
        check("shut it down and start it" in said, "a machine that runs with a TPM is not protected until it starts again, and it is said:", said)
        a.must("POST", f"/vms/{id}/power/shutdown")
        until("it is off", lambda: v.running(a, id) == 0, 300, 0.2)
        since = time.time()
        # High availability starts it by itself too.
        until("it is on again", lambda: a.api("POST", f"/vms/{id}/power/start")[0] and v.running(a, id) == 1, 120, 2)
        check(h.goes_on(since) and h.starts() == 2, "it was shut down and started: its keys went beside its disks, and it opened its disk", h.wrong)
        until("it is protected", lambda: ready(id), 300, 1)
        if location == "nas":
            first = writes(id)
            time.sleep(20)
            told, x = h.most, writes(id)
            say(f"MEASURE its first start, with the disk that it sealed, brought {first} writes of the state of its TPM at most, and 20 s of counting {x - first}")
        for how in ("power", "move", *(["firmware", "move"] if T.options.firmware else []), "power", "cable"):
            say(f"-- {how}")
            if how == "firmware":
                # What a node gets with its updates. The machine goes on with the one that it has until it starts again.
                for x in NODES:
                    x.put(T.options.firmware, "/root/ovmf.deb")
                    say(f"  {x} has now", x.sh("dpkg -i /root/ovmf.deb >/dev/null && dpkg-query -W ovmf", 120))
                continue
            until("two others could start it", lambda: ready(id), 600, 1)
            x, n, told = home(id), h.starts(), h.most
            before = writes(id) if location == "nas" else None
            since = time.time()
            if how == "move":
                to = next(y for y in NODES if y is not x)
                node = to.must("GET", "/ha")["ha"]["node"]
                until("the move is accepted", lambda: x.api("POST", f"/ha/machines/{id}/move", {"to": node})[0] in (200, 204), 60, 1)
                until(f"it runs in {to}", lambda: home(id) is to, 600, 1)
                good = h.goes_on(time.time())
                check(good and h.starts() == n, f"it was moved from {x} to {to} while it ran, and its TPM goes on: {told} before, {h.most} now", h.wrong)
                continue
            x.cut_power() if how == "power" else x.cut_wire()
            others = [y for y in NODES if y is not x]
            y, took = v.runs_again(id, *others, since=since, limit=300)
            good = h.goes_on(since + took)
            check(good and h.starts() == n + 1, f"{x} lost its {how}: it runs in {y} after {took:.1f} s, and {h.at - since:.0f} s after the cut it had opened its disk alone. It had told {told}, and now {h.most}", h.wrong)
            if before:
                say(f"MEASURE that start, and what it counted since, brought {writes(id) - before} writes; it told {h.most - told} numbers")
            if how == "power":
                x.start()
            else:
                check(not v.running(x, id), f"{x}, which is on, does not run it any more")
                x.mend_wire()
            S.wait_cluster(*NODES, limit=300)
            v.rest(130, 130)
            check([z for z in NODES if v.running(z, id)] == [y], f"with {x} back, it runs only in {y}")
        since = time.time()
        check(h.goes_on(since), "and it goes on counting", h.wrong)
    finally:
        h.over = True
    x = home(id)
    x.must("DELETE", f"/ha/machines/{id}")
    x.must("POST", f"/vms/{id}/power/stop")


def folder():
    trial(100, "nas")


def copies():
    who = {x: x.must("GET", "/nodes")["fingerprint"] for x in NODES}
    pool = {"id": os.urandom(6).hex(), "name": "safe", "rev": 1, "failures": 1, "location": None,
            "members": [{"slot": i + 1, "fingerprint": who[x], "name": x.name, "address": f"{x.ip}:{STORE_PORT}", "witness": False, "replaced": False} for i, x in enumerate(NODES)]}
    for x in NODES:
        x.must("POST", "/storage/replicated", pool | {"capacity_mib": 10 * 1024})
    def complete():
        l = [next(l["several"] for l in x.must("GET", "/storage") if l["name"] == "safe") for x in NODES]
        return all(x["health"] == "complete" and not x["away"] and not x["connecting"] for x in l)
    until("the location is complete", complete, 180, 1)
    trial(101, "safe")


T = Trial(__doc__, [folder, copies], minutes=110, firmware="a package of ovmf that is later than the one of the system: the nodes are updated to it halfway")
with T, Servers(["a", "b", "c", "w"], image=T.image, work=T.work, memory={"w": 1024, None: 3328}, cpus={"w": 1, None: 2}, root_size="30G") as S:
    *NODES, w = S
    for x in S:
        say(x, x.sh("uname -r; . /etc/os-release; echo $PRETTY_NAME").replace("\n", ", "), "KVM" if x.kvm else "without KVM")
    say(re.search("model name.*", open("/proc/cpuinfo").read())[0])
    ready_image = prepare(T.image, T.work)
    S.install(T.deb, on=NODES)
    say("swtpm there:", NODES[0].sh("swtpm --version | head -n 1; dpkg-query -W ovmf"))
    S.pair(*NODES)
    S.cluster(*NODES)
    if T.wants(folder):
        S.nfs(w, on=NODES)
    upload(NODES[0], "sealed.qcow2", ready_image)
    T.run()
T.end()
