#!/usr/bin/env python3
"""What the boards `virt` of a program that runs, QEMU's or ours, give to their guest: the tree of devices, every file of fw_cfg (the tables of ACPI and SMBIOS are there) and where the processors start.

    virt.py ask FOLDER PROGRAM...       each case of CASES that is of the architecture of the program, in FOLDER/ARCHITECTURE-CASE
    virt.py same THEIRS OURS            compares two folders byte by byte, but what is of chance. It ends with 1 if something is different

The processors do not run. Nothing is read of how a program is made: only what it gives."""
import concurrent.futures, os, re, socket, struct, subprocess, sys, tempfile
import pages

# Where fw_cfg is, and the memory in which the processors start.
RISCV, ARM = (0x10100000, 0x1000, 0x80), (0x9020000, 0, 0)
BARE = ["-nodefaults", "-bios", "none"]
RISCV_CASES = {
    "plain": ("virt", []), "tests": ("virt,aclint=on,aia=aplic-imsic", []), "aclint": ("virt,aclint=on", []), "aplic": ("virt,aia=aplic", []), "guests": ("virt,aia=aplic-imsic,aia-guests=3", ["-smp", "2"]), "noacpi": ("virt,acpi=off", []),
    "smp4": ("virt", ["-smp", "4"]), "iommu": ("virt,iommu-sys=on", []), "iommu-msi": ("virt,iommu-sys=on,aia=aplic-imsic", []), "m64": ("virt", ["-m", "64M"]), "m3g": ("virt", ["-m", "3G"]),
    "numa": ("virt", ["-m", "256M", "-smp", "4"] + [a for n in "01" for a in ("-object", f"memory-backend-ram,id=n{n},size=128M", "-numa", f"node,nodeid={n},memdev=n{n},cpus={int(n) * 2}-{int(n) * 2 + 1}")]),
    "numa-msi": ("virt,aclint=on,aia=aplic-imsic", ["-m", "256M", "-smp", "4"] + [a for n in "01" for a in ("-object", f"memory-backend-ram,id=n{n},size=128M", "-numa", f"node,nodeid={n},memdev=n{n},cpus={int(n) * 2}-{int(n) * 2 + 1}")]),
    "net": ("virt", ["-device", "virtio-net-pci", "-device", "virtio-rng-device", "-device", "virtio-rng-device"]), "serials": ("virt", ["-serial", "null", "-serial", "null"]),
}
ARM_CASES = {"plain": ("virt", ["-cpu", "max"]), "gic3": ("virt,gic-version=3", ["-cpu", "max"]), "smp4": ("virt,gic-version=3", ["-cpu", "max", "-smp", "4"]), "virt": ("virt,virtualization=on,secure=on,gic-version=3", ["-cpu", "max"]), "smmu": ("virt,iommu=smmuv3,gic-version=3", ["-cpu", "max"]), "a15": ("virt", ["-cpu", "cortex-a15"]), "noits": ("virt,its=off,gic-version=3", ["-cpu", "max"]), "nohigh": ("virt,highmem=off", ["-cpu", "max"])}
OF = {"riscv32": (RISCV, RISCV_CASES), "riscv64": (RISCV, RISCV_CASES), "arm": (ARM, ARM_CASES), "aarch64": (ARM, ARM_CASES)}


def architecture(program):
    return os.path.basename(program).removeprefix("qemu-system-")


class Tests:
    """The memory of a guest by the orders of the tests."""

    def __init__(self, m):
        self.m, self.little = m, m.ask("endianness") == "OK little"

    def read(self, at, size, each=1):
        return bytes(self.m.rd("readb", at + n * (each == 1)) for n in range(size))

    def choose(self, at, key):
        self.m.wr("writew", at, struct.unpack("<H", struct.pack(">H", key))[0] if self.little else key)


class Debugger:
    """The same by the door of a debugger, for a program that has no orders of the tests. Its addresses are those of the machine, and a register is read and written as by a processor."""

    def __init__(self, at):
        self.s, self.rest = socket.socket(socket.AF_UNIX), b""
        self.s.settimeout(pages.LIMIT)
        self.s.connect(at)
        assert self.ask("Qqemu.PhyMemMode:1") == "OK"

    def ask(self, text):
        self.s.sendall(f"${text}#{sum(text.encode()) & 0xff:02x}".encode())
        while not (found := re.search(rb"\$([^#]*)#..", self.rest, re.S)):
            new = self.s.recv(1 << 16)
            if not new:
                raise pages.Ended("the debugger closed")
            self.rest += new
        self.rest = self.rest[found.end():]
        self.s.sendall(b"+")
        return found[1].decode("latin-1")

    def read(self, at, size, each=1):
        out, most = b"", 0x400 if each == 1 else 1
        while len(out) < size:
            n = min(most, size - len(out))
            got = bytes.fromhex(self.ask(f"m{at + len(out) * (each == 1):x},{n:x}"))
            assert len(got) == n
            out += got
        return out

    def choose(self, at, key):
        assert self.ask(f"M{at:x},2:{key:04x}") == "OK"


def files(d, base):
    """All that fw_cfg has. Its letters come one by one from the same place."""
    def key(k, size):
        d.choose(base + 8, k)
        return d.read(base, size, 0)
    out = {f"key-{k:x}": key(k, 8) for k in (0, 1, 3, 5, 0xf, 0x8000)}
    count = struct.unpack(">I", key(0x19, 4))[0]
    list_ = [struct.unpack(">IHH56s", d.read(base, 64, 0)) for _ in range(min(count, 64))]
    for size, k, _, name in list_:
        out[name.rstrip(b"\0").decode()] = key(k, min(size, 0x20000))
    return out


def one(folder, program, name):
    a = architecture(program)
    (base, rom, rom_len), cases = OF[a]
    board, more = cases[name]
    at = os.path.join(folder, f"{a}-{name}")
    os.makedirs(at, exist_ok=True)
    has = "qtest" in subprocess.run([program, "-accel", "help"], stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, timeout=60, text=True).stdout
    accel = "qtest" if has else "tcg"
    said = subprocess.run([program, "-machine", f"{board},dumpdtb={at}/dtb", "-accel", accel, "-display", "none", *BARE, *more], stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, timeout=60)
    try:
        with tempfile.TemporaryDirectory() as here, pages.Machine("-machine", board, *BARE, *more, *([] if has else ["-S", "-gdb", f"unix:{here}/g,server=on,wait=off"]), program=program, accel=accel, qtest=has) as m:
            d = Tests(m) if has else Debugger(f"{here}/g")
            all_ = files(d, base)
            if rom_len:
                all_["start"] = d.read(rom, rom_len)
                to = struct.unpack("<Q", all_["start"][0x20:0x28])[0] & (0xffffffff if a == "riscv32" else (1 << 64) - 1)
                if to:
                    size = struct.unpack(">I", d.read(to + 4, 4))[0]
                    all_["dtb-seen"] = struct.pack("<Q", to) + d.read(to, min(size, 0x10000))
            for what in ("mtree", "qtree", "qom-tree"):
                all_["info-" + what] = m.ok("human-monitor-command", command_line="info " + what).replace("\r", "").encode()
            for path, data in all_.items():
                with open(os.path.join(at, path.replace("/", "_")), "wb") as f:
                    f.write(data)
        return f"{a}-{name}: {len(all_)} files"
    except (AssertionError, OSError, pages.Ended, struct.error) as e:
        return f"{a}-{name}: wrong: {e}; {said.stdout.decode(errors='replace')[-300:]}"


def ask(folder, programs):
    with concurrent.futures.ThreadPoolExecutor(os.cpu_count()) as pool:
        print(*pool.map(lambda c: one(folder, *c), [(p, c) for p in programs for c in OF[architecture(p)][1]]), sep="\n")


def without_chance(data):
    """The tree of devices with zeros in what is another one each time."""
    for name in (b"rng-seed", b"kaslr-seed"):
        at = 0
        strings = struct.unpack(">I", data[12:16])[0] if data[:4] == b"\xd0\x0d\xfe\xed" else 0
        where = data.find(name + b"\0", strings) - strings
        while strings and where >= 0:
            found = re.compile(re.escape(b"\0\0\0\x03") + b"(....)" + re.escape(struct.pack(">I", where)), re.S).search(data, at)
            if not found:
                break
            size = struct.unpack(">I", found[1])[0]
            data, at = data[:found.end()] + bytes(size) + data[found.end() + size:], found.end()
    return data


def same(theirs, ours):
    bad = 0
    for case in sorted(os.listdir(ours)):
        a, b = (sorted(n for n in os.listdir(os.path.join(f, case)) if not n.startswith("info-")) for f in (theirs, ours))
        wrong = [f"{n} is only in one" for n in set(a) ^ set(b)]
        for n in set(a) & set(b):
            x, y = (without_chance(open(os.path.join(f, case, n), "rb").read()) for f in (theirs, ours))
            if x != y:
                first = next((i for i, (p, q) in enumerate(zip(x, y)) if p != q), min(len(x), len(y)))
                wrong.append(f"{n}: {len(x)} and {len(y)} bytes, from {first:#x}: {x[first:first + 32].hex()} and {y[first:first + 32].hex()}")
        print(f"{'FAIL' if wrong else 'good'} {case}: {len(a)} files", *wrong, sep="\n    " if wrong else "")
        bad += bool(wrong)
    return bad


if __name__ == "__main__":
    if sys.argv[1] == "ask":
        ask(sys.argv[2], sys.argv[3:])
    else:
        sys.exit(bool(same(sys.argv[2], sys.argv[3])))
