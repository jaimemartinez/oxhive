#!/usr/bin/env python3
"""What docs/guide says of machines (chapters 10 to 17), done with a real Ubuntu and the package installed here.

    sudo packaging/trial/machines.py --throwaway --image noble-server-cloudimg-amd64.img --work DIR [--rehearse] [running] [iron] [screen] [share] [copies] [imports] [folders]

`running`: what is changed while a machine runs, also when its system does not help or refuses.
`iron`: the drive is full, the drive fails, and the firmware, Secure Boot and the TPM are changed.
`screen`: chapter 14, with the page pressed in a real browser by screen.mjs: keys, clipboard, files, size, sound, two people, a phone.
`share`: three machines that want all of the processor and of the memory (chapter 13).
`copies`: copies, templates and the initial configuration (chapter 11).
`imports`: each kind of image, a machine exported by VirtualBox, which has to be installed, and an image from a server of the inner network (chapter 16).
`folders`: folders of the node, which need virtiofsd (chapter 17).

With `--rehearse`, all the steps with less waiting and shorter measures, in 25 minutes at most: to see that the trial itself is right.

Needs KVM, nftables, genisoimage, dmsetup, root, Node 22 and Chrome for the last one, and a way to the Internet. Only for a computer that is thrown away after."""
import argparse, base64, http.client, json, os, re, signal, subprocess, sys, time, traceback

sys.dont_write_bytecode = True
import cards, installed as t
from agent import Inside, answers
from installed import check, sh, wait

REHEARSE = "--rehearse" in sys.argv

WEB, BARE = 9201, 9202
# What the API reads as null, and not as a question without a body.
NOTHING = object()
NAT = {"mode": "user", "slot": 0, "forwards": [{"host": 2201, "guest": 22}]}
SMALL, WEAK = "/srv/small", "/srv/weak"


began = time.monotonic()


def title(text):
    print(f"-- {text} ({time.monotonic() - began:.0f} s)", flush=True)


class Node(cards.Node):
    def said(self, method, path, body=None):
        """How a task ended, whatever it was: its state and its message."""
        s, v = self.call(method, path, body)
        if s == 202:
            task = f"/tasks/{v['task']}"
            v = wait(lambda: (lambda x: x if x.get("state") in ("ok", "error") else None)(self.call("GET", task)[1]), 300) or {}
            s, v = v.get("state"), v.get("message") or ""
        else:
            s, v = "error" if s >= 400 else "ok", json.dumps(v)
        print(f"    {method} {path}: {s}, {v}", flush=True)
        return s, v

    def vm(self, id):
        return self.call("GET", f"/vms/{id}")[1]

    def ask(self, id, change):
        """What would change with those settings, and how it ends."""
        s = self.vm(id)["settings"]
        change(s)
        seen = self.call("POST", f"/vms/{id}/changes/check", s)[1]
        print("   ", json.dumps(seen), flush=True)
        return seen["changes"], *self.said("PUT", f"/vms/{id}?at=now", s)

    def forget(self, id):
        self.said("PUT", f"/vms/{id}?at=next-start", self.vm(id)["settings"])

    def turn(self, id, action):
        self.do("POST", f"/vms/{id}/power/{action}")

    def ubuntu(self, id, image, key):
        name = f"machine-{id}.qcow2"
        self.upload(name, image)
        with open(key + ".pub") as f:
            guest = {"hostname": "web", "user": "trial", "agent": True, "ssh_keys": [f.read().strip()], "network": {"mode": "dhcp"}}
        self.do("POST", f"/imports/{name}", {"id": id, "name": f"web-{id}", "cores": 1, "memory_mib": 1024, "bus": "virtio", "firmware": "uefi", "guest": guest})
        self.settings(id, lambda s: s.update(networks=[NAT]))

    def remove(self, *ids):
        for id in ids:
            self.said("POST", f"/vms/{id}/power/stop")
            while left := self.vm(id).get("detached"):
                self.do("DELETE", f"/vms/{id}/detached/{left[0]['disk']['number']}")
            self.do("DELETE", f"/vms/{id}")


def number(text):
    m = re.search(r"\d+", text)
    return int(m.group()) if m else -1


def running(api, ready, key, work):
    ssh = Inside(2201, key)
    api.make_networks()
    api.ubuntu(WEB, ready, key)
    api.turn(WEB, "start")
    ssh.there()
    check(answers(api, WEB, 900), "the agent answers")
    ssh.finished()

    title("processors")
    _, state, text = api.ask(WEB, lambda s: s.update(cores=2))
    check(state == "ok" and "agent" not in text and wait(lambda: ssh("nproc")[1] == "2", 20), "with the agent, the new processor is in use at once", text)
    ssh("sudo systemctl stop qemu-guest-agent")
    check(wait(lambda: api.vm(WEB)["agent"]["state"] == "quiet", 60), "the agent is stopped")
    _, state, text = api.ask(WEB, lambda s: s.update(cores=3))
    check("without the guest agent" in text, "without it, it is said that they may be off inside", text, ssh("nproc; cat /sys/devices/system/cpu/cpu2/online")[1].split())
    wait(lambda: ssh("test -e /sys/devices/system/cpu/cpu2/online")[0] == 0, 10)
    ssh("echo 1 | sudo tee /sys/devices/system/cpu/cpu2/online")
    check(ssh("nproc")[1] == "3", "and the command of the guide turns it on")

    title("memory")
    total = lambda: number(ssh("grep MemTotal /proc/meminfo")[1])
    before = total()
    _, state, text = api.ask(WEB, lambda s: s.update(memory_mib=1536))
    check(state == "ok" and wait(lambda: total() - before > 400_000, 10), "512 MiB more are there in less than 10 s", before, total())
    _, state, text = api.ask(WEB, lambda s: s.update(memory_mib=1024))
    left = (api.vm(WEB)["unsettled"] or {}).get("memory_mib")
    check(state == "ok" and left is None and wait(lambda: total() - before < 10_000, 10), "they are given back, and nothing is said of a last block", total() - before, left)
    _, state, text = api.ask(WEB, lambda s: s.update(memory_mib=512))
    check(state == "ok" and "From its next start" in text, "less than it started with waits", text)
    api.forget(WEB)
    check(not api.vm(WEB)["changes"], "the change is forgotten")

    title("disks, without the agent")
    api.do("POST", f"/vms/{WEB}/disks", {"size_gib": 2, "bus": "virtio"})
    one, two = ("/dev/disk/by-id/virtio-disk1", "/dev/disk/by-id/virtio-disk2")
    check(wait(lambda: ssh(f"test -e {one}")[0] == 0, 20) and api.vm(WEB)["serials"][1] == "disk1", "the disk has inside the name that the page gives", api.vm(WEB)["serials"])
    print(ssh(f"sudo mkfs.ext4 -q {one} && sudo mkdir -p /srv/data && echo '{one}  /srv/data  ext4  defaults,nofail  0  2' | sudo tee -a /etc/fstab && sudo systemctl daemon-reload && sudo mount /srv/data && echo orders | sudo tee /srv/data/a.txt")[1])
    said = api.said("POST", f"/vms/{WEB}/disks/1/detach", {"sure": False})
    check(said[0] == "ok", "without the agent nobody knows that it is mounted, and it is let go", said)
    print(ssh("sudo umount -l /srv/data; sudo dmesg | tail -4")[1])
    api.do("POST", f"/vms/{WEB}/detached/1/attach", {})
    ssh("sudo systemctl start qemu-guest-agent")
    check(answers(api, WEB, 60), "the agent answers again")

    title("disks, with it")
    check(wait(lambda: ssh("sudo mount /srv/data; cat /srv/data/a.txt")[1].endswith("orders"), 20), "what was in the file system is there after attaching it", ssh("ls -la /srv/data")[1])
    said = api.said("POST", f"/vms/{WEB}/disks/1/detach", {"sure": False})
    check(said[0] == "error" and "using it in /srv/data" in said[1], "with it, a mounted one is refused")
    api.do("POST", f"/vms/{WEB}/disks/1/resize", {"size_gib": 3})
    check(wait(lambda: number(ssh(f"sudo resize2fs {one} >/dev/null 2>&1; df --output=size -BM /srv/data | tail -1")[1]) > 2800, 20), "it grows in use", ssh("df -h /srv/data")[1])
    api.do("POST", f"/vms/{WEB}/disks", {"size_gib": 1, "bus": "virtio"})
    wait(lambda: ssh(f"test -e {two}")[0] == 0, 20)
    print(ssh(f"echo ',,L' | sudo sfdisk -q --label gpt {two}; sudo udevadm settle; sudo mkfs.ext4 -q {two}-part1; sudo mkdir -p /srv/part; sudo mount {two}-part1 /srv/part; df -h /srv/part")[1])
    api.do("POST", f"/vms/{WEB}/disks/2/resize", {"size_gib": 2})
    print(ssh(f"sudo growpart $(readlink -f {two}) 1; sudo udevadm settle; sudo resize2fs {two}-part1; df -h /srv/part")[1])
    check(number(ssh("df --output=size -BM /srv/part | tail -1")[1]) > 1800, "one with a partition grows with growpart")
    said = api.said("POST", f"/vms/{WEB}/disks/0/detach", {"sure": False})
    check(said[0] == "error" and "The first disk" in said[1], "the first one stays")
    said = api.said("POST", f"/vms/{WEB}/disks", {"size_gib": 1, "bus": "sata"})
    check(said[0] == "error" and "SATA disk can only" in said[1], "a SATA one waits until it is off")

    title("the disc")
    os.makedirs(f"{work}/disc", exist_ok=True)
    with open(f"{work}/disc/readme.txt", "w") as f:
        f.write("prices\n")
    iso = f"{work}/prices.iso"
    cards.must("genisoimage", "-quiet", "-J", "-r", "-o", iso, f"{work}/disc")
    c = http.client.HTTPConnection("127.0.0.1", 8080)
    with open(iso, "rb") as f:
        c.request("PUT", "/api/isos/prices.iso", f, {"x-oxhive": "1", "cookie": api.cookie, "content-length": str(os.path.getsize(iso))})
        check(c.getresponse().status < 300, "the disc is uploaded")
    api.do("PUT", f"/vms/{WEB}/disc", {"iso": "prices.iso"})
    check(wait(lambda: ssh("sudo mount /dev/sr0 /mnt 2>/dev/null; cat /mnt/readme.txt")[1] == "prices", 20), "it is read inside")
    # As a program does that locks the door while it reads.
    ssh("sudo eject -i on /dev/sr0; sudo nohup sleep 600 </dev/sr0 >/dev/null 2>&1 &")
    said = api.said("PUT", f"/vms/{WEB}/disc", {"iso": None})
    refused = said[0] == "error"
    print("    with its door locked it is", "refused" if refused else "let out")
    if refused:
        check("take it out by force" in said[1], "it is refused, and force is offered")
        said = api.said("PUT", f"/vms/{WEB}/disc", {"iso": None, "force": True})
    check(said[0] == "ok" and not api.vm(WEB)["settings"].get("iso"), "it is out in the end", said)

    title("network cards")
    _, state, text = api.ask(WEB, lambda s: s["networks"].append({"mode": "named", "network": "lan"}))
    mac = api.vm(WEB)["macs"][1]
    check(state == "ok" and wait(lambda: mac in ssh("ip -br link")[1], 20), "a new card is there, and it is down", text, ssh("ip -br link")[1])
    ssh(f"printf '[Match]\\nMACAddress={mac}\\n[Network]\\nDHCP=ipv4\\n[DHCPv4]\\nUseRoutes=false\\n' | sudo tee /etc/systemd/network/01-second.network; sudo networkctl reload")
    address = lambda net: wait(lambda: net in ssh("ip -4 -br addr")[1], 60)
    check(address(cards.LAN), "told to use it, it gets an address of its network", ssh("ip -4 -br addr")[1])
    _, state, text = api.ask(WEB, lambda s: s["networks"][1].update(network="nowhere"))
    check(state == "error" and "goes on as it was" in text and len(api.vm(WEB)["settings"]["networks"]) == 2 and address(cards.LAN), "asked for a network that does not exist, it stays where it was", text, ssh("ip -4 -br addr")[1])
    api.forget(WEB)
    _, state, text = api.ask(WEB, lambda s: s["networks"][1].update(network="inside"))
    check(state == "ok" and api.vm(WEB)["macs"][1] == mac and address(cards.INSIDE), "the same card goes to another network while it runs", text, ssh("ip -4 -br addr")[1])
    _, state, text = api.ask(WEB, lambda s: s["networks"].pop())
    check(state == "ok" and wait(lambda: (lambda l: "eth0" in l and mac not in l)(ssh("ip -br link")[1]), 20), "and is taken out, and the first one stays", text)

    title("after a restart")
    api.turn(WEB, "reboot")
    ssh.there()
    check(ssh("cat /srv/data/a.txt && findmnt -n /srv/data")[1].startswith("orders"), "the line of /etc/fstab counts")
    ssh("sudo umount /srv/data")
    check(answers(api, WEB, 120), "the agent answers")
    api.do("POST", f"/vms/{WEB}/disks/1/detach", {"sure": False})
    api.turn(WEB, "reboot")
    check(ssh.there(), "and with nofail it starts without that disk")

    title("confinement")
    print("   ", json.dumps(api.vm(WEB)["confinement"]))
    changes, _, _ = api.ask(WEB, lambda s: s["networks"][0]["forwards"].append({"host": 2255, "guest": 80}))
    kernel = tuple(int(x) for x in re.findall(r"\d+", os.uname().release)[:2])
    if kernel >= (6, 7):
        check("ports it started with" in (changes[0]["why"] or ""), f"Linux {kernel}: a new port waits for the next start", changes)
    else:
        check(changes[0]["now"], f"Linux {kernel}: a new port is open at once", changes)
    api.turn(WEB, "reboot")
    ssh.there()
    ssh("sudo nohup python3 -m http.server 80 -d /etc/netplan >/dev/null 2>&1 &")
    check(not api.vm(WEB)["changes"] and wait(lambda: "HTTP" in sh("curl", "-sI", "http://127.0.0.1:2255/"), 20), "after it, that port leads to the machine")

    title("a system that does not take part: only its firmware")
    api.do("POST", "/vms", {"id": BARE, "settings": {"name": "bare", "cores": 1, "memory_mib": 256, "firmware": "uefi", "networks": []}, "disks": [{"size_gib": 1}, {"size_gib": 1}]})
    api.turn(BARE, "start")
    time.sleep(15)
    said = api.said("POST", f"/vms/{BARE}/disks/1/detach", {"sure": False})
    v = api.vm(BARE)
    check(said[0] == "error" and "has not let go of it yet" in said[1] and v["unsettled"]["leaving"] == ["disk1"] and len(v["disks"]) == 2, "it is asked, does not answer, and the disk stays", said, v["unsettled"])
    _, state, text = api.ask(BARE, lambda s: s.update(memory_mib=512))
    check(state == "error" and "does not take more memory" in text, "it takes no memory", text)
    changes, _, _ = api.ask(BARE, lambda s: (s.update(memory_mib=512), s["networks"].append({"mode": "user"})))
    check(any("started without permission to use the network" in (c["why"] or "") for c in changes), "it began without a card with NAT, so one waits", changes)
    api.turn(BARE, "stop")
    api.turn(BARE, "start")
    v = api.vm(BARE)
    check(v["settings"]["memory_mib"] == 512 and len(v["settings"]["networks"]) == 1 and not v["changes"], "from its next start it has all of it", v["settings"])
    print("    its disks after the start:", v["disks"], v.get("detached"))
    api.turn(BARE, "stop")
    sh("sysctl", "-w", "vm.overcommit_memory=2", "vm.overcommit_ratio=95")
    try:
        api.turn(BARE, "start")
        changes, _, _ = api.ask(BARE, lambda s: s.update(memory_mib=768))
        check(changes[0]["why"] == "The memory is given when it starts", "where memory is never promised, more waits", changes)
        api.turn(BARE, "stop")
    finally:
        sh("sysctl", "-w", "vm.overcommit_memory=0")
    api.remove(WEB, BARE)


def drive(at, mib, breaks=False):
    """A drive of its own for a location. One of them can be told to fail."""
    os.makedirs(at, exist_ok=True)
    image = f"/var/tmp/{os.path.basename(at)}.img"
    with open(image, "wb") as f:
        f.truncate(mib << 20)
    dev = cards.must("losetup", "-f", "--show", image)
    if breaks:
        cards.must("dmsetup", "create", "weak", "--table", f"0 {(mib << 20) // 512} linear {dev} 0")
        dev = "/dev/mapper/weak"
    cards.must("mkfs.ext4", "-q", "-m", "0", dev)
    cards.must("mount", dev, at)
    cards.must("chown", "oxhive:oxhive", at)


def works(good, mib):
    """Whether the drive answers, or gives an error to all that is asked."""
    dev = sh("losetup", "-nO", "NAME", "-j", "/var/tmp/weak.img")
    size = (mib << 20) // 512
    for a in (["suspend", "--nolockfs", "--noflush", "weak"], ["load", "weak", "--table", f"0 {size} linear {dev} 0" if good else f"0 {size} error"], ["resume", "weak"]):
        cards.must("dmsetup", *a)


def mended(api, at):
    """If its file system gave up while the drive failed, it stays as read only until somebody mounts it again, which is what a person would do."""
    try:
        with open(f"{at}/mended", "w") as f:
            f.write("yes")
            f.flush()
            os.fsync(f.fileno())
        return os.remove(f"{at}/mended")
    except OSError as e:
        print(f"{at} is mounted again: {e}")
    dev = cards.must("findmnt", "-no", "SOURCE", at)
    # It holds the old one, and with somebody in it the same would come back.
    cards.must("systemctl", "stop", "oxhive.service")
    cards.must("umount", at)
    print(sh("fsck.ext4", "-p", dev))
    cards.must("mount", dev, at)
    cards.must("systemctl", "start", "oxhive.service")
    api.login()


def paused(api, id):
    v = api.vm(id)
    return v["status"] != "running" and v.get("problem")


def iron(api, ready, key, work):
    ssh = Inside(2201, key)
    drive(SMALL, 1024)
    drive(WEAK, 1024, True)
    # As docs/STORAGE.md says for a folder that is not of Oxhive.
    os.makedirs("/etc/systemd/system/oxhive.service.d", exist_ok=True)
    with open("/etc/systemd/system/oxhive.service.d/override.conf", "w") as f:
        f.write(f"[Service]\nReadWritePaths=-{SMALL} -{WEAK}\n")
    cards.must("systemctl", "daemon-reload")
    cards.must("systemctl", "restart", "oxhive.service")
    api.login()
    for name, at in (("small", SMALL), ("weak", WEAK)):
        api.do("POST", "/storage", {"name": name, "path": at})
    api.ubuntu(WEB, ready, key)
    api.turn(WEB, "start")
    ssh.there()
    answers(api, WEB, 900)
    ssh.finished()
    api.do("POST", f"/vms/{WEB}/disks", {"size_gib": 4, "bus": "virtio", "location": "small"})
    api.do("POST", f"/vms/{WEB}/disks", {"size_gib": 1, "bus": "virtio", "location": "weak"})
    for n in (1, 2):
        d = f"/dev/disk/by-id/virtio-disk{n}"
        wait(lambda: ssh(f"test -e {d}")[0] == 0, 20)
        print(ssh(f"sudo mkfs.ext4 -q {d}; sudo mkdir -p /srv/{n}; sudo mount {d} /srv/{n}; sudo chown trial /srv/{n}")[1])

    title("the drive is full")
    with open(f"{SMALL}/other", "wb") as f:
        f.write(os.urandom(500 << 20))
    ssh("nohup sh -c 'head -c 600000000 /dev/urandom | tee /srv/1/big | sha256sum >/srv/2/sum; sync; echo done >/srv/2/done' >/dev/null 2>&1 &")
    why = wait(lambda: paused(api, WEB), 300)
    check(why and "no space left in location small for disk 1" in why, "it is paused and says where", why, api.vm(WEB)["status"])
    os.remove(f"{SMALL}/other")
    said = api.said("POST", f"/vms/{WEB}/power/resume")
    check(said[0] == "ok" and wait(lambda: ssh("cat /srv/2/done")[1] == "done", 240), "with room, it goes on where it was", said)
    ssh("echo 3 | sudo tee /proc/sys/vm/drop_caches")
    a, b = ssh("cut -c1-64 /srv/2/sum; sha256sum /srv/1/big | cut -c1-64", 200)[1].split()
    check(a == b and "I/O error" not in ssh("sudo dmesg")[1], "nothing was lost, and its system noticed nothing", a, b)

    title("the drive fails")
    ssh("nohup sh -c 'i=0; while [ $i -lt 40000 ]; do i=$((i+1)); echo line $i; [ $((i % 100)) != 0 ] || { sync /srv/2/lines && echo $i >/srv/1/kept && sync /srv/1/kept; }; done >/srv/2/lines' >/dev/null 2>&1 &")
    time.sleep(1)
    works(False, 1024)
    why = wait(lambda: paused(api, WEB), 120)
    check(why and "returned an error" in why and "location weak" in why, "it is paused and says which drive", why)
    said = api.said("POST", f"/vms/{WEB}/power/resume")
    check(said[0] == "error" and "stop the machine by force and start it" in said[1], "it is not resumed, and it says what to do", said)
    works(True, 1024)
    said = api.said("POST", f"/vms/{WEB}/power/resume")
    check(said[0] == "error", "nor with the drive back: it may have forgotten something that its system believes saved", said)
    api.turn(WEB, "stop")
    mended(api, WEAK)
    api.turn(WEB, "start")
    ssh.there()
    for n in (1, 2):
        print(ssh(f"sudo fsck.ext4 -p /dev/disk/by-id/virtio-disk{n}; sudo mount /dev/disk/by-id/virtio-disk{n} /srv/{n}")[1])
    kept = ssh("cat /srv/1/kept")[1]
    lines = ssh(f"seq -f 'line %.0f' {kept or 0} >/tmp/want; head -n {kept or 0} /srv/2/lines | cmp - /tmp/want && echo same")[1]
    check(kept.isdigit() and int(kept) >= 100 and lines == "same", "started again, nothing that was confirmed is missing", kept, lines, api.vm(WEB).get("problem"))

    title("firmware")
    api.turn(WEB, "shutdown")
    api.do("PUT", f"/vms/{WEB}/security", {"secure_boot": True, "tpm": True})
    api.turn(WEB, "start")
    ssh.there()
    seen = ssh("mokutil --sb-state; ls /dev/tpmrm0; cat /sys/class/tpm/tpm0/tpm_version_major")[1]
    check("SecureBoot enabled" in seen and "/dev/tpmrm0" in seen and seen.endswith("2"), "Secure Boot and TPM 2.0 are on inside after changing them", seen)
    api.turn(WEB, "shutdown")
    api.do("PUT", f"/vms/{WEB}/security", {"secure_boot": False, "tpm": False})
    api.turn(WEB, "start")
    ssh.there()
    seen = ssh("mokutil --sb-state; ls /dev/tpmrm0")[1]
    # Without Secure Boot this firmware does not even have it.
    check(("SecureBoot disabled" in seen or "doesn't support Secure Boot" in seen) and "No such file" in seen, "and off again", seen)
    # This image starts with both. One that was installed with UEFI has nothing for the other.
    print(ssh("sudo sgdisk -d 14 /dev/vda; sudo dd if=/dev/zero of=/dev/vda bs=440 count=1 conv=notrunc; sync")[1])
    api.turn(WEB, "shutdown")
    api.settings(WEB, lambda s: s.update(firmware="bios"))
    api.turn(WEB, "start")
    check(not wait(lambda: ssh("true")[0] == 0, 120), "a disk installed with UEFI does not start with Legacy BIOS")
    api.turn(WEB, "stop")
    api.settings(WEB, lambda s: s.update(firmware="uefi"))
    api.turn(WEB, "start")
    check(ssh.there(), "and starts again with UEFI")
    said = api.said("POST", f"/vms/{WEB}/power/start")
    check(said[0] == "error" and "already running" in said[1], "started twice, it says so", said)
    api.turn(WEB, "stop")
    said = api.said("POST", f"/vms/{WEB}/power/shutdown")
    check("already stopped" in said[1], "stopped twice, it says so", said)
    api.do("POST", "/vms", {"id": BARE, "settings": {"name": "bare", "cores": 1, "memory_mib": 256, "firmware": "uefi", "networks": []}, "disks": [{"size_gib": 1}]})
    said = api.said("PUT", f"/vms/{BARE}", {**api.vm(BARE)["settings"], "memory_mib": 64, "secure_boot": True})
    check("at least 128 MiB" in said[1], "Secure Boot with 64 MiB is refused", said)
    api.remove(WEB, BARE)


# What stands for the desktop: a terminal that keeps each line that is typed, the tools, and a list of what is pressed.
SESSION = """#!/bin/sh
export LANG=C.UTF-8
xset s off -dpms
: >/tmp/typed; : >/tmp/events
spice-vdagent -x >/tmp/tools 2>&1 &
stdbuf -oL xinput test-xi2 --root >>/tmp/events 2>&1 &
# As a desktop does when the screen changes its size.
while sleep 1; do xrandr --output "$(xrandr | awk '/ connected/ { print $1; exit }')" --auto; done &
exec xterm -u8 -fa Monospace -fs 14 -geometry 300x100+0+0 -e sh -c 'while true; do IFS= read -r l && printf "%s\\n" "$l" >>/tmp/typed; done'
"""
UNIT = """[Unit]
After=systemd-user-sessions.service
[Service]
User=trial
WorkingDirectory=/home/trial
ExecStart=/usr/bin/xinit /usr/local/bin/trial-session -- /usr/bin/X :0 vt7 -ac
Restart=always
[Install]
WantedBy=multi-user.target
"""
# Without a session manager, the tools cannot ask which user is sitting there.
TOOLS = "[Service]\nExecStart=\nExecStart=/usr/sbin/spice-vdagentd -X\n"
DESKTOP = """set -e; export DEBIAN_FRONTEND=noninteractive
apt-get update -q
apt-get install -qy --no-install-recommends linux-modules-extra-$(uname -r) xserver-xorg-core xserver-xorg-legacy xserver-xorg-input-libinput xinit xterm fonts-dejavu-core x11-xserver-utils x11-xkb-utils xinput xdotool xclip spice-vdagent alsa-utils
printf 'allowed_users=anybody\\nneeds_root_rights=yes\\n' >/etc/X11/Xwrapper.config
chmod 755 /usr/local/bin/trial-session
systemctl daemon-reload
systemctl enable trial-desktop
"""


def screen(api, ready, key, work):
    ssh = Inside(2201, key)
    api.ubuntu(WEB, ready, key)
    api.settings(WEB, lambda s: s.update(cores=2, memory_mib=2048, screen={"card": "virtio", "pointer": "tablet", "tools": True, "sound": True}))
    api.turn(WEB, "start")
    ssh.there()
    ssh.finished()

    def put(path, text):
        subprocess.run([*ssh.a, f"sudo mkdir -p {os.path.dirname(path)}; sudo tee {path} >/dev/null"], input=text, text=True, check=True, timeout=60)
    put("/usr/local/bin/trial-session", SESSION)
    put("/etc/systemd/system/trial-desktop.service", UNIT)
    put("/etc/systemd/system/spice-vdagentd.service.d/trial.conf", TOOLS)
    put("/root/desktop.sh", DESKTOP)
    code, text = ssh("sudo bash /root/desktop.sh", 900)
    if not check(code == 0, "the desktop is installed", text[-1500:] if code else ""):
        return
    api.turn(WEB, "reboot")
    ssh.there()
    if not check(wait(lambda: ssh("pgrep xterm")[0] == 0, 90), "the desktop is there"):
        print(ssh("sudo journalctl -b -u trial-desktop -u spice-vdagentd --no-pager | tail -40; ls /dev/dri /dev/snd; tail -30 /var/log/Xorg.0.log")[1])
        return
    api.do("POST", f"/vms/{WEB}/disks", {"size_gib": 1, "bus": "virtio"})
    other = base64.b32encode(os.urandom(15)).decode()
    s, v = api.call("POST", "/users", {"name": "ana", "password": other, "access": {"role": "operator", "vms": [WEB]}})
    check(s < 300, "another user", s, v)
    r = subprocess.run(["node", os.path.join(os.path.dirname(os.path.abspath(__file__)), "screen.mjs")], timeout=1500,
                       env={**os.environ, "PASSWORD": t.password(), "ANA": other, "VM": str(WEB), "SSH": json.dumps(ssh.a), "SHOTS": f"{work}/shots"})
    if not check(r.returncode == 0, "the screen does what the guide says"):
        print(ssh("sudo journalctl -b -u trial-desktop -u spice-vdagentd --no-pager | tail -40; cat /tmp/tools; tail -5 /tmp/typed; tail -30 /tmp/events")[1])
    tools(api, ssh, other)


def tools(api, ssh, other):
    """The port of the tools inside is held for as long as the machine runs, whether somebody looks or not."""
    def held(when):
        socket = f"{cards.MACHINES}/{WEB}/tools.sock"
        seen = lambda: [l for l in sh("ss", "-xHa").splitlines() if socket in l and "ESTAB" in l]
        check(wait(lambda: len(seen()) == 1, 40), f"the node holds the port of the tools {when}", seen())

    def used():
        """Seconds of processor of what is installed inside, and its process."""
        lines = ssh("for p in $(pgrep -x spice-vdagentd) $(pgrep -x spice-vdagent); do echo $p $(awk '{ print $14 + $15 }' /proc/$p/stat); done")[1].split("\n")
        return {l.split()[0]: int(l.split()[1]) / 100 for l in lines if len(l.split()) == 2}

    def copies(when):
        r = subprocess.run(["node", os.path.join(os.path.dirname(os.path.abspath(__file__)), "screen.mjs")], timeout=400,
                           env={**os.environ, "PASSWORD": t.password(), "ANA": other, "VM": str(WEB), "SSH": json.dumps(ssh.a), "ONLY": "clipboard again"})
        check(r.returncode == 0, f"the clipboard works {when}")

    def desktop():
        ssh.there()
        check(wait(lambda: ssh("pgrep xterm && pgrep -x spice-vdagent")[0] == 0, 90), "the desktop is there again")

    # Whatever was done with it before, it starts anew and nobody has looked at it.
    api.said("POST", f"/vms/{WEB}/power/stop")
    api.turn(WEB, "start")
    desktop()
    held("when nobody looks")
    before, secret = used(), "kept-to-itself-" + os.urandom(8).hex()
    ssh(f"export DISPLAY=:0; for n in $(seq {20 if REHEARSE else 100}); do printf '{secret}' | timeout 3 xclip -i -selection clipboard >/dev/null 2>&1; sleep 0.1; done", 400)
    time.sleep(10 if REHEARSE else 30)
    after = used()
    check(before and set(before) == set(after), "what is copied while nobody looks does not end its tools", before, after)
    check(all(after.get(p, 0) - v < 3 for p, v in before.items()), "nor makes them work without end", before, after)
    said = sh("sh", "-c", f"journalctl --no-pager -u oxhive.service | grep -c {secret}; grep -rc {secret} /var/lib/oxhive/logs | grep -v ':0$'")
    check(said.split() == ["0"], "and it is written nowhere in the node", said)
    copies("after somebody else had left")
    held("when the last one leaves")
    process = lambda: sh("pgrep", "-f", f"name oxhive-{WEB} ").split()[:1]
    was = process()
    sh("systemctl", "restart", "oxhive.service")
    check(wait(lambda: api.call("GET", "/vms")[0] < 500, 60), "the service is there again")
    api.login()
    check(was and process() == was, "the machine went on while the service started again", was, process())
    held("after the service starts again")
    copies("after the service starts again")
    api.turn(WEB, "pause")
    time.sleep(5)
    api.turn(WEB, "resume")
    held("after a pause")
    copies("after a pause")
    api.turn(WEB, "reboot")
    desktop()
    held("after its system starts again")
    copies("after its system starts again")


GROUPS = "/sys/fs/cgroup/system.slice/oxhive.service"
# Takes memory until it is told to stop, and is the last one that the system would choose.
EATER = """import os, sys, time
open("/proc/self/oom_score_adj", "w").write("-999")
group, most = sys.argv[1], int(sys.argv[2])
open(group + "/cgroup.procs", "w").write(str(os.getpid()))
kept = []
while len(kept) * 32 < most:
    kept.append(bytearray(os.urandom(4096)) * 8192)
    time.sleep(0.01)
    if os.path.exists("/run/eat-no-more"):
        break
time.sleep(5)
"""


def eat(group, most, until):
    """Eats until something happens."""
    sh("rm", "-f", "/run/eat-no-more")
    p = subprocess.Popen(["python3", "-c", EATER, group, str(most)])
    seen = wait(until, 180)
    with open("/run/eat-no-more", "w"):
        pass
    p.wait(60)
    return seen


def share(api, ready, key, work):
    """Three machines that want all of the node (chapter 13)."""
    ids, cpus = (WEB, BARE, 9203), os.cpu_count()
    ssh = {}
    for n, id in enumerate(ids):
        api.ubuntu(id, ready, key)
        api.settings(id, lambda s: s.update(cores=cpus, networks=[{"mode": "user", "slot": 0, "forwards": [{"host": 2201 + n, "guest": 22}]}]))
        api.turn(id, "start")
        ssh[id] = Inside(2201 + n, key)
    for id in ids:
        ssh[id].there()
    for id in ids:
        ssh[id].finished()
    missing = api.vm(WEB)["share"]["missing"]
    check(not missing, "nothing is left without its limit", missing)

    def importance(id, kind, **more):
        api.do("PUT", f"/vms/{id}", {**api.vm(id)["settings"], "resources": {"importance": kind, **more}})

    def work_on(id, on):
        ssh[id](f"for i in $(seq {cpus}); do nohup sh -c 'while :; do :; done' >/dev/null 2>&1 & done" if on else "pkill -f 'while :'")

    def used(of, seconds=8 if REHEARSE else 20):
        """Cores of the node that each one used in that time."""
        now = lambda: {id: number(open(f"{GROUPS}/machine-{id}/cpu.stat").read()) for id in of}
        a, at = now(), time.monotonic()
        time.sleep(seconds)
        b, took = now(), time.monotonic() - at
        r = {id: round((b[id] - a[id]) / 1e6 / took, 2) for id in of}
        s = {id: api.vm(id)["share"] for id in of}
        print("    cores used:", r, "at least:", {id: s[id]["cpu_least"] / 100 for id in of}, "waited %:", {id: s[id]["cpu_waited"] for id in of}, "at its limit %:", {id: s[id]["cpu_held"] for id in of}, flush=True)
        return r, s

    title("two that want all")
    two = (WEB, BARE)
    for id in two:
        work_on(id, True)
    for kinds, least, most in (((("normal", {}), ("normal", {})), 0.8, 1.25), ((("critical", {}), ("normal", {})), 3, 5), ((("normal", {}), ("background", {})), 3, 5), ((("normal", {"cpu_share": 300}), ("normal", {})), 2.4, 3.6)):
        for id, (kind, more) in zip(two, kinds):
            importance(id, kind, **more)
        time.sleep(6)
        r, s = used(two)
        check(least < r[WEB] / r[BARE] < most, f"{kinds}: {r[WEB] / r[BARE]:.2f} to 1")
        check(r[BARE] >= s[BARE]["cpu_least"] / 100 * 0.9, "it gets at least what the page says", r[BARE], s[BARE]["cpu_least"])
    check(s[BARE]["cpu_waited"] > 5, "the page says that it waits", s[BARE]["cpu_waited"])

    title("one alone, and a limit")
    work_on(WEB, False)
    importance(BARE, "background")
    time.sleep(6)
    r, s = used((BARE,))
    check(r[BARE] > cpus * 0.75, "a background one alone uses the node", r)
    importance(BARE, "normal", cpu_limit=50)
    time.sleep(6)
    r, s = used((BARE,))
    check(0.4 < r[BARE] < 0.56 and s[BARE]["cpu_held"] > 20, "with a limit of half a core it uses half a core, and the page says that it is at its limit", r, s[BARE]["cpu_held"])
    work_on(BARE, False)

    title("the ceiling of memory")
    # What goes to it would not count.
    sh("swapoff", "-a")
    ceiling = api.vm(BARE)["share"]["memory_ceiling"]
    check(ceiling == int(open(f"{GROUPS}/machine-{BARE}/memory.max").read()), "the ceiling of the page is that of the kernel", ceiling)
    ended = lambda id: api.vm(id)["status"] == "stopped"
    eat(f"{GROUPS}/machine-{BARE}", (ceiling >> 20) + 512, lambda: ended(BARE))
    v = api.vm(BARE)
    check(ended(BARE) and not ended(WEB) and not ended(9203), "past it only that machine is ended", v["status"])
    by = wait(lambda: (api.vm(BARE).get("ended_by") or {}).get("by"), 25)
    check(by == "ceiling", "and the page says why", by)

    title("the node has no memory left")
    ranks = {WEB: "critical", BARE: "normal", 9203: "background"}

    def ready_again():
        """The three run, with their importance, and what each one has. What only is there to read files faster would hide how much is left."""
        for id in ids:
            if ended(id):
                api.turn(id, "start")
                ssh[id].there()
            importance(id, ranks[id])
        time.sleep(6)
        sh("sh", "-c", "sync; echo 3 >/proc/sys/vm/drop_caches")
        held = {id: number(open(f"{GROUPS}/machine-{id}/memory.current").read()) >> 20 for id in ids}
        return held, {int(p): id for id in ids for p in open(f"{GROUPS}/machine-{id}/cgroup.procs").read().split()}

    def killed(since, pids):
        """Who was ended, in order, as the kernel wrote it. One that is not a machine is said by its number."""
        log = sh("journalctl", "-k", "--no-pager", "-o", "short-monotonic", "--since", f"@{since}")
        print("\n".join(l for l in log.splitlines() if re.search(r"invoked oom-killer|memory: usage|Killed process", l)), flush=True)
        return [pids.get(int(p), int(p)) for p in re.findall(r"Killed process (\d+) ", log)]

    # More in the normal one, so that it is clear that ending it is enough.
    api.turn(BARE, "start")
    ssh[BARE].there()
    ssh[BARE]("nohup python3 -c 'import time; kept = b\"x\" * (300 << 20); time.sleep(9999)' >/dev/null 2>&1 &")
    held, pids = ready_again()
    # The programs of this server say of themselves that they may go before a machine, and with them would go the trial.
    for p in filter(str.isdigit, os.listdir("/proc")):
        try:
            if int(p) not in pids and number(open(f"/proc/{p}/oom_score_adj").read()) > 0:
                open(f"/proc/{p}/oom_score_adj", "w").write("0")
        except OSError:
            pass
    free = number(re.search(r"MemFree:.*", open("/proc/meminfo").read()).group()) >> 10
    print("    free, MiB:", free, held, flush=True)
    beside, since = "/sys/fs/cgroup/trial", int(time.time())
    os.makedirs(beside, exist_ok=True)
    gone = lambda *which: not any(os.path.exists(f"/proc/{p}") for p, id in pids.items() if id in which)
    # It does not fit without the memory of two of them, and with it there is room for the critical one.
    eat(beside, free + held[9203] + held[BARE] // 2, lambda: gone(9203, BARE))
    os.rmdir(beside)
    wait(lambda: api.call("GET", "/vms")[0] == 200, 120)
    wait(lambda: ended(9203) and ended(BARE), 20)
    order = killed(since, pids)
    check(order == [9203, BARE] and not ended(WEB), "the background one goes first, then the normal one, and the critical one stays", order, [api.vm(id)["status"] for id in ids])
    by = wait(lambda: (api.vm(9203).get("ended_by") or {}).get("by"), 25)
    check(by == "node", "the page says why", by)

    title("a limit put on Oxhive")
    # Here the kernel does not always wait until the memory of the one that it ended is back, and ends the next one some
    # milliseconds later, also the critical one and even programs of Oxhive (docs/RESOURCES.md). So what is looked at is
    # the order, and the reason in a turn in which Oxhive itself was not ended, which would have nobody to see it.
    for turn in range(4):
        held, pids = ready_again()
        beside, since = f"{GROUPS}/trial", int(time.time())
        os.makedirs(beside, exist_ok=True)
        now = number(open(f"{GROUPS}/memory.current").read()) >> 20
        print("    in use, MiB:", now, held, flush=True)
        cards.must("systemctl", "set-property", "--runtime", "oxhive.service", f"MemoryMax={now + 512}M")
        eat(beside, 512 + held[9203] // 2, lambda: gone(9203))
        cards.must("systemctl", "set-property", "--runtime", "oxhive.service", "MemoryMax=infinity")
        os.rmdir(beside)
        order = killed(since, pids)
        ours = [x for x in order if x not in ids]
        check(order and order == [9203, BARE, WEB][:len(order) - len(ours)] + ours, "the background one goes first, then the normal one, then the critical one, and Oxhive after them", order)
        if not ours:
            break
        wait(lambda: api.call("GET", "/me")[0] in (200, 401), 60)
        api.login()
    by = wait(lambda: (api.vm(9203).get("ended_by") or {}).get("by"), 25)
    check(not ours and by == "limit", "the page says that it was a limit", by, ours)
    api.remove(*ids)


def copies(api, ready, key, work):
    """Copies, templates and the initial configuration (chapter 11)."""
    make = 9210
    api.make_networks()
    api.ubuntu(WEB, ready, key)
    ssh = Inside(2201, key)
    api.turn(WEB, "start")
    ssh.there()
    ssh.finished()
    ssh("echo ours | sudo tee /etc/ours; sync")
    who = lambda s: s("hostname; cat /etc/machine-id; sudo ssh-keygen -lf /etc/ssh/ssh_host_ed25519_key.pub | cut -d' ' -f2; cat /etc/ours")[1].split()
    first, asks = who(ssh), lambda: ssh("networkctl status eth0 | sed -n 's/.*DHCP4 Client ID: *//p'")[1]
    asked = asks()
    said = api.said("POST", f"/vms/{WEB}/clone", {"name": "early", "linked": False})
    check(said[0] == "error", "one that runs is not copied", said)
    api.turn(WEB, "shutdown")
    size = lambda id: int(sh("sh", "-c", f"du -sk {cards.MACHINES}/{id}/*.qcow2 | awk '{{ n += $1 }} END {{ print n }}'")) >> 10

    title("a full copy")
    at = time.monotonic()
    api.do("POST", f"/vms/{WEB}/clone", {"id": make, "name": "web-copy", "linked": False})
    v, o = api.vm(make), api.vm(WEB)
    print(f"    in {time.monotonic() - at:.0f} s, {size(make)} MiB; the original has {size(WEB)} MiB")
    check(v["macs"] != o["macs"] and not v["settings"]["networks"][0].get("forwards"), "it has its own network address and no published ports", v["macs"], v["settings"]["networks"])
    said = api.said("POST", f"/vms/{WEB}/clone", {"name": "x", "linked": True})
    check(said[0] == "error" and "Only templates" in said[1], "a linked one needs a template", said)
    api.settings(make, lambda s: s.update(networks=[NAT]))
    api.turn(make, "start")
    ssh.there()
    ssh.finished()
    copy = who(ssh)
    print("   ", first, copy)
    check(copy[0] == "web-copy" and copy[2] != first[2] and copy[3] == "ours", "inside it has its own name and SSH keys, and the files of the original", first, copy)
    check(copy[1] != first[1] or asks() != asked, "a server of addresses that goes by who asks, and not by the card, does not take both for the same one", copy[1] == first[1], asked, asks())
    api.remove(make)
    backup = apart(api, ssh, make, key)

    title("a template")
    # As the guide says to prepare it.
    api.turn(WEB, "start")
    ssh.there()
    ssh("sudo cloud-init clean --logs --machine-id; sudo rm -f /etc/ssh/ssh_host_*; sync")
    api.turn(WEB, "shutdown")
    api.do("PUT", f"/vms/{WEB}/template", {"active": True})
    said = api.said("POST", f"/vms/{WEB}/power/start")
    check(said[0] == "error" and "template" in said[1].lower(), "it does not start", said)
    at = time.monotonic()
    api.do("POST", f"/vms/{WEB}/clone", {"id": make, "name": "shop", "linked": True})
    print(f"    linked, in {time.monotonic() - at:.1f} s, {size(make)} MiB")
    check(size(make) < 20, "a linked one stores only the differences", size(make))
    check(api.call("GET", f"/vms/{WEB}/links")[1]["machines"] == [make], "the template knows its machines")
    said = api.said("PUT", f"/vms/{WEB}/template", {"active": False})
    check(said[0] == "error" and "linked" in said[1], "with machines linked it is not turned back", said)
    said = api.said("DELETE", f"/vms/{WEB}")
    check(said[0] == "error" and api.vm(WEB).get("status"), "nor deleted", said)
    api.settings(make, lambda s: s.update(networks=[NAT]))
    api.turn(make, "start")
    ssh.there()
    ssh.finished()
    new = who(ssh)
    check(new[0] == "shop" and new[1] != first[1] and new[2] != first[2] and new[3] == "ours", "it starts with its own name, number and keys, and the files of the template", first, new)
    print(f"    after its first start, {size(make)} MiB")

    title("the initial configuration, again")
    api.turn(make, "shutdown")
    g = {k: x for k, x in api.vm(make)["guest"].items() if k in ("user", "ssh_keys", "agent")}
    secret = base64.b32encode(os.urandom(10)).decode()
    api.do("PUT", f"/vms/{make}/guest", {**g, "hostname": "till", "password": secret, "network": {"mode": "static", "address": "10.0.2.77/24", "gateway": "10.0.2.2", "dns": ["10.0.2.3"]}})
    stored = open(f"{cards.MACHINES}/{make}/config.json").read()
    check(secret not in stored and "$6$" in stored, "the password is kept only as a hash")
    said = api.said("POST", f"/vms/{make}/clone", {"name": "y", "linked": False})
    check(said[0] == "error" and "fixed network address" in said[1], "a fixed address is not copied without asking", said)
    api.turn(make, "start")
    ssh.there()
    s, _ = ssh.finished()
    seen = ssh("hostname; ip -4 -br addr; ip route; resolvectl dns")[1]
    check(seen.startswith("till") and "10.0.2.77/24" in seen and "via 10.0.2.2" in seen and "10.0.2.3" in seen, "the system set itself up again, with a fixed address", s["status"], seen)
    ok = ssh("sudo passwd -S trial")[1]
    check(" P " in ok, "and the password is set", ok)
    api.remove(make)
    api.do("PUT", f"/vms/{WEB}/template", {"active": False})
    api.turn(WEB, "start")
    check(ssh.there() is not None, "without linked ones it is a machine again, and starts")
    api.remove(WEB)
    api.do("POST", f"/backups/{backup}/restore", {"id": WEB, "new_address": False, "locations": []})
    check(not api.vm(WEB).get("apart"), "restored when its original is gone, nothing holds it back", api.vm(WEB).get("apart"))
    api.settings(WEB, lambda s: s["networks"][0].update(forwards=NAT["forwards"]))
    api.turn(WEB, "start")
    check(ssh.there(), "and it is on its networks from its first start")
    api.remove(WEB)


def apart(api, ssh, make, key):
    """The copy of one without an initial configuration, in a network with others: it may not pass for the original."""
    title("a full copy without an initial configuration")
    guest = {k: x for k, x in api.vm(WEB)["guest"].items() if k in ("hostname", "user", "ssh_keys", "agent", "network")}
    api.do("PUT", f"/vms/{WEB}/guest", NOTHING)
    api.settings(WEB, lambda s: s.update(networks=[NAT, {"mode": "named", "network": "lan"}]))
    api.turn(WEB, "start")
    ssh.there()
    # As an installer leaves it: any card asks, whatever its MAC.
    ssh("echo 'network: {version: 2, ethernets: {all: {match: {name: \"e*\"}, dhcp4: true, optional: true}}}' | sudo tee /etc/netplan/50-cloud-init.yaml; sudo sync; sudo reboot")
    time.sleep(10)
    ssh.there()
    seen = lambda s=ssh: (s("cat /etc/machine-id")[1], wait(lambda: next(iter(re.findall(re.escape(cards.LAN) + r"\d+", s("ip -4 -br addr")[1])), None), 60))
    first = seen()
    api.turn(WEB, "shutdown")
    api.do("POST", f"/vms/{WEB}/clone", {"id": make, "name": "shop-copy", "linked": False})
    v = api.vm(make).get("apart") or {}
    check(v.get("state") == "waiting" and not v["joined"], "before its first start the page says that it is not on its networks", v)
    api.settings(make, lambda s: s["networks"][0].update(forwards=NAT["forwards"]))
    api.turn(make, "start")
    v = wait(lambda: (lambda a: a if a and (a["connected"] or a["state"] == "person") else None)(api.vm(make).get("apart")), 600)
    check(v and v["connected"], "its agent gives it another identity, and it starts again on its networks", v)
    ssh.there()
    second = seen()
    check(all(first) and all(second) and first[0] != second[0] and first[1] != second[1], "it has another machine-id and another address than the original", first, second)
    api.remove(make)

    title("restored beside its original, which runs")
    api.turn(WEB, "start")
    ssh.there()
    first = seen()
    check(api.said("POST", f"/vms/{WEB}/backups")[0] == "ok", "a backup of it")
    backup = max((b for b in api.call("GET", "/backups")[1]["items"] if b["vm"] == WEB), key=lambda b: b["created"])["id"]
    api.do("POST", f"/backups/{backup}/restore", {"id": make, "new_address": True, "locations": []})
    v = api.vm(make).get("apart") or {}
    check(v.get("state") == "waiting" and not v["joined"], "with a new address, it waits for its agent", v)
    api.settings(make, lambda s: s["networks"][0].update(forwards=[{"host": 2202, "guest": 22}]))
    api.turn(make, "start")
    v = wait(lambda: (lambda a: a if a and (a["connected"] or a["state"] == "person") else None)(api.vm(make).get("apart")), 600)
    check(v and v["connected"], "its agent gives it another identity, and it starts again on its networks", v)
    beside = Inside(2202, key)
    beside.there()
    second = seen(beside)
    check(all(second) and first[0] != second[0] and first[1] != second[1] and seen() == first, "both run, each with its own machine-id and address", first, second, seen())
    api.remove(make)
    api.do("POST", f"/backups/{backup}/restore", {"id": make, "new_address": False, "locations": []})
    # The original has that port of the node.
    api.settings(make, lambda s: s["networks"][0].update(forwards=[]))
    api.turn(make, "start")
    time.sleep(20 if REHEARSE else 60)
    v = api.vm(make)["apart"]
    check(v["state"] == "person" and not v["joined"] and "still exists on this node" in v["why"], "with the address of the original, a person has to connect it", v)
    check(seen() == first, "and meanwhile the original goes on with its address, although both run", first, seen())
    api.remove(make)
    api.turn(WEB, "shutdown")
    api.settings(WEB, lambda s: s.update(networks=[NAT]))
    api.do("PUT", f"/vms/{WEB}/guest", guest)
    return backup


def imports(api, ready, key, work):
    """Disks and machines from other platforms (chapter 16)."""
    ssh, made = Inside(2201, key), 9220
    with open(key + ".pub") as f:
        guest = {"hostname": "arrived", "user": "trial", "agent": False, "ssh_keys": [f.read().strip()], "network": {"mode": "dhcp"}}

    def bring(file, path, start=False, **more):
        api.upload(file, path)
        said = api.said("POST", f"/imports/{file}", {"id": made, "guest": guest, **more})
        if not check(said[0] == "ok", file, "is taken", said):
            api.call("DELETE", f"/imports/{file}")
            return None
        v = api.vm(made)
        same = subprocess.run(["qemu-img", "compare", ready, f"{cards.MACHINES}/{made}/disk-0.qcow2"], capture_output=True, text=True).stdout.strip()
        check("identical" in same, file, "has the same inside", same)
        check(file not in json.dumps(api.call("GET", "/imports")[1]), file, "the file that was uploaded is gone")
        if start:
            api.settings(made, lambda s: s.update(networks=[NAT]))
            api.turn(made, "start")
            check(ssh.there(), file, "starts, and somebody can log in")
        api.remove(made)
        return v

    title("one file for each kind")
    asked = {"name": "arrived", "cores": 2, "memory_mib": 1024, "firmware": "uefi"}
    kinds = [("disk.qcow2", "qcow2", []), ("disk.raw", "raw", []), ("disk.img", "raw", []), ("disk.vmdk", "vmdk", []), ("stream.vmdk", "vmdk", ["-o", "subformat=streamOptimized"]), ("disk.vdi", "vdi", []), ("disk.vhd", "vpc", ["-o", "force_size=on"]), ("disk.vhdx", "vhdx", [])]
    for name, kind, options in kinds:
        path = f"{work}/{name}"
        cards.must("qemu-img", "convert", "-O", kind, *options, ready, path)
        # With SATA, which is what is offered, in some; and with the other one.
        bring(name, path, start=name in ("stream.vmdk", "disk.vhdx"), bus="sata" if kind != "vhdx" else "virtio", **asked)
        if name != "disk.vdi":
            os.remove(path)

    title("a machine exported by VirtualBox")
    box = lambda *a: cards.must("VBoxManage", *a)
    box("createvm", "--name", "Shop of Ana", "--ostype", "Ubuntu_64", "--register", "--basefolder", f"{work}/box")
    box("modifyvm", "Shop of Ana", "--cpus", "3", "--memory", "1280", "--firmware", "efi")
    box("storagectl", "Shop of Ana", "--name", "SATA", "--add", "sata", "--controller", "IntelAhci")
    box("storageattach", "Shop of Ana", "--storagectl", "SATA", "--port", "0", "--device", "0", "--type", "hdd", "--medium", f"{work}/disk.vdi")
    # Without sums, as it does by itself, and with them.
    box("export", "Shop of Ana", "-o", f"{work}/summed.ova", "--manifest")
    box("export", "Shop of Ana", "-o", f"{work}/shop.ova")
    marked = {}
    for name in ("summed.ova", "shop.ova"):
        print(sh("tar", "tvf", f"{work}/{name}"))
        with open(f"{work}/{name}", "rb") as f:
            f.seek(-1024, os.SEEK_END)
            marked[name] = not any(f.read())
        print(f"    {name}: {os.path.getsize(f'{work}/{name}')} bytes, {'with' if marked[name] else 'without'} the mark of its end")
    v = bring("summed.ova", f"{work}/summed.ova", bus="sata", firmware="uefi")
    check(v and not v["settings"].get("note"), "with its sums, nothing is left to say of it", v and v["settings"].get("note"))
    v = bring("shop.ova", f"{work}/shop.ova", start=True, bus="sata", firmware="uefi")
    if v:
        s = v["settings"]
        check(("could not be checked" in s.get("note", "")) != marked["shop.ova"], "without its sums nor the mark of its end, the machine says it", s.get("note"))
        check((s["name"], s["cores"], s["memory_mib"]) == ("Shop-of-Ana", 3, 1280), "its name, processors and memory come from the file", s)
    box("export", "Shop of Ana", "-o", f"{work}/loose.ovf")

    title("what cannot be imported")
    cards.must("qemu-img", "create", "-q", "-f", "qcow2", "-b", ready, "-F", "qcow2", f"{work}/child.qcow2")
    with open(f"{work}/empty.raw", "wb") as f:
        f.truncate(64 << 20)
    sh("sh", "-c", f"gzip -c {work}/empty.raw >{work}/packed.img")
    with open(f"{work}/names.vmdk", "w") as f:
        f.write("# Disk DescriptorFile\nversion=1\n")
    with open(f"{work}/shop.ova", "rb") as f, open(f"{work}/cut.ova", "wb") as g:
        g.write(f.read(50 << 20))
    for name, words in (("child.qcow2", "depends on another file"), ("packed.img", "compressed with gzip"), ("names.vmdk", "only describes a disk"), ("cut.ova", "incomplete")):
        api.upload(name, f"{work}/{name}")
        said = api.said("POST", f"/imports/{name}", {"id": made, **asked})
        check(said[0] == "error" and words in said[1], name, "is refused, and it says why", said)
        api.call("DELETE", f"/imports/{name}")
    check(api.call("GET", f"/vms/{made}")[0] == 404, "nothing is left of them")
    from_inside(api, work)


def from_inside(api, work):
    """An image from a server that has no public address, which is another computer as far as this one knows."""
    title("an image from a server of the inner network")
    at, place = f"{work}/shelf", "10.86.0.2:8099"
    url = f"http://{place}/small.img"
    os.makedirs(at)
    cards.must("qemu-img", "create", "-q", "-f", "qcow2", f"{at}/small.img", "1G")
    sum_ = sh("sha256sum", f"{at}/small.img").split()[0]
    for line in ("netns add shelf", "link add shelf0 type veth peer name eth0 netns shelf", "addr add 10.86.0.1/24 dev shelf0", "link set shelf0 up", "-n shelf addr add 10.86.0.2/24 dev eth0", "-n shelf link set eth0 up"):
        cards.must("ip", *line.split())
    server = subprocess.Popen(["ip", "netns", "exec", "shelf", sys.executable, "-m", "http.server", "8099", "--directory", at], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    look = lambda u: api.call("POST", "/downloads/look", {"url": u})
    inside = lambda: api.call("GET", "/downloads")[1]["inside"]
    get = lambda name: api.said("POST", "/downloads", {"url": url, "name": name, "sum": sum_})
    try:
        check(wait(lambda: sh("curl", "-sI", url).startswith("HTTP/"), 20), "the server answers this computer")
        s, v = look(url)
        check(s == 200 and v == {"inside": place}, "it is not looked at, and it says which place it is", s, v)
        said = get("refused.img")
        check(said[0] == "error" and "inside your network" in said[1], "nor downloaded", said)
        api.call("DELETE", "/downloads/refused.img")
        had = inside()
        check(api.call("PUT", "/downloads/inside", {"places": [*had, place]})[0] == 204 and place in inside(), "somebody who may allow it does")
        s, v = look(url)
        check(s == 200 and v.get("host") == "10.86.0.2" and v["encrypted"] is False and v["size"] == os.path.getsize(f"{at}/small.img"), "now it is looked at", s, v)
        check(look("http://10.86.0.2:8098/small.img")[1] == {"inside": "10.86.0.2:8098"}, "only that port is allowed")
        s, v = api.call("POST", "/downloads", {"url": url, "name": "bare.img", "unchecked": True})
        check(s == 400 and "Without encryption" in json.dumps(v), "without encryption it asks for the sum", s, v)
        said = get("small.img")
        check(said[0] == "ok" and any(i["name"] == "small.img" for i in api.call("GET", "/imports")[1]), "it is downloaded, with its sum", said)
        # Allowed or not, never this computer nor what no server has.
        for bad in ("127.0.0.1:8080", "10.86.0.1:8080", "169.254.169.254:80", "224.0.0.1:80", "240.0.0.1:80"):
            api.call("PUT", "/downloads/inside", {"places": [place, bad]})
            v = look(f"http://{bad}/small.img")[1]
            check(v.get("inside") == bad and v.get("never", False) == (bad[:3] in ("127", "10.")), bad, "is never asked, also when it is in the list", v)
        check(api.call("PUT", "/downloads/inside", {"places": ["http://10.86.0.2/"]})[0] == 400, "what is not a name and a port is refused")
        s, v = api.call("GET", "/audit?limit=50")
        check(s == 200 and "image.inside" in json.dumps(v), "the audit log has it", s)
        check(api.call("PUT", "/downloads/inside", {"places": had})[0] == 204 and look(url)[1] == {"inside": place}, "taken from the list, it is refused again")
    finally:
        server.terminate()
        sh("ip", "netns", "del", "shelf")
        api.call("DELETE", "/downloads/small.img")
        api.call("DELETE", "/imports/small.img")


def folders(api, ready, key, work):
    """A folder of the node inside a machine, with the steps of chapter 17."""
    ssh = Inside(2201, key)
    api.ubuntu(WEB, ready, key)
    seen = api.call("GET", f"/vms/{WEB}/folders")[1]
    print("    before anything:", json.dumps(seen))
    for n in ("photos", "incoming"):
        os.makedirs(f"/srv/{n}", exist_ok=True)
    with open("/srv/photos/one.txt", "w") as f:
        f.write("first\n")
    os.symlink("/etc/shadow", "/srv/photos/link")
    cards.must("chown", "oxhive-folders:oxhive-folders", "/srv/incoming")
    text = open("/usr/share/doc/oxhive/folders.example.toml").read()
    with open("/etc/oxhive/folders.toml", "w") as f:
        f.write(text + '\n[[folders]]\nname = "photos"\npath = "/srv/photos"\n\n[[folders]]\nname = "incoming"\npath = "/srv/incoming"\nwrite = true\n')
    said = cards.must("/usr/lib/oxhive/oxhive-folders", "check")
    print("    check:", said)
    cards.must("systemctl", "enable", "--now", "oxhive-folders")
    api.do("PUT", f"/vms/{WEB}/folders", {"folders": [{"name": "photos", "write": False}, {"name": "incoming", "write": True}]})
    api.turn(WEB, "start")
    ssh.there()
    ssh.finished()
    ssh("sudo mkdir -p /srv/photos /srv/incoming; printf 'photos  /srv/photos  virtiofs  ro,nofail  0  0\\nincoming  /srv/incoming  virtiofs  nofail  0  0\\n' | sudo tee -a /etc/fstab; sudo systemctl daemon-reload; sudo mount -a")
    check(ssh("cat /srv/photos/one.txt")[1] == "first", "the file of the node is read inside")
    with open("/srv/photos/two.txt", "w") as f:
        f.write("second\n")
    check(wait(lambda: ssh("cat /srv/photos/two.txt")[1] == "second", 10), "one that is added is seen")
    check(ssh("sudo mount -o remount,rw /srv/photos; sudo touch /srv/photos/x")[0] != 0 and not os.path.exists("/srv/photos/x"), "the one that is only read is not written, not even by root")
    check("root:" not in ssh("sudo cat /srv/photos/link")[1] or ssh("sudo cat /srv/photos/link")[1] == ssh("sudo cat /etc/shadow")[1], "a link that leads outside gives nothing of the node")
    ssh("echo order | sudo tee /srv/incoming/order.txt")
    owner = sh("stat", "-c", "%U", "/srv/incoming/order.txt")
    check(owner == "oxhive-folders", "what is written inside is in the node, and belongs to the user of the folders", owner)
    print("    another user of the machine writes:", ssh("sudo chmod 777 /srv/incoming; echo a | tee /srv/incoming/mine.txt")[1])
    changes, _, _ = api.ask(WEB, lambda s: s.update(memory_mib=1280))
    check(changes[0]["why"], "more memory waits for the next start", changes)
    api.forget(WEB)
    pid = sh("pgrep", "-f", "virtiofsd.*photos").split() or sh("pgrep", "-x", "virtiofsd").split()
    api.turn(WEB, "reboot")
    ssh.there()
    check(ssh("cat /srv/photos/one.txt")[1] == "first", "after a restart they are there again", pid)
    for p in sh("pgrep", "-x", "virtiofsd").split():
        sh("kill", "-9", p)
    trouble = wait(lambda: api.vm(WEB)["folder_trouble"], 40)
    check(trouble and "has ended" in trouble[0] and api.vm(WEB)["status"] == "running" and ssh("true")[0] == 0, "if what serves them ends, the machine goes on and its page says so", trouble)
    api.turn(WEB, "stop")
    api.turn(WEB, "start")
    ssh.there()
    check(wait(lambda: ssh("cat /srv/photos/one.txt")[1] == "first", 20), "shut down and started, it has them again")
    api.turn(WEB, "shutdown")
    api.do("POST", f"/vms/{WEB}/clone", {"id": BARE, "name": "copy", "linked": False})
    said = api.said("POST", f"/vms/{BARE}/power/start")
    check(said[0] == "error" and "folder" in said[1].lower(), "a copy does not start until somebody says which ones it may see", said)
    api.do("PUT", f"/vms/{BARE}/folders", {"folders": []})
    api.turn(BARE, "start")
    check(True, "and then it does")
    os.rename("/srv/photos", "/srv/gone")
    said = api.said("POST", f"/vms/{WEB}/power/start")
    check(said[0] == "error" and "photos" in said[1], "without its folder it does not start, and says why", said)
    api.remove(WEB, BARE)


PARTS = {"running": running, "iron": iron, "screen": screen, "share": share, "copies": copies, "imports": imports, "folders": folders}


def main(a):
    os.makedirs(a.work, exist_ok=True)
    ready, key = f"{a.work}/ready.qcow2", f"{a.work}/key"
    cards.must("qemu-img", "convert", "-O", "qcow2", a.image, ready)
    cards.must("qemu-img", "resize", "-q", ready, "8G")
    cards.must("ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-f", key)
    api = Node()
    api.login()
    for p in a.parts or PARTS:
        print(f"== {p}", flush=True)
        at = time.monotonic()
        try:
            PARTS[p](api, ready, key, a.work)
        finally:
            print(f"    {p}: {(time.monotonic() - at) / 60:.1f} minutes", flush=True)


def too_long(*_):
    raise SystemExit("the rehearsal has not ended in 25 minutes")


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--throwaway", action="store_true", required=True)
    p.add_argument("--image", required=True)
    p.add_argument("--work", required=True)
    p.add_argument("--rehearse", action="store_true")
    p.add_argument("parts", nargs="*", metavar="PART")
    a = p.parse_args()
    if os.geteuid() != 0:
        sys.exit(__doc__)
    if a.rehearse:
        t.most = 300
        signal.signal(signal.SIGALRM, too_long)
        signal.alarm(25 * 60)
    try:
        main(a)
    except (SystemExit, LookupError, TypeError, ValueError, OSError, subprocess.TimeoutExpired) as e:
        traceback.print_exc()
        check(False, type(e).__name__, e)
    if t.failed:
        print(sh("sh", "-c", "grep -v Password: /var/lib/oxhive/logs/vm.log | tail -60; dmesg | tail -20"))
    print(f"{len(t.failed)} failed", *(" ".join(map(str, f))[:200] for f in t.failed), sep="\n  ")
    sys.exit(bool(t.failed))
