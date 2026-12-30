#!/usr/bin/env python3
"""What people come to the page for, done in a real browser and counted: thirty tasks, from the first minute to a bad night (tasks.mjs), and
how long the page takes with three hundred machines and a slow network (tasks-speed.mjs). `parts` turns networks and containers on and off
(tasks-parts.mjs), with a restart and an update of the node in between, and goes by itself.

    sudo packaging/trial/tasks.py --throwaway --image debian-13-generic-amd64.qcow2 --deb oxhive.deb [--part tasks|speed|parts]

Two servers of servers.py, with Debian 13 and the package, and in them a machine with a whole system. It fails when a task does not get to its
end, or needs more presses, fields or pages than tasks.json says. It wants Node 22 and Chrome.
"""
import argparse, base64, json, os, shutil, subprocess, sys
from concurrent.futures import ThreadPoolExecutor
from servers import Servers, host, say, until

HERE = os.path.dirname(os.path.abspath(__file__))
WEB, HTTPS = 100, 8443
SSH = "ssh -i /root/guest -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null -o LogLevel=ERROR -o ConnectTimeout=5 -p 2201 root@127.0.0.1"


def is_off(a, *units):
    for u in units:
        said = a.run(f"systemctl is-enabled {u}; systemctl is-active {u}")[1].split()
        assert said == ["disabled", "inactive"], (u, said)


def services(a):
    """Networks and containers are off, as they come, and the tasks turn them on. The key is of whoever makes the packages."""
    is_off(a, "oxhive-net", "oxhive-box")
    key = base64.b64encode(b"Ed" + os.urandom(40)).decode()
    a.sh(f"install -d /etc/oxhive/update-keys && printf 'untrusted comment: of the trial\\n{key}\\n' >/etc/oxhive/update-keys/trial.pub && systemctl restart 'oxhive-update*' || true")


def open_page(s):
    """Also at its own address, as anybody would reach it, and not only through the way of the trial."""
    s.sh(f"""sed -i '0,/args = \\["serve"\\]/s//args = ["serve", "--https", "0.0.0.0:{HTTPS}"]/' /etc/oxhive/oxhive.toml && systemctl restart oxhive""")
    until(f"the page of {s.name} at its address", lambda: subprocess.run(["curl", "-skf", "-o", "/dev/null", f"https://{s.control}:{HTTPS}/"]).returncode == 0, 90)


def bring(a, id, name, file, **more):
    a.sh(f"install -d -o oxhive -g oxhive -m 700 /var/lib/oxhive/import && install -o oxhive -g oxhive -m 600 /root/{file} /var/lib/oxhive/import/{file}", 300)
    a.must("POST", f"/imports/{file}", {"id": id, "name": name, "bus": "virtio", **more}, 900)


def web(a, image):
    """The machine of somebody who has been here for a time: with its system, its address and its guest agent."""
    a.put(image, "/root/debian-13.qcow2")
    a.sh("ssh-keygen -q -t ed25519 -N '' -f /root/guest")
    key = a.sh("cat /root/guest.pub")
    bring(a, WEB, "web", "debian-13.qcow2", cores=1, memory_mib=768, guest={"hostname": "web", "user": "ana", "ssh_keys": [key], "network": {"mode": "dhcp"}, "agent": True})
    v = a.must("GET", f"/vms/{WEB}")["settings"]
    v["networks"] = [{**v["networks"][0], "forwards": [{"host": 2201, "guest": 22}]}] if v["networks"] else [{"mode": "user", "forwards": [{"host": 2201, "guest": 22}]}]
    a.must("PUT", f"/vms/{WEB}", v)
    a.must("POST", f"/vms/{WEB}/power/start")
    ana = SSH.replace("root@", "ana@")
    until("the system of the machine is there", lambda: a.run(f"{ana} true", 15)[0] == 0, 400, 3)
    # What is done inside is done as root, which its cloud image does not let in.
    a.sh(f"{ana} 'sudo sed -i s/^.*ssh-/ssh-/ /root/.ssh/authorized_keys; sudo install -d -m 700 /root/.ssh; sudo cp ~/.ssh/authorized_keys /root/.ssh/; sudo cloud-init status --wait >/dev/null; true'", 400)
    until("its guest agent answers", lambda: (a.api("GET", f"/vms/{WEB}")[1].get("agent") or {}).get("state") == "up", 300, 3)


def tasks(o, s):
    a, b = s
    services(a)
    web(a, o.image)
    work = f"{s.work}/files"
    os.makedirs(work)
    # Of a disc only its name is looked at here: installing a system is of other trials.
    # And with which processor it starts, that a real one says with this file.
    os.makedirs(f"{s.work}/disc/EFI/BOOT")
    shutil.copy(f"{HERE}/page.mjs", f"{s.work}/disc/EFI/BOOT/BOOTX64.EFI")
    for name in ("debian-13.2.0-amd64-netinst.iso", "Win11_25H2_English_x64.iso"):
        host("genisoimage", "-quiet", "-output", f"{work}/{name}", "-V", "DISC", "-J", "-r", f"{s.work}/disc")
    host("qemu-img", "create", "-q", "-f", "vmdk", "-o", "subformat=streamOptimized", f"{work}/old-server.vmdk", "1G")
    shell = lambda x: ["ssh", "-i", f"{s.work}/key", "-o", "StrictHostKeyChecking=no", "-o", "UserKnownHostsFile=/dev/null", "-o", "LogLevel=ERROR", f"root@{x.control}"]
    how = {"a": f"https://{a.control}:{HTTPS}", "b": f"https://{b.control}:{HTTPS}", "passwords": {"a": a.first_password(), "b": b.first_password()}, "address": f"{b.ip}:8445",
           "files": work, "shell": {"a": shell(a), "b": shell(b)}, "guest": SSH, "limits": f"{HERE}/tasks.json"}
    return subprocess.run(["node", f"{HERE}/tasks.mjs"], input=json.dumps(how), text=True).returncode


def speed(o, s):
    a = s["a"]
    have = {v["id"] for v in a.must("GET", "/vms")}
    names = ["web", "db", "mail", "build", "shop", "files", "test", "proxy"]
    for n in range(300 - len(have)):
        # Without disks and off: what is measured is the page, and not the node.
        a.must("POST", "/vms", {"id": 1000 + n, "settings": {"name": f"{names[n % 8]}-{n:03}", "cores": 1 + n % 4, "memory_mib": 512 << n % 3, "networks": [{"mode": "user"}], "tags": [["shop", "office", "lab"][n % 3]]}, "disks": []})
    say(f"{len(a.must('GET', '/vms'))} machines")
    how = {"url": f"https://{a.control}:{HTTPS}", "password": a.first_password()}
    bad = 0
    for delay in (0, 300):
        host("tc", "qdisc", "del", "dev", a.ctl, "root", ok=False)
        if delay:
            # All of the wait is in what comes back, which is the same for who waits. As a connection by mobile telephone.
            host("tc", "qdisc", "add", "dev", a.ctl, "root", "netem", "delay", f"{delay}ms", "rate", "20mbit", "limit", "10000")
        bad |= subprocess.run(["node", f"{HERE}/tasks-speed.mjs"], input=json.dumps({**how, "delay": delay}), text=True).returncode
    host("tc", "qdisc", "del", "dev", a.ctl, "root", ok=False)
    return bad


# What a node has that somebody could be reached through. The numbers and the ages change by themselves.
WAY = "ip -o address | grep -v 'scope link' | sed 's/valid_lft.*//'; ip route; sysctl -n net.ipv4.ip_forward net.ipv6.conf.all.forwarding net.ipv4.conf.all.rp_filter; ss -Hltn | awk '{ print $4 }' | sort -u"


def parts_of(o):
    """Networks and containers, from the first press to the last one."""
    def run(o, s):
        a = s["a"]
        units = ("oxhive-net", "oxhive-box")
        state = lambda: a.run("for u in oxhive-net oxhive-box; do systemctl is-enabled $u; systemctl is-active $u; done")[1].split()
        def check(good, *what):
            say("ok  " if good else "FAIL", *what)
            assert good, what
        def page(phase):
            how = {"url": f"https://{a.control}:{HTTPS}", "password": a.first_password(), "phase": phase}
            assert subprocess.run(["node", f"{HERE}/tasks-parts.mjs"], input=json.dumps(how), text=True).returncode == 0, phase
        turn = lambda part, to: a.api("POST", "/setup/parts", {"part": part, "to": to}, 120)
        is_off(a, *units)
        for tool in ("nft", "runc", "xz", "dmsetup"):
            check(a.run(f"command -v {tool}")[0] == 0, "the package brought", tool)
        before, rules = a.sh(WAY), a.sh("nft list ruleset")

        # It does not start: the page says why, and it stays as it was.
        a.sh("mkdir -p /run/systemd/system/oxhive-net.service.d && printf '[Service]\\nExecStart=\\nExecStart=/bin/sh -c \"echo Error: the trial broke it >&2; exit 1\"\\n' >/run/systemd/system/oxhive-net.service.d/broken.conf && systemctl daemon-reload")
        page("broken")
        is_off(a, "oxhive-net")
        a.sh("rm -r /run/systemd/system/oxhive-net.service.d && systemctl daemon-reload && systemctl reset-failed oxhive-net || true")

        # By itself it changes nothing of the network, and two people may press at once.
        with ThreadPoolExecutor(4) as x:
            got = [f.result() for f in [x.submit(turn, "networks", "on") for _ in range(2)] + [x.submit(turn, "containers", "on") for _ in range(2)]]
        check([g[0] for g in got] == [200] * 4 and state() == ["enabled", "active"] * 2, "two people turn both on at once", got, state())
        now = a.sh(WAY)
        # The module of the networks has its API at this port of the node, and only there.
        check(set(now.split("\n")) - set(before.split("\n")) <= {"127.0.0.1:8084"} and not set(before.split("\n")) - set(now.split("\n")), "the network of the node is as it was", before, now)
        check(a.sh("nft list ruleset") == rules, "and so are its rules", a.sh("nft list ruleset"))
        for part in ("networks", "containers"):
            check(turn(part, "off")[0] == 200, part, "turned off with nothing in it")
        is_off(a, *units)
        check(a.sh(WAY) == before and a.sh("nft list ruleset") == rules and a.run("systemctl is-active oxhive-front")[1].strip() != "active", "nothing is left behind", a.sh(WAY), a.sh("nft list ruleset"))

        page("on")
        check(state() == ["enabled", "active"] * 2, "both are on", state())
        a.restart()
        until("the page is back", lambda: a.api("GET", "/modules")[0] == 200, 180)
        check(state() == ["enabled", "active"] * 2, "both are on after a restart of the node", state())
        until("the network is back", lambda: "10.10.0.0/24" in json.dumps(a.api("GET", "/networks")[1]) and a.run("ip link show oxb-inside")[0] == 0, 60)
        until("the container is back", lambda: [c["state"] for c in a.api("GET", "/containers")[1].get("data", [])] == ["running"], 120)
        # As the page of updates does it: the package over itself.
        update = "DEBIAN_FRONTEND=noninteractive apt-get install -qy --reinstall --allow-downgrades /root/oxhive.deb"
        a.sh(update, 600)
        until("the page is back", lambda: a.api("GET", "/modules")[0] == 200, 180)
        check(state() == ["enabled", "active"] * 2, "both are on after an update", state())

        page("used")
        check(state() == ["enabled", "active"] * 2, "what is used was not turned off")
        # As somebody who takes the page server could ask, and what it has to be told.
        ask = lambda who, q: a.run(f"runuser -u {who} -- python3 -c \"import socket,sys; s=socket.socket(socket.AF_UNIX); s.connect('/run/oxhive-keeper/vm.sock'); s.sendall(sys.argv[1].encode()+b'\\n'); print(s.makefile().read())\" '{q}'")[1]
        for q in ({"op": "turn", "part": "ssh", "on": False, "by": "x"}, {"op": "turn", "part": "oxhive-net.service", "on": False, "by": "x"}, {"op": "turn", "part": "networks", "unit": "ssh.service", "on": False, "by": "x"}):
            check("not understood" in ask("oxhive", json.dumps(q)), "refused", q)
        check("in use" in ask("oxhive", json.dumps({"op": "turn", "part": "networks", "on": False, "by": "x"})), "the page server cannot turn off what is used either")
        check('"Ok"' in ask("oxhive", json.dumps({"op": "parts"})) and '"Ok"' not in ask("nobody", json.dumps({"op": "parts"})), "another user gets no answer")

        for c in a.must("GET", "/containers")["data"]:
            a.must("POST", f"/containers/{c['id']}/power/stop")
            a.must("DELETE", f"/containers/{c['id']}")
        v = a.must("GET", "/networks")["data"]
        a.must("PUT", "/networks", {"revision": v["revision"], "intent": {**v["intent"], "networks": []}, "accept_risk": True})
        pending = (a.must("GET", "/networks")["data"].get("pending") or {}).get("id")
        if pending:
            a.must("POST", "/networks/confirm", {"id": pending})
        # A machine that is off, with a card on a bridge of the node.
        a.must("POST", "/vms", {"id": 300, "settings": {"name": "bridged", "cores": 1, "memory_mib": 64, "networks": [{"mode": "bridge", "bridge": "br0"}]}, "disks": []})
        got = turn("networks", "off")
        check(got[0] == 409 and "machine bridged" in json.dumps(got[1]), "a machine that is off uses it too", got)
        a.must("DELETE", "/vms/300")
        page("off")
        is_off(a, *units)
        # Before any restart, that would hide it.
        now = a.sh("ip -br link; sysctl net.ipv4.ip_forward; nft list ruleset")
        check("oxb-" not in now and "oxhive_net" not in now, "neither switches nor rules are left behind", now)
        a.sh(update, 600)
        until("the page is back", lambda: a.api("GET", "/modules")[0] == 200, 180)
        is_off(a, *units)
        a.restart()
        until("the page is back", lambda: a.api("GET", "/modules")[0] == 200, 180)
        is_off(a, *units)
        check(a.sh("nft list ruleset") == rules, "no rules are left", a.sh("nft list ruleset"))
        check(a.sh(WAY) == before, "and the network of the node is as on the first day", a.sh(WAY))
        log = [json.loads(l) for l in a.sh("/usr/lib/oxhive/oxhive-keeper log").splitlines()]
        say("; ".join(f"{l['what']} {l.get('part')} by {l['by']}" for l in log))
        check([l["what"] for l in log].count("not turned on") == 1, "the record of the node says it all")
        audit = json.dumps(a.must("GET", "/audit"))
        check("node.part" in audit and "networks" in audit, "and so does the audit log")
        say(a.sh("journalctl -u oxhive-keeper -o cat --no-pager | tail -40"))
        return 0
    return run


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--throwaway", action="store_true", required=True)
    p.add_argument("--image", required=True)
    p.add_argument("--deb", required=True)
    p.add_argument("--work", default="/var/tmp/oxhive-servers")
    p.add_argument("--part", choices=["tasks", "speed", "parts"], action="append")
    o = p.parse_args()
    parts, bad = o.part or ["tasks", "speed"], 0
    with Servers(["a", "b"] if "tasks" in parts else ["a"], image=o.image, work=o.work, root_size="40G", cards={"a": ["oxsrv"]} if "tasks" in parts else {}, memory={"a": 7168, None: 2560}, cpus=3) as s:
        s.install(o.deb)
        for x in s:
            open_page(x)
        for part in parts:
            say(f"== {part}")
            bad |= {"tasks": tasks, "speed": speed, "parts": parts_of(o)}[part](o, s)
    sys.exit(1 if bad else 0)


if __name__ == "__main__":
    main()
