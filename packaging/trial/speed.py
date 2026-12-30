#!/usr/bin/python3
"""Runs inside a machine: does the same work several times, and sends to HOST PORT how much of each there was per second.

    speed.py HOST PORT
"""
import json, os, re, socket, subprocess, sys, time

to = (sys.argv[1], int(sys.argv[2]))
out = {}
DATA = b"".join(b"%d of the lines of a file with some order in it\n" % (i * i) for i in range(400_000))


def keep(name, value):
    out.setdefault(name, []).append(round(value, 2))


def openssl(kind):
    said = subprocess.run(["openssl", "speed", "-elapsed", "-seconds", "2", "-bytes", "16384", "-evp", kind], capture_output=True, text=True).stdout
    return float(re.findall(r"([\d.]+)k\s*$", said, re.M)[-1]) / 1000


def rate(work, amount=1):
    began = time.monotonic()
    work()
    return amount / (time.monotonic() - began)


def python():
    n = 0
    for i in range(3_000_000):
        n = (n * 31 + i) & 0xffffffff


def copies():
    a = bytearray(64 << 20)
    b = memoryview(bytearray(64 << 20))
    for _ in range(40):
        b[:] = a


time.sleep(15)
for _ in range(3):
    keep("AES-256-GCM, MB/s", openssl("aes-256-gcm"))
    keep("SHA-256, MB/s", openssl("sha256"))
    for tool in (["gzip", "-6"], ["xz", "-1"]):
        keep(f"{tool[0]}, MB/s", rate(lambda: subprocess.run(tool, input=DATA, stdout=subprocess.DEVNULL, check=True), len(DATA) / 1e6))
    keep("python, turns/s", rate(python, 1))
    keep("copies of memory, GB/s", rate(copies, 40 * 64 / 1000))
    keep("calls to the system, thousands/s", rate(lambda: [os.getppid() for _ in range(1_000_000)], 1000))
    keep("processes, per s", rate(lambda: [subprocess.run(["/bin/true"]) for _ in range(300)], 300))
flags = next(l for l in open("/proc/cpuinfo") if l.startswith("flags")).split()
faults = {f: open(f"/sys/devices/system/cpu/vulnerabilities/{f}").read().strip() for f in sorted(os.listdir("/sys/devices/system/cpu/vulnerabilities"))}
name = next(l for l in open("/proc/cpuinfo") if l.startswith("model name")).split(":")[1].strip()
s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
for _ in range(600):
    s.sendto(json.dumps({"name": name, "flags": len(flags), "speed": out, "faults": faults}).encode(), to)
    time.sleep(1)
