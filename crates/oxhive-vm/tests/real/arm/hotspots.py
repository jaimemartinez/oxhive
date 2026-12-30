#!/usr/bin/env python3
"""Where the time goes in QEMU while an ARM machine works.

    sudo python3 hotspots.py DIR QEMU WORK ...    after `trial.py prepare DIR`

WORK is one of work.c, or sha256, aes-128-gcm, start (from nothing until the first process), compile (the
first time, everything still to be translated), compile-again, and iso (the ISO of Alpine with its UEFI
until it asks who is there, told by stages: how much each took and how much of it was work). QEMU has to be a build with its symbols.

perf looks at the processors of the guest about 2,000 times in a second. What it finds in the C code of
QEMU is put in groups by source file; what it finds in translated code is disassembled, to tell the
search for addresses from the work itself. A sample may fall one instruction late: read the shares of
translated code as about right, not exact.
"""
import bisect, collections, os, re, select, shutil, signal, socket, subprocess, sys, tempfile, time, traceback
import capstone
import trial

SECONDS, FREQUENCY = 12, 1999
WARM = 3
STAGES = [("GRUB", r"GRUB"), ("Linux", r"EFI stub|Booting Linux|Linux version"), ("its services", r"OpenRC|Starting "), ("the end", r"login:")]
MD = capstone.Cs(capstone.CS_ARCH_X86, capstone.CS_MODE_64)

# The first that matches the function or its file. The order matters.
GROUPS = [
    ("flushes of the address cache", r"\btlb_flush|flush_all_helper|tlb_mmu_flush|tlb_reset|tlbi", None),
    ("search of the next block", r"lookup_tb_ptr|tb_lookup|tb_htable|tb_jmp_cache|cpu_exec|cpu_tb_exec|cpu_get_tb_cpu_state|qht_lookup", None),
    ("translation", None, r"(?<!accel)(?<!arm)/tcg/|^tcg/|accel/tcg/(translat|tb-)|target/arm/tcg/(translate|gengvec)|decode-|util/(qht|interval|qtree)|disas"),
    ("addresses: misses and page tables", None, r"accel/tcg/(cputlb|ldst|atomic)|target/arm/ptw|target/arm/tcg/tlb_helper|system/(physmem|memory)"),
    ("crypto", r"crypto|aes(enc|dec)|sha(1|256|512)|pmull|clmul", r"crypto/|crypto_helper"),
    ("float", r"float(16|32|64|128)|vfp|fma|muladd|soft_f|gvec_f|gvec_rf|do_fml", r"fpu/|vfp_helper|vfp_fpscr"),
    ("vector, not float", None, r"vec_helper|tcg-runtime-gvec|neon_helper"),
    ("exceptions and system registers", None, r"target/arm/|hw/intc/|hw/core/cpu"),
    ("rest of the loop and devices", None, r""),
]


def group_of(function, path):
    for name, f, p in GROUPS:
        if (f and re.search(f, function)) or (p is not None and re.search(p, path)):
            return name


def disassemble(code, at):
    return list(MD.disasm(code, at))


def kinds(ins):
    """What each host instruction of the translation of one guest instruction is for."""
    out = [None] * len(ins)
    text = [f"{i.mnemonic} {i.op_str}" for i in ins]

    def mark(a, b, kind):
        for k in range(max(a, 0), min(b, len(ins))):
            out[k] = out[k] or kind
    for i, t in enumerate(text):
        # and L0, [env - mask]; add L0, [env - table]; ... cmp; jne; add L0, [L0 + addend]
        if t.startswith("and ") and "[rbp - " in t and i + 1 < len(ins) and text[i + 1].startswith("add ") and "[rbp - " in text[i + 1]:
            first = i - 1 if i and text[i - 1].startswith("shr") else i
            if first and first < i and text[first - 1].startswith("mov") and "[" not in text[first - 1]:
                first -= 1
            end = next((k for k in range(i, min(i + 12, len(ins))) if ins[k].mnemonic == "jne"), i + 6) + 1
            if end < len(ins) and re.match(r"(add|mov) r\w+, qword ptr \[", text[end]):
                end += 1
            mark(first, end, "search of the address")
            mark(end, end + 1, "the load or store itself")
        elif re.match(r"(mov|cmp) .*\[rbp - ", t):
            jump = next((k for k in range(i, min(i + 3, len(ins))) if ins[k].mnemonic in ("jl", "js", "jne")), None)
            if jump is not None:
                mark(i, jump + 1, "check for interrupts")
        elif t.startswith("call"):
            first = i
            while first and re.match(r"(mov|movabs|lea|xor) (rdi|edi|rsi|esi|rdx|edx|rcx|ecx|r8d?|r9d?),", text[first - 1]):
                first -= 1
            mark(first, i + 1, "calls to C with their arguments")
    for i, t in enumerate(text):
        if not out[i]:
            out[i] = ("jumps" if t.startswith("j") else "guest registers in memory" if "[rbp" in t else
                      "vector work" if "mm" in t else "other work")
    return out


def monitor(path, line, last):
    """Asks and waits for the last thing that the answer has."""
    with socket.socket(socket.AF_UNIX) as s:
        s.settimeout(20)
        for left in range(50, -1, -1):  # At the start it may not be there yet.
            try:
                s.connect(path)
                break
            except OSError:
                if not left:
                    raise
                time.sleep(0.1)
        s.sendall(line.encode() + b"\n")
        text = ""
        while not re.search(last, text):
            more = s.recv(65536)
            if not more:
                raise SystemExit("FAILED: the monitor closed")
            text += more.decode(errors="replace").replace("\r", "")
        return text


def counts(path):
    text = monitor(path, "info jit", r"TLB elided flushes\s+\d+\s")
    return {k.strip(): int(v) for k, v in re.findall(r"^((?:TB|TLB)[\w ]+?)\s+(\d+)\b", text, re.M)}


class Guest:
    def __init__(self, cmd):
        self.p = subprocess.Popen(cmd, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
        self.text, self.heard = "", []  # And how much there was at each moment.

    def wait(self, what, limit):
        end = time.time() + limit
        while what not in self.text:
            left = end - time.time()
            if left <= 0:
                return False
            if select.select([self.p.stdout], [], [], left)[0]:
                more = os.read(self.p.stdout.fileno(), 65536)
                if not more:
                    raise SystemExit("FAILED: the machine ended: " + self.text[-2000:])
                self.text += more.decode(errors="replace").replace("\r", "")
                self.heard.append((time.monotonic(), len(self.text)))
        return True


def switches(pid):
    """How many times each thread has waited for something."""
    out = collections.Counter()
    for t in os.listdir(f"/proc/{pid}/task"):
        try:
            name = open(f"/proc/{pid}/task/{t}/comm").read().strip()
            out[name] += int(re.search(r"^voluntary_ctxt_switches:\s+(\d+)", open(f"/proc/{pid}/task/{t}/status").read(), re.M)[1])
        except OSError:  # It has just ended.
            pass
    return out


def record(qemu, work, dir):
    v = {**trial.BASE, "qemu": qemu, "cpu": trial.CANDIDATE, "sets": f"profile:{work}", "how": "iso" if work == "iso" else "guest"}
    trial.SECONDS = SECONDS + WARM + 4
    cmd, mon = trial.command(v), f"{dir}/monitor"
    cmd[cmd.index("-monitor") + 1] = f"unix:{mon},server=on,wait=off"
    whole = work in ("start", "compile", "iso")  # From its beginning to its end.
    off = work in ("start", "iso")  # Not even switched on until perf looks.
    g = Guest(cmd + ["-perfmap", "-name", "guest,debug-threads=on"] + ["-S"] * off)
    pid = g.p.pid
    perf, seconds = None, []
    try:
        if not off:
            if not g.wait("WORKING", 120):
                raise SystemExit("FAILED: the work never began: " + g.text[-2000:])
            time.sleep(0 if whole else WARM)
        before, began, waits = counts(mon), time.monotonic(), switches(pid)
        perf = subprocess.Popen(["perf", "record", "-q", "-k", "CLOCK_MONOTONIC", "-e", "cpu-clock", "-F", str(FREQUENCY), "-p", str(pid), "-o", f"{dir}/perf.data"])
        if off:
            time.sleep(2)
            began = time.monotonic()
            monitor(mon, "cont\ninfo status", r"VM status: running")
        if whole:
            what = {"start": "READY", "iso": "login:"}.get(work, "DONE")
            end = time.monotonic() + 180
            while not g.wait(what, 1) and time.monotonic() < end:
                if work == "iso":
                    seconds.append((time.monotonic(), counts(mon)))
            if what not in g.text:
                raise SystemExit(f"FAILED: {what} never came: " + g.text[-2000:])
        else:
            g.wait("DONE", SECONDS)
        perf.send_signal(signal.SIGINT)
        perf.wait(60)
        took, after = time.monotonic() - began, counts(mon)
        waits = switches(pid) - waits
        if work != "iso":
            g.wait("DONE", 120)
        os.kill(pid, signal.SIGSTOP)
        maps = open(f"/proc/{pid}/maps").read()
        code = {}
        with open(f"/proc/{pid}/mem", "rb", 0) as m:
            for a, b in re.findall(r"^(\w+)-(\w+) rwxp", maps, re.M):
                a, b = int(a, 16), int(b, 16)
                for at in range(a, b, 1 << 20):
                    piece = os.pread(m.fileno(), min(1 << 20, b - at), at)
                    if piece.strip(b"\0"):
                        code[at] = piece
        os.kill(pid, signal.SIGCONT)
        g.p.terminate()  # An ordered end, which writes the rest of the map.
        g.p.wait(60)
    finally:
        for p in (perf, g.p):
            if p and p.poll() is None:
                p.kill()
                p.wait()
    shutil.move(f"/tmp/perf-{pid}.map", f"{dir}/map")
    said = " / ".join(l for l in g.text.split("\n") if l.startswith("R "))
    return maps, code, before, after, took, said, waits, began, g.text, g.heard, seconds


def stages_of(text, heard, began):
    """When each stage ended: the moment that its first words arrived. Those not found, or out of order, are left out."""
    out, last = [], began
    for name, what in STAGES:
        m = re.search(what, text)
        t = next((t for t, n in heard if m and n >= m.end()), None)
        if t is not None and t > last:
            out.append((name, t))
            last = t
    return out


def show_stages(stages, began, guest, groups):
    """GROUPS has the one of each sample of GUEST. A hundredth of a second is of waiting if no processor has worked in it."""
    print("\n| until | seconds | nobody works | one | more | seconds of work | where |\n|---|---|---|---|---|---|---|")
    first = began
    for name, end in stages:
        part, busy = collections.Counter(), collections.Counter()
        for s, group in zip(guest, groups):
            if first < s[4] <= end:
                part[group] += 1
                busy[int((s[4] - first) * 100), s[0]] += 1
        # One sample alone is the clock of an idle guest.
        many = collections.Counter(slot for (slot, _), n in busy.items() if n > 1)
        one, more = (sum(1 for n in many.values() if f(n)) / 100 for f in (lambda n: n == 1, lambda n: n > 1))
        work = sum(part.values())
        print(f"| {name} | {end - first:.1f} | {max(end - first - one - more, 0):.1f} | {one:.1f} | {more:.1f} | {work / FREQUENCY:.1f} | "
              + ", ".join(f"{k} {100 * v / work:.0f}%" for k, v in part.most_common(8)) + " |")
        first = end


def show_seconds(seconds, began, guest, groups, whose):
    """The same by seconds. WHOSE has the kind of code of each sample that was in translated code."""
    print("\n| second | of work | blocks | invalidated | partial flushes | where | whose code |\n|---|---|---|---|---|---|---|")
    last, old = began, {}
    for t, now in seconds:
        part, who = collections.Counter(), collections.Counter()
        for s, group, w in zip(guest, groups, whose):
            if last < s[4] <= t:
                part[group.replace("C: ", "")] += 1
                who[w] += w is not None
        work = sum(part.values()) or 1
        print(f"| {t - began:.1f} | {sum(part.values()) / FREQUENCY:.2f} | " + " | ".join(f"{now.get(k, 0) - old.get(k, 0):,}" for k in ("TB count", "TB invalidate count", "TLB partial flushes"))
              + " | " + ", ".join(f"{k} {100 * v / work:.0f}%" for k, v in part.most_common(5)) + " | " + ", ".join(f"{k} {100 * v / work:.0f}%" for k, v in who.most_common(3) if k) + " |")
        last, old = t, now


def show_text(text, heard, began):
    """Each line with the moment of its first letter: it comes in pieces of any size."""
    print("\nWhat the machine said, and when:")
    ends, at = [n for _, n in heard], 0
    for l in text.split("\n"):
        k = bisect.bisect_right(ends, at)
        clean = " ".join(re.sub(r"\x1b\[[0-9;?=]*[A-Za-z]|\x1b.|[^\x20-\x7e]", " ", l).split())
        if clean and k < len(heard):
            print(f"  {heard[k][0] - began:6.2f}  {clean[:150]}")
        at += len(l) + 1


def samples(dir):
    text = subprocess.run(["perf", "script", "-i", f"{dir}/perf.data", "-F", "comm,tid,time,ip,sym,dso"], stdout=subprocess.PIPE, text=True, errors="replace", check=True).stdout
    out = []
    for l in text.split("\n"):
        m = re.match(r"\s*(.*?)\s+\d+\s+(\d+\.\d+):\s+([0-9a-f]+) (.*) \((.*)\)\s*$", l)
        if m:
            out.append((m[1], int(m[3], 16), m[4], m[5], float(m[2])))
    if len(out) < 500:
        raise SystemExit(f"FAILED: only {len(out)} samples:\n{text[:2000]}")
    return out


def native(qemu, maps, ips):
    """Function and file of each address in the program of QEMU: the function that is not inlined, and the innermost."""
    real = os.path.realpath(qemu)
    load = [[int(x, 16) for x in m] for m in re.findall(r"LOAD\s+(0x\w+)\s+(0x\w+)\s+0x\w+\s+(0x\w+)", subprocess.run(["readelf", "-lW", real], stdout=subprocess.PIPE, text=True, check=True).stdout)]
    where = {}
    for a, b, off in re.findall(rf"^(\w+)-(\w+) r-xp (\w+) .*{re.escape(real)}$", maps, re.M):
        a, b, off = int(a, 16), int(b, 16), int(off, 16)
        for ip in ips:
            if a <= ip < b:
                at = ip - a + off
                where[ip] = next((at - o + v for o, v, size in load if o <= at < o + size), None)
    where = {k: v for k, v in where.items() if v is not None}
    order = sorted(set(where.values()))
    if not order:
        raise SystemExit("FAILED: nothing found in the program of QEMU")
    text = subprocess.run(["addr2line", "-a", "-f", "-i", "-e", real], input="\n".join(map(hex, order)), stdout=subprocess.PIPE, text=True, check=True).stdout
    found, now = {}, None
    for l in text.split("\n"):
        if re.fullmatch(r"0x[0-9a-f]+", l):
            now = found.setdefault(int(l, 16), [])
        elif l:
            now.append(l)
    return {ip: (found[v][-2], found[v][-1].split(":")[0], found[v][0]) for ip, v in where.items() if len(found.get(v, [])) > 1}


def translated(dir, code, ips):
    """For each address in translated code: the kind of its instruction and the guest instruction it belongs to."""
    ips = sorted(ips)
    inside, before = [None] * len(ips), [0] * len(ips)
    with open(f"{dir}/map") as f:
        for l in f:
            p = l.split(None, 2)
            if len(p) < 3:
                continue
            a, size = int(p[0], 16), int(p[1], 16)
            i = bisect.bisect_left(ips, a)
            while i < len(ips) and ips[i] < a + size:
                inside[i] = (a, size, p[2].strip())
                i += 1
            if i < len(ips) and a + size > before[i]:
                before[i] = a + size
    starts, out, cache = sorted(code), {}, {}

    def read(a, n):
        k = bisect.bisect_right(starts, a) - 1
        if k < 0:
            return b""
        data = code[starts[k]][a - starts[k]:][:n]
        if len(data) < n and starts[k] + (1 << 20) in code:
            data += code[starts[k] + (1 << 20)][:n - len(data)]
        return data
    last = 0
    for i, ip in enumerate(ips):
        last = max(last, before[i])
        if not inside[i]:
            out[ip] = ("slow paths at the end of blocks", None)
            continue
        a, size, name = inside[i]
        if name == "tcg-prologue-buffer":
            out[ip] = ("way in and out", None)
            continue
        if a not in cache:
            ins = disassemble(read(a, size), a)
            cache[a] = (ins, dict(zip((x.address for x in ins), kinds(ins))))
        out[ip] = (cache[a][1].get(ip, "not understood"), inside[i])
    return out, cache


def show(title, counter, total, most=99, least=0.0):
    print(f"\n{title}\n\n| | share |\n|---|---|")
    for k, n in counter.most_common(most):
        if 100 * n / total >= least:
            print(f"| {k} | {100 * n / total:.1f}% |")


def profile(qemu, work):
    with tempfile.TemporaryDirectory(dir=trial.DIR) as dir:
        maps, code, before, after, took, said, waits, began, text, heard, seconds = record(qemu, work, dir)
        every = samples(dir)
        guest = [s for s in every if s[0].startswith("CPU ")]
        ranges = [(int(a, 16), int(b, 16)) for a, b in re.findall(r"^(\w+)-(\w+) rwxp", maps, re.M)]
        jit = {s[1] for s in guest if any(a <= s[1] < b for a, b in ranges)}
        c = native(qemu, maps, {s[1] for s in guest} - jit)
        t, cache = translated(dir, code, jit)
    groups, functions, inner, kind, level, hot, at = (collections.Counter() for _ in range(7))
    of, whose = [], []
    for _, ip, sym, dso, _ in guest:
        owner = None
        if ip in t:
            what, entry = t[ip]
            group = "translated code"
            kind[what] += 1
            at[ip] += 1
            if entry:
                hot[entry] += 1
                m = re.search(r"guest-0x(\w+)", entry[2])
                # Without a kernel yet, what is low is the firmware, GRUB and what unpacks Linux.
                owner = "kernel" if m and len(m[1]) == 16 and m[1].startswith("f") else "programs"
                level[owner] += 1
        elif ip in c:
            f, path, innermost = c[ip]
            group = "C: " + group_of(f, path)
            functions[f"{f}, {re.sub(r'^.*?(?=(target|accel|tcg|fpu|hw|util|system|include|crypto|qom)/)', '', path)}"] += 1
            inner[innermost] += 1
        else:
            place = "kernel of the node" if dso.startswith("[") else os.path.basename(dso)
            group = place
            functions[f"{sym.split('+')[0]}, {place}"] += 1
        groups[group] += 1
        of.append(group)
        whose.append(owner)
    n = len(guest)
    print(f"\n## {work}\n\n{said}\n\n{n:,} samples of the guest processors in {took:.1f} s, {len(every) - n:,} of other threads. "
          f"On average {n / FREQUENCY / took:.2f} processors worked.")
    print("Times that each thread waited:", ", ".join(f"{k} {v:,}" for k, v in waits.most_common(8)))
    if work == "iso":
        show_stages(stages_of(text, heard, began), began, guest, of)
        show_seconds(seconds, began, guest, of, whose)
        show_text(text, heard, began)
    print("\n| counted by QEMU | in the time | each second |\n|---|---|---|")
    for k in after:
        if "avg" in k or "occupancy" in k:
            print(f"| {k} | {after[k]:,} at the end | |")
            continue
        d = after[k] - before.get(k, 0)
        print(f"| {k} | {d:,} | {d / took:,.0f} |")
    if after.get("TB flush count", 0) != before.get("TB flush count", 0):
        print("\nThe translated code was thrown away meanwhile: the shares inside it are not to be trusted.")
    show("Where", groups, n)
    show("Inside translated code, share of the whole", kind, n)
    show("Translated code by who asked for it, share of the whole", level, n)
    show("Functions", functions, n, 45, 0.3)
    show("Functions, those inlined apart", inner, n, 25, 0.5)
    print("\nThe translated guest instructions that take the most:")
    for entry, k in hot.most_common(14):
        ins, what = cache[entry[0]]
        print(f"\n{entry[2]}: {100 * k / n:.2f}%")
        for x in ins[:60]:
            print(f"  {at[x.address] or '':>6} {x.mnemonic} {x.op_str}".ljust(64) + what[x.address])
    sys.stdout.flush()
    return groups, kind, n


def prepare_node():
    print("node:", re.search(r"model name\s*: (.*)", trial.read("/proc/cpuinfo"))[1], "with", os.cpu_count(), "processors")
    print("flags:", re.search(r"flags\s*: (.*)", trial.read("/proc/cpuinfo"))[1])
    print(trial.output("perf", "--version"))
    for path, value in (("perf_event_paranoid", "-1"), ("kptr_restrict", "0"), ("perf_event_max_sample_rate", "10000")):
        try:
            open(f"/proc/sys/kernel/{path}", "w").write(value)
        except OSError as e:
            print("could not set", path, e)


def main(qemu, works):
    prepare_node()
    print(trial.output(qemu, "--version").split("\n")[0])
    done, failed = {}, []
    for w in works:
        try:
            done[w] = profile(qemu, w)
        except (SystemExit, Exception) as e:
            failed.append(w)
            traceback.print_exc(file=sys.stdout)
            print(f"\n## {w}\n\nFAILED: {type(e).__name__}: {e}", flush=True)
    if done:
        out = ["\n## All together: share of the time of the guest processors", "", "| | " + " | ".join(done) + " |", "|---" * (len(done) + 1) + "|"]
        for part, before in ((0, ""), (1, "translated: ")):
            names = collections.Counter()
            for d in done.values():
                names.update({k: v / d[2] for k, v in d[part].items()})
            for k, _ in names.most_common():
                out.append(f"| {before}{k} | " + " | ".join(f"{100 * d[part][k] / d[2]:.1f}%" for d in done.values()) + " |")
        text = "\n".join(out) + "\n"
        print(text)
        if "GITHUB_STEP_SUMMARY" in os.environ:
            open(os.environ["GITHUB_STEP_SUMMARY"], "a").write(text)
    if failed:
        raise SystemExit(f"FAILED: {failed}")


if __name__ == "__main__":
    if len(sys.argv) < 4:
        raise SystemExit(__doc__)
    trial.DIR = os.path.abspath(sys.argv[1])
    main(os.path.abspath(sys.argv[2]), sys.argv[3:])
