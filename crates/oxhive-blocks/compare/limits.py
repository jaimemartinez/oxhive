#!/usr/bin/env python3
"""The same requests, one after another and with the same limits, by the qemu-io of the system and by ours: how long each one takes, and what it should.

    limits.py ORIGINAL OURS

OURS is the example `limits` of the crate. It ends with 1 if one of ours is more than 50 ms or 2 % away from what it should be. If the original is, it is only said."""

import subprocess
import sys
import time
from concurrent.futures import ThreadPoolExecutor

K, M = 1024, 1 << 20
# Limits, requests, and the seconds that docs/engine-specs/THROTTLING.md says: until the account is within its allowance again.
CASES = [
    ("a large one is not held, and the next one pays", "bps-total=1048576", ["r%d" % (10 * M), "r512"], 9.9),
    ("the same, writing", "bps-write=1048576", ["w%d" % (3 * M), "w512"], 2.9),
    ("reads do not pay for writes", "bps-write=1048576", ["w%d" % (3 * M), "r512"], 0),
    ("both pay the total", "bps-total=1048576", ["w%d" % (3 * M), "r512"], 2.9),
    ("one by one", "iops-total=10", ["r512"] * 32, 3.0),
    ("a burst all at once", "iops-total=10,iops-total-max=50", ["r512"] * 81, 3.0),
    ("a burst of several seconds", "iops-total=10,iops-total-max=20,iops-total-max-length=3", ["r512"] * 63, 3.0),
    ("large ones count as several", "iops-total=2,iops-size=4096", ["r8192", "r6144", "r512"], 1.65),
    ("the longest of two", "iops-total=100,bps-total=1048576", ["r%d" % (2 * M), "r512"], 1.9),
]


def took(command):
    begun = time.monotonic()
    subprocess.run(command, check=True, stdout=subprocess.DEVNULL)
    return time.monotonic() - begun


def one(case):
    _, limits, requests, _ = case
    asked = ["-c" + {"r": "read", "w": "write"}[r[0]] + " 0 " + r[1:] for r in requests]
    group = "throttle-group,id=g," + ",".join("limits." + x for x in limits.split(","))
    options = "driver=throttle,throttle-group=g,file.driver=null-co,file.size=1G,file.read-zeroes=on"
    theirs = [sys.argv[1], "--object", group, "--image-opts", options, *asked]
    ours = [sys.argv[2], limits, *requests]
    # By turns, and the middle one of three.
    times = [(took(theirs), took(ours)) for _ in range(3)]
    return [sorted(t)[1] for t in zip(*times)]


bad = 0
with ThreadPoolExecutor(3) as pool:
    for case, (theirs, ours) in zip(CASES, pool.map(one, CASES)):
        far = [abs(t - case[3]) > max(0.05, case[3] * 0.02) for t in (theirs, ours)]
        bad += far[1]
        print(f"{'BAD ' if far[1] else 'good'}  should {case[3]:6.2f} s  original {theirs:6.2f}{' (far)' if far[0] else ''}  ours {ours:6.2f}  {case[0]}")
sys.exit(bad > 0)
