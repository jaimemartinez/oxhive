#!/usr/bin/env python3
"""How a QEMU lays out the state of each machine and device when it moves them, asked of the program that runs: states.py PROGRAMS FOLDER [ARCHITECTURE...]

What it writes at the end of its own stream, the description of all that went before, is what is kept: names, kinds, sizes and versions. See docs/engine-specs/stream.md.
For each qemu-system, FOLDER/NAME.states.json.xz has:
    declared    all that each type of device may have, also what is only sent sometimes (-dump-vmstate). Its sizes are those in memory, and it does not say the kinds
    layouts     each different layout that was seen: number -> name, version, fields and subsections
    boards      each machine, stopped before its first instruction; `ran NAME`, after some seconds of its firmware; `kvm NAME`, with KVM: a list of its sections
    devices     each device that starts in one of the boards of WITH: the sections that the board alone does not have, or has in another way
A section is [name, instance, version, layout, state], and state its bytes in hexadecimal, or how many there are if they are many."""
import concurrent.futures, glob, json, lzma, os, re, struct, sys, tempfile, threading, time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from answers import Asked, Wrong

MANY = 4096   # bytes of a state that is kept whole
LONG = 90     # seconds for one to be written
# Boards where the devices of an architecture are tried, in order.
WITH = {"x86_64": ["q35", "pc"], "i386": ["q35", "pc"], "aarch64": ["virt"], "arm": ["virt"], "riscv64": ["virt"], "riscv32": ["virt"], "loongarch64": ["virt"], "ppc64": ["pseries"], "ppc": ["g3beige"],
        "s390x": ["s390-ccw-virtio"], "sparc64": ["sun4u"], "hppa": ["B160L"], "alpha": ["clipper"], "mips64el": ["malta"], "sh4": ["r2d"], "m68k": ["virt"], "or1k": ["virt"]}
# What a device may ask for behind it, tried from the least.
BEHIND = [("", []), (",drive=d", ["-blockdev", "null-co,node-name=d,size=1048576,read-zeroes=on"]), (",netdev=n", ["-netdev", "hubport,id=n,hubid=0"]), (",chardev=c", ["-chardev", "null,id=c"]),
          (",memdev=m", ["-object", "memory-backend-ram,id=m,size=128M"]), (",rng=r", ["-object", "rng-random,id=r,filename=/dev/urandom"]), (",cryptodev=y", ["-object", "cryptodev-backend-builtin,id=y"]),
          (",audiodev=a", ["-audiodev", "none,id=a"])]
# The buses that a board alone does not have, and what some ask for by name: the same way, after the others. What stands behind is not counted as of the device.
DISK = ["-blockdev", "null-co,node-name=d,size=1048576,read-zeroes=on"]
USB, SCSI = ["-device", "qemu-xhci"], ["-device", "virtio-scsi-pci"]
BEHIND += [("", USB), (",drive=d", USB + DISK), (",netdev=n", USB + ["-netdev", "hubport,id=n,hubid=0"]), (",chardev=c", USB + ["-chardev", "null,id=c"]), (",audiodev=a", USB + ["-audiodev", "none,id=a"]),
           (",chardev=c", USB + ["-device", "usb-ccid", "-chardev", "null,id=c"]), ("", SCSI), (",drive=d", SCSI + DISK), (",drive=d", ["-device", "sdhci-pci"] + DISK), (",drive=d", ["-device", "nvme,serial=1"] + DISK),
           (",drive=d,serial=1", DISK), ("", ["-device", "intel-hda"]), (",audiodev=a", ["-device", "intel-hda", "-audiodev", "none,id=a"]), ("", ["-device", "virtio-serial-pci"]), (",chardev=c", ["-device", "virtio-serial-pci", "-chardev", "null,id=c"]),
           (",chassis_nr=1", []), (",bmc=b", ["-device", "ipmi-bmc-sim,id=b"]), (",memdev=m", ["-m", "256M,slots=2,maxmem=1G", "-object", "memory-backend-ram,id=m,size=128M"])]


def twice(pairs):
    """A list in the stream says the same names again for each of its elements: none is lost."""
    out = {}
    for k, v in pairs:
        n, name = 1, k
        while name in out:
            n += 1
            name = f"{k}#{n}"
        out[name] = v
    return out


def length(layout):
    """How many bytes a description says that there are."""
    n = sum(f["size"] * f.get("array_len", 1) for f in layout.get("fields", ()))
    return n + sum(6 + len(s["vmsd_name"].encode()) + length(s) for s in layout.get("subsections", ()))


def sections(data):
    """What the description at the end says, and the bytes of each section. A mark, the length in four bytes with the highest first, and the text up to the end."""
    at = data.rfind(b'{"configuration"')
    if at < 5 or data[at - 5] != 6 or struct.unpack(">I", data[at - 4:at])[0] != len(data) - at:
        raise Wrong("the description is not at the end")
    said = json.loads(data[at:], object_pairs_hook=twice)
    out, after = [], 0
    for d in said["devices"]:
        name, instance = d.pop("name"), d.pop("instance_id")
        head = bytes([len(name.encode())]) + name.encode() + struct.pack(">I", instance)
        size = length(d)
        # Memory has the same name in its first bytes only if somebody does it on purpose; the end is looked at too.
        begins = data.find(head, after)
        while begins >= 0:
            first = begins + len(head) + 4
            if data[first + size:first + size + 5] == b"\x7e" + data[begins - 4:begins] and data[begins - 5] == 4:
                break
            begins = data.find(head, begins + 1)
        if begins < 0:
            # What was written is not what is said: some kinds write more than they tell.
            out.append((name, instance, None, d, None))
            continue
        after = first + size
        out.append((name, instance, struct.unpack(">I", data[first - 4:first])[0], d, data[first:after]))
    return {k: v for k, v in said.items() if k != "devices"}, out


class Kept:
    """The layouts, each one once."""

    def __init__(self):
        self.of, self.all = {}, []

    def __call__(self, found):
        rows = []
        for name, instance, version, layout, state in found:
            key = json.dumps(layout, sort_keys=True)
            if key not in self.of:
                self.of[key] = len(self.all)
                self.all.append(layout)
            rows.append([name, instance, version, self.of[key], state if state is None else state.hex() if len(state) <= MANY else len(state)])
        return rows


def moved(program, args, run=0):
    """The stream of one machine, written to a file."""
    with tempfile.TemporaryDirectory() as at:
        q = Asked(program, *args)
        try:
            if run:
                q("cont")
                time.sleep(run)
                q("stop")
            q("migrate", uri=f"file:{at}/stream")
            until = time.monotonic() + LONG
            while True:
                now = q("query-migrate")
                if now.get("status") == "completed":
                    break
                if now.get("status") in ("failed", "cancelled"):
                    raise Wrong(now.get("error-desc", "it could not be moved"))
                if time.monotonic() > until:
                    raise Wrong("it did not get to its end in time")
                time.sleep(0.05)
        finally:
            q.end()
        with open(f"{at}/stream", "rb") as f:
            return sections(f.read())


def declared(program):
    with tempfile.TemporaryDirectory() as at:
        try:
            Asked(program, "-machine", "none", "-dump-vmstate", f"{at}/all").end()
        except Wrong:
            pass  # It ends as soon as it has written it.
        try:
            with open(f"{at}/all", encoding="utf-8") as f:
                return json.load(f, object_pairs_hook=twice)
        except (OSError, ValueError) as e:
            return {"wrong": type(e).__name__}


class Alone:
    """What a board has with each thing that can stand behind a device, without the device: asked once for each."""

    def __init__(self, program, board):
        self.program, self.board, self.had, self.lock = program, board, {}, threading.Lock()

    def __call__(self, behind):
        with self.lock:
            key = tuple(behind)
            if key not in self.had:
                _, found = moved(self.program, ["-machine", self.board, "-accel", "tcg", *behind])
                self.had[key] = {(f[0], f[1]): f[3] for f in found}
            return self.had[key]


def device(program, board, name, alone):
    """The first way in which it starts, and what it adds: the sections that were not there, and those that are now laid out in another way."""
    whys = []
    for more, behind in BEHIND:
        try:
            _, found = moved(program, ["-machine", board, "-accel", "tcg", *behind, "-device", f"{name}{more}"])
        except Wrong as e:
            whys.append(str(e).splitlines()[-1][-200:] if str(e) else "")
            continue
        except (ValueError, KeyError, struct.error) as e:
            whys.append(f"it was not understood: {type(e).__name__}")
            continue
        try:
            had = alone(behind)
        except Wrong as e:
            whys.append(f"what stands behind it: {e}"[:200])
            continue
        return [f for f in found if had.get((f[0], f[1])) != f[3]]
    return {"wrong": list(dict.fromkeys(whys))}


def whole(program, folder, pool):
    arch = os.path.basename(program)[len("qemu-system-"):]
    q = Asked(program, "-machine", "none")
    machines = [m["name"] for m in q("query-machines") if m["name"] != "none"]
    names = [t["name"] for t in q("qom-list-types", implements="device") if not t["name"].endswith("-cpu")]
    q.end()
    kept, out, bad = Kept(), {"declared": declared(program), "boards": {}, "devices": {}}, {}

    def one(job):
        title, args, run = job
        try:
            return title, moved(program, args, run)
        except (Wrong, ValueError, KeyError, struct.error) as e:
            return title, str(e) or type(e).__name__

    kvm = arch in ("x86_64", "i386") and os.access("/dev/kvm", os.W_OK)
    jobs = [(m, ["-machine", m, "-accel", "tcg"], 0) for m in machines]
    jobs += [(f"ran {m}", ["-machine", m, "-accel", "tcg"], 4) for m in machines if not re.search(r"\d\.\d+$", m)]
    jobs += [(f"kvm {m}", ["-machine", m, "-accel", "kvm"], 2) for m in machines if kvm and "microvm" not in m]
    for title, got in pool.map(one, jobs):
        if isinstance(got, str):
            bad[title] = got
            out["boards"][title] = {"wrong": got[-300:]}
        else:
            out["boards"][title] = {"first": got[0], "sections": kept(got[1])}
    for board in WITH.get(arch, []):
        alone = Alone(program, board)
        try:
            alone([])
        except Wrong:
            continue
        for name, found in zip(names, pool.map(lambda n: device(program, board, n, alone), names)):
            old = out["devices"].get(name)
            if isinstance(found, dict):
                out["devices"].setdefault(name, found)
            elif old is None or "wrong" in old:
                out["devices"][name] = {"board": board, "sections": kept(found)}
    out["layouts"] = kept.all
    with lzma.open(f"{folder}/{arch}.states.json.xz", "wt", encoding="utf-8") as f:
        json.dump(out, f, sort_keys=True)
    started = sum("wrong" not in d for d in out["devices"].values())
    lost = sum(s[4] is None for b in out["boards"].values() for s in b.get("sections", ()))
    print(f"{arch}: {len(out['declared'])} types declared; {len(jobs) - len(bad)} of {len(jobs)} boards written, {started} of {len(names)} devices, {len(kept.all)} layouts; {lost} sections whose bytes were not found", flush=True)
    for title, why in sorted(bad.items())[:40]:
        print(f"  {title}: {why.splitlines()[-1][:140] if why else ''}", flush=True)


def test():
    inside = {"vmsd_name": "a", "version": 1, "fields": [{"name": "x", "type": "uint8", "size": 1}, {"name": "y", "array_len": 2, "type": "uint16", "size": 2}], "subsections": [{"vmsd_name": "a/b", "version": 3, "fields": [{"name": "z", "type": "bool", "size": 1}]}]}
    text = json.dumps({"configuration": {}, "page_size": 4096, "devices": [{"name": "a", "instance_id": 0} | inside]}).encode()
    body = b"\x07\x00\x01\x00\x02" + b"\x05\x03a/b" + struct.pack(">I", 3) + b"\x01"
    data = b"QEVM...." + b"\x04" + struct.pack(">I", 9) + b"\x01a" + struct.pack(">II", 0, 1) + body + b"\x7e" + struct.pack(">I", 9) + b"\x00\x06" + struct.pack(">I", len(text)) + text
    first, found = sections(data)
    assert first["page_size"] == 4096 and found == [("a", 0, 1, inside, body)], found
    assert sections(data.replace(b"\x7e", b"\x7f"))[1][0][4] is None
    assert json.loads('{"a": 1, "a": 2}', object_pairs_hook=twice) == {"a": 1, "a#2": 2}
    keep = Kept()
    assert keep(found)[0][3] == keep(found)[0][3] == 0 and len(keep.all) == 1


def main():
    test()
    if len(sys.argv) < 3:
        sys.exit(__doc__)
    programs, folder, wanted = os.path.abspath(sys.argv[1]), sys.argv[2], sys.argv[3:]
    os.makedirs(folder, exist_ok=True)
    with concurrent.futures.ThreadPoolExecutor(os.cpu_count()) as pool:
        for p in sorted(glob.glob(f"{programs}/qemu-system-*")):
            if os.access(p, os.X_OK) and (not wanted or os.path.basename(p)[len("qemu-system-"):] in wanted):
                began = time.monotonic()
                try:
                    whole(p, folder, pool)
                except Wrong as e:
                    print(f"{os.path.basename(p)}: {e}", flush=True)
                print(f"  in {time.monotonic() - began:.0f} s", flush=True)


if __name__ == "__main__":
    main()
