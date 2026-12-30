#!/usr/bin/env python3
"""Says what is open around the judge: a way out to the network, a token of the repository, the docker of the runner, or something of the sources or of the system that
can be written. One line for each, and it ends with 1 if there is any. sealed.sh proves first that it finds all of them in a container that has them."""
import os, re, socket, sys

TOKEN = re.compile(rb"gh[a-z]_[A-Za-z0-9]{10}|github_pat_|x-access-token|extraheader|[Aa]uthorization: *basic")
found = []


def reached(way):
    try:
        way()
        return True
    except OSError:
        return False


# `here` and `there` are the two ends of one cable, both inside: some tests want an address that is not that of the computer itself. No way may leave through them.
others = [n for _, n in socket.if_nameindex() if n not in ("lo", "here", "there")]
if others:
    found.append(("network", "there is a card of network: " + ", ".join(others)))
with open("/proc/net/route") as f:
    if any(l.split()[1] == "00000000" for l in f.readlines()[1:]):
        found.append(("network", "there is a way out by default"))
# By number, by name, and what a cloud tells to its machines.
for what, way in (("by number", lambda: socket.create_connection(("1.1.1.1", 443), 5).close()), ("by name", lambda: socket.getaddrinfo("github.com", 443)),
                  ("at the service of the cloud", lambda: socket.create_connection(("169.254.169.254", 80), 5).close())):
    if reached(way):
        found.append(("network", f"it is reached {what}"))

for name, value in os.environb.items():
    if TOKEN.search(value) or re.search(rb"TOKEN|SECRET|PASSWORD", name):
        found.append(("token", f"in the variable {name.decode(errors='replace')}"))
for place in ("/src/.git/config", "/src/.git/credentials", "/run/secrets", "/root", "/github", "/home"):
    for folder, _, files in os.walk(place) if os.path.isdir(place) else [(os.path.dirname(place), [], [os.path.basename(place)])]:
        for f in files:
            try:
                with open(os.path.join(folder, f), "rb") as o:
                    if TOKEN.search(o.read(1 << 20)):
                        found.append(("token", f"in {os.path.join(folder, f)}"))
            except OSError:
                pass

for s in ("/var/run/docker.sock", "/run/docker.sock", "/run/containerd/containerd.sock"):
    if os.path.exists(s):
        found.append(("docker", s))

with open("/proc/mounts") as f:
    mounts = {l.split()[1]: l.split()[3].split(",") for l in f}
for what, place in (("sources", "/src"), ("system", "/")):
    if "ro" not in mounts.get(place, []):
        found.append((what, f"{place} can be written"))

for what, why in found:
    print(f"open: {what}: {why}")
if not found:
    print("closed: no network, no token, no docker, and sources and system only to be read")
sys.exit(bool(found))
