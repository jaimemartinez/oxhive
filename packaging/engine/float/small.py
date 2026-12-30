#!/usr/bin/env python3
# Own
# Public: MicroBlaze Processor Reference Guide (UG984); OpenRISC 1000 Architecture Manual; Hexagon V67 Programmer's Reference Manual
"""small.py WORK PROBE: floating point of the processors for which Debian has no compiler with a library, as qemu-user runs it, against ours.

The programs are written here, instruction by instruction, one after the other and without a loop, for MicroBlaze and OpenRISC; for Hexagon clang writes them. Each one writes the result and the flags of each case,
and what comes out is given to `examples/probe.rs` as `probe.c` does it."""
import os, random, struct, subprocess, sys

INVALID, ZERO, OVER, UNDER, INEXACT = 1, 2, 4, 8, 16
random.seed(1)


def number(bits):
    e, d = (8, 23) if bits == 32 else (11, 52)
    half, last = (1 << e - 1) - 1, (1 << e) - 1
    x = random.choice([0, 1, last - 1, last, half, half + 1, half - d, half + 31, 2, 3] + [None] * 6)
    if x is None: x = half + random.randrange(-d - 2, d + 2)
    y = random.choice([0, 1, (1 << d) - 1, 1 << d - 1, 1 << d - 1 | 5, 5, random.getrandbits(d), random.getrandbits(d), random.getrandbits(d) >> 9 << 9])
    return random.getrandbits(1) << e + d | x << d | y


def elf(machine, order, words, data, flags=0):
    """The code at 0x10000, and the data in the next page after it, with room behind for what comes out."""
    code = struct.pack(f"{order}{len(words)}I", *words)
    head = struct.pack(order + "HHIIIIIHHHHHH", 2, machine, 1, 0x10054, 52, 0, flags, 52, 32, 1, 0, 0, 0)
    ident = b"\x7fELF\x01" + (b"\x01" if order == "<" else b"\x02") + b"\x01" + bytes(9)
    size = 84 + len(code)
    all = ident + head + struct.pack(order + "IIIIIIII", 1, 0, 0x10000, 0x10000, AT + len(data) - 0x10000, OUT + 0x100000 - 0x10000, 7, 0x1000) + code
    assert size <= AT - 0x10000 and AT + len(data) <= OUT
    return all + bytes(AT - 0x10000 - size) + data


AT, OUT = 0x800000, 0x1000000


def microblaze(order, ops, cases):
    a = lambda op, d, x, y, f=0: op << 26 | d << 21 | x << 16 | y << 11 | f
    b = lambda op, d, x, n: op << 26 | d << 21 | x << 16 | n & 0xFFFF
    code = {"add2": (0x16, 1, 2, 0), "sub2": (0x16, 1, 2, 0x80), "mul2": (0x16, 1, 2, 0x100), "div2": (0x16, 1, 2, 0x180), "eq2": (0x16, 1, 2, 0x220), "less2": (0x16, 1, 2, 0x210), "i32": (0x16, 1, 0, 0x300), "sqrt": (0x16, 1, 0, 0x380)}
    out = []
    large = lambda r, n: [b(0x2C, 0, 0, n >> 16), b(0x28, r, 0, n)]
    out += large(20, AT) + large(21, OUT)
    for op, _, _, _ in cases:
        f = code[op]
        # Those that take away and divide have the two the other way round: rD = rB - rA.
        x, y = (6, 5) if op in ("sub2", "div2", "less2") else (5, 6)
        out += [b(0x3A, 5, 20, 0), b(0x3A, 6, 20, 4), a(f[0], 7, x, y if f[2] else 0, f[3]), b(0x3E, 7, 21, 0), b(0x3E, 0, 21, 4), b(0x0C, 20, 20, 8), b(0x0C, 21, 21, 8)]
    n = len(cases) * 8
    out += large(6, OUT) + large(7, n) + [b(0x28, 5, 0, 1), b(0x28, 12, 0, 4), 0xB9CC0008, b(0x28, 5, 0, 0), b(0x28, 12, 0, 1), 0xB9CC0008]
    data = b"".join(struct.pack(order + "II", x, y) for _, _, x, y in cases)
    return elf(189, order, out, data), {}, False


def openrisc(order, ops, cases):
    r = lambda op, d, x, y, f: op << 26 | d << 21 | x << 16 | y << 11 | f
    i = lambda op, d, x, n: op << 26 | d << 21 | x << 16 | n & 0xFFFF
    large = lambda d, n: [i(0x06, d, 0, n >> 16), i(0x2A, d, d, n)]
    code = {"add2": 0, "sub2": 1, "mul2": 2, "div2": 3, "i32": 5, "eq2": 8, "lt2": None, "less2": 0xC}
    ways = {"e": 0, "z": 1, "u": 2, "d": 3}
    store = lambda x, n, y: 0x35 << 26 | x << 16 | y << 11 | n
    out = [i(0x06, 0, 0, 0)] + large(20, AT) + large(22, OUT) + large(9, 1)
    for op, way, _, _ in cases:
        out += [i(0x21, 5, 20, 0), i(0x21, 6, 20, 4), i(0x2A, 8, 0, ways[way] << 1), r(0x30, 0, 0, 8, 20), r(0x32, 7 if code[op] < 8 else 0, 5, 6 if op[-1] == "2" and op != "i32" else 0, code[op]), i(0x2D, 8, 0, 20)]
        # The flag, as a number.
        if code[op] >= 8: out.append(r(0x38, 7, 9, 0, 0xE))
        out += [store(22, 0, 7), store(22, 4, 8), i(0x27, 20, 20, 8), i(0x27, 22, 22, 8)]
    out += large(3, 1) + large(4, OUT) + large(5, len(cases) * 8) + large(11, 64) + [0x20000000] + large(3, 0) + large(11, 93) + [0x20000000, 0x15000000]
    data = b"".join(struct.pack(order + "II", x, y) for _, _, x, y in cases)
    return elf(92, order, out, data), {1 << 9: INVALID, 1 << 11: ZERO, 1 << 3: OVER, 1 << 4: UNDER, 1 << 8: INEXACT}, True


HEXAGON = {"add2": "{0} = sfadd(r0,r2)", "sub2": "{0} = sfsub(r0,r2)", "mul2": "{0} = sfmpy(r0,r2)", "eq2": "p0 = sfcmp.eq(r0,r2)", "i32": "{0} = convert_sf2w(r0):chop", "u32": "{0} = convert_sf2uw(r0):chop", "i64": "r5:4 = convert_sf2d(r0):chop", "u64": "r5:4 = convert_sf2ud(r0):chop", "to64": "r5:4 = convert_sf2df(r0)"}
HEXAGON64 = {"add2": "r5:4 = dfadd(r1:0,r3:2)", "sub2": "r5:4 = dfsub(r1:0,r3:2)", "eq2": "p0 = dfcmp.eq(r1:0,r3:2)", "i32": "r4 = convert_df2w(r1:0):chop", "u32": "r4 = convert_df2uw(r1:0):chop", "i64": "r5:4 = convert_df2d(r1:0):chop", "u64": "r5:4 = convert_df2ud(r1:0):chop", "to32": "r4 = convert_df2sf(r1:0)"}


def hexagon(work, bits, cases):
    ways = {"e": 0, "z": 1, "d": 2, "u": 3}
    lines = [".text", ".globl _start", "_start:", "{ r20 = ##data }", "{ r21 = ##out }"]
    for op, way, _, _ in cases:
        text = (HEXAGON if bits == 32 else HEXAGON64)[op].format("r4")
        lines += ["{ r1:0 = memd(r20++#8) }", "{ r3:2 = memd(r20++#8) }", "{ r5:4 = combine(#0,#0) }", f"{{ r8 = ##{ways[way] << 22} }}", "{ usr = r8 }", f"{{ {text} }}"]
        if text.startswith("p0"): lines.append("{ r4 = mux(p0,#1,#0) }")
        lines += ["{ r6 = usr }", "{ memd(r21++#8) = r5:4 }", "{ r7 = #0 }", "{ memd(r21++#8) = r7:6 }"]
    lines += ["{ r0 = #1; r1 = ##out }", f"{{ r2 = ##{len(cases) * 16}; r6 = #64 }}", "{ trap0(#1) }", "{ r0 = #0; r6 = #94 }", "{ trap0(#1) }", ".data", ".p2align 3", "data:"]
    lines += [f".quad {x:#x}, {y:#x}" for _, _, x, y in cases] + [".bss", ".p2align 3", f"out: .space {len(cases) * 16}"]
    source, out = f"{work}/hexagon.s", f"{work}/hexagon"
    open(source, "w").write("\n".join(lines) + "\n")
    subprocess.run(["clang", "--target=hexagon-unknown-linux-musl", "-mv67", "-nostdlib", "-static", "-fuse-ld=lld", "-Wl,-e,_start", "-o", out, source], check=True)
    return out, {2: INVALID, 4: ZERO, 8: OVER, 16: UNDER, 32: INEXACT}


def main():
    work, probe = sys.argv[1:]
    os.makedirs(work, exist_ok=True)
    bad = 0
    for name, order, make, ops, ways in [
        ("microblaze", ">", microblaze, "add2 sub2 mul2 div2 eq2 less2 i32 sqrt", "e"), ("microblazeel", "<", microblaze, "add2 sub2 mul2 div2 eq2 less2 i32 sqrt", "e"), ("or1k", ">", openrisc, "add2 sub2 mul2 div2 eq2 less2 i32", "ezud"),
        ("hexagon", 32, None, " ".join(HEXAGON), "ezud"), ("hexagon", 64, None, " ".join(HEXAGON64), "ezud")]:
        bits = 32 if make else order
        cases = [(op, way, number(bits), number(bits)) for op in ops.split() for way in ways for _ in range(8000 // len(ways) // (1 if make else 2))]
        exact = True
        if make:
            all, flags, exact = make(order, ops, cases)
            path = f"{work}/{name}"
            open(path, "wb").write(all)
            os.chmod(path, 0o755)
            each, how = 8, order + "II"
        else:
            path, flags = hexagon(work, bits, cases)
            each, how = 16, "<QQ"
        # Some have no unit of floating point unless it is asked for.
        for cpu in ([], ["-cpu", "any,use-fpu=2"], ["-cpu", "microblaze-cpu,use-fpu=2"], ["-cpu", "or1200"], ["-cpu", "any"]) if make else ([],):
            ran = subprocess.run([f"qemu-{name}", *cpu, path], stdout=subprocess.PIPE, stderr=subprocess.PIPE)
            if not ran.returncode: break
            print(f"{name} {' '.join(cpu)}: {ran.returncode} {ran.stderr.decode(errors='replace').strip()[:200]}")
        if ran.returncode:
            subprocess.run([f"qemu-{name}", *(["-cpu", "any,use-fpu=2"] if name != "or1k" else []), "-d", "in_asm,int,cpu", "-D", f"{work}/log", path], stdout=subprocess.PIPE, stderr=subprocess.PIPE)
            print("".join(open(f"{work}/log", errors="replace").readlines()[-60:]))
            print(subprocess.run([f"qemu-{name}", "-cpu", "help"], capture_output=True, text=True).stdout[:600])
        if ran.returncode or len(ran.stdout) != each * len(cases):
            print(f"{name}: it ended with {ran.returncode} and {len(ran.stdout)} bytes of {each * len(cases)}")
            bad = 1
            continue
        lines = []
        for (op, way, x, y), at in zip(cases, range(0, len(ran.stdout), each)):
            z, f = struct.unpack(how, ran.stdout[at:at + each])
            f = sum(v for k, v in flags.items() if f & k)
            lines.append(f"{op} {bits} {way} {x:x} {y:x} 0 {z:x} {f:x}")
        rules = {"microblazeel": "MICROBLAZE", "or1k": "OPENRISC"}.get(name, name.upper())
        print(f"{name} {bits}: {len(lines)} cases" + ("" if exact else ", without their flags, that a program may not clear"), flush=True)
        bad |= subprocess.run([probe, rules], input="\n".join(lines) + "\n", text=True).returncode != 0
    sys.exit(bad)


main()
