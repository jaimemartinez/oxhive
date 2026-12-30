#!/usr/bin/env python3
"""What a snapshot holds, read by others while its disk goes on being used.

  held-snapshot.py FOLDER [SECONDS]

Copies of a running machine read a snapshot that is inside a qcow2 which another QEMU writes. This
opens it again and again while snapshots are taken and deleted, the disk grows and space is given
back, and after its QEMU is killed, and compares all of it each time with what it has to be. Then ten
guests read through one process that is killed and started again. It needs qemu-system-x86_64,
qemu-img and qemu-nbd, and neither root nor KVM. It prints ok or FAIL for each thing.
"""
import collections, json, os, random, shutil, socket, subprocess as sp, sys, threading, time

W = os.path.join(os.path.abspath(sys.argv[1]), "held-snapshot")
LAST = float(sys.argv[2]) if len(sys.argv) > 2 else 60
MIB, SIZE = 1 << 20, 256
shutil.rmtree(W, ignore_errors=True)
os.makedirs(W)
bad, programs = 0, []


def say(good, what):
    global bad
    bad += not good
    print("ok  " if good else "FAIL", what, flush=True)


def run(*a, **k):
    return sp.run(a, check=True, capture_output=True, text=True, **k).stdout


class Qemu:
    """One, by default without a guest: what a guest would write goes through its monitor."""

    def __init__(self, name, *blocks, guest=None):
        self.at, self.lock = f"{W}/{name}.qmp", threading.Lock()
        if os.path.exists(self.at):
            os.remove(self.at)
        a = ["qemu-system-x86_64", "-machine", "pc" if guest else "none", "-display", "none", "-nodefaults", "-qmp", f"unix:{self.at},server=on,wait=off"]
        for b in blocks:
            a += ["-blockdev", json.dumps(b)]
        a += guest or []
        self.p = sp.Popen(a, stdout=open(f"{W}/{name}.out", "w"), stderr=open(f"{W}/{name}.err", "w"))
        self.out = open(f"{W}/{name}.out")
        programs.append(self.p)
        for _ in range(200):
            s = socket.socket(socket.AF_UNIX)
            try:
                s.connect(self.at)
                break
            except OSError:
                time.sleep(0.05)
        else:
            raise SystemExit(open(f"{W}/{name}.err").read())
        self.f = s.makefile("rw")
        self.f.readline()
        self.ask("qmp_capabilities")

    def ask(self, cmd, **a):
        with self.lock:
            self.f.write(json.dumps({"execute": cmd, "arguments": a}) + "\n")
            self.f.flush()
            while True:
                r = json.loads(self.f.readline())
                if "event" not in r:
                    break
        if "return" not in r:
            raise RuntimeError(f"{cmd}: {r['error']['desc']}")
        return r["return"]

    def io(self, line):
        # What it did goes to the output of the program, and only what is wrong with the order comes back.
        r = self.ask("human-monitor-command", **{"command-line": f'qemu-io disk "{line}"'}) + self.out.read()
        if "rror" in r or "ailed" in r:
            raise RuntimeError(f"{line}: {r}")
        return r


def disk(path):
    return {"driver": "qcow2", "node-name": "disk", "discard": "unmap", "file": {"driver": "file", "filename": path, "discard": "unmap"}}


def opened(path, at, people=4):
    """Starts a reader and waits until it answers, or says why it did not."""
    if os.path.exists(at):
        os.remove(at)
    image = f"driver=qcow2,force-share=on,file.driver=file,file.locking=off,file.filename={path}"
    p = sp.Popen(["qemu-nbd", "-r", "-t", "-e", str(people), "-k", at, "-x", "base", "-l", "snapshot.name=held", "--image-opts", image], stderr=sp.PIPE, text=True)
    programs.append(p)
    while p.poll() is None:
        s = socket.socket(socket.AF_UNIX)
        try:
            s.connect(at)
            if s.recv(8) == b"NBDMAGIC":
                return p, None
        except OSError:
            time.sleep(0.005)
        finally:
            s.close()
    return None, p.stderr.read().strip().split("\n")[-1]


def same(at, known):
    """All of it. What the disk grew afterwards has to be zeros."""
    r = sp.run(["qemu-img", "compare", "--image-opts", f"driver=raw,file.driver=nbd,file.server.type=unix,file.server.path={at},file.export=base", f"driver=raw,file.driver=file,file.filename={known}"], capture_output=True, text=True)
    return r.returncode == 0, (r.stdout + r.stderr).strip().split("\n")[-1]


def end(p, sig=9):
    if p and p.poll() is None:
        p.send_signal(sig)
    if p:
        p.wait()
        programs.remove(p)


def prepare(name, linked, first=b""):
    raw, path = f"{W}/{name}.raw", f"{W}/{name}.qcow2"
    with open(raw, "wb") as f:
        for i in range(SIZE):
            f.write(b"\0" * MIB if i % 5 == 4 else os.urandom(MIB))
        f.seek(0)
        f.write(first)
    if linked:
        run("qemu-img", "convert", "-O", "qcow2", raw, f"{W}/{name}-template.qcow2")
        run("qemu-img", "create", "-f", "qcow2", "-b", f"{W}/{name}-template.qcow2", "-F", "qcow2", path)
        run("qemu-io", "-f", "raw", "-c", "write -P 0x5a 3M 9M", raw)
        run("qemu-io", "-c", "write -P 0x5a 3M 9M", path)
    else:
        run("qemu-img", "convert", "-O", "qcow2", raw, path)
    return raw, path


def under_change(name, linked, locked):
    """`locked`: the reader opens while nobody takes or deletes snapshots nor grows the disk."""
    raw, path = prepare(name, linked)
    q = [Qemu(name, disk(path))]
    q[0].ask("blockdev-snapshot-internal-sync", device="disk", name="held")
    first, why = opened(path, f"{W}/{name}-first")
    assert first, why
    turn, stop, did, trouble = threading.Lock(), threading.Event(), collections.Counter(), []

    def change():
        r, taken, n, size = random.Random(7), [], 0, SIZE
        while not stop.is_set():
            try:
                for _ in range(r.randrange(4)):
                    at = r.randrange(SIZE)
                    q[0].io(f"write -P {r.randrange(1, 255)} {at}M {r.choice((64, 192, 1024))}k" if r.random() < 0.7 else f"discard {at}M 1M")
                    did["writes"] += 1
                with turn:
                    what = r.random()
                    if what < 0.5 or not taken:
                        n += 1
                        q[0].ask("blockdev-snapshot-internal-sync", device="disk", name=f"s{n}")
                        taken.append(f"s{n}")
                        did["taken"] += 1
                    elif what < 0.93:
                        q[0].ask("blockdev-snapshot-delete-internal-sync", device="disk", name=taken.pop(r.randrange(len(taken))))
                        did["deleted"] += 1
                    elif size < SIZE * 8:
                        size += 64
                        q[0].ask("block_resize", **{"node-name": "disk", "size": size * MIB})
                        did["grown"] += 1
            except Exception as e:
                trouble.append(str(e))
                return

    t = threading.Thread(target=change)
    t.start()
    until, tally, notes = time.time() + LAST, collections.Counter(), collections.Counter()
    while time.time() < until and not trouble:
        at = f"{W}/{name}-again"
        if locked:
            with turn:
                p, why = opened(path, at)
        else:
            p, why = opened(path, at)
        if not p:
            tally["did not open"] += 1
            notes[why.replace(path, "DISK")] += 1
            continue
        good, why = same(at, raw)
        tally["right" if good else "WRONG"] += 1
        if not good:
            notes[why] += 1
        end(p)
    stop.set()
    t.join()
    way = "one at a time with the changes" if locked else "at any moment"
    text = f"{name}: opened {way}: {dict(tally)} during {dict(did)} {dict(notes) or ''}"
    if locked:
        say(tally["right"] > 0 and not tally["WRONG"] and not tally["did not open"] and not trouble, text)
    else:
        print("    ", text, flush=True)
    say(not trouble, f"{name}: the disk took everything {trouble or ''}")
    say(same(f"{W}/{name}-first", raw)[0], f"{name}: the reader that was open all the time still reads the same")
    if locked:
        cuts(name, raw, path, q)
    end(first)
    end(q[0].p)


def cuts(name, raw, path, q):
    """Its QEMU dies in the middle of changing it."""
    r, tally = random.Random(3), collections.Counter()
    for n in range(12):
        q[0].ask("blockdev-snapshot-internal-sync", device="disk", name=f"c{n}")

        def busy(one=q[0], n=n):
            try:
                for k in range(1000):
                    one.io(f"write -P {k % 250 + 1} {k * 7 % SIZE}M 1M")
                    one.ask("blockdev-snapshot-internal-sync", device="disk", name=f"c{n}-{k}")
                    one.ask("blockdev-snapshot-delete-internal-sync", device="disk", name=f"c{n}-{k}")
            except Exception:
                pass

        t = threading.Thread(target=busy)
        t.start()
        time.sleep(r.uniform(0.02, 0.6))
        end(q[0].p)
        t.join()
        for when in ("cut", "running again"):
            if when != "cut":
                q[0] = Qemu(name, disk(path))
            p, why = opened(path, f"{W}/{name}-cut")
            good, why = same(f"{W}/{name}-cut", raw) if p else (False, why)
            tally[f"{when}: right" if good else f"{when}: WRONG {why}"] += 1
            end(p)
    say(not any("WRONG" in k for k in tally), f"{name}: after its QEMU is killed {dict(tally)}")
    # With it off, going back to another snapshot does not touch this one either.
    end(q[0].p, 15)
    first, _ = opened(path, f"{W}/{name}-off")
    run("qemu-img", "snapshot", "-a", "c0", path)
    good = same(f"{W}/{name}-off", raw)[0]
    again, why = opened(path, f"{W}/{name}-off2")
    say(good and again is not None and same(f"{W}/{name}-off2", raw)[0], f"{name}: the disk went back to another snapshot {why or ''}")
    end(first)
    end(again)
    code = sp.run(["qemu-img", "check", path], capture_output=True).returncode
    say(code in (0, 3), f"{name}: qemu-img check says {code} (0 whole, 3 only space to give back)")
    q[0] = Qemu(name, disk(path))


# With each tick of the clock it reads the next sector of its disk. If it is ever told that it could not,
# it stops for good. The same as in the tests of a machine that arrives from a backup.
GUEST = bytes.fromhex("31c08ed8fbbe197cb442cd137207ff06217cf4ebf3faf4ebfc" "10000100007e00000000000000000000").ljust(510, b"\0") + b"\x55\xaa"


def many():
    """Ten guests that read through one process, which dies and comes back."""
    raw, path = prepare("many", False, GUEST)
    for i in range(10):
        run("qemu-img", "create", "-f", "qcow2", f"{W}/copy{i}.qcow2", f"{SIZE}M")
    owner = Qemu("many", disk(path))
    owner.ask("blockdev-snapshot-internal-sync", device="disk", name="held")
    at = f"{W}/many-base"
    p, why = opened(path, at, 12)
    assert p, why
    behind = {"driver": "nbd", "node-name": "base", "read-only": True, "server": {"type": "unix", "path": at}, "export": "base", "reconnect-delay": 30}
    guest = ["-accel", "tcg", "-m", "32", "-device", "virtio-blk-pci,drive=disk,bootindex=0,id=root,werror=stop,rerror=stop"]
    copies = [Qemu(f"copy{i}", behind, {**disk(f"{W}/copy{i}.qcow2"), "backing": "base"}, guest=guest) for i in range(10)]
    known, stop, reads, wrong, slowest = open(raw, "rb").read(), threading.Event(), [0] * 10, [], [0.0] * 10
    start = time.time()

    def guest_reads(c):
        return next(d for d in c.ask("query-blockstats") if d.get("qdev", "").startswith("/machine/peripheral/root"))["stats"]["rd_operations"]

    def go_on(seconds):
        """Whether all the guests read again, and how long it took. Those that were paused are resumed."""
        before, begun, paused = [guest_reads(c) for c in copies], time.time(), set()
        left = set(range(10))
        while left and time.time() - begun < seconds:
            for i in sorted(left):
                state = copies[i].ask("query-status")["status"]
                if state != "running":
                    paused.add(f"{i} {state}")
                    copies[i].ask("cont")
                # More than one that was halfway and ends now.
                elif guest_reads(copies[i]) > before[i] + 20:
                    left.discard(i)
            time.sleep(0.2)
        return left, time.time() - begun, len(paused)

    def use(i):
        r = random.Random(i)
        while not stop.is_set():
            n = r.randrange(SIZE * 16)
            piece = known[n << 16:(n << 16) + 512]
            begun = time.time()
            try:
                text = copies[i].io(f"read -v {n * 64}k 512")
            except Exception as e:
                wrong.append(f"copy {i}, asked at {begun - start:.1f} s, after {time.time() - begun:.1f} s: {e}")
                return
            slowest[i] = max(slowest[i], time.time() - begun)
            got = bytes.fromhex("".join(l.split(":", 1)[1][:50].replace(" ", "") for l in text.splitlines() if ":" in l and len(l.split(":", 1)[0]) == 8))
            if got != piece:
                wrong.append(f"copy {i} at {n * 64}k: {len(got)} bytes, others")
                return
            reads[i] += 1

    left, took, _ = go_on(120)
    say(not left, f"ten copies: their guests read, after {took:.1f} s {left or ''}")
    threads = [threading.Thread(target=use, args=(i,)) for i in range(10)]
    for t in threads:
        t.start()
    # QEMU tries again after 1, 3, 7 and 15 s, and then every 16: each absence ends well before its 30.
    for away in (0, 3, 10):
        time.sleep(3)
        end(p)
        time.sleep(away)
        # What the snapshot holds is then given with another size.
        owner.io("write -P 9 1M 8M")
        owner.ask("block_resize", **{"node-name": "disk", "size": (SIZE + 64 * (away + 1)) * MIB})
        p, why = opened(path, at, 12)
        assert p, why
        left, took, paused = go_on(60)
        say(not left and not paused, f"ten copies, their reader away for {away} s: all go on {took:.1f} s after it is back, {paused} paused {left or ''}")
    stop.set()
    for t in threads:
        t.join()
    say(not wrong, f"ten copies: {sum(reads)} reads were right, the slowest {max(slowest):.1f} s {wrong[:3] or ''}")

    # Longer than they wait, and twice in a row: their guests are paused, and never told of an error.
    end(p)
    time.sleep(3)
    p, why = opened(path, at, 12)
    assert p, why
    time.sleep(1)
    end(p)
    time.sleep(40)
    states = [c.ask("query-status")["status"] for c in copies]
    p, why = opened(path, at, 12)
    assert p, why
    left, took, paused = go_on(90)
    say(set(states) == {"io-error"} and not left, f"ten copies, their reader away for longer than they wait: {states.count('io-error')} paused, and resumed all go on after {took:.1f} s {left or ''}")
    for i, c in enumerate(copies):
        n = 77 + i
        text = c.io(f"read -v {n * 64}k 512")
        got = bytes.fromhex("".join(l.split(":", 1)[1][:50].replace(" ", "") for l in text.splitlines() if ":" in l and len(l.split(":", 1)[0]) == 8))
        if got != known[n << 16:(n << 16) + 512]:
            say(False, f"copy {i} reads others after it")
    for c in copies:
        end(c.p)
    end(owner.p)
    end(p)


try:
    print(run("qemu-system-x86_64", "--version").split("\n")[0], flush=True)
    for name, linked in (("alone", False), ("linked", True)):
        under_change(name + "-any", linked, False)
        under_change(name, linked, True)
    many()
finally:
    for p in list(programs):
        end(p)
    shutil.rmtree(W, ignore_errors=True)
print("FAIL" if bad else "ok  ", "all", flush=True)
sys.exit(bad > 0)
