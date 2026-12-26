#!/usr/bin/env python3
"""What each machine gets when several want everything at the same time, measured inside of them: importance, guarantees and
limits of processor, disk and network, and the memory that is asked for when the node runs short.

    sudo packaging/trial/busy.py --throwaway --image CLOUD.qcow2 --work DIR

With the package installed here and its networks on. It needs KVM, 4 processors, 14 GiB of memory and root, and takes about
40 minutes. Only for a computer that is thrown away after: it makes networks and machines, and takes nearly all its memory."""
import argparse, http.client, os, subprocess, sys, time, traceback

sys.dont_write_bytecode = True
import installed as t
from installed import check, sh, wait
from load import Broke, Machine, Node, measure, prepare, processor

MIB = 1 << 20
LONG = 60


def table(title, rows):
    print(f"\n== {title}", flush=True)
    for name, *values in rows:
        print(f"   {name:<44}", *(f"{v:>9.2f}" if isinstance(v, float) else f"{v:>9}" for v in values), flush=True)


def cores(machines, unit, seconds=LONG):
    return [processor(r) / unit for r in measure(machines, seconds)]


def main(a):
    os.makedirs(a.work, exist_ok=True)
    image, node = prepare(a.image, a.work), Node()
    node.login()
    node.network("lan", "10.60.0.0/24", "10.60.0.1")
    n = os.cpu_count()
    card = lambda i: [{"mode": "named", "network": "lan", "addresses": [f"10.60.0.{i}"]}]
    make = lambda i, c: Machine(node, image, 9100 + i, c, disks=[{"size_gib": 2}], cards=card(10 + i))
    small, two, big, other = make(1, 1), make(2, 2), make(3, n), make(4, n)
    every = [small, two, big, other]
    for m in every:
        m.start()
    for i, m in enumerate(every):
        m.ready()
        m.join(f"10.60.0.{11 + i}/24")
    sending = [small, big, other]
    if not wait(lambda: not two.connects("127.0.0.1"), 60):
        raise Broke(f"nothing receives in machine {two.id}: {two.connects('127.0.0.1')}\n{two.sh('ss -ltn; systemctl status trial-load --no-pager')}")
    for m in sending:
        why = m.connects("10.60.0.12")
        check(why, "nothing gets in before a rule allows it", m.id, why)
    node.allow("work", sending, [two], "tcp/9000")
    for m in sending:
        if not wait(lambda: not m.connects("10.60.0.12"), 60):
            asked = node.call("POST", "/networks/explain", {"from": f"vm-{m.id}", "to": f"vm-{two.id}", "service": "tcp/9000"})
            raise Broke(f"machine {m.id} does not reach the one that receives, which does answer to itself: {m.connects('10.60.0.12')}\n"
                        f"Oxhive says: {asked}\nwho sends:\n{m.sh('ip -br addr; ip route; ip neigh')}\nwho receives:\n{two.sh('ip -br addr; ss -ltn')}")
    dev = {m.id: m.work(2) for m in every}

    # One core of this node when all of them work, which is less than one that works alone.
    big.busy()
    time.sleep(10)
    [r] = measure([big], 30)
    unit = processor(r) / n
    table("one core when all work, in blocks for each second", [("alone in the node", unit)])

    # Importance.
    other.busy()
    for name, one, three, least in (("critical to normal", "critical", "normal", 2.5), ("normal to background", "normal", "background", 2.5), ("critical to background", "critical", "background", 4.0)):
        big.gets(importance=one), other.gets(importance=three)
        time.sleep(15)
        x, y = cores([big, other], unit)
        table(name, [("cores of each", x, y), ("times", x / max(y, 1e-9))])
        check(x / max(y, 1e-9) >= least, name, f"{x:.2f} and {y:.2f} cores: {x / max(y, 1e-9):.1f} times")
        check(y > 0.02, "and nobody is left with nothing", f"{y:.3f}")

    # Guarantees, against two that want the whole node.
    big.gets(), other.gets()
    small.busy(), two.busy()
    time.sleep(15)
    before = cores(every, unit)
    small.gets(cpu_guaranteed=100), two.gets(cpu_guaranteed=150)
    begun, rows = time.time(), []
    for _ in range(6):
        rows.append((f"after {time.time() - begun:.0f} s", *cores(every, unit, 30)))
    table("cores of 1 (100 % guaranteed), 2 (150 %), and two of all", [("before", *before), *rows])
    late = rows[2:]
    a1, a2 = (sum(r[i] for r in late) / len(late) for i in (1, 2))
    check(a1 >= 0.9 and a2 >= 1.35, "what is guaranteed is had after a minute", f"{a1:.2f} of 1 and {a2:.2f} of 1.5")
    check(all(r[3] > 0.02 and r[4] > 0.02 for r in late), "and the others go on", late[-1][3:])
    why = small.node.tried("PUT", f"/vms/{big.id}", {**big.view()["settings"], "resources": {"importance": "normal", "cpu_guaranteed": n * 100}})
    check(why, "what does not fit any more is refused", why)

    # What nobody may go over, with the node empty and with it full.
    small.gets(), two.gets(cpu_limit=50), big.gets(cpu_limit=100)
    small.stop(), other.stop()
    time.sleep(10)
    x, y = cores([two, big], unit, 30)
    other.busy()
    time.sleep(10)
    x2, y2, z2 = cores([two, big, other], unit, 30)
    table("limits of 0.5 and 1 core", [("with room for more", x, y), ("with another that wants all", x2, y2, z2)])
    # An empty node gives more work for each core, because each real one has two of these: twice is the most.
    check(x <= 1.1 and y <= 2.2 and x2 <= 0.6 and y2 <= 1.15, "nobody goes over its limit of processor", f"{x:.2f} {y:.2f} {x2:.2f} {y2:.2f}")

    # The disk: one that reads here and there, as a database, beside two that write all they can.
    for m in every:
        m.stop()
        m.gets()
        m.run(fill={"of": "disk", "dev": dev[m.id], "seed": 1})
    # As many as fit: only then the disk has something of its own to read.
    if not wait(lambda: all(m.now()["jobs"]["fill"]["pieces"] >= 2047 for m in every), 900):
        raise Broke(f"the disks were not filled: {[m.now()['jobs']['fill'] for m in every]}")
    for m in every:
        m.stop()
    reads = {"db": {"of": "disk", "dev": dev[small.id], "block": 4096, "read": True, "spread": True, "span": 1024}}
    writes = lambda m: {"w": {"of": "disk", "dev": dev[m.id], "span": 1024}}
    small.run(**reads)
    small.works("db")
    row = lambda rs: [rs[0]["db"]["ops"], rs[0]["db"]["ms"], rs[0]["db"]["worst_ms"], *(r["w"]["bytes"] / MIB for r in rs[1:])]
    alone = row(measure([small], LONG))
    big.run(**writes(big)), other.run(**writes(other))
    big.works("w"), other.works("w")
    free = row(measure([small, big, other], LONG))
    big.gets(disk_limit=20), other.gets(disk_limit=20)
    time.sleep(5)
    held = row(measure([small, big, other], LONG))
    big.gets(disk_operations=50), other.gets(disk_limit=20)
    time.sleep(5)
    few = measure([big, other], 30)
    table("a machine that reads 4 KiB here and there, and two that write (reads/s, ms, worst ms, MiB/s of each)",
          [("alone", *alone), ("the others without limit", *free), ("the others at 20 MiB/s each", *held)])
    check(max(held[3:]) <= 21.5 and min(held[3:]) >= 15, "the limit of the disk is kept by both at once", held[3:])
    check(few[0]["w"]["ops"] <= 52, "and that of operations", f"{few[0]['w']['ops']:.1f} of 50 for each second")
    check(held[0] >= free[0] * 0.95, "the one that reads does not lose with the limits of the others", f"{free[0]:.0f} to {held[0]:.0f} reads/s")
    for m in every:
        m.stop()
        m.gets()

    # The network: two send to a third one, all with a limit, and then one receives with a limit from two without.
    mbit = lambda v: v * 8 / 1e6
    small.run(s={"of": "send", "to": "10.60.0.12"}), big.run(s={"of": "send", "to": "10.60.0.12"})
    small.works("s"), big.works("s")
    free = measure([small, big, two], 30)
    small.gets(network_limit=100), big.gets(network_limit=200)
    time.sleep(10)
    held = measure([small, big, two], 30)
    small.gets(), big.gets(), two.gets(network_limit=150)
    time.sleep(10)
    taken = measure([small, big, two], 30)
    line = lambda rs: [mbit(rs[0]["s"]["bytes"]), mbit(rs[1]["s"]["bytes"]), mbit(rs[2]["received"])]
    table("Mbit/s that two send, and what the third one receives", [("without limits", *line(free)), ("sending at most 100 and 200", *line(held)), ("receiving at most 150", *line(taken))])
    x, y, _ = line(held)
    check(70 <= x <= 105 and 140 <= y <= 210, "each sends up to its limit", f"{x:.0f} and {y:.0f}")
    check(100 <= line(taken)[2] <= 158, "and receives up to it, whoever sends", f"{line(taken)[2]:.0f}")
    for m in every:
        m.stop()
        m.gets()

    # Everything at once: what each has is kept while the others want all of all.
    small.gets(cpu_guaranteed=100), big.gets(disk_limit=20, network_limit=100), other.gets(importance="background", disk_limit=20)
    small.busy()
    for m in (big, other):
        m.busy()
        m.run(**writes(m), s={"of": "send", "to": "10.60.0.12"})
    small.run(**reads)
    small.works("db"), big.works("w", "s"), other.works("w", "s")
    time.sleep(75)
    rs = measure([small, big, other], 90)
    table("everything at once", [("cores", *(processor(r) / unit for r in rs)), ("reads/s of the first, ms, worst ms", rs[0]["db"]["ops"], rs[0]["db"]["ms"], rs[0]["db"]["worst_ms"]),
          ("MiB/s that the others write", *(r["w"]["bytes"] / MIB for r in rs[1:])), ("Mbit/s that they send", *(mbit(r["s"]["bytes"]) for r in rs[1:]))])
    # Its one core is shared by what it reads and what it works out.
    check(processor(rs[0]) / unit >= 0.8, "the guaranteed core is had with disk and network busy too", f"{processor(rs[0]) / unit:.2f}")
    check(max(r["w"]["bytes"] / MIB for r in rs[1:]) <= 21.5 and mbit(rs[1]["s"]["bytes"]) <= 105, "and no limit gives way")
    began = time.time()
    node.get("/vms")
    check(time.time() - began < 2, "the page of the node still answers", f"in {time.time() - began:.2f} s")
    for m in every:
        m.stop()
        m.gets()

    # Memory: all of them have filled theirs with files, and something else takes the one of the node.
    small.gets(memory_guaranteed=1536), other.gets(importance="background")
    for m in every:
        m.sh(f"cat {dev[m.id]} > /dev/null; true")
    two.run(m={"of": "memory", "mib": 700})
    for m in every:
        m.gives()
    total = lambda: [m.now()["mem"]["Has"] / 1024 for m in every]
    free_kib = lambda: int(next(l for l in open("/proc/meminfo") if l.startswith("MemAvailable")).split()[1])
    all_kib = int(open("/proc/meminfo").readline().split()[1])
    had, holder = total(), subprocess.Popen([sys.executable, "-c", f"""
import mmap, time
held = []
def available(): return int(next(l for l in open('/proc/meminfo') if l.startswith('MemAvailable')).split()[1])
while available() > {all_kib} * 0.075:
    m = mmap.mmap(-1, 64 << 20)
    for at in range(0, len(m), 4096): m[at] = 1
    held.append(m)
print('held', flush=True)
time.sleep(3600)"""], stdout=subprocess.PIPE, text=True)
    try:
        holder.stdout.readline()
        short, least = free_kib(), had
        for _ in range(24):
            time.sleep(5)
            least = [min(x, y) for x, y in zip(least, total())]
        worked = measure([two], 20)[0]["m"]["work"]
        now = free_kib()
        # Below a tenth it is asked back.
        if short > all_kib * 0.09:
            raise Broke(f"the node was not short: {short >> 10} of {all_kib >> 10} MiB were left")
        views = [{k: v for k, v in (m.view()["share"] or {}).items() if "memory" in k} for m in every]
    finally:
        holder.kill()
        holder.wait()
    table("MiB of memory that each system sees", [("before", *had), ("the least while the node was short", *least)])
    table("MiB free in the node", [("when it was taken", short / 1024), ("two minutes later", now / 1024)])
    check(least[0] >= had[0] - 1, "nothing is asked of the one that has it guaranteed", f"{had[0]:.0f} to {least[0]:.0f}")
    check(min(had[i] - least[i] for i in (2, 3)) >= 100, "the others give what they do not use", [f"{x - y:.0f}" for x, y in zip(had, least)], views)
    check(worked > 0 and all(m.view()["status"] == "running" for m in every), "all go on, and the one that uses its memory works", f"{worked:.0f}")
    killed = [m.sh("dmesg | grep -ci 'out of memory' || true") for m in every]
    check(all(k == "0" for k in killed), "no system ended a program of its own", killed)
    back = wait(lambda: all(x >= y - 1 for x, y in zip(total(), had)), 240)
    check(back, "and all have it back when the node has enough", [f"{x:.0f}" for x in total()])
    for m in every:
        node.do("POST", f"/vms/{m.id}/power/stop")
        node.do("DELETE", f"/vms/{m.id}")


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
        print(sh("journalctl", "--no-pager", "-n", "150", "-u", "oxhive.service", "-u", "oxhive-net.service").replace(t.password() or "\0", "(hidden)"))
        print(sh("sh", "-c", "grep -v Password: /var/lib/oxhive/logs/vm.log | tail -60"))
    for f in t.failed:
        print("FAIL", *f)
    if broke:
        print("BROKE", broke)
    print(f"{len(t.failed)} failed, {int(broke is not None)} broke")
    sys.exit(1 if t.failed else 2 if broke else 0)
