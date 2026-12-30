#!/usr/bin/env python3
"""Whether a module of ours looks like a file of QEMU that is not free.

    packaging/engine/alike.py check SOURCE [MODULE.rs ...]    every module of the engine, or only those
    packaging/engine/alike.py judge SOURCE FILE.rs PATH ...   how one does against one file of QEMU, whatever its licence: to try this script

SOURCE is the whole source of QEMU, so who describes runs this and reads what it says, never who writes. The two languages are different, so besides
words it looks at what a translation keeps:

- names of three words or more, however they are joined, that are in a few files of QEMU which are not free and in no other place;
- numbers that are not round, in the same case;
- five words in a row of a comment or of a text;
- the shape of each function: the order of its decisions, turns, calls, returns, operations and numbers, against that of every function of QEMU.

A thing that is also in a file that is free, or in the description that the module names, does not count. What is found is not a proof of anything: it is for a
person to look at. ACCEPTED, in docs/engine-specs/ALIKE.md, has what was looked at and why it is no copy."""
import collections, glob, math, os, pickle, re, sys

HERE = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
SPECS = f"{HERE}/docs/engine-specs"
FEW = 5
# Below this nobody can tell one short function from another.
SHORT = 24
# How alike two functions are, from 0 to 1. The trials of `judge` with translations and with independent programs are in ALIKE.md.
ALIKE = 0.42

LEAD = re.compile(r'/\*.*?\*/|//[^\n]*|b?r#"(?:.*?)"#|"(?:\\.|[^"\\\n])*"|\'(?:\\.[^\']*|[^\'\\\n])\'', re.S)
WORD = re.compile(r"[A-Za-z_]\w*")
NUMBER = re.compile(r"(?<![\w.])(0[xX][0-9a-fA-F_]+|0b[01_]+|\d[\d_]*)(?:[uUlL]+|[ui](?:8|16|32|64|128|size))?(?![\w.])")
PIECE = re.compile(r"0[xX][0-9a-fA-F_]+\w*|\d\w*|[A-Za-z_]\w*!?|<<=?|>>=?|&&|\|\||[-+*/%&|^!=<>]=|->|=>|\.\.=?|::|[-+*/%&|^!~=<>?.;{}(),\[\]:#]")
PLAIN = {"static", "inline", "const", "struct", "unsigned", "void", "sizeof", "let", "mut", "pub", "self", "fn", "impl", "ref", "as", "unsafe"}


def split(text):
    """Its code without comments and texts, and those."""
    said = []

    def out(m):
        t = m[0]
        said.append(t)
        return " " if t[0] in "/" else ' "" ' if t[-1] in '"#' else " 0 "
    return LEAD.sub(out, text), said


def words(name):
    return tuple(w.lower() for w in re.findall(r"[A-Z]+(?![a-z])|[A-Z]?[a-z]+|\d+", name))


def names(code):
    """Those that somebody had to think of."""
    for n in set(WORD.findall(code)):
        w = words(n)
        if len(w) >= 3 and len("".join(w)) >= 12:
            yield "_".join(w)


def value(text):
    t = text.replace("_", "")
    return int(t, 16) if t[:2] in ("0x", "0X") else int(t, 2) if t[:2] == "0b" else int(t)


def numbers(code):
    for t in set(NUMBER.findall(code)):
        v = value(t)
        # Powers of two, masks without holes and round ones are everybody's.
        low = v & -v
        if v >= 0x100 and (v + low) & v and v % 100 and v % 0x100:
            yield v


def rows(said):
    for t in said:
        w = re.findall(r"[a-z0-9]+", t.lower())
        if re.search(r"copyright|license|permission is", t, re.I):
            continue
        for i in range(len(w) - 4):
            yield " ".join(w[i:i + 5])


def bodies(code, rust):
    """(name, body) of each function."""
    if rust:
        for m in re.finditer(r"\bfn\s+(\w+)", code):
            # Up to its first bracket, unless it is only announced.
            e = re.compile(r"[;{]").search(code, m.end())
            if e and e[0] == "{":
                yield m[1], code[e.end():close(code, e.end())]
        return
    deep, begun = 0, 0
    for m in re.finditer(r"[{}]", code):
        if m[0] == "}":
            deep = max(deep - 1, 0)
            if not deep and begun:
                yield name, code[begun:m.start()]
                begun = 0
            continue
        deep += 1
        if deep == 1 and (before := code[max(0, m.start() - 600):m.start()].rstrip()).endswith(")"):
            open_, i = 0, len(before) - 1
            while i > 0 and (open_ := open_ + {")": 1, "(": -1}.get(before[i], 0)):
                i -= 1
            if n := re.search(r"(\w+)\s*$", before[:i]):
                name, begun = n[1], m.end()


def close(code, at):
    deep = 1
    for m in re.compile(r"[{}]").finditer(code, at):
        deep += 1 if m[0] == "{" else -1
        if not deep:
            return m.start()
    return len(code)


def shape(body):
    out, piece = [], PIECE.findall(body)
    for i, p in enumerate(piece):
        after = piece[i + 1] if i + 1 < len(piece) else ""
        if p in ("if", "return", "break", "continue"):
            out.append(p)
        elif p in ("for", "while", "loop", "do"):
            out.append("turn")
        elif p in ("switch", "match"):
            out.append("choose")
        elif p in ("case", "default", "=>"):
            out.append("way")
        elif p == "goto":
            out.append("return")
        elif p[0].isdigit():
            m = NUMBER.match(p)
            v = value(m[1]) if m else 0
            out.append(f"n{v:x}" if v > 1 else "n")
        elif p in ("&", "|", "^", "<<", ">>", "+", "-", "*", "/", "%", "&&", "||", "==", "!=", "<", ">", "<=", ">=", "=", "!", "~"):
            # What one language writes for a pointer the other does not write.
            if p in "&*" and (i == 0 or piece[i - 1] in "(,=;{}[&*" or piece[i - 1] in ("return", "&&", "||")):
                continue
            out.append("!" if p == "~" else p)
        elif p in ("&=", "|=", "^=", "<<=", ">>=", "+=", "-="):
            out += ["=", p[:-1]]
        elif WORD.fullmatch(p.rstrip("!")) and after == "(" and p not in PLAIN and p not in ("Some", "Ok", "Err", "None"):
            out.append("call")
    return out


def grams(s, n=4):
    return collections.Counter(tuple(s[i:i + n]) for i in range(len(s) - n + 1))


class Qemu:
    """What is in its source, once for all: reading it takes some minutes, so it is kept beside it."""

    def __init__(self, source):
        kept = f"{source}/../alike.pickle"
        stamp = os.path.getmtime(__file__)
        if os.path.exists(kept):
            with open(kept, "rb") as f:
                self.__dict__ = pickle.load(f)
            if self.stamp == stamp:
                return
        free = set()
        for name in ("TAKE.tsv", "LOOKED.tsv"):
            with open(f"{SPECS}/{name}", encoding="utf-8") as f:
                free |= {l.split("\t")[0].strip() for l in f if l[0] != "#"}
        self.stamp, self.free = stamp, {"names": set(), "numbers": set(), "rows": set()}
        self.where = {k: collections.defaultdict(set) for k in self.free}
        self.shapes = []
        for at, below, files in os.walk(source):
            below[:] = [d for d in below if d not in ("roms", ".git", "build", "pc-bios")]
            for f in files:
                if not f.endswith((".c", ".h", ".inc", ".rs", ".def", ".hx")):
                    continue
                path = os.path.relpath(os.path.join(at, f), source).replace("\\", "/")
                with open(os.path.join(at, f), encoding="utf-8", errors="replace") as t:
                    code, said = split(t.read())
                for kind, found in (("names", names(code)), ("numbers", numbers(code)), ("rows", rows(said))):
                    if path in free:
                        self.free[kind].update(found)
                    else:
                        for x in found:
                            if len(self.where[kind][x]) <= FEW:
                                self.where[kind][x].add(path)
                for name, body in bodies(code, f.endswith(".rs")):
                    s = shape(body)
                    if len(s) >= SHORT:
                        self.shapes.append((path, name, path in free, grams(s)))
        seen = collections.Counter(g for *_, c in self.shapes for g in c)
        self.weight = {g: math.log(len(self.shapes) / n) for g, n in seen.items()}
        self.most = math.log(max(len(self.shapes), 2))
        self.where = {k: dict(v) for k, v in self.where.items()}
        with open(kept, "wb") as f:
            pickle.dump(self.__dict__, f)

    def near(self, a, b):
        """What two shapes have together, over what the smaller one has: what one adds to the other does not hide it."""
        w = lambda g: self.weight.get(g, self.most)
        both = sum(w(g) * min(n, b[g]) for g, n in a.items() if g in b)
        whole = lambda c: sum(w(g) * n for g, n in c.items())
        x, y = whole(a), whole(b)
        # A small one inside of a very big one is chance.
        return both / max(min(x, y), max(x, y) / 2, 1e-9)

    def look(self, text, spec, only=None, everything=False):
        code, said = split(text)
        s_names, s_numbers = set(names(spec)) | {w for w in re.findall(r"[a-z0-9_]+", spec.lower())}, {value(t) for t in NUMBER.findall(spec)}
        s_rows = set(rows([spec]))
        out = {"names": [], "numbers": [], "rows": [], "shapes": []}
        for kind, found, told in (("names", names(code), s_names), ("numbers", numbers(code), s_numbers), ("rows", rows(said), s_rows)):
            for x in sorted(set(found)):
                w = self.where[kind].get(x, ())
                if w and len(w) <= FEW and x not in told and (everything or x not in self.free[kind]) and (only is None or only in w):
                    out[kind].append((x, sorted(w)))
        for name, body in bodies(code, True):
            s = shape(body)
            if len(s) < SHORT:
                continue
            mine = grams(s)
            best = max(((self.near(mine, c), p, n) for p, n, free, c in self.shapes if (everything or not free) and (only is None or p == only)), default=(0, "", ""))
            out["shapes"].append((name, *best))
        return out


def told_of(text):
    """The descriptions that a module names."""
    out = ""
    for p in re.findall(r"^// Spec: *(\S+)", text, re.M):
        with open(f"{HERE}/{p}", encoding="utf-8") as f:
            out += f.read()
    return out


def check(source, modules):
    q = Qemu(source)
    with open(f"{SPECS}/ALIKE.md", encoding="utf-8") as f:
        accepted = set(re.findall(r"^- `([^`]+)`", f.read(), re.M))
    bad = 0
    for path in modules:
        with open(path, encoding="utf-8") as f:
            text = f.read()
        here = os.path.relpath(path, HERE).replace("\\", "/")
        found = q.look(text, told_of(text))
        lines = [(f"{here} {k} {x}", f"{x}: {', '.join(w)}") for k in ("names", "numbers", "rows") for x, w in found[k]]
        lines += [(f"{here} shape {n}", f"fn {n} is like {of} of {p}: {v:.2f}") for n, v, p, of in found["shapes"] if v >= ALIKE]
        for key, line in lines:
            if key not in accepted:
                bad += 1
                print(f"{here}: {line}")
    print(f"{len(modules)} modules looked at, {bad} things for who describes")
    return bad


def judge(source, path, of):
    q = Qemu(source)
    with open(path, encoding="utf-8") as f:
        text = f.read()
    for p in of:
        r = q.look(text, "", None if p == "any" else p, True)
        s = sorted((v for _, v, *_ in r["shapes"]), reverse=True)
        print(f"{os.path.basename(os.path.dirname(path))}/{os.path.basename(path)} against {p}: {len(r['names'])} names, {len(r['numbers'])} numbers, {len(r['rows'])} rows, "
              f"{sum(v >= ALIKE for v in s)} of {len(s)} functions; the most alike: {' '.join(f'{v:.2f}' for v in s[:6])}")


def test():
    c = 'static int a_b(S *s, int v)\n{\n    if (s->x & 0x1f7) {\n        s->y |= 3; /* say it to who asks */\n        return -1;\n    }\n    for (i = 0; i < 12; i++) f(s);\n    return s->z;\n}\n'
    r = "fn other(&mut self, v: i32) -> i32 {\n    if self.x & 0x1f7 != 0 { self.y |= 3; return -1; }\n    for i in 0..12 { self.f(); }\n    self.z\n}\n"
    (name, body), = bodies(split(c)[0], False)
    (_, ours), = bodies(split(r)[0], True)
    assert name == "a_b" and "n1f7" in shape(body) and "n1f7" in shape(ours) and "turn" in shape(ours)
    assert list(rows(split(c)[1])) == ["say it to who asks"]
    assert set(names("fooBarBazzle FOO_BAR_BAZZLE foo_bar")) == {"foo_bar_bazzle"}
    assert set(numbers("0x100 0x1ff 0x3f8 1000 0xcafe 12")) == {0xcafe}


if __name__ == "__main__":
    test()
    if sys.argv[1:2] == ["check"] and len(sys.argv) > 2:
        mods = sys.argv[3:] or sorted(p for c in glob.glob(f"{HERE}/crates/oxhive-engine*") for p in glob.glob(f"{c}/**/*.rs", recursive=True) if "/target/" not in p.replace("\\", "/"))
        sys.exit(1 if check(os.path.abspath(sys.argv[2]), mods) else 0)
    elif sys.argv[1:2] == ["judge"] and len(sys.argv) > 4:
        judge(os.path.abspath(sys.argv[2]), sys.argv[3], sys.argv[4:])
    else:
        sys.exit(__doc__)
