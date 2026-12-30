#!/usr/bin/env python3
"""What a machine answers with nodes of memory and with processors in places, by its orders, by its own words when it is wrong, and by what its firmware reads.

    packaging/engine/numa.py OUT PROGRAM [PROGRAM...]      each one writes OUT/N.json, and with two what is not the same is said

Nothing runs: the machine is one of the tests, or stopped for a QEMU of a distribution, that has no `-accel qtest`."""
import json, os, re, socket, subprocess, sys, tempfile

NODES = ["-numa", "node,nodeid=0,cpus=0-1,mem=64M", "-numa", "node,nodeid=1,cpus=2-3,mem=64M"]
FAR = ["-machine", "hmat=on", "-m", "128M", "-object", "memory-backend-ram,size=64M,id=m0", "-object", "memory-backend-ram,size=64M,id=m1", "-smp", "2,sockets=2"]
TWO = [*FAR, "-numa", "node,nodeid=0,memdev=m0", "-numa", "node,nodeid=1,memdev=m1,initiator=0", "-numa", "cpu,node-id=0,socket-id=0", "-numa", "cpu,node-id=0,socket-id=1"]
LB = "hmat-lb,initiator=0,target=%d,hierarchy=%s,data-type=%s"
CACHE = "hmat-cache,node-id=%d,size=%s,level=%d,associativity=direct,policy=write-back,line=8"


def lb(*all):
    return [w for t in all for w in ("-numa", t)]


SPEEDS = lb(LB % (0, "memory", "access-latency") + ",latency=1", LB % (0, "memory", "access-bandwidth") + ",bandwidth=65534M", LB % (1, "memory", "access-latency") + ",latency=65534", LB % (1, "memory", "access-bandwidth") + ",bandwidth=32767M")
CASES = {
    "none": [],
    "two": ["-smp", "4", *NODES],
    "old legacy": ["-machine", "pc-i440fx-5.0", "-smp", "4", *NODES],
    "old q35": ["-machine", "pc-q35-5.0", "-smp", "4", *NODES],
    "old, one by itself": ["-machine", "pc-q35-5.0", "-smp", "2", "-numa", "node"],
    "old, part of them": ["-machine", "pc-q35-5.0", "-smp", "8", "-numa", "node,cpus=0-3,cpus=6", "-numa", "node,mem=128M,cpus=4-5"],
    "old, two without memory": ["-machine", "pc-q35-5.0", "-smp", "2", "-numa", "node", "-numa", "node"],
    "old, a node too little": ["-machine", "pc-q35-5.0", "-smp", "2", "-numa", "node,mem=64M"],
    "one": ["-numa", "node"],
    "memdev": ["-smp", "4,sockets=2", "-object", "memory-backend-ram,size=128M,id=m", "-numa", "node,memdev=m"],
    "memdev that is not": ["-numa", "node,memdev=x"],
    "memdev of another kind": ["-chardev", "null,id=x", "-numa", "node,memdev=x"],
    "memdev, too much": ["-object", "memory-backend-ram,size=256M,id=m", "-numa", "node,memdev=m"],
    "both": ["-machine", "pc-q35-5.0", "-object", "memory-backend-ram,size=64M,id=m", "-numa", "node,mem=64M", "-numa", "node,memdev=m"],
    "twice": ["-numa", "node,nodeid=1", "-numa", "node,nodeid=1"],
    "hole": ["-numa", "node,nodeid=2"],
    "128": ["-numa", "node,nodeid=128"],
    "127": ["-numa", "node,nodeid=127"],
    "70000": ["-numa", "node,nodeid=70000"],
    "cpu beyond": ["-machine", "pc-q35-5.0", "-smp", "2", "-numa", "node,cpus=2"],
    "cpu twice": ["-machine", "pc-q35-5.0", "-smp", "2", "-numa", "node,cpus=0", "-numa", "node,cpus=0-1"],
    "cpus wrong": ["-numa", "node,cpus=1-"],
    "cpus wrong 2": ["-numa", "node,cpus=3-1"],
    "cpus wrong 3": ["-numa", "node,cpus=x"],
    "mem wrong": ["-machine", "pc-q35-5.0", "-numa", "node,mem=x"],
    "nothing": ["-numa", "x"],
    "no type": ["-numa", "nodeid=1"],
    "unknown key": ["-numa", "node,colour=1"],
    "initiator without hmat": ["-numa", "node,initiator=0"],
    "initiator beyond": ["-machine", "hmat=on", "-numa", "node,initiator=200"],
    "initiator that is not": [*FAR, "-numa", "node,memdev=m0", "-numa", "node,memdev=m1,initiator=1", "-numa", "cpu,node-id=0,socket-id=0", "-numa", "cpu,node-id=0,socket-id=1"],
    "initiator of none": [*FAR, "-numa", "node,memdev=m0", "-numa", "node,memdev=m1", "-numa", "cpu,node-id=0,socket-id=0", "-numa", "cpu,node-id=0,socket-id=1"],
    "initiator of itself": [*FAR, "-numa", "node,memdev=m0,initiator=1", "-numa", "node,memdev=m1,initiator=1", "-numa", "cpu,node-id=0,socket-id=0", "-numa", "cpu,node-id=1,socket-id=1"],
    "cpu": ["-smp", "4,sockets=2,cores=2", "-object", "memory-backend-ram,size=64M,id=m0", "-object", "memory-backend-ram,size=64M,id=m1", "-numa", "node,memdev=m0", "-numa", "node,memdev=m1", "-numa", "cpu,node-id=1,socket-id=0", "-numa", "cpu,node-id=0,socket-id=1"],
    "cpu, by cores": ["-smp", "4,sockets=2,cores=2", "-object", "memory-backend-ram,size=64M,id=m0", "-object", "memory-backend-ram,size=64M,id=m1", "-numa", "node,memdev=m0", "-numa", "node,memdev=m1", "-numa", "cpu,node-id=0,socket-id=1,core-id=0",
                      "-numa", "cpu,node-id=0,socket-id=0,core-id=1,thread-id=0", "-numa", "cpu,node-id=1,socket-id=0,core-id=0", "-numa", "cpu,node-id=1,socket-id=1,core-id=1"],
    "cpu, all by core": ["-smp", "4,sockets=2,cores=2", "-object", "memory-backend-ram,size=128M,id=m0", "-numa", "node,memdev=m0", "-numa", "cpu,node-id=0,core-id=1"],
    "cpu, some": ["-smp", "4,sockets=2,cores=2", "-object", "memory-backend-ram,size=128M,id=m0", "-numa", "node,memdev=m0", "-numa", "cpu,node-id=0,socket-id=1"],
    "cpu, to come": ["-smp", "2,maxcpus=4,sockets=2,cores=2", "-object", "memory-backend-ram,size=128M,id=m0", "-numa", "node,memdev=m0", "-numa", "cpu,node-id=0,socket-id=1"],
    "cpu, no node": ["-numa", "cpu,socket-id=0"],
    "cpu, no such node": ["-numa", "cpu,node-id=0,socket-id=0"],
    "cpu, node 300": ["-numa", "node", "-numa", "cpu,node-id=127,socket-id=0"],
    "cpu, nothing": ["-numa", "node", "-numa", "cpu,node-id=0"],
    "cpu, no such socket": ["-numa", "node", "-numa", "cpu,node-id=0,socket-id=9"],
    "cpu, a cluster": ["-numa", "node", "-numa", "cpu,node-id=0,socket-id=0,cluster-id=0"],
    "cpu, a die": ["-numa", "node", "-numa", "cpu,node-id=0,socket-id=0,die-id=0"],
    "cpu, a module": ["-numa", "node", "-numa", "cpu,node-id=0,socket-id=0,module-id=0"],
    "cpu, a book": ["-numa", "node", "-numa", "cpu,node-id=0,book-id=0"],
    "cpu twice, another node": ["-machine", "pc-q35-5.0", "-smp", "2", "-numa", "node", "-numa", "node", "-numa", "cpu,node-id=0,socket-id=0", "-numa", "cpu,node-id=1,socket-id=0"],
    "cpu twice, the same": ["-object", "memory-backend-ram,size=128M,id=m0", "-numa", "node,memdev=m0", "-numa", "cpu,node-id=0,socket-id=0", "-numa", "cpu,node-id=0,socket-id=0"],
    "dist": ["-smp", "4", "-machine", "pc-q35-5.0", *NODES, "-numa", "dist,src=0,dst=1,val=21"],
    "dist, both ways": ["-smp", "4", "-machine", "pc-q35-5.0", *NODES, "-numa", "dist,src=0,dst=1,val=21", "-numa", "dist,src=1,dst=0,val=31"],
    "dist, the same": ["-smp", "4", "-machine", "pc-q35-5.0", *NODES, "-numa", "dist,src=0,dst=0,val=11"],
    "dist, little": ["-smp", "4", "-machine", "pc-q35-5.0", *NODES, "-numa", "dist,src=0,dst=1,val=9"],
    "dist, missing": ["-smp", "4", "-machine", "pc-q35-5.0", *NODES, "-numa", "dist,src=0,dst=0,val=10"],
    "dist, no node": ["-smp", "4", "-machine", "pc-q35-5.0", *NODES, "-numa", "dist,src=0,dst=2,val=20"],
    "dist, beyond": ["-smp", "4", "-machine", "pc-q35-5.0", *NODES, "-numa", "dist,src=0,dst=128,val=20"],
    "dist, 300": ["-smp", "4", "-machine", "pc-q35-5.0", *NODES, "-numa", "dist,src=0,dst=1,val=300"],
    "dist, uneven": ["-machine", "pc-q35-5.0", "-smp", "3", "-numa", "node,cpus=0", "-numa", "node,cpus=1", "-numa", "node,cpus=2,mem=128M", "-numa", "dist,src=0,dst=1,val=21", "-numa", "dist,src=1,dst=0,val=31", "-numa", "dist,src=0,dst=2,val=31", "-numa", "dist,src=1,dst=2,val=31"],
    "hmat off": ["-numa", "node", "-numa", LB % (0, "memory", "access-latency") + ",latency=1"],
    "hmat cache off": ["-numa", "node", "-numa", CACHE % (0, "10K", 1)],
    "hmat": [*TWO, *SPEEDS, *lb(CACHE % (0, "10K", 1), CACHE % (1, "10K", 1))],
    "hmat, latency missing": [*TWO, *lb(LB % (0, "memory", "access-latency"))],
    "hmat, latency with bandwidth": [*TWO, *lb(LB % (0, "memory", "access-latency") + ",latency=1,bandwidth=1M")],
    "hmat, bandwidth missing": [*TWO, *lb(LB % (0, "memory", "access-bandwidth"))],
    "hmat, bandwidth not whole": [*TWO, *lb(LB % (0, "memory", "access-bandwidth") + ",bandwidth=1K")],
    "hmat, twice": [*TWO, *lb(LB % (0, "memory", "access-latency") + ",latency=1", LB % (0, "memory", "access-latency") + ",latency=2")],
    "hmat, too far": [*TWO, *lb(LB % (0, "memory", "access-latency") + ",latency=1", LB % (1, "memory", "access-latency") + ",latency=65535")],
    "hmat, no such level": [*TWO, *lb(LB % (0, "x", "access-latency") + ",latency=1")],
    "hmat, no target": [*TWO, *lb(LB % (2, "memory", "access-latency") + ",latency=1")],
    "hmat, not one that asks": [*TWO, *lb((LB % (0, "memory", "access-latency")).replace("initiator=0", "initiator=1") + ",latency=1")],
    "hmat, cache before": [*TWO, *lb(CACHE % (0, "10K", 1))],
    "hmat, cache 0": [*TWO, *SPEEDS, *lb(CACHE % (0, "10K", 0))],
    "hmat, cache 4": [*TWO, *SPEEDS, *lb(CACHE % (0, "10K", 4))],
    "hmat, cache 2 alone": [*TWO, *SPEEDS, *lb(CACHE % (0, "10K", 2))],
    "hmat, cache less": [*TWO, *SPEEDS, *lb(CACHE % (0, "10K", 1), CACHE % (0, "5K", 2))],
    "hmat, cache twice": [*TWO, *SPEEDS, *lb(CACHE % (0, "10K", 1), CACHE % (0, "10K", 1))],
    "hmat, cache of no node": [*TWO, *SPEEDS, *lb(CACHE % (2, "10K", 1))],
    "smp as a property": ["-machine", "smp.cpus=4,smp.sockets=2"],
    "smp as a property and by itself": ["-smp", "2", "-machine", "smp.cpus=4"],
    "smp, two dies": ["-smp", "8,dies=2,maxcpus=16"],
    "smp, less than there are": ["-smp", "4,maxcpus=2"],
    "smp, 300": ["-smp", "300"],
    "smp, 5000": ["-smp", "5000"],
    "none, a node": ["-machine", "none", "-numa", "node"],
    "memory of a kind": ["-object", "memory-backend-ram,size=128M,id=m", "-machine", "memory-backend=m"],
    "memory of a kind, twice": ["-object", "memory-backend-ram,size=128M,id=m", "-machine", "memory-backend=m", "-numa", "node,memdev=m"],
    "memory of a kind, another size": ["-object", "memory-backend-ram,size=64M,id=m", "-machine", "memory-backend=m", "-m", "128M"],
    "memory of a kind that is not": ["-machine", "memory-backend=m"],
    "hmat=x": ["-machine", "hmat=x"],
}


def ask(program, more):
    args = [] if any(w.startswith(("pc-", "none")) for w in more) else ["-machine", "q35"]
    with tempfile.TemporaryDirectory() as d:
        with socket.socket(socket.AF_UNIX) as s:
            s.bind(f"{d}/q")
            s.listen(1)
            still = ["-accel", "qtest"] if "oxhive" in program else ["-accel", "tcg", "-S"]
            p = subprocess.Popen([program, *args, *still, "-nodefaults", "-display", "none", "-qmp", "stdio", "-qtest", f"unix:{d}/q", "-qtest-log", "none", *more], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
            try:
                out = {}
                # Some say what is wrong only after they have said hello.
                try:
                    if p.stdout.readline():

                        def qmp(order, **with_):
                            p.stdin.write(json.dumps({"execute": order, "arguments": with_}) + "\n")
                            p.stdin.flush()
                            while "event" in (a := json.loads(p.stdout.readline())):
                                pass
                            return a.get("return", a.get("error"))

                        qmp("qmp_capabilities")
                        cpus = qmp("query-cpus-fast")
                        out["cpus"] = [{k: v for k, v in c.items() if k != "thread-id"} for c in cpus] if isinstance(cpus, list) else cpus
                        out["places"] = qmp("query-hotpluggable-cpus")
                        out["people"] = qmp("human-monitor-command", **{"command-line": "info numa"})
                        out["people, places"] = qmp("human-monitor-command", **{"command-line": "info hotpluggable-cpus"})
                        if "none" not in more:
                            t = s.accept()[0].makefile("rw")

                            def port(line):
                                t.write(line + "\n")
                                t.flush()
                                return t.readline().split()

                            for key, long in ((0xD, 8 * 24), (5, 2), (0xF, 2)):
                                port(f"outw 0x510 {key:#x}")
                                out[f"fw_cfg {key:#x}"] = "".join(f"{int(port('inb 0x511')[1], 16):02x}" for _ in range(long))
                except (json.JSONDecodeError, OSError):
                    out = {}
                p.kill()
                said = p.communicate(timeout=20)[1]
                return {**out, "said": [re.sub(r"^\S*qemu-system-\S+: |^oxhive-engine: ", "", l) for l in said.splitlines() if not l.startswith("[")]}
            finally:
                p.kill()


def main():
    to, *programs = sys.argv[1:]
    done = []
    for i, p in enumerate(programs):
        done.append({})
        for name, more in CASES.items():
            try:
                done[-1][name] = ask(p, more)
            except Exception as e:
                done[-1][name] = {"failed": f"{type(e).__name__}: {e}"}
        with open(os.path.join(to, f"{i}.json"), "w") as f:
            json.dump(done[-1], f, indent=1)
    if len(done) == 2:
        bad = [(n, k, done[0][n].get(k), done[1][n].get(k)) for n in CASES if "unsupported machine type" not in str(done[1][n]) for k in sorted(done[0][n].keys() | done[1][n].keys()) if done[0][n].get(k) != done[1][n].get(k)]
        for n, k, a, b in bad:
            print(f"{n}: {k}:\n    {str(a)[:600]}\n    {str(b)[:600]}")
        print(f"{len(CASES)} cases, {len(bad)} things are not the same")
        sys.exit(bool(bad))


if __name__ == "__main__":
    main()
