#!/usr/bin/env python3
"""What each machine gets when several want everything at the same time, measured inside of them: importance, guarantees and
limits of processor, disk and network, and the memory that is asked for when the node runs short.

    sudo packaging/trial/busy.py --throwaway --image CLOUD.qcow2 --work DIR

With the package installed here and its networks on. It needs KVM, 4 processors, 14 GiB of memory and root, and takes about
50 minutes, or 25 with --rehearse. Only for a computer that is thrown away after: it makes networks and machines, and takes nearly all its memory."""
import argparse, http.client, json, os, subprocess, sys, time, traceback

sys.dont_write_bytecode = True
import installed as t
from installed import check, sh, wait
from load import Broke, Machine, Node, Taker, account, measure, meminfo, prepare, press, processor

MIB = 1 << 20
LONG = 60
short = False


def pace(whole, rehearsal):
    return rehearsal if short else whole


def table(title, rows):
    print(f"\n== {title}", flush=True)
    for name, *values in rows:
        print(f"   {name:<44}", *(f"{v:>9.2f}" if isinstance(v, float) else f"{v:>9}" for v in values), flush=True)


# The same reads, by the node itself in its own drive: what is late there too is not of the machines. It goes before everybody.
OWN = """import json, mmap, os, random, sys, time
f, end, took = os.open(sys.argv[1], os.O_RDONLY | os.O_DIRECT), time.monotonic() + float(sys.argv[2]), []
room, buf = os.lseek(f, 0, os.SEEK_END) // 4096, mmap.mmap(-1, 4096)
while time.monotonic() < end:
    began = time.monotonic()
    if os.preadv(f, [buf], random.randrange(room) * 4096) != 4096: sys.exit('it did not read')
    took.append(time.monotonic() - began)
    time.sleep(0.002)
print(json.dumps([len(took), sum(took) / len(took) * 1000, max(took) * 1000]))"""


def cores(machines, unit, seconds=None):
    return [processor(r) / unit for r in measure(machines, seconds or pace(LONG, 20))]


def main(a):
    global short
    short = a.rehearse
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

    if a.only in (None, "processor"):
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
        for _ in range(pace(6, 4)):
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

    # The disks for the work, with as many pieces as fit: only then they have something of their own to read.
    for m in every:
        m.stop()
        m.gets()
        m.run(fill={"of": "disk", "dev": dev[m.id], "seed": 1})
    if not wait(lambda: all(m.now()["jobs"]["fill"]["pieces"] >= 2047 for m in every), 900):
        raise Broke(f"the disks were not filled: {[m.now()['jobs']['fill'] for m in every]}")
    for m in every:
        m.stop()
    reads = {"db": {"of": "disk", "dev": dev[small.id], "block": 4096, "read": True, "spread": True, "span": 1024}}
    writes = lambda m: {"w": {"of": "disk", "dev": dev[m.id], "span": 1024}}
    mbit = lambda v: v * 8 / 1e6

    if a.only in (None, "disk"):
        # The disk: one that reads here and there, as a database, beside two that write all they can.
        small.run(**reads)
        small.works("db")
        row = lambda rs: [rs[0]["db"]["ops"], rs[0]["db"]["ms"], rs[0]["db"]["worst_ms"], *(r["w"]["bytes"] / MIB for r in rs[1:])]
        alone = row(measure([small], pace(LONG, 20)))
        big.run(**writes(big)), other.run(**writes(other))
        big.works("w"), other.works("w")
        free = row(measure([small, big, other], pace(LONG, 20)))
        big.gets(disk_limit=20), other.gets(disk_limit=20)
        time.sleep(5)
        held = row(measure([small, big, other], pace(LONG, 20)))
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

    if a.only in (None, "all"):
        # Everything at once: what each has is kept while the others want all of all.
        small.gets(cpu_guaranteed=100), big.gets(disk_limit=20, network_limit=100), other.gets(importance="background", disk_limit=20)
        seen = []

        def share(name, own, theirs):
            """What the first one has of its core, with its own disk at work or not, while the others work with everything or only with the processor."""
            small.busy()
            for m in (big, other):
                m.busy()
                if theirs:
                    m.run(**writes(m), s={"of": "send", "to": "10.60.0.12"})
                    m.works("w", "s")
            if own:
                small.run(**reads)
                small.works("db")
            time.sleep(75)
            print(f"\n== where the processor goes: {name}", flush=True)
            rs, where = account([small, big, other], pace(90, 30))
            w = where[small.id]
            seen.append((name, processor(rs[0]) / unit, w["used"], w["cpu"], w["waited"], w["rest"], where["node"].get("steal", 0.0)))
            return rs

        def rest():
            for m in (small, big, other):
                m.stop()

        rs = share("it reads, others with all", True, True)
        table("everything at once", [("cores", *(processor(r) / unit for r in rs)), ("reads/s of the first, ms, worst ms", rs[0]["db"]["ops"], rs[0]["db"]["ms"], rs[0]["db"]["worst_ms"]),
              ("MiB/s that the others write", *(r["w"]["bytes"] / MIB for r in rs[1:])), ("Mbit/s that they send", *(mbit(r["s"]["bytes"]) for r in rs[1:]))])
        # Its one core also pays for what QEMU does for its disk, so its programs have less: `seen` says how much.
        check(seen[0][2] >= 0.95, "the guaranteed core is had with disk and network busy too", f"{seen[0][2]:.2f} for the machine, and {seen[0][1]:.2f} of it for what its programs work out")
        check(max(r["w"]["bytes"] / MIB for r in rs[1:]) <= 21.5 and mbit(rs[1]["s"]["bytes"]) <= 105, "and no limit gives way")
        began = time.time()
        node.get("/vms")
        check(time.time() - began < 2, "the page of the node still answers", f"in {time.time() - began:.2f} s")
        rest()
        # The same without its own reads: then all that it lacks was taken by somebody else.
        alone = share("no reads, others with all", False, True)
        rest()
        if not a.rehearse:
            share("it reads, others only work out", True, False)
            rest()
            share("no reads, others only work out", False, False)
        table("its core: work of its programs, time of its group, of its processors, that they waited, of the rest of QEMU; steal of the node", seen)
        check(processor(alone[0]) / unit >= 0.9, "and all of it is for its programs if it does not read: the disk and the network of the others take nothing", f"{processor(alone[0]) / unit:.2f}")
        for m in every:
            m.stop()
            m.gets()

    if a.only == "reads":
        # The slowest read of one that reads as a database, in turns: is it of the guarantee, of the others or of the drive of the node?
        file, seconds, rows = f"{a.work}/own-reads", pace(90, 45), []
        sh("dd", "if=/dev/urandom", f"of={file}", "bs=1M", "count=1024", "conv=fsync")

        def turn(name):
            small.works("db")
            own = subprocess.Popen(["chrt", "-f", "50", sys.executable, "-c", OWN, file, str(seconds)], stdout=subprocess.PIPE, text=True)
            r = measure([small, big, other] if name != "nobody else works" else [small], seconds)
            out = own.communicate(timeout=60)[0]
            if own.returncode or not out:
                raise Broke(f"the node did not read its own drive: {own.returncode} {out}")
            if len(r) > 1 and min(processor(x) for x in r[1:]) <= 0 or min([x["w"]["bytes"] for x in r[1:]], default=1) <= 0:
                raise Broke(f"the others do not do their work: {r[1:]}")
            db, (many, ms, worst) = r[0]["db"], json.loads(out)
            rows.append((name, db["ops"], db["ms"], db["worst_ms"], many / seconds, ms, worst))

        big.gets(disk_limit=20, network_limit=100), other.gets(importance="background", disk_limit=20)
        for i in range(pace(3, 1)):
            for m in every:
                m.stop()
            small.busy(), small.run(**reads)
            time.sleep(10)
            turn("nobody else works")
            for m in (big, other):
                m.busy()
                m.run(**writes(m), s={"of": "send", "to": "10.60.0.12"})
                m.works("w", "s")
            # The order changes, so that what goes with the time is not taken for something else.
            for sure in ((True, False) if i % 2 == 0 else (False, True)):
                small.gets(**({"cpu_guaranteed": 100} if sure else {}))
                time.sleep(75)
                turn("one core guaranteed" if sure else "without a guarantee")
        table("reads of 4 KiB in the machine (for each second, ms, worst ms), and at the same time in the drive of the node", rows)
        for m in every:
            m.stop()
            m.gets()

    if a.only in (None, "memory"):
        # Memory: all of them have filled theirs with files, and something else takes the one of the node.
        small.gets(memory_guaranteed=1536), other.gets(importance="background")
        for m in every:
            # Linux forgets what it read of a drive when nobody has it open any more.
            m.sh(f"exec 3< {dev[m.id]}; cat <&3 > /dev/null; sleep 3600 <&3 > /dev/null 2>&1 &")
            mem = m.now()["mem"]
            if mem["Buffers"] + mem["Cached"] < 700 << 10:
                raise Broke(f"machine {m.id} has not filled its memory with files: {mem}")
        two.run(m={"of": "memory", "mib": 700})
        for m in every:
            m.gives()
        total = lambda: [m.now()["mem"]["Has"] / 1024 for m in every]
        had = total()
        with Taker() as holder:
            p = press(holder, meminfo("MemTotal"), lambda: meminfo("MemAvailable"), total, lambda now: min(had[i] - now[i] for i in (2, 3)) >= 100)
            worked, least = measure([two], 20)[0]["m"]["work"], total()
            views = [{k: v for k, v in (m.view()["share"] or {}).items() if "memory" in k} for m in every]
        table("MiB of memory that each system sees", [("before", *had), ("while the node was short", *p.now), ("20 s later", *least)])
        check(not p.early, "nobody is asked while the node has enough", p.when)
        check(min(p.now[0], least[0]) >= had[0] - 1, "nothing is asked of the one that has it guaranteed", f"{had[0]:.0f} to {least[0]:.0f}")
        check(p.given, "the others give what they do not use", [f"{x - y:.0f}" for x, y in zip(had, p.now)], p.after, *([] if p.given else [views]))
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
    p.add_argument("--rehearse", action="store_true", help="every part with less time for each measure")
    p.add_argument("--only", choices=("processor", "disk", "all", "memory", "reads"), help="one part. `reads` is only done if it is asked for")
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
