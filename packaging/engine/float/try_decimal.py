#!/usr/bin/env python3
"""Tries our decimal numbers against the `decimal` of Python, that is another program (libmpdec): try_decimal.py PROGRAM CASES. PROGRAM is `examples/decimal.rs`.
How they are written in bits is worked out here from the equations of Cowlishaw, and not from tables."""
import decimal as d, random, subprocess, sys

WAYS = [d.ROUND_HALF_EVEN, d.ROUND_DOWN, d.ROUND_CEILING, d.ROUND_FLOOR, d.ROUND_HALF_UP, d.ROUND_HALF_DOWN, d.ROUND_UP, d.ROUND_05UP]
FORMS = {32: (7, 96, 2), 64: (16, 384, 5), 128: (34, 6144, 11)}
WHAT = ["add", "sub", "mul", "div", "like", "compare", "whole", "to32", "to64", "to128", "digits", "int", "ofint"]


def context(width, way):
    digits, last, _ = FORMS[width]
    return d.Context(prec=digits, Emax=last, Emin=1 - last, clamp=1, rounding=way, traps=[])


def pack(n):
    """Three digits in ten bits."""
    a, b, c, d_, e, f, g, h, i, j, k, m = (int(x) for x in "".join(f"{int(x):04b}" for x in f"{n:03d}"))
    N = lambda x: 1 - x
    p = b | (a & j) | (a & f & i)
    q = c | (a & k) | (a & g & i)
    r = d_
    s = (f & (N(a) | N(i))) | (N(a) & e & j) | (e & i)
    t = g | (N(a) & e & k) | (a & i)
    u = h
    v = a | e | i
    w = a | (e & i) | (N(e) & j)
    x = e | (a & i) | (N(a) & k)
    return int("".join(map(str, (p, q, r, s, t, u, v, w, x, m))), 2)


PACKED = [pack(n) for n in range(1000)]
UNPACKED = {bits: n for n, bits in enumerate(PACKED)}


def encode(n, width):
    digits, last, groups = FORMS[width]
    more = width - 6 - 10 * groups
    sign, all_, power = n.as_tuple()
    value = int("".join(map(str, all_)) or "0")
    rest = 0
    for g in range(groups):
        rest |= PACKED[value // 1000**g % 1000] << 10 * g
    if power == "F":
        return sign << width - 1 | 30 << width - 6
    if isinstance(power, str):
        return sign << width - 1 | 31 << width - 6 | (power == "N") << 10 * groups + more - 1 | rest
    power += last + digits - 2
    first = value // 1000**groups
    high = power >> more
    first = high << 3 | first if first < 8 else 24 | high << 1 | first & 1
    return sign << width - 1 | first << width - 6 | (power & (1 << more) - 1) << 10 * groups | rest


def some(chance, width):
    digits, last, _ = FORMS[width]
    kind = chance.randrange(40)
    sign = chance.randrange(2)
    if kind == 0:
        return d.Decimal((sign, (), "F"))
    if kind < 3:
        return d.Decimal((sign, tuple(chance.randrange(10) for _ in range(chance.randrange(digits))), "nN"[kind - 1]))
    many = chance.randrange(1, digits + 1)
    value = chance.choice([lambda: 0, lambda: 1, lambda: 5, lambda: 10**many - 1, lambda: 10 ** (many - 1), lambda: 5 * 10 ** (many - 1), lambda: 10 ** (many - 1) + 1, *[lambda: chance.randrange(10**many)] * 6])()
    least, most = 2 - last - digits, last - digits + 1
    power = chance.choice([lambda: chance.randrange(least, most + 1), lambda: least + chance.randrange(digits), lambda: most - chance.randrange(digits), *[lambda: chance.randrange(-digits, digits)] * 5])()
    return d.Decimal((sign, tuple(map(int, str(value))), power))


def right(what, width, way, a, b):
    """The result as bits, and the flags."""
    c = context(width, way)
    out = width
    if what in ("add", "sub", "mul", "div"):
        value = {"add": c.add, "sub": c.subtract, "mul": c.multiply, "div": c.divide}[what](a, b)
    elif what == "like":
        # Of two that are not numbers POWER looks first at the one whose power is taken.
        value = c.add(b, a) if a.is_nan() and b.is_nan() else c.quantize(a, b)
    elif what == "whole":
        value = c.to_integral_exact(a)
    elif what.startswith("to"):
        out = int(what[2:])
        c = context(out, way)
        # `plus` takes the sign of a zero away.
        value = c.plus(a) if a.is_nan() else c.create_decimal(a)
    elif what == "compare":
        value = c.compare(a, b)
        return 3 if value.is_nan() else int(value) + 1, 1 if c.flags[d.InvalidOperation] else 0
    elif what == "digits":
        if a.is_nan() or b == 0 or a.is_infinite():
            value = c.plus(a) if a.is_nan() else a
        else:
            wide = d.Context(prec=b, Emax=d.MAX_EMAX, Emin=d.MIN_EMIN, rounding=way, traps=[])
            value = wide.create_decimal(a)
            if not value.is_zero() and value.as_tuple().exponent > FORMS[width][1] - FORMS[width][0] + 1:
                return encode(d.Decimal("NaN"), width), 1
            c = wide
    elif what == "int":
        if a.is_nan():
            return 1 << 63, 1
        wide = d.Context(prec=60, Emax=d.MAX_EMAX, Emin=d.MIN_EMIN, rounding=way, traps=[])
        value = a if a.is_infinite() or a.adjusted() > 30 else wide.to_integral_exact(a)
        if value > 2**63 - 1:
            return 2**63 - 1, 1
        if value < -(2**63):
            return 1 << 63, 1
        return int(value) & 2**64 - 1, 16 if wide.flags[d.Inexact] else 0
    else:
        value = c.create_decimal(a)
    tiny = c.flags[d.Underflow]
    flags = (1 if c.flags[d.InvalidOperation] else 0) | (2 if c.flags[d.DivisionByZero] else 0) | (4 if c.flags[d.Overflow] else 0) | (8 if tiny else 0) | (16 if c.flags[d.Inexact] else 0)
    if value.is_nan():
        sign, all_, kind = value.as_tuple()
        value = d.Decimal((sign, all_[-(FORMS[out][0] - 1):], kind))
    return encode(value, out), flags


def main():
    program, cases = sys.argv[1], int(sys.argv[2])
    chance, asked, wanted = random.Random(1), [], []
    for n in range(cases):
        what, width, way = WHAT[n % len(WHAT)], chance.choice([32, 64, 64, 128, 128]), chance.randrange(8)
        a, b = some(chance, width), some(chance, width)
        if what == "digits":
            b = chance.randrange(FORMS[width][0] + 1)
        if what == "ofint":
            if width == 32:
                width = 64
            a = chance.choice([chance.randrange(-(2**63), 2**63), chance.randrange(-10**16 - 50, 10**16 + 50), -(2**63), 2**63 - 1])
        bits = lambda v: v & 2**64 - 1 if isinstance(v, int) else encode(v, width)
        asked.append(f"{what} {width} {way:x} {bits(a):x} {bits(b):x}")
        wanted.append("%x %x" % right(what, width, WAYS[way], a, b))
    got = subprocess.run([program], input="\n".join(asked) + "\n", capture_output=True, text=True, check=True).stdout.splitlines()
    assert len(got) == cases
    did, bad = {}, {}
    for one, ours, theirs in zip(asked, got, wanted):
        what = " ".join(one.split()[:2])
        did[what] = did.get(what, 0) + 1
        if ours != theirs:
            bad[what] = bad.get(what, 0) + 1
            if bad[what] <= 4:
                print(f"  {one}: ours {ours}, and it is {theirs}")
    for what in sorted(did):
        print(f"decimal {what}: {did[what]} cases, {bad.get(what, 0)} wrong")
    sys.exit(1 if bad else 0)


main()
