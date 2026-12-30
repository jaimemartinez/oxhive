#!/usr/bin/env python3
"""What it costs a machine that its memory can be handed over: python3 shared.py [speed] [back] [moves] [alike] [limit]

As root, with KVM and QEMU alone. The same guest with the memory that QEMU gives it today and with a file without a name that two processes can
have, taking turns. ROUNDS (4) and SECONDS (200, to wait for a guest) in the environment."""
from lib import *

ROUNDS, WAIT = int(os.environ.get("ROUNDS", 4)), int(os.environ.get("SECONDS_TO_WAIT", 200))
HUGE = "/sys/kernel/mm/transparent_hugepage/shmem_enabled"
KINDS = ["today", "shared", "shared, large pages"]


def born(kind, mib, group=None, extra=(), **k):
    if kind != "today":
        with open(HUGE, "w") as f:
            f.write("advise" if "large" in kind else "never")
    mem = None if kind == "today" else Memory(mib)
    q = Qemu([*machine(mib, ram=mem and mem.args("large" in kind), **k), *extra], keep=[mem.fd] if mem else [], group=group)
    # Only QEMU has it from here on, so that it goes away with it.
    if mem:
        mem.close()
    return q


def table(got):
    for kind, rows in got.items():
        for what, v in rows.items():
            say(f"  {kind:20} {what:46} {spread(v, '')}")


def note(got, kind, **what):
    for k, v in what.items():
        got.setdefault(kind, {}).setdefault(k.replace("_", " "), []).append(v)


def speed(h):
    say("  large pages:", "usual memory", read("/sys/kernel/mm/transparent_hugepage/enabled").strip(), "| shared", read(HUGE).strip())
    got, never = {}, set()
    seen = False
    for turn in range(ROUNDS):
        for kind in KINDS[turn % 3:] + KINDS[:turn % 3]:
            for jump in (0, 1):
                if (kind, jump) in never:
                    continue
                q = born(kind, 2048, use=1024, say=f"jump={jump}")
                try:
                    first, _ = h.begin(WAIT)
                    n = h.speed(5)[0]
                    if jump:
                        note(got, kind, reads_here_and_there_M_per_s=n / 1e6)
                    else:
                        r = q.rollup()
                        if "large" in kind and not seen:
                            seen = True
                            say("  of its memory:", re.search(r"\n[^\n]*memfd:oxhive-ram.*?VmFlags[^\n]*", read(f"/proc/{q.p.pid}/smaps"), re.S)[0].replace("\n", "; ")[:900])
                        note(got, kind, QEMU_ready_ms=q.ready * 1000, first_packet_of_the_guest_s=first - q.began, first_GiB_written_ms=h.last[8], written_and_looked_at_MiB_per_s=n / 256,
                             in_large_pages_MiB=r.get("AnonHugePages", 0) + r.get("ShmemPmdMapped", 0), of_the_node_MiB=q.has())
                except TimeoutError as e:
                    never.add((kind, jump))
                    check(False, kind, f"jump={jump}: in {WAIT} s it did not get there:", e, read(f"{AT}/{q.name}.serial")[-300:])
                h.close()
                q.end()
    table(got)


def back(h):
    """What the guest frees, and what is asked back."""
    got = {}
    for turn in range(max(2, ROUNDS // 2)):
        for kind in KINDS:
            q = born(kind, 2048, use=64, rate=16, say="free=1024")
            h.begin(WAIT, talk=False)
            time.sleep(3)
            a = q.has()
            c = socket.create_connection(("10.9.0.2", 7), 10)
            c.settimeout(100)
            c.sendall(b"free")
            c.recv(4)
            b = q.has()
            c.sendall(b"go")
            began = time.monotonic()
            while q.has() > a + 128 and time.monotonic() - began < 60:
                time.sleep(0.2)
            took, d = time.monotonic() - began, q.has()
            q("balloon", value=1024 << 20)
            time.sleep(5)
            e = q.has()
            q("balloon", value=2048 << 20)
            time.sleep(3)
            c.close()
            note(got, kind, started_MiB=a, with_1_GiB_taken_MiB=b, after_it_was_freed_MiB=d, s_until_it_was_back=took, asked_for_half_MiB=e)
            check(h.last[4] == 0, kind, "its memory is right after giving back, and it had to have it back:", d < a + 256)
            q.end()
    table(got)


def pair(h, kind, other, rate, use):
    old = born(kind, 2048, use=use, rate=rate)
    new = None
    try:
        h.begin(WAIT)
        new = born(other, 2048, use=use, rate=rate, extra=["-S", "-incoming", "defer"])
        a, b = socket.socketpair()
        new("getfd", fd=b.fileno(), fdname="m")
        old("getfd", fd=a.fileno(), fdname="m")
        a.close(), b.close()
        new("migrate-incoming", uri="fd:m")
        old("migrate-set-parameters", **{"max-bandwidth": 0, "downtime-limit": 300})
        before = old.has()
        t = time.monotonic()
        old("migrate", uri="fd:m")
        if old.until("completed", "failed", limit=100, every=0.005) == "failed":
            raise Refused(old("query-migrate").get("error-desc"))
        new.until("completed", limit=30)
        new("cont")
        whole = time.monotonic() - t
        time.sleep(1)
        out = dict(whole_s=whole, silence_ms=h.silence(t), old_one_before_MiB=before, old_one_after_MiB=old.has(), new_one_MiB=new.has())
        old.end()
        h.right(kind, "->", other, passes=1)
        return out
    finally:
        h.close()
        old.end()
        if new:
            new.end()


def moves(h):
    """A usual move, which copies the memory, from each kind to each kind."""
    got = {}
    for turn in range(max(2, ROUNDS // 2)):
        for load, rate, use in (("at rest", 8, 64), ("writes 200 MiB/s", 200, 1024)):
            for kind in KINDS[::2]:
                for other in KINDS[::2]:
                    try:
                        note(got, f"{load}: {kind} -> {other}", **pair(h, kind, other, rate, use))
                    except (Refused, TimeoutError, OSError) as e:
                        check(False, load, kind, "->", other, repr(e))
    table(got)


def alike(h):
    """Equal memory kept once (KSM), of two machines alike."""
    k = "/sys/kernel/mm/ksm"
    for f, v in (("pages_to_scan", "20000"), ("sleep_millisecs", "10")):
        with open(f"{k}/{f}", "w") as o:
            o.write(v)
    for kind in KINDS[::2]:
        with open(f"{k}/run", "w") as o:
            o.write("1")
        q = born(kind, 1024, use=256, rate=8)
        h.begin(WAIT, talk=False)
        # Neither is heard well: they have the same address, and only their memory counts here.
        p = born(kind, 1024, use=256, rate=8)
        time.sleep(40)
        say(f"  {kind}: kept once {int(read(k + '/pages_sharing')) >> 8} MiB")
        q.end(), p.end()
        with open(f"{k}/run", "w") as o:
            o.write("2")


def limit(h):
    """Whether it counts for the group of the machine, and whether it all goes back when it is ended."""
    root = "/sys/fs/cgroup/ns-trial"
    os.makedirs(root, exist_ok=True)
    subprocess.run("echo +memory >/sys/fs/cgroup/cgroup.subtree_control", shell=True)
    if not os.path.exists(f"{root}/memory.max"):
        return say("  there are no groups of memory here")
    shmem = lambda: int(re.search(r"^Shmem: +(\d+)", read("/proc/meminfo"), re.M)[1]) >> 10
    for kind in KINDS:
        before = shmem()
        q = born(kind, 2048, use=1024, group=root)
        h.begin(WAIT, talk=False)
        now = int(read(f"{root}/memory.current")) >> 20
        stat = dict(l.split() for l in read(f"{root}/memory.stat").splitlines())
        say(f"  {kind}: it has {q.has()} MiB and its group counts {now}: usual {int(stat['anon']) >> 20}, shared {int(stat['shmem']) >> 20}; the node has {shmem() - before} MiB more of shared memory")
        with open(f"{root}/memory.swap.max", "w") as f:
            f.write("0")
        with open(f"{root}/memory.max", "w") as f:
            f.write(str(now - 300 << 20))
        try:
            q.p.wait(60)
        except subprocess.TimeoutExpired:
            pass
        check(q.p.poll() == -9, kind, "with a smaller limit the kernel ends it:", q.p.poll())
        q.end()
        time.sleep(1)
        check(shmem() - before < 32, kind, "and nothing stays in the node:", shmem() - before, "MiB")
        for f in ("memory.max", "memory.swap.max"):
            with open(f"{root}/{f}", "w") as o:
                o.write("max")


parts({"speed": speed, "back": back, "moves": moves, "limit": limit, "alike": alike})
