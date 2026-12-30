#!/usr/bin/env python3
"""A drive that fills up while several systems write on it: first one of a storage location, then the one where Oxhive has
everything, and then a pool of LVM and another of ZFS from which a disk is moved with its machine on.

    sudo packaging/trial/full.py --throwaway --image CLOUD.qcow2 --work DIR

Each system writes numbered pieces, waits until each one is confirmed, and reads all of them back at the end. With the
package installed here. It needs KVM, root, lvm2, zfsutils-linux, chromedriver and 35 GiB of disk, and takes about 30
minutes. Only for a computer that is thrown away after: it fills its drives and changes where Oxhive has its data."""
import argparse, http.client, os, re, sys, time, traceback

sys.dont_write_bytecode = True
import installed as t
from browser import Browser
from installed import check, sh, wait
from load import Broke, Machine, Node, must, prepare

GIB, MIB = 1 << 30, 1 << 20
SMALL, DATA = "/srv/small", "/var/lib/oxhive"


def drive(work, name, gib, at):
    """A drive of its own, in a file."""
    must("truncate", "-s", f"{gib}G", f"{work}/{name}.img")
    # Nothing is kept aside for root, so that full is full.
    must("mkfs.ext4", "-q", "-m", "0", f"{work}/{name}.img")
    os.makedirs(at, exist_ok=True)
    must("mount", "-o", "loop", f"{work}/{name}.img", at)


def free(at):
    s = os.statvfs(at)
    return s.f_bavail * s.f_frsize


def paused(m):
    v = m.view()
    return v["status"] != "running" and v.get("problem")


def writing(m, seconds=4):
    a = m.now()["jobs"]["w"]
    time.sleep(seconds)
    b = m.now()["jobs"]["w"]
    return b["pieces"] > a["pieces"]


def held(m):
    """What its disk takes of the small drive. The name of the machine is in the one of the file."""
    return sum(os.stat(os.path.join(d, f)).st_blocks * 512 for d, _, fs in os.walk(SMALL) for f in fs if re.search(rf"(?<!\d){m.id}(?!\d)", f))


def goes_on(m, small=False, press=None, gone=lambda: False):
    """Resumed as a person does, until it answers. On the `small` drive it may fill it again before anybody looks: then
    it is paused again for that, and its disk has grown since it was resumed. `gone` tells whether another one wrote all
    the room that there was: only then is it right that it gets nothing."""
    was, why = held(m), press() if press else m.node.tried("POST", f"/vms/{m.id}/power/resume")
    if why:
        return check(False, m.id, "it goes on after resuming", why)
    again = lambda: small and "no space left" in (paused(m) or "") and ("paused again" if held(m) > was else gone() and "the other one wrote all the room")
    how = wait(lambda: (m.view()["status"] == "running" and m.answers() and "it answers") or again(), 60)
    grown = held(m) - was
    return check(how, m.id, "it goes on after resuming", how or "neither", m.view()["status"], m.view().get("problem"), f"{grown >> 20} MiB more, {free(SMALL) >> 20} MiB free")


def whole(m, least=1):
    """Every piece that was confirmed is there, and its system never knew of anything."""
    j = m.now()["jobs"]["w"]
    m.stop()
    bad = m.ask("POST", "/verify", {"dev": work(m), "seed": m.id, "pieces": j["pieces"]})
    check(j["error"] == 0 and j["pieces"] >= least and not bad, m.id, f"{j['pieces']} pieces were confirmed and all are there", j["error"], bad[:5])
    said = m.sh("dmesg | grep -iE 'i/o error|remount|critical' || true")
    check(said == "", m.id, "its system saw no error", said)


def work(m):
    return m.work(3 if m.id // 10 == 922 else 2)


def fill(m):
    m.run(w={"of": "disk", "dev": work(m), "seed": m.id})


def location(node, image, web, work):
    """Three machines on a small drive, and one that has nothing there."""
    three = [Machine(node, image, 9200 + i, 1, 1024, disks=[{"size_gib": 2, "location": "small"}]) for i in range(3)]
    apart = Machine(node, image, 9210, 1, 1024, disks=[{"size_gib": 2}])
    for m in (*three, apart):
        m.start()
    for m in (*three, apart):
        m.ready()
    # What is freed later, a part for each one.
    parts = [f"{SMALL}/something-{i}" for i in range(3)]
    for p in parts:
        must("fallocate", "-l", str(GIB // 3), p)
    for m in (*three, apart):
        fill(m)
    if not check(wait(lambda: all(paused(m) for m in three), 600), "all that write on the full drive are paused", [m.view()["status"] for m in three]):
        raise SystemExit("it cannot go on")
    for m in three:
        check("no space left in location small for disk 1" in m.view()["problem"], m.id, "and it is said why", m.view()["problem"])
    j = apart.now()["jobs"]["w"]
    check(apart.view()["status"] == "running" and (j["pieces"] == 2048 or writing(apart)), "the one on another drive goes on", j)
    web.go(f"http://127.0.0.1:8080/#/vm/{three[0].id}")
    web.reads("there is no space left in location small")
    web.shot(f"{work}/full.png")

    # Resumed with nothing free it stops again, with nothing lost.
    three[0].node.tried("POST", f"/vms/{three[0].id}/power/resume")
    check(wait(lambda: paused(three[0]), 60), "resumed with the drive still full, it is paused again", three[0].view().get("problem"))
    # One after the other: whoever is resumed first writes all the room there is.
    for m, p in zip(three, parts):
        os.remove(p)
        goes_on(m, small=True, press=(lambda: web.press("Resume")) if m is three[0] else None)
        wait(lambda: paused(m), 600)
    check(all(paused(m) for m in three), "it fills up a second time, and they are paused again")

    # One leaves while it is paused, and what it took is free at once for the other two.
    was, had = free(SMALL), held(three[1])
    node.do("POST", f"/vms/{three[0].id}/disks/1/move", {"location": None})
    got = wait(lambda: free(SMALL) - was > GIB / 4 and free(SMALL) - was, 20) or 0
    check(got, "its disk is moved with the machine paused, and its room is free at once", f"{got / GIB:.1f} GiB")
    check("already in its new place" in (three[0].view().get("problem") or ""), "its page says that only resuming is missing", three[0].view().get("problem"))
    goes_on(three[0])
    goes_on(three[1], small=True)
    goes_on(three[2], small=True, gone=lambda: free(SMALL) < 8 * MIB and held(three[1]) - had > got * 0.9)
    ended = lambda m: (v := m.answers()) and v["jobs"]["w"]["pieces"] == 2048
    wait(lambda: ended(three[0]) and all(paused(m) or ended(m) for m in three[1:]), 900)
    # Two of 2 GiB do not fit in one of 3 either: they leave too.
    for m in three[1:]:
        if paused(m):
            node.do("POST", f"/vms/{m.id}/disks/1/move", {"location": None})
            goes_on(m)
    check(wait(lambda: all(ended(m) for m in three), 900), "all of them end")
    for m in (*three, apart):
        whole(m, 2048)
        node.do("POST", f"/vms/{m.id}/power/stop")
        node.do("DELETE", f"/vms/{m.id}")


def data(node, image, web, work):
    """The drive of Oxhive itself: what it knows is there too."""
    two = [Machine(node, image, 9220 + i, 1, 1024, disks=[{"size_gib": 3}]) for i in range(2)]
    for m in two:
        m.start()
    for m in two:
        m.ready()
    room = free(DATA)
    must("fallocate", "-l", str(max(room - 5 * GIB // 2, 0)), f"{DATA}/something-else")
    for m in two:
        fill(m)
    if not check(wait(lambda: all(paused(m) for m in two), 600), "with its own drive full, the machines are paused", [m.view()["status"] for m in two]):
        raise SystemExit("it cannot go on")
    # To the last byte: what QEMU did not get may still fit a small file.
    sh("sh", "-c", f"dd if=/dev/zero of={DATA}/last bs=4k; sync")
    kept = {m.id: m.view()["settings"] for m in two}
    why = node.tried("PUT", f"/vms/{two[0].id}", {**kept[two[0].id], "name": "another"})
    now = two[0].view()["settings"]["name"]
    check((why is None) == (now == "another"), "what cannot be written is refused, and what was there stays", why, now)
    why = node.tried("POST", "/vms", {"id": 9230, "settings": {"name": "one-more", "cores": 1, "memory_mib": 64, "networks": []}, "disks": [{"size_gib": 1}]})
    print("   a new machine:", why)
    # The service starts again with nothing free, as after an update or a power cut.
    must("systemctl", "restart", "oxhive.service")
    node.cookie = None
    check(wait(lambda: node.call("POST", "/login", {"user": "admin", "password": FIRST})[0] == 200, 60), "it starts with its drive full, and lets people in")
    for m in two:
        s, v = node.call("GET", f"/vms/{m.id}")
        check(s == 200 and v["settings"]["cores"] == 1 and v["status"] != "stopped", m.id, "it is still there, paused and not off", s, v if s != 200 else v["status"])
    # The page says it to whoever comes to see what happens, and every module is there.
    web.enter("http://127.0.0.1:8080", FIRST)
    web.go("http://127.0.0.1:8080/#/storage")
    web.reads("Nothing can be saved in the data folder")
    web.shot(f"{work}/data-full.png")
    said = sh("systemctl", "show", "-p", "ActiveState", "--value", "oxhive.service").strip()
    log = sh("journalctl", "--no-pager", "-u", "oxhive.service", "--since", "-3min")
    check(said == "active" and "exited by itself" not in log, "none of its modules ends for it", [l for l in log.splitlines() if "exited" in l][:5])
    os.remove(f"{DATA}/last")
    os.remove(f"{DATA}/something-else")
    for m in two:
        goes_on(m)
    wait(lambda: all(m.now()["jobs"]["w"]["pieces"] >= 3000 for m in two), 600)
    why = node.tried("PUT", f"/vms/{two[0].id}", {**kept[two[0].id], "name": "another"})
    check(why is None and two[0].view()["settings"]["name"] == "another", "and settings are saved again", why)
    for m in two:
        whole(m, 3000)
        node.do("POST", f"/vms/{m.id}/power/stop")
        node.do("DELETE", f"/vms/{m.id}")
    if why := node.tried("DELETE", "/vms/9230"):
        print("   the one that was not made:", why)


def pools(node, image):
    """The room of a volume that was left by a machine that goes on, which is confined to the names of its devices."""
    for name, used in (("lvm", lambda: float(sh("lvs", "--noheadings", "-o", "data_percent", "trialvg/thin")) / 100 * 4 * GIB), ("zfs", lambda: int(sh("zfs", "get", "-Hpo", "value", "used", "trialpool/oxhive")))):
        m = Machine(node, image, 9240, 1, 1024, disks=[{"size_gib": 2, "location": name}])
        m.start()
        m.ready()
        fill(m)
        wait(lambda: m.now()["jobs"]["w"]["pieces"] >= 1500, 300)
        sh("sync")
        before = used()
        node.do("POST", f"/vms/{m.id}/disks/1/move", {"location": None})
        check(m.view()["status"] == "running", name, "the disk leaves with the machine on")
        after = wait(lambda: used() < before / 4 and used() + 1, 60) or used()
        check(before > GIB and after < before / 4, name, "and its room in the pool is free", f"{before / GIB:.2f} to {after / GIB:.2f} GiB")
        wait(lambda: m.now()["jobs"]["w"]["pieces"] >= 2048, 300)
        whole(m, 2048)
        node.do("POST", f"/vms/{m.id}/power/stop")
        node.do("DELETE", f"/vms/{m.id}")


def main(a):
    global FIRST
    os.makedirs(a.work, exist_ok=True)
    image = prepare(a.image, a.work)
    drive(a.work, "small", 3, SMALL)
    must("chown", "oxhive:oxhive", SMALL)
    must("truncate", "-s", "5G", f"{a.work}/lvm.img", f"{a.work}/zfs.img")
    loop = must("losetup", "-f", "--show", f"{a.work}/lvm.img")
    must("vgcreate", "-q", "trialvg", loop)
    must("lvcreate", "-q", "--type", "thin-pool", "-L", "4G", "-n", "thin", "trialvg")
    must("lvchange", "--errorwhenfull", "y", "trialvg/thin")
    must("modprobe", "zfs")
    # What the machines write repeats itself: compressed it takes nothing.
    must("zpool", "create", "-O", "compression=off", "trialpool", f"{a.work}/zfs.img")
    must("zfs", "create", "trialpool/oxhive")
    with open("/etc/oxhive/volumes.toml", "w") as f:
        f.write('user = "oxhive"\n[[pools]]\nname = "lvm"\nlvm = "trialvg/thin"\n[[pools]]\nname = "zfs"\nzfs = "trialpool/oxhive"\n')
    # Everything of Oxhive goes to a drive of its own, before it has any machine.
    must("systemctl", "stop", "oxhive.service")
    drive(a.work, "data", 14, "/mnt/data")
    must("cp", "-a", f"{DATA}/.", "/mnt/data/")
    must("umount", "/mnt/data")
    must("mount", "-o", "loop", f"{a.work}/data.img", DATA)
    must("chown", "oxhive:oxhive", DATA)
    must("chmod", "0700", DATA)
    os.makedirs("/etc/systemd/system/oxhive.service.d", exist_ok=True)
    with open("/etc/systemd/system/oxhive.service.d/trial.conf", "w") as f:
        f.write(f"[Service]\nReadWritePaths={SMALL}\n")
    must("systemctl", "daemon-reload")
    must("systemctl", "enable", "--now", "oxhive-volumes.service")
    must("systemctl", "start", "oxhive.service")
    node, FIRST = Node(), wait(t.password)
    node.login()
    node.do("POST", "/storage", {"name": "small", "path": SMALL})
    for name in ("lvm", "zfs"):
        node.do("POST", "/storage", {"name": name, "pool": name})
    with Browser(f"{a.work}/browser.log") as web:
        web.enter("http://127.0.0.1:8080", FIRST)
        location(node, image, web, a.work)
        data(node, image, web, a.work)
    pools(node, image)


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--throwaway", action="store_true", required=True)
    p.add_argument("--image", required=True)
    p.add_argument("--work", required=True)
    a = p.parse_args()
    if os.geteuid() != 0:
        sys.exit(__doc__)
    broke = None
    try:
        main(a)
    except (Broke, SystemExit, OSError, http.client.HTTPException, StopIteration, KeyError, ValueError, TypeError) as e:
        broke = f"{type(e).__name__}: {e}"
        traceback.print_exc()
    if t.failed or broke:
        print(sh("journalctl", "--no-pager", "-n", "150", "-u", "oxhive.service", "-u", "oxhive-volumes.service").replace(t.password() or "\0", "(hidden)"))
        print(sh("sh", "-c", "grep -v Password: /var/lib/oxhive/logs/vm.log | tail -60; df -h; lvs; zfs list"))
    for f in t.failed:
        print("FAIL", *f)
    if broke:
        print("BROKE", broke)
    print(f"{len(t.failed)} failed, {int(broke is not None)} broke")
    sys.exit(1 if t.failed else 2 if broke else 0)
