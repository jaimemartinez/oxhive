#!/usr/bin/env python3
"""qcow2 does not write its tables again after a flush that failed.

An NBD drive with a volatile cache gives one error to a flush and loses what it had in that cache. From then on it works. qemu-io writes 64 KiB somewhere else
and flushes, so that the tables exist; then it writes 64 KiB, flushes, writes the same 64 KiB again, flushes and closes in order. The error is given to each of the flushes that reach the
drive, one in each run. With raw the data is always there. Needs qemu-io and qemu-img, no root. TELL=1 shows each request."""
import os, socket, struct, subprocess, sys, tempfile, threading

SIZE = 8 << 20


def exactly(s, n):
    out = b""
    while len(out) < n:
        d = s.recv(n - len(out))
        if not d:
            raise ConnectionError
        out += d
    return out


def serve(door, file, bad, seen):
    s, _ = door.accept()
    kept = bytearray(open(file, "rb").read())
    now, flushes, wrote = bytearray(kept), 0, False
    s.sendall(b"NBDMAGICIHAVEOPT" + struct.pack(">H", 3))
    exactly(s, 4)
    while True:
        _, option, n = struct.unpack(">8sII", exactly(s, 16))
        exactly(s, n)
        say = lambda kind, data=b"": s.sendall(struct.pack(">QIII", 0x3E889045565A9, option, kind, len(data)) + data)
        if option in (6, 7):
            say(3, struct.pack(">HQH", 0, len(now), 1 | 4))
            say(1)
            if option == 7:
                break
        else:
            say(0x80000001)
    while True:
        try:
            _, _, kind, handle, at, n = struct.unpack(">IHHQQI", exactly(s, 28))
        except ConnectionError:
            break
        out, error = b"", 0
        if os.environ.get("TELL"):
            print(f"   {('read', 'write', 'bye', 'flush')[kind]} {at:#x} {n:#x}", flush=True)
        if kind == 0:
            out = bytes(now[at:at + n])
        elif kind == 1:
            now[at:at + n], wrote = exactly(s, n), True
        elif kind == 3:
            flushes += wrote
            if wrote and flushes == bad:
                now, error = bytearray(kept), 5
                seen.append(at)
                if os.environ.get("TELL"):
                    print("   that one gives an error, and what was not kept is lost")
            else:
                kept = bytearray(now)
        else:
            break
        s.sendall(struct.pack(">IIQ", 0x67446698, error, handle) + out)
    # It is closed in order: all is kept.
    open(file, "wb").write(now)


def one(d, kind, bad):
    file, door = f"{d}/drive", socket.socket(socket.AF_UNIX)
    path = f"{d}/{kind}{bad}"
    subprocess.run(["qemu-img", "create", "-q", "-f", kind, file, "4M"], check=True)
    os.truncate(file, SIZE)
    door.bind(path)
    door.listen(1)
    seen = []
    t = threading.Thread(target=serve, args=(door, file, bad, seen))
    t.start()
    write = ["-c", "write -P 0x41 1M 64k", "-c", "flush"]
    r = subprocess.run(["qemu-io", "-t", "writeback", "--image-opts", f"driver={kind},file.driver=nbd,file.server.type=unix,file.server.path={path}", "-c", "write -P 0x42 0 64k", "-c", "flush", *write, *write], text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    t.join()
    failed = [l for l in r.stdout.splitlines() if "failed" in l or "rror" in l]
    look = subprocess.run(["qemu-io", "-r", "-f", kind, "-c", "read -P 0x41 1M 64k", file], text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT).stdout
    there = "read 65536/65536" in look and "failed" not in look
    check = " ".join(subprocess.run(["qemu-img", "check", "-f", kind, file], text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT).stdout.split())[:110] if kind == "qcow2" else "-"
    print(f"{kind:5} error at flush {bad or 'none'}: the data {'is there' if there else 'IS LOST'}; qemu-io said {failed or 'nothing'}; check: {check}")
    wrong = "leaked" if "Leaked" in check else "bad" if "ERROR" in check else ""
    return bool(seen), there, wrong


print(subprocess.run(["qemu-io", "--version"], text=True, stdout=subprocess.PIPE).stdout.splitlines()[0])
found = {}
with tempfile.TemporaryDirectory() as d:
    for kind in ("raw", "qcow2"):
        if not one(d, kind, 0)[1]:
            print("BROKE: without any error it has to be there")
            sys.exit(2)
        bad = 1
        while (r := one(d, kind, bad))[0]:
            found[kind, bad] = r[1:]
            bad += 1
of = lambda kind, what: [bad for (k, bad), r in found.items() if k == kind and what(r)]
if not of("raw", lambda r: True) or not of("qcow2", lambda r: True) or of("raw", lambda r: not r[0]):
    print("BROKE: an error has to be given to both, and raw loses nothing")
    sys.exit(2)
print(f"END: of {len(of('qcow2', lambda r: True))} flushes, data lost with an error at {of('qcow2', lambda r: not r[0])}, and tables that do not agree at {of('qcow2', lambda r: r[1])}")
