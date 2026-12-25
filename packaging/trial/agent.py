#!/usr/bin/env python3
"""Whether the guest agent arrives although the first start went wrong, with the package installed here and a cloud image of Ubuntu.

    sudo packaging/trial/agent.py --throwaway --image noble-server-cloudimg-amd64.img --work DIR

One machine is reset, without a word to its system, in the middle of installing the agent. Another has its first start
without any network, and in the second it has one and its system is updating itself. In both the agent has to answer
afterwards. If somebody takes it away or turns it off, it stays so. A third one never has a network: its start may not
take longer because of this, and after ten it is not tried again.

Needs KVM, root and a way to the Internet. Only for a computer that is thrown away after."""
import argparse, json, os, subprocess, sys

sys.dont_write_bytecode = True
import cards, installed as t
from installed import check, sh, wait

CUT, ALONE, CLOSED = 9111, 9112, 9113
AGAIN = "/var/lib/cloud/scripts/per-boot/oxhive-guest-agent"
SCRIPT = os.path.join(os.path.dirname(os.path.abspath(__file__)), "../../crates/oxhive-vm/src/guest-agent.sh")

# What each machine does by itself in its starts, before the last part of cloud-init.
STARTS = """#!/bin/sh
at=/var/lib/trial; mkdir -p $at; n=$(($(ls $at | grep -c '^start-') + 1)); touch $at/start-$n; sync
ended() { cloud-init status --wait --format json >$at/ended-$n; cut -d' ' -f1 /proc/uptime >>$at/ended-$n; sleep 5; sync; }
again=AGAIN
case $(hostname)-$n in
agent-CUT-1)
  # Reset by its own kernel as soon as the agent is being unpacked: nothing is written out.
  until [ -e /var/lib/dpkg/info/qemu-guest-agent.list ] || grep -qs '^Package: qemu-guest-agent' /var/lib/dpkg/updates/*; do sleep 0.02; done
  sleep 0.3; echo 1 >/proc/sys/kernel/sysrq; echo b >/proc/sysrq-trigger ;;
agent-ALONE-1) ended; systemctl poweroff ;;
agent-ALONE-2)
  # As if its system were updating itself.
  python3 -c "import fcntl, time; f = open('/var/lib/dpkg/lock-frontend', 'w'); fcntl.lockf(f, fcntl.LOCK_EX); time.sleep(90)" ;;
agent-CLOSED-[123]) ended; [ $n != 3 ] || mv $again $at/kept; sync; systemctl reboot ;;
agent-CLOSED-[45]) ended; [ $n != 5 ] || { mv $at/kept $again; echo 9 >/var/lib/oxhive-guest-agent.tries; }; sync; systemctl reboot ;;
agent-CLOSED-6) ended; systemctl poweroff ;;
esac
"""
# Lists of whoever made the image. The two of the same name as one of Oxhive cannot both count.
OWN = """#cloud-config
runcmd: [touch /var/lib/own-runcmd]
write_files: [{path: /var/lib/own-file, content: own}]
"""
UNIT = """[Unit]
Description=Trial of the guest agent
After=cloud-config.service
Before=cloud-final.service
[Service]
ExecStart=/usr/local/sbin/trial-starts
[Install]
WantedBy=multi-user.target
"""


def prepare(image, work):
    d = cards.Disk(image, work, write=True)
    with d as root:
        for path, text, mode in (("usr/local/sbin/trial-starts", STARTS.replace("AGAIN", AGAIN).replace("CUT", str(CUT)).replace("ALONE", str(ALONE)).replace("CLOSED", str(CLOSED)), 0o755), ("etc/systemd/system/trial-starts.service", UNIT, 0o644), ("etc/cloud/cloud.cfg.d/95-own.cfg", OWN, 0o644)):
            with open(f"{root}/{path}", "w") as f:
                f.write(text)
            os.chmod(f"{root}/{path}", mode)
        wants = f"{root}/etc/systemd/system/multi-user.target.wants"
        os.makedirs(wants, exist_ok=True)
        os.symlink("/etc/systemd/system/trial-starts.service", f"{wants}/trial-starts.service")
    cards.must("qemu-img", "convert", "-O", "qcow2", d.raw, f"{work}/ready.qcow2")
    os.remove(d.raw)
    return f"{work}/ready.qcow2"


def ended(root, id, n):
    """How cloud-init ended in that start, and how many seconds after the kernel began."""
    with open(f"{root}/var/lib/trial/ended-{n}") as f:
        text = f.read()
    s, end = json.JSONDecoder().raw_decode(text[text.find("{"):])
    up = float(text[text.find("{") + end:].split()[0])
    print(f"{id}: start {n} ended after {up} s: {s['status']}", s["errors"], s.get("recoverable_errors"), flush=True)
    return up


class Inside:
    """A person with a key, through the published port."""

    def __init__(self, port, key):
        self.a = ["ssh", "-q", "-i", key, "-p", str(port), "-o", "BatchMode=yes", "-o", "ConnectTimeout=5", "-o", "StrictHostKeyChecking=no", "-o", "UserKnownHostsFile=/dev/null", "trial@127.0.0.1"]

    def __call__(self, command, seconds=60):
        r = subprocess.run([*self.a, command], stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, timeout=seconds)
        return r.returncode, r.stdout.strip()

    def there(self, seconds=420):
        return check(wait(lambda: self("true")[0] == 0, seconds), "somebody can log in")

    def finished(self):
        """How cloud-init ends, and in how many seconds of this start."""
        text = self("cloud-init status --wait --format json; cut -d' ' -f1 /proc/uptime", 900)[1]
        s, end = json.JSONDecoder().raw_decode(text[text.find("{"):])
        return s, float(text[text.find("{") + end:].split()[0])


def answers(api, id, seconds):
    return wait(lambda: (api.call("GET", f"/vms/{id}")[1].get("agent") or {}).get("state") == "up", seconds)


def make(api, id, image, port, key, networks):
    name = f"agent-{id}.qcow2"
    api.upload(name, image)
    with open(key + ".pub") as f:
        guest = {"hostname": f"agent-{id}", "user": "trial", "agent": True, "ssh_keys": [f.read().strip()], "network": {"mode": "dhcp"}}
    api.do("POST", f"/imports/{name}", {"id": id, "name": f"agent-{id}", "cores": 2, "memory_mib": 1536, "bus": "virtio", "guest": guest})
    api.settings(id, lambda s: s.update(networks=networks))
    api.do("POST", f"/vms/{id}/power/start")


def main(a):
    os.makedirs(a.work, exist_ok=True)
    ready, key = prepare(a.image, a.work), f"{a.work}/key"
    cards.must("ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-f", key)
    api = cards.Node()
    api.login()
    nat = lambda port: [{"mode": "user", "slot": 0, "forwards": [{"host": port, "guest": 22}]}]

    ssh = Inside(2201, key)
    make(api, CUT, ready, 2201, key, nat(2201))
    ssh.there()
    check(answers(api, CUT, 900), CUT, "the agent answers although its installation was cut")
    s, _ = ssh.finished()
    starts = ssh("grep -c \"running 'init-local'\" /var/log/cloud-init-output.log")[1]
    check(starts == "2", CUT, "it was cut once", starts)
    check(s["status"] == "done" and not s["errors"], CUT, "cloud-init ends well", s["status"], s["errors"])
    half = ssh("sudo dpkg --audit; dpkg-query -W -f '${Status}' qemu-guest-agent")[1]
    check(half == "install ok installed", CUT, "nothing is left half installed", half)
    check(wait(lambda: ssh(f"test ! -e {AGAIN}")[0] == 0, 30), CUT, "what installs it is gone")
    print(ssh("sudo tail -n 80 /var/log/cloud-init-output.log")[1])

    print(ssh("sudo apt-get purge -yq qemu-guest-agent | tail -3", 300)[1])
    api.do("POST", f"/vms/{CUT}/power/reboot")
    ssh.there()
    ssh.finished()
    check(ssh("command -v qemu-ga")[0] != 0, CUT, "whoever takes it away does not get it back")
    with open(SCRIPT) as f:
        subprocess.run([*ssh.a, f"sudo apt-get install -yq qemu-guest-agent </dev/null >/dev/null 2>&1; sudo systemctl mask --now qemu-guest-agent </dev/null; sudo tee {AGAIN} >/dev/null; sudo chmod 755 {AGAIN}; echo 1 | sudo tee /var/lib/oxhive-guest-agent.tries"], stdin=f, timeout=300)
    api.do("POST", f"/vms/{CUT}/power/reboot")
    ssh.there()
    ssh.finished()
    state = ssh(f"systemctl is-enabled qemu-guest-agent; systemctl is-active qemu-guest-agent; test -e {AGAIN} && echo waits")[1].split()
    check(state == ["masked", "inactive"], CUT, "and whoever turns it off before it went away has it off", state)
    api.do("POST", f"/vms/{CUT}/power/shutdown")

    ssh = Inside(2202, key)
    make(api, ALONE, ready, 2202, key, [])
    # Nobody can come in, so it is read from its disk.
    check(wait(lambda: api.call("GET", f"/vms/{ALONE}")[1].get("status") == "stopped", 1500), ALONE, "its first start ends without a network")
    with cards.Disk(f"{cards.MACHINES}/{ALONE}/disk-0.qcow2", a.work) as root:
        ended(root, ALONE, 1)
        own = [os.path.exists(f"{root}/var/lib/own-{x}") for x in ("runcmd", "file")]
        check(own == [True, False], ALONE, "of what the image had for cloud-init, its commands count and its files give way to those of Oxhive", own)
        check(os.path.exists(root + AGAIN) and not os.path.exists(f"{root}/usr/sbin/qemu-ga"), ALONE, "it has no agent, and what installs it waits")
    api.settings(ALONE, lambda s: s.update(networks=nat(2202)))
    api.do("POST", f"/vms/{ALONE}/power/start")
    ssh.there()
    check(answers(api, ALONE, 900), ALONE, "the agent answers after the second start, with a network")
    s, up = ssh.finished()
    check(s["status"] == "done" and not s["errors"], ALONE, f"cloud-init ends well, {up:.0f} s after it was switched on", s["status"], s["errors"])
    check(wait(lambda: ssh(f"test ! -e {AGAIN}")[0] == 0, 30), ALONE, "what installs it is gone")
    print(ssh("sudo tail -n 80 /var/log/cloud-init-output.log")[1])
    # A closed network is normal. Three starts with what installs it, two without it, and one that is its tenth.
    make(api, CLOSED, ready, 2203, key, [])
    check(wait(lambda: api.call("GET", f"/vms/{CLOSED}")[1].get("status") == "stopped", 2400), CLOSED, "it starts six times without a network")
    with cards.Disk(f"{cards.MACHINES}/{CLOSED}/disk-0.qcow2", a.work) as root:
        took = [ended(root, CLOSED, n) for n in range(1, 7)]
        given_up = not os.path.exists(root + AGAIN)
        said = sh("journalctl", "--no-pager", "-t", "oxhive-guest-agent", "-D", f"{root}/var/log/journal")
    print(said)
    mine, without = sum(took[1:3]) / 2, sum(took[3:5]) / 2
    check(mine - without < 3, CLOSED, f"its start ends after {mine:.1f} s with what installs the agent, and {without:.1f} s without it", took)
    check(given_up and "after 10 starts" in said, CLOSED, "after ten starts it gives up and says so")
    for id in (CUT, ALONE, CLOSED):
        api.call("POST", f"/vms/{id}/power/stop")
        api.do("DELETE", f"/vms/{id}")


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--throwaway", action="store_true", required=True)
    p.add_argument("--image", required=True)
    p.add_argument("--work", required=True)
    a = p.parse_args()
    if os.geteuid() != 0:
        sys.exit(__doc__)
    try:
        main(a)
    except SystemExit as e:
        check(False, e)
    if t.failed:
        print(sh("sh", "-c", "grep -v Password: /var/lib/oxhive/logs/vm.log | tail -60"))
    print(f"{len(t.failed)} failed")
    sys.exit(bool(t.failed))
