#!/usr/bin/env python3
"""A machine with a TPM, in our engine and in Debian's QEMU: the firmware of Debian 13 finds it and measures what it starts, a Linux reads and adds to its registers, and writes in what it keeps; that has to be there after the machine starts again, and with another program.

    packaging/engine/tpm.py PROGRAM

It runs as root in a container that is thrown away (WHAT=tpm firmware.sh), with KVM and `swtpm`. It goes on after something that does not do what it should, and ends badly."""
import glob, hashlib, json, lzma, os, re, shutil, socket, subprocess, sys, tempfile, time
import firmware
from firmware import ok
from small import LINE, Machine, system

QEMU = "qemu-system-x86_64"
CODE, VARS = "/usr/share/OVMF/OVMF_CODE_4M.fd", "/usr/share/OVMF/OVMF_VARS_4M.fd"
KVM = ["-accel", "kvm", "-cpu", "host", "-m", "1024", "-smp", "2", "-nodefaults", "-display", "none", "-serial", "stdio"]

ASK = r"""t() { exec 3<>/dev/tpm0; printf "$1" >&3; dd bs=4096 count=1 <&3 2>/dev/null | hexdump -v -e '1/1 "%02x"'; exec 3>&-; echo; }"""
PASSWORD = bytes.fromhex("00000009" "40000009" "0000" "00" "0000")
OWNER, PLACE = bytes.fromhex("40000001"), bytes.fromhex("01500001")


def order(code, handles, body, password=True):
    inside = handles + (PASSWORD if password else b"") + body
    return bytes([0x80, 2 if password else 1]) + (10 + len(inside)).to_bytes(4, "big") + code.to_bytes(4, "big") + inside


EXTEND = order(0x182, (16).to_bytes(4, "big"), bytes.fromhex("00000001000b") + b"\x61" * 32)
# Eight bytes that its owner, who has no password, writes and reads.
DEFINE = order(0x12A, OWNER, bytes.fromhex("0000" "000e") + PLACE + bytes.fromhex("000b" "00060006" "0000" "0008"))
WRITE = order(0x137, OWNER + PLACE, bytes.fromhex("0008") + b"it stays" + bytes(2))
READ = order(0x14E, OWNER + PLACE, bytes.fromhex("0008" "0000"))


class Tpm:
    def __init__(self, at):
        self.at = at
        os.makedirs(at, exist_ok=True)
        self.start()

    def start(self):
        self.said = open(f"{self.at}/said", "ab")
        self.p = subprocess.Popen(["swtpm", "socket", "--tpm2", "--tpmstate", f"dir={self.at}", "--ctrl", f"type=unixio,path={self.at}/control"], stdout=self.said, stderr=self.said)
        for _ in range(500):
            if os.path.exists(f"{self.at}/control"):
                return
            time.sleep(0.01)
        sys.exit("swtpm does not begin: " + open(f"{self.at}/said").read())

    def end(self):
        self.p.kill()
        self.p.wait()


def with_modules(at, first, wanted=("tpm_crb", "tpm_tis", "qemu_fw_cfg"), more_of=lambda folder: None):
    """Those drivers, with those that they need, in the first disk, if they are apart in this kernel. `more_of` puts there what else is wanted."""
    all = {os.path.basename(p).split(".ko")[0].replace("-", "_"): p for p in glob.glob(f"{at}/k/**/*.ko*", recursive=True)}
    order, data = [], {}
    def need(n):
        if n in order or n not in all:
            return
        with open(all[n], "rb") as f:
            data[n] = f.read()
        if all[n].endswith(".xz"):
            data[n] = lzma.decompress(data[n])
        for d in filter(None, re.search(rb"\0depends=([^\0]*)\0", data[n])[1].decode().split(",")):
            need(d.replace("-", "_"))
        order.append(n)
    for n in wanted:
        need(n)
    print("modules:", *order)
    more = f"{at}/more"
    os.makedirs(f"{more}/m")
    for i, n in enumerate(order):
        with open(f"{more}/m/{i:02}-{n}.ko", "wb") as f:
            f.write(data[n])
    more_of(more)
    subprocess.run(f"find . | cpio -o -H newc --quiet >{at}/disk2", shell=True, cwd=more, check=True)
    with open(f"{at}/both", "wb") as out:
        for f in (first, f"{at}/disk2"):
            out.write(open(f, "rb").read())
    return f"{at}/both"


def look(m):
    """What a guest that has just started sees of its TPM."""
    ms, _ = m.until(b"= up", 120)
    said = m.inside("for f in /m/*.ko; do insmod $f; done 2>&1; sleep 1; mount -t securityfs s /sys/kernel/security; dmesg | grep -iE 'tpm|mor|TCG'")
    version = m.inside("cat /sys/class/tpm/tpm0/tpm_version_major").strip()
    registers = m.inside("for n in $(seq 0 23); do cat /sys/class/tpm/tpm0/pcr-sha256/$n; done").split()
    log = m.inside("wc -c </sys/kernel/security/tpm0/binary_bios_measurements").strip()
    m.inside(ASK)
    return ms, said, version, registers, log


KINDS = {1: "POST_CODE", 3: "NO_ACTION", 4: "SEPARATOR", 5: "ACTION", 8: "S_CRTM_VERSION", 9: "CPU_MICROCODE", 0xA: "PLATFORM_CONFIG_FLAGS", 0xB: "TABLE_OF_DEVICES", 0xD: "IPL", 0x80000001: "EFI_VARIABLE_DRIVER_CONFIG",
         0x80000002: "EFI_VARIABLE_BOOT", 0x80000003: "EFI_BOOT_SERVICES_APPLICATION", 0x80000006: "EFI_GPT_EVENT", 0x80000007: "EFI_ACTION", 0x80000008: "EFI_PLATFORM_FIRMWARE_BLOB", 0x80000009: "EFI_HANDOFF_TABLES",
         0x8000000A: "EFI_PLATFORM_FIRMWARE_BLOB2", 0x8000000B: "EFI_HANDOFF_TABLES2", 0x8000000C: "EFI_VARIABLE_BOOT2"}


def named(kind, data):
    """What an event is of, in a word: the name of its variable, or its text."""
    if "VARIABLE" in kind and len(data) >= 32:
        n = int.from_bytes(data[16:24], "little")
        return data[32:32 + 2 * n].decode("utf-16-le", "replace")
    text = data[1:1 + data[0]] if data and ("BLOB2" in kind or "TABLES2" in kind) else data
    return re.sub(r"[^ -~]+", ".", text.decode("latin-1").replace("\0", ""))[:60]


def events(log):
    """Those of the log of the firmware: register, kind, its SHA-256, and its bytes. The first one says how the others are."""
    number = lambda at, n: int.from_bytes(log[at:at + n], "little")
    at = 32 + number(28, 4)
    head = log[32:at]
    sizes = {int.from_bytes(head[28 + 4 * n:30 + 4 * n], "little"): int.from_bytes(head[30 + 4 * n:32 + 4 * n], "little") for n in range(int.from_bytes(head[24:28], "little"))}
    all = []
    while at + 12 <= len(log):
        register, kind, many = (number(at + 4 * n, 4) for n in range(3))
        at += 12
        digests = {}
        for _ in range(many):
            of = number(at, 2)
            digests[of] = log[at + 2:at + 2 + sizes[of]]
            at += 2 + sizes[of]
        n = number(at, 4)
        all.append((register, KINDS.get(kind, hex(kind)), digests.get(11, b"").hex(), log[at + 4:at + 4 + n]))
        at += 4 + n
    return all


def replay(all, register):
    """What the register has if nobody else added to it."""
    now = bytes(32)
    for r, kind, digest, _ in all:
        if r == register and kind != "NO_ACTION":
            now = hashlib.sha256(now + bytes.fromhex(digest)).digest()
    return now.hex()


def measured(m, name, registers):
    """The log, that has to give the registers, and what the kernel begins its own register with."""
    all = events(bytes.fromhex(m.inside("hexdump -v -e '1/1 \"%02x\"' /sys/kernel/security/tpm0/binary_bios_measurements; echo").strip()))
    good = [n for n in range(8) if replay(all, n) == registers[n].lower()]
    ok(good == list(range(8)), f"{name}: its log gives the registers {good}, with {len(all)} events")
    own = m.inside("cat /sys/kernel/security/ima/ascii_runtime_measurements").strip().split("\n")
    # OVMF adds up what the program gives it for the tables: which is which.
    for f in ("table-loader", "acpi/rsdp", "acpi/tables", "tpm/log"):
        said = m.inside(f"sha256sum /sys/firmware/qemu_fw_cfg/by_name/etc/{f}/raw").split()
        at = [n for n, e in enumerate(e for e in all if e[0] == 1) if said and e[2] == said[0]]
        print(f"      etc/{f}: {said[0] if said else 'it is not there'}, the events {at} of register 1", flush=True)
    first = hashlib.sha256(b"".join(bytes.fromhex(r) for r in registers[:10])).hexdigest()
    ok(len(own) == 1 and first in own[0] and "boot_aggregate" in own[0], f"{name}: register 10 has one thing, the sum of the registers 0 to 9: {own}")
    return all


def tables(m):
    """The ACPI tables as the guest has them, by their name."""
    names = m.inside("cd /sys/firmware/acpi/tables && for t in *; do [ -f $t ] && echo $t; done; cd /").split()
    return {n: bytes.fromhex(m.inside(f"hexdump -v -e '1/1 \"%02x\"' /sys/firmware/acpi/tables/{n}; echo").strip()) for n in names}


def other_tables(a, b):
    """Those that are not the same in both, whole: whoever writes them sees there what is another thing."""
    for n in sorted({*a, *b}):
        x, y = a.get(n), b.get(n)
        if x == y:
            print(f"      table {n}: the same, {len(x)} bytes")
            continue
        print(f"      table {n}: ours has {len(x or b'')} bytes and QEMU's {len(y or b'')}; the first other one is {next((i for i, (p, q) in enumerate(zip(x or b'', y or b'')) if p != q), None)}")
        for who, t in (("ours", x), ("qemu", y)):
            print(f"        {who}: {(t or b'').hex()}")
    sys.stdout.flush()


def compared(a, b):
    """The events that are not the same in two logs."""
    for n in range(16):
        one, two = ([(k, d, named(k, e), e) for r, k, d, e in x if r == n] for x in (a, b))
        if [x[1] for x in one] == [x[1] for x in two]:
            continue
        print(f"      register {n}: {len(one)} events, and in QEMU {len(two)}")
        for i in range(max(len(one), len(two))):
            x, y = (one[i] if i < len(one) else None), (two[i] if i < len(two) else None)
            if x is None or y is None or x[1] != y[1]:
                for who, e in (("ours", x), ("qemu", y)):
                    print(f"        {i} {who}: " + (f"{e[0]} {e[2]!r} {e[1]} {e[3][:400].hex()}" if e else "nothing"))
    sys.stdout.flush()


PLACE_OF_MARK, MARK = 0x30000000, "it-was-here-before"


def cleared(m, name):
    """The guest leaves a mark in memory that nobody uses, and starts again: first as it is, and then having asked that its memory be cleared."""
    read = f"dd if=/dev/mem bs=1 skip={PLACE_OF_MARK} count={len(MARK)} 2>/dev/null | hexdump -v -e '1/1 \"%02x\"'; echo"
    write = f"echo -n {MARK} | dd of=/dev/mem bs=1 seek={PLACE_OF_MARK} conv=notrunc 2>&1 | tail -1"
    got = []
    for order in ("", f"printf '\\001' | dd of=/dev/mem bs=1 seek={0xfed45000 + 0x15a} conv=notrunc 2>&1 | tail -1"):
        said = m.inside(write), m.inside(read).strip(), order and m.inside(order)
        if order:
            # Linux does not write above the memory by `dd`, which copies nothing and does not say it; `devmem` does. What each one answers is written down.
            at = f"0x{0xfed45000 + 0x15a:x}"
            print(f"      {name}: dd answers {said[2].strip()!r}, and it reads {m.inside(f'devmem {at} 8').strip()!r}", flush=True)
            print(f"      {name}: devmem answers {m.inside(f'devmem {at} 8 1').strip()!r}, and it reads {m.inside(f'devmem {at} 8').strip()!r}", flush=True)
        if said[1] != MARK.encode().hex():
            ok(False, f"{name}: the mark is not written: {said}")
            return
        m.type("reboot -f")
        look(m)
        got.append(m.inside(read).strip())
    ok(got[0] == MARK.encode().hex(), f"{name}: its memory is as it was after starting again: {got[0]}")
    ok(got[1] == "00" * len(MARK), f"{name}: and it is cleared if the guest asked for it: {got[1]}")


def ask(m, what):
    return m.inside("t '" + "".join(f"\\{b:03o}" for b in what) + "'").strip()


# Ours goes with all that it can deny itself: also when it calls another swtpm, long after its start.
SHUT = ["-sandbox", "on,obsolete=deny,elevateprivileges=deny,spawn=deny,resourcecontrol=deny"]


def begins(program, at, name, args, tpm, more=""):
    variables = f"{at}/{name}.vars"
    args = args if program == QEMU else [*args, *SHUT]
    if not os.path.exists(variables):
        shutil.copy(VARS, variables)
    return Machine([program, *args, *KVM, "-drive", f"if=pflash,unit=0,format=raw,readonly=on,file={CODE}", "-drive", f"if=pflash,unit=1,format=raw,file={variables}",
                    "-chardev", f"socket,id=c,path={tpm.at}/control{more}", "-tpmdev", "emulator,id=t,chardev=c", "-qmp", f"unix:{at}/{name}.qmp,server=on,wait=off"])


class Orders:
    def __init__(self, path):
        self.s = socket.socket(socket.AF_UNIX)
        self.s.settimeout(60)
        for _ in range(500):
            try:
                self.s.connect(path)
                break
            except OSError:
                time.sleep(0.01)
        self.f = self.s.makefile("rw")
        self.f.readline()
        self("qmp_capabilities")

    def __call__(self, what, **about):
        self.f.write(json.dumps({"execute": what, "arguments": about}) + "\n")
        self.f.flush()
        while True:
            said = json.loads(self.f.readline())
            if "return" in said or "error" in said:
                return said.get("return", said)


def moves(program, at, name, args, m, registers):
    """To another program with another swtpm, that has nothing of the first one but what came in the file."""
    before = ask(m, EXTEND), m.inside("cat /sys/class/tpm/tpm0/pcr-sha256/16").strip()
    orders, file = Orders(f"{at}/{name}.qmp"), f"{at}/{name}.machine"
    orders("migrate", uri=f"file:{file}")
    for _ in range(600):
        now = orders("query-migrate")
        if now.get("status") in ("completed", "failed") or "error" in now:
            break
        time.sleep(0.05)
    if not ok(now.get("status") == "completed", f"{name}: given to a file: {now}"):
        return None
    orders("quit")
    m.p.wait(20)
    other = Tpm(f"{at}/{name}-other")
    n = begins(program, at, name, [*args, "-incoming", f"file:{file}"], other, ",reconnect=1")
    # What is typed before the state has come would be for the serial port that there was before it.
    orders, began = Orders(f"{at}/{name}.qmp"), time.monotonic()
    while (now := orders("query-status")).get("status") != "running" and time.monotonic() < began + 30:
        time.sleep(0.02)
    if not ok(now.get("status") == "running", f"{name}: it runs in the other one after {time.monotonic() - began:.2f} s: {now}, {orders('query-migrate')}"):
        n.p.kill()
        print(n.said)
        return None
    n.type("")
    after = n.inside("cat /sys/class/tpm/tpm0/pcr-sha256/16").strip()
    again = n.inside("for n in $(seq 0 15); do cat /sys/class/tpm/tpm0/pcr-sha256/$n; done").split()
    kept = b"it stays".hex() in ask(n, READ)
    ok(after == before[1] and int(after or "0", 16) != 0, f"{name}: after the move register 16 is the same: {after}")
    ok(again == registers[:16] and kept, f"{name}: and so are the others, and what it keeps")
    ok(ask(n, EXTEND)[12:20] == "00000000" and n.inside("cat /sys/class/tpm/tpm0/pcr-sha256/16").strip() != after, f"{name}: and the guest goes on adding to it")
    os.unlink(file)
    return n, other


def ends(m, text="it ended"):
    m.p.stdin.close()
    m.p.terminate()
    try:
        code = m.p.wait(20)
    except subprocess.TimeoutExpired:
        m.p.kill()
        code = "nothing in 20 s"
    return ok(code == 0, f"{text}, with {code}")


def one(program, who, at, machine, device, kernel, disk):
    name = f"{who}-{machine}-{device}"
    tpm = Tpm(f"{at}/{name}")
    args = ["-machine", machine, "-device", f"{device},tpmdev=t", "-kernel", kernel, "-initrd", disk, "-append", LINE.replace(" panic=1", "") + f" iomem=relaxed memmap=1M${PLACE_OF_MARK:#x}"]
    m = begins(program, at, name, args, tpm)
    ms, said, version, registers, log = look(m)
    ok(version == "2", f"{name}: Linux up after {ms:.0f} ms, and it sees a TPM of version {version!r}")
    print(*said.split("\n"), sep="\n      ")
    if len(registers) != 24:
        ok(False, f"{name}: its registers: {registers}")
        return None
    full = [n for n in range(8) if int(registers[n], 16)]
    ok(len(full) == 8 and log.isdigit() and int(log) > 0, f"{name}: the firmware measured in the registers {full}, with a log of {log} bytes")
    events_of = measured(m, name, registers)
    has = tables(m)
    got = ask(m, EXTEND)
    now = m.inside("cat /sys/class/tpm/tpm0/pcr-sha256/16").strip().lower()
    ok(now == hashlib.sha256(bytes(32) + b"\x61" * 32).hexdigest(), f"{name}: added to register 16: {got} {now}")
    wrote = [ask(m, o) for o in (DEFINE, WRITE, READ)]
    ok(b"it stays".hex() in wrote[2], f"{name}: written in what it keeps: {wrote}")
    m.type("reboot -f")
    ms, _, version, again, _ = look(m)
    ok(version == "2" and again == registers, f"{name}: after starting again the registers are those of the first start; others: {[n for n, (a, b) in enumerate(zip(registers, again)) if a != b]}")
    ok(b"it stays".hex() in ask(m, READ), f"{name}: and what it keeps is there")
    cleared(m, name)
    ends(m)
    time.sleep(0.5)
    ok(tpm.p.poll() is not None, f"{name}: swtpm was told to end: {tpm.p.poll()}")
    tpm.end()
    # Another program and another swtpm, with the same files.
    tpm.start()
    m = begins(program, at, name, args, tpm, ",reconnect=1" if who == "ours" else "")
    _, _, _, third, _ = look(m)
    ok(third == registers and b"it stays".hex() in ask(m, READ), f"{name}: the same in another process")
    if who == "ours":
        moved = moves(program, at, name, args, m, registers)
        tpm.end()
        if not moved:
            return registers, events_of, has
        m, tpm = moved
        tpm.end()
        got = ask(m, READ)
        ok(m.inside("echo alive").strip() == "alive", f"{name}: swtpm was killed, and the guest goes on; its answer: {got!r}")
        os.unlink(f"{tpm.at}/control")
        tpm.start()
        m.type("reboot -f")
        _, _, version, fourth, _ = look(m)
        ok(version == "2" and fourth == registers and b"it stays".hex() in ask(m, READ), f"{name}: another swtpm, and the guest that starts again has its TPM")
    ends(m)
    tpm.end()
    return registers, events_of, has


def main():
    program = sys.argv[1]
    at = tempfile.mkdtemp(dir="/dev/shm")
    kernel, disk = system(at)
    disk = with_modules(at, disk)
    for machine in ("q35", "pc"):
        for device in ("tpm-crb", "tpm-tis"):
            got = {}
            for who, bin in (("qemu", QEMU), ("ours", program)):
                try:
                    got[who] = one(bin, who, at, machine, device, kernel, disk)
                except SystemExit as e:
                    ok(False, f"{who} {machine} {device}: {e}")
            if got.get("ours") and got.get("qemu"):
                # The first ones have the tables and the variables too, which are not the same in both.
                print(f"   {machine} {device}: registers that are not as in QEMU:", [n for n, (a, b) in enumerate(zip(got["ours"][0], got["qemu"][0])) if a != b], flush=True)
                compared(got["ours"][1], got["qemu"][1])
                other_tables(got["ours"][2], got["qemu"][2])
    sys.exit(firmware.bad and f"{firmware.bad} did not do what they should")


if __name__ == "__main__":
    main()
