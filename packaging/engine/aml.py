#!/usr/bin/env python3
"""Shows the pieces of a table of ACPI one by one as they are in its bytes, for whoever compares two: aml.py TABLE.aml

`iasl -d` writes what it means, and two different ways of writing the same come out equal; here they do not. The names of the pieces are those of crates/oxhive-engine-tables/src/aml.rs."""
import re, struct, sys

TWO = {0x93: "equal", 0x94: "greater", 0x95: "less", 0x90: "and_also", 0x91: "or_else"}
THREE = {0x72: "add", 0x73: "concat", 0x74: "subtract", 0x77: "multiply", 0x79: "shift_left", 0x7A: "shift_right", 0x7B: "and", 0x7D: "or", 0x7F: "xor", 0x88: "index", 0x9C: "to_string", 0x85: "mod"}
ONE = {0x92: "not_", 0x75: "increment", 0x76: "decrement", 0x87: "size_of", 0x83: "deref", 0x8E: "object_type", 0xA4: "ret", 0x71: "ref_of"}
CONV = {0x98: "to_hex", 0x96: "to_buffer", 0x99: "to_integer", 0x97: "to_decimal", 0x80: "bit_not"}


class Reader:
    def __init__(self, data, methods):
        self.d, self.methods = data, methods

    def length(self, p):
        b = self.d[p]
        n, more = b & 0x3F, b >> 6
        if more:
            n = b & 0xF
            for k in range(more):
                n |= self.d[p + 1 + k] << (4 + 8 * k)
        return n, p + 1 + more

    def path(self, p):
        head = ""
        while self.d[p] in b"\\^":
            head += chr(self.d[p])
            p += 1
        many = 1
        if self.d[p] == 0:
            return head, p + 1
        if self.d[p] == 0x2E:
            many, p = 2, p + 1
        elif self.d[p] == 0x2F:
            many, p = self.d[p + 1], p + 2
        parts = [self.d[p + 4 * k:p + 4 * k + 4].decode("latin-1") for k in range(many)]
        assert all(re.fullmatch(r"[A-Z_][A-Z0-9_]{3}", x) for x in parts), (hex(p), parts)
        return head + ".".join(x.rstrip("_") or "_" for x in parts), p + 4 * many

    def items(self, p, end, deep):
        out = []
        while p < end:
            s, p = self.one(p, deep)
            out.append(s)
        assert p == end, (hex(p), hex(end))
        return out

    def body(self, p, end, deep):
        pad = "  " * (deep + 1)
        out = self.items(p, end, deep + 1)
        flat = ", ".join(out)
        return f"[{flat}]" if len(flat) < 110 and "\n" not in flat else "[\n" + "".join(f"{pad}{x},\n" for x in out) + "  " * deep + "]"

    def fields(self, p, end):
        out = []
        while p < end:
            if self.d[p] == 0:
                name, p = "", p + 1
            else:
                name, p = self.d[p:p + 4].decode("latin-1").rstrip("_"), p + 4
            n, p = self.length(p)
            out.append(f'("{name}", {n})')
        return "[" + ", ".join(out) + "]"

    def one(self, p, deep=0):
        d, b = self.d, self.d[p]
        if b in (0, 1):
            return str(b), p + 1
        if b == 0xFF:
            return "ones()", p + 1
        for code, size, form in ((0x0A, 1, "<B"), (0x0B, 2, "<H"), (0x0C, 4, "<I"), (0x0E, 8, "<Q")):
            if b == code:
                n = struct.unpack_from(form, d, p + 1)[0]
                small = n < {1: 2, 2: 0x100, 4: 0x10000, 8: 1 << 32}[size]
                more = ""
                if size == 4:
                    v = struct.unpack(">I", d[p + 1:p + 5])[0]
                    letters = "".join(chr(0x40 + (v >> k & 31)) for k in (26, 21, 16))
                    if letters.isalpha() and letters.isupper() and letters in ("PNP", "ACP", "QEM", "IPI", "BOC", "INT"):
                        return f'eisa("{letters}{v & 0xFFFF:04X}")', p + 5
                return (f"dword/{size}({n:#x})" if small else f"{n:#x}"), p + 1 + size
        if b == 0x0D:
            e = d.index(0, p)
            return '"' + d[p + 1:e].decode("latin-1") + '"', e + 1
        if 0x60 <= b <= 0x67:
            return f"local({b - 0x60})", p + 1
        if 0x68 <= b <= 0x6E:
            return f"arg({b - 0x68})", p + 1
        if b == 0x08:
            at, p = self.path(p + 1)
            v, p = self.one(p, deep)
            return f'name("{at}", {v})', p
        if b == 0x06:
            x, p = self.path(p + 1)
            y, p = self.path(p)
            return f'alias("{x}", "{y}")', p
        if b in (0x10, 0x14, 0xA0, 0xA1, 0xA2, 0x11, 0x12, 0x13):
            n, q = self.length(p + 1)
            end = p + 1 + n
            if b == 0x10:
                at, q = self.path(q)
                return f'scope("{at}", {self.body(q, end, deep)})', end
            if b == 0x14:
                at, q = self.path(q)
                return f'method("{at}", {d[q] & 7}, {"true" if d[q] & 8 else "false"}, {self.body(q + 1, end, deep)})' + (f"/*flags {d[q]:#x}*/" if d[q] & 0xF0 else ""), end
            if b in (0xA0, 0xA2):
                yes, q = self.one(q, deep)
                return f'{"if_" if b == 0xA0 else "while_"}({yes}, {self.body(q, end, deep)})', end
            if b == 0xA1:
                return f"else_({self.body(q, end, deep)})", end
            if b == 0x11:
                size, q = self.one(q)
                rest = d[q:end]
                if rest[-2:-1] == b"\x79" and rest:
                    try:
                        return f"resources({size}, [{', '.join(resources(rest))}])", end
                    except (ValueError, struct.error, IndexError):
                        pass
                if len(rest) == 16:
                    a, b_, c = struct.unpack_from("<IHH", rest)
                    return f'uuid("{a:08x}-{b_:04x}-{c:04x}-{rest[8:10].hex()}-{rest[10:].hex()}")', end
                return f"buffer({size}, {rest.hex()})", end
            if b == 0x12:
                return f"package({d[q]}, {self.body(q + 1, end, deep)})", end
            size, q = self.one(q)
            return f"var_package({size}, {self.body(q, end, deep)})", end
        if b in TWO or b == 0x70 or b == 0x86:
            x, p = self.one(p + 1, deep)
            y, p = self.one(p, deep)
            return f'{TWO.get(b) or {0x70: "store", 0x86: "notify"}[b]}({x}, {y})', p
        if b in THREE:
            x, p = self.one(p + 1, deep)
            y, p = self.one(p, deep)
            z, p = self.one(p, deep)
            return f"{THREE[b]}({x}, {y}, {'nowhere' if z == '0' else z})", p
        if b in ONE:
            x, p = self.one(p + 1, deep)
            return f"{ONE[b]}({x})", p
        if b in CONV:
            x, p = self.one(p + 1, deep)
            y, p = self.one(p, deep)
            return f"{CONV[b]}({x}, {y})", p
        if b == 0x78:
            x = []
            p += 1
            for _ in range(4):
                s, p = self.one(p, deep)
                x.append(s)
            return f"divide({', '.join(x)})", p
        if b in (0x8A, 0x8B, 0x8C, 0x8F):
            x, p = self.one(p + 1, deep)
            y, p = self.one(p, deep)
            at, p = self.path(p)
            return f'create_{ {0x8A: "dword", 0x8B: "word", 0x8C: "byte", 0x8F: "qword"}[b]}_field({x}, {y}, "{at}")', p
        if b in (0xA5, 0x9F, 0xA3):
            return {0xA5: "break_()", 0x9F: "continue_()", 0xA3: "noop()"}[b], p + 1
        if b == 0x15:
            at, p = self.path(p + 1)
            return f'external("{at}", {d[p]}, {d[p + 1]})', p + 2
        if b == 0x5B:
            c = d[p + 1]
            if c in (0x82, 0x81, 0x83, 0x86):
                n, q = self.length(p + 2)
                end = p + 2 + n
                at, q = self.path(q)
                if c == 0x82:
                    return f'device("{at}", {self.body(q, end, deep)})', end
                if c == 0x81:
                    return f'field("{at}", flags {d[q]:#x}, {self.fields(q + 1, end)})', end
                if c == 0x86:
                    data, q = self.path(q)
                    return f'index_field("{at}", "{data}", flags {d[q]:#x}, {self.fields(q + 1, end)})', end
                return f'processor("{at}", {d[q]}, {struct.unpack_from("<I", d, q + 1)[0]:#x}, {d[q + 5]}, {self.body(q + 6, end, deep)})', end
            if c == 0x80:
                at, q = self.path(p + 2)
                kind = d[q]
                x, q = self.one(q + 1)
                y, q = self.one(q)
                return f'region("{at}", {kind}, {x}, {y})', q
            if c in (0x01, 0x23, 0x27, 0x02):
                at, q = self.path(p + 2)
                return {1: lambda: (f'mutex("{at}", {d[q]})', q + 1), 2: lambda: (f'event("{at}")', q), 0x23: lambda: (f'acquire("{at}", {struct.unpack_from("<H", d, q)[0]:#x})', q + 2), 0x27: lambda: (f'release("{at}")', q)}[c]()
            if c == 0x13:
                x, q = self.one(p + 2)
                y, q = self.one(q)
                z, q = self.one(q)
                at, q = self.path(q)
                return f'create_field({x}, {y}, {z}, "{at}")', q
            if c == 0x22:
                x, q = self.one(p + 2)
                return f"sleep({x})", q
            if c == 0x31:
                return "debug()", p + 2
            raise AssertionError(f"5b {c:#x} at {p:#x}")
        if chr(b) in "\\^_./" or 0x41 <= b <= 0x5A or b in (0x2E, 0x2F):
            at, p = self.path(p)
            many = self.methods.get(at.split(".")[-1].lstrip("\\^"), 0)
            if not many:
                return f'call("{at}", [])', p
            out = []
            for _ in range(many):
                s, p = self.one(p, deep)
                out.append(s)
            return f'call("{at}", [{", ".join(out)}])', p
        raise AssertionError(f"{b:#x} at {p:#x}")


def resources(d):
    out, p = [], 0
    while True:
        b = d[p]
        if b == 0x79:
            if p + 2 != len(d):
                raise ValueError
            return out + ([f"end {d[p + 1]:#x}"] if d[p + 1] else [])
        if b & 0x80:
            n = struct.unpack_from("<H", d, p + 1)[0]
            v = d[p + 3:p + 3 + n]
            kind = {0x87: ("range32", "I"), 0x88: ("range16", "H"), 0x8A: ("range64", "Q")}.get(b)
            if kind:
                g, lo, hi, tr, ln = struct.unpack_from("<5" + kind[1], v, 3)
                out.append(f"{kind[0]}(kind {v[0]} flags {v[1]:#x} own {v[2]:#x}, {lo:#x}, {hi:#x})" + (f" gran {g:#x} move {tr:#x} len {ln:#x}" if g or tr or ln != hi - lo + 1 else ""))
            elif b == 0x89:
                out.append(f"interrupt(flags {v[0]:#x}, {list(struct.unpack_from(f'<{v[1]}I', v, 2))})")
            elif b == 0x86:
                out.append("memory32({1:#x}, {2:#x}, {0})".format(*struct.unpack("<BII", v)))
            else:
                out.append(f"large {b:#x} {v.hex()}")
            p += 3 + n
        else:
            n = b & 7
            v = d[p + 1:p + 1 + n]
            if b >> 3 == 4:
                m = v[0] | v[1] << 8
                out.append(f"irq({[k for k in range(16) if m >> k & 1]}{', flags ' + hex(v[2]) if n > 2 else ''})")
            elif b == 0x47:
                out.append("io({1:#x}, {2:#x}, {3:#x}, {4:#x})".format(*struct.unpack("<BHHBB", v)) + ("" if v[0] == 1 else f" decode {v[0]}"))
            elif b == 0x2A:
                out.append(f"dma({[k for k in range(8) if v[0] >> k & 1]}, {v[1]:#x})")
            else:
                out.append(f"small {b:#x} {v.hex()}")
            p += 1 + n


def show(data):
    methods = {}
    for at in range(36, len(data) - 6):
        if data[at] == 0x14:
            r = Reader(data, {})
            try:
                n, q = r.length(at + 1)
                name, q = r.path(q)
            except (AssertionError, IndexError):
                continue
            if name and at + 1 + n <= len(data) and data[q] < 16:
                methods.setdefault(name.split(".")[-1], data[q] & 7)
    return Reader(data, methods).items(36, len(data), 0)


if __name__ == "__main__":
    print("\n".join(show(open(sys.argv[1], "rb").read())))
