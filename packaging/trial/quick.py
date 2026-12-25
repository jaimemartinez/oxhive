#!/usr/bin/env python3
"""How long a system takes to start in a machine inside a virtual server, with what Oxhive gives to its machines, with QEMU alone, without one
thing each time, and with shared memory. Oxhive is not installed. Which processor the computer has is said first.

    sudo packaging/trial/quick.py --image DEBIAN

It ends with 2 if a system does not start in 150 s, which is what stops the trials that need one (see `Servers.quick`)."""
import argparse, sys

sys.dont_write_bytecode = True
from servers import Servers

p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
p.add_argument("--image", required=True)
p.add_argument("--work", default="/var/tmp/oxhive-servers")
A = p.parse_args()
with Servers(["one"], image=A.image, memory=4096, cpus=4, work=A.work) as S:
    S["one"].packages("qemu-system-x86")
    S.quick(S["one"], A.image, whole=True)
