#!/usr/bin/env python3
"""Gives the same options, good and bad, to the qemu-img of the system and to ours, and says every difference.

    options.py ORIGINAL OURS [--random N] [--seed N] [--show N]
    options.py ORIGINAL OURS --speed ROUNDS

OURS is the example `options` of the crate. Four ways are tried: a name `json:{...}`, `--image-opts`, `-o` when creating, and `--object`. What the original
does after it has read them (whether a size is possible, whether a file is there) is not compared. The differences that are wanted are in KNOWN, each with
its reason, and it is said how many times each one was seen. It ends with 1 if there is another."""

import argparse
import collections
import json
import os
import random
import re
import subprocess
import sys
import tempfile
from concurrent.futures import ThreadPoolExecutor

SIZES = """0 1 512 010 0x10 0X1f 0x 0xg 0x1k 0x1b 0x1.8 1k 1K 1.5k 1.5 1.5b 1. 1.k .5k . .k 1..k 1b 1B 1kk 1kb 1KiB 1e 1E 1e3 1e+3 1M 0.5M 1G 1T 1P 7E 8E 15.9E 16E 16383P 16384P
-1 -0 -1k -1x - + +1 +-1 --1 1_0 nan inf NaN 0b1 0b101 0b 0B1 08 0o7 9223372036854775807 9223372036854775808 18446744073709551615 18446744073709551616 18446744073709551615.9
18446744073709551615.9k 99999999999999999999 99999999999999999999k -18446744073709551615 -18446744073709551616 0.1k 0.00000001k 1.9999999999999999999999k 0.99999999999999999999
0.99999999999999999999k 1.1E 0.3P 2.7T 1.23456789G .5 -.5 -.5k 1.0 1.00b 00 007 k b x 1,5 0.0000000000000000000000000000000000000000000001k""".split()
SIZES += ["", " 1", "\t1", "\n1", "\v1", "1 ", " ", "1 k", "+ 1", "é", "1é", "½"]
SWITCHES = ["on", "off", "yes", "no", "true", "false", "y", "n", "ON", "1", "0", "", "x", " on"]
TEXTS = ["a", "a b", "a,b", "a,,b", ",", "=", "a=b", "é", "\"", "\\", "help", "?", "no", "", "x" * 200, "😀", "a\nb", "'"]


def escaped(t):
    return t.replace(",", ",,")


def old_options(r):
    """For -o."""
    out = []
    for _ in range(r.choice([1, 1, 1, 2, 3, 5])):
        kind = r.randrange(12)
        if kind < 3:
            out.append(r.choice(["cluster_size", "extent_size_hint"][:1]) + "=" + r.choice([escaped, str])(r.choice(SIZES)))
        elif kind < 5:
            out.append(r.choice(["refcount_bits", "encrypt.iter-time"]) + "=" + r.choice([escaped, str])(r.choice(SIZES)))
        elif kind < 7:
            out.append(r.choice(["lazy_refcounts", "extended_l2", "data_file_raw", "encryption"]) + "=" + r.choice(SWITCHES))
        elif kind == 7:
            out.append("backing_fmt=raw,backing_file=" + r.choice([escaped, str])(r.choice(TEXTS)))
        elif kind == 8:
            out.append(r.choice(["data_file", "compat", "preallocation", "compression_type", "id"]) + "=" + escaped(r.choice(TEXTS)))
        elif kind == 9:
            out.append(r.choice(["", "no"]) + r.choice(["lazy_refcounts", "extended_l2", "cluster_size", "compat", "help", "?", "foo", "id", "", "refcount_bits"]))
        elif kind == 10:
            out.append(r.choice(["foo", "", "help", "?", " cluster_size", "Cluster_size", "é", "no", "nolazy_refcounts"]) + "=" + r.choice(["", "1", "help"]))
        else:
            out.append(r.choice(["", ",", "=", "==", "help", "?"]))
    return ",".join(out)


def layers(r):
    """Raw over a disk that is nowhere, with one thing wrong at most, because which of two is told is not fixed."""
    o = [("driver", "raw"), ("file.driver", "null-co"), ("file.size", r.choice(["1M", "4k", "1048576"]))]
    if r.random() < 0.7:
        o.append((r.choice(["size", "offset"]), r.choice(SIZES)))
    elif r.random() < 0.6:
        o.append((r.choice(["", "file."]) + r.choice(["foo", "é", "", "a.b", "x..y", " ", "k" * 300, "sise"]), r.choice(["1", "", "a,b", "é"])))
    r.shuffle(o)
    return o


def image_options(r):
    o = [f"{k}={escaped(v)}" for k, v in layers(r)]
    if r.random() < 0.2:
        o.insert(r.randrange(len(o) + 1), r.choice(["foo", "nofoo", "no", "id=x", "id=1x", "id=", "id", "help", "?", "size", "nooffset", "id=é"]))
    return ",".join(o) + r.choice(["", "", "", ","])


def tree_name(r):
    top, file = {}, {}
    nested = r.random() < 0.5
    for k, v in layers(r):
        if r.random() < 0.3 and re.fullmatch(r"-?[1-9]\d{0,25}", v):
            v = int(v)
        elif r.random() < 0.1 and k in ("size", "offset"):
            v = r.choice([True, None, 1.5, 1e3, 1e16, 1e17, 512.0, [], {}, 0.42, 1e300, -1, 2**63, 2**64 - 1, 2**64])
        if nested and k.startswith("file."):
            file[k[5:]] = v
        else:
            top[k] = v
    if nested:
        top["file"] = file
    return "json:" + json.dumps(top, ensure_ascii=r.random() < 0.5)


PIECES = ["{", "}", "[", "]", ",", ":", '"a"', '"b"', "'c'", "1", "-1", "0", "01", "1.5", "1.", "-", "1e5", "1e", "1E-3", "0e1", "true", "false", "null", "nul", "True", "x", "x1", "x_", " ", "\t", "\n",
          '"', "'", '"\\n"', '"\\q"', '"\\u12"', '"\\u1g23"', '"\\u12g4"', '"\\ug123"', '"\\uD800"', '"\\uDC00"', '"\\uD834\\uDD1E"', '"\\uD800\\u0041"', '"\\uD800\\uDBFF"', '"\\uFFFF"', '"\\uFDD0"', '"\\u0000"', '"é"',
          '"\\u00e"', '"\\uD800\\uDC0"', '"\\uD800\\uDFFF"', '"\\uDBFF\\uDFFE"', "@", "\x01", "\x0b", "é", "/", "1" * 30, "1e999", '"\x7f"', '"\ufffe"', '"\ufdd0"', "\\", '"\\', "+1", ".5", "-0", "1" * 19, "9" * 19]


def some_json(r):
    def value(depth):
        k = r.randrange(9 if depth < 4 else 6)
        if k < 6:
            return r.choice(['"a"', "1", "-1.5e3", "true", "null", "'b\"'", '"\\u00e9"', "0", '"é"'])
        pad = r.choice(["", "", " ", "\n"])
        if k == 6:
            return "[" + pad + ",".join(value(depth + 1) for _ in range(r.randrange(4))) + "]"
        return "{" + pad + ("," + pad).join(f'"{r.choice("abcdefgh")}":' + value(depth + 1) for _ in range(r.randrange(4))) + "}"

    if r.random() < 0.4:
        return "".join(r.choice(PIECES) for _ in range(r.randrange(1, 9)))
    t = value(0) if r.random() < 0.2 else '{"k":' + value(0) + "}"
    for _ in range(r.choice([0, 1, 1, 2])):
        at = r.randrange(len(t) + 1)
        t = t[:at] + r.choice(["", r.choice(PIECES)]) + t[at + r.choice([0, 1, 1, 3]):]
    return t


KEYS = ["a", "b", "a.b", "a.0", "a.1", "a.2", "a.00", "a.01", "a.b.0", "a.b.c", "a.0.b", "a.1.b", "1", "a.", ".a", "a..b", "a.0a", "a-b", "a_b", "-a", "_a", "__a_b", "__a.b", "__a.b_c", "a.__x_y",
        "__", "__a_", "é", "a b", "k" * 127, "k" * 128, "a." + "k" * 127, "a." + "k" * 128, "9" * 130, "a." + "0" * 130, "a.99999999999999999999", "help", "help.x", "?", "A", "a.B9"]
OBJECTS = {
    "secret": [("data", TEXTS), ("format", ["raw", "base64", "x", ""])],
    "throttle-group": [(f"{p}{k}{m}", SIZES) for p in ("limits.", "x-") for k in ("bps-total", "iops-total", "bps-read", "iops-write") for m in ("", "-max", "-max-length")] + [("limits.iops-size", SIZES)],
    "authz-list": [("policy", ["allow", "deny", "x"]), ("rules.0.match", TEXTS), ("rules.0.policy", ["allow", "deny", "x"]), ("rules.0.format", ["exact", "glob", "x"]), ("rules.1.match", ["a"]), ("rules", ["a"])],
    "authz-simple": [("identity", TEXTS)],
    "main-loop": [("aio-max-batch", SIZES), ("thread-pool-max", SIZES), ("thread-pool-min", SIZES)],
    "tls-creds-anon": [("verify-peer", SWITCHES), ("endpoint", ["client", "server", "x"]), ("priority", ["a"])],
}
IDS = ["a", "a1", "a.b-c_d", "1a", "", "é", "a b", "-", "a" * 300]


def an_object(r):
    if r.random() < 0.4:
        o = [r.choice(KEYS) + "=" + r.choice(["1", "", "a,,b", "x"]) for _ in range(r.randrange(1, 4))]
        if r.random() < 0.3:
            o.insert(r.randrange(len(o) + 1), r.choice(["help", "?", "a", "", "a.b", "é"]))
        if r.random() < 0.6:
            o.insert(0, "secret,id=s,data=d")
        return ",".join(o) + r.choice(["", "", ","])
    kind = r.choice(list(OBJECTS))
    o = []
    if r.random() < 0.95:
        o.append(("id", r.choice(IDS) if r.random() < 0.1 else "a"))
    for _ in range(r.choice([0, 1, 1, 2, 3])):
        k, values = r.choice(OBJECTS[kind])
        o.append((k, r.choice(values)))
    if r.random() < 0.1:
        o.append((r.choice(["foo", "id.x", "limits", "limits.foo", "limits.0", "data.x", "rules.x", "rules.0.z", "policy.0", "verify-peer.a"]), "1"))
    if r.random() < 0.6:
        return ",".join([kind] + [f"{k}={escaped(v)}" for k, v in o] + r.choice([[], [], [], [], ["help"]]))
    tree = {"qom-type": kind}
    for k, v in o:
        if re.fullmatch(r"-?[1-9]\d*", v) and r.random() < 0.8:
            v = int(v)
        elif v in ("on", "off") and r.random() < 0.8:
            v = v == "on"
        elif r.random() < 0.05:
            v = r.choice([None, 1.5, [], {}, True, 1, "x", [1], {"a": 1}])
        at, *rest = k.split(".")
        if at == "rules" and len(rest) == 2:
            rules = tree.setdefault("rules", [])
            if isinstance(rules, list):
                while len(rules) <= int(rest[0]) if rest[0].isdigit() else False:
                    rules.append({"match": "z", "policy": "deny"})
                if rest[0].isdigit() and isinstance(rules[int(rest[0])], dict):
                    rules[int(rest[0])][rest[1]] = v
        elif at == "limits" and rest:
            if isinstance(tree.setdefault("limits", {}), dict):
                tree["limits"][rest[0]] = v
        else:
            tree[k] = v
    return json.dumps(tree, ensure_ascii=r.random() < 0.5)


FIXED = [("create", f"{k}={v}") for k in ("cluster_size", "refcount_bits", "lazy_refcounts") for v in SIZES + SWITCHES]
FIXED += [("object", f"throttle-group,id=g,{k}={v}") for k in ("limits.iops-total", "x-bps-read", "limits.bps-write-max-length") for v in SIZES]
FIXED += [("object", f"{k}=1") for k in KEYS] + [("object", k) for k in KEYS] + [("object", f"secret,id=a,data=d,{k}=1") for k in KEYS]
FIXED += [("object", f"{k},help") for k in list(OBJECTS) + ["foo", "", "secret_keyring", "tls-creds-x509", "tls-creds-psk", "authz-list-file"]] + [("object", "a" + ".a" * 200 + "=1")]
FIXED += [("json", a + b) for a in PIECES for b in PIECES] + [("json", "[" + a + "]") for a in PIECES] + [("json", '{"a":' + a + "}") for a in PIECES]
FIXED += [("json", t) for t in ("", "[" * 1025, "[" * 1024, "[" * 1024 + "]" * 1024, "[" * 1030 + "@", "{\"a\":" * 1030)]

# Name, kinds, and what the text, the original and ours have to be. The first that fits counts.
KNOWN = [
    ("a zero with an exponent is a number", "json name", lambda t, a, b: re.search(r"(?<![\d.])0[eE]", t)),
    ("a number that is infinite is refused", "json name", lambda t, a, b: re.search(r"[eE]\+?\d{3}|1e300", t) and ("1e999" in b or "stray" in b)),
    ("an option given twice is an error", "json name", lambda t, a, b: "is given twice" in b),
    ("a space is not missing in a text", "object", lambda t, a, b: a.replace("therange", "the range") == b),
    ("only what we make is listed", "object", lambda t, a, b: a.startswith("List of") and b.startswith("List of")),
    ("no limit is negative", "object", lambda t, a, b: "-1" in t and re.search("must be (with)?in", b)),
    ("a place of a list written in two ways, as 1 and 01", "object", lambda t, a, b: re.search(r"\.0\d", t) and "inconsistently" in b),
    ("whoever makes the secret looks inside of it", "object", lambda t, a, b: "Base64 data" in a and not b),
    ("no key has more than 256 pieces", "object", lambda t, a, b: t.count(".") >= 256),
]


def original(program, kind, text):
    """What it said, without what is of whoever called it. `None`: it read the options, and something else was wrong or it crashed."""
    command = {
        "json": ["info", "json:" + text], "name": ["info", text], "image": ["info", "--image-opts", text],
        "create": ["create", "-u", "-f", "qcow2", "-o", text, "n", "1M"], "object": ["info", "--object", text, "r"],
    }[kind]
    with tempfile.TemporaryDirectory() as d:
        open(d + "/r", "wb").close()
        p = subprocess.run([program, *command], cwd=d, capture_output=True, stdin=subprocess.DEVNULL, timeout=60)
    out, err = p.stdout.decode(errors="replace"), p.stderr.decode(errors="replace")
    if kind == "create":
        if out.startswith("Formatting"):
            return "ok" + out[:-1]
        if out.startswith("Supported"):
            return "okhelp"
        return "no" + err.removeprefix("qemu-img: ") if re.search(r"^qemu-img: (n: )?(Invalid (parameter|option list)|Parameter '|Value ')", err) else None
    if kind == "object":
        return "ok" + (out if "options:" in out or "List of" in out else "") if p.returncode == 0 else "no" + err.removeprefix("qemu-img: ")
    said = "".join(re.findall(r"^qemu-img: (warning: .*\n.*\n)", err, re.M)) if kind == "image" else ""
    named = f"Could not open '{command[-1]}': "
    at = err.find(named)
    if at >= 0:
        reason = err[at + len(named):].removeprefix("Could not parse the JSON options: " if kind == "json" else "")
        if kind == "json":
            return "no" + reason if reason.startswith(("JSON", "Expecting", "Invalid JSON")) else "ok"
        if re.search(r"offset|Offset|sector|too large|[Ii]mage size|multiple of", reason) and "arameter" not in reason and "support the option" not in reason:
            return None
        return "no" + said + reason
    if p.returncode:
        # Before it opens anything. A negative one is a crash.
        return "no" + said + err[err.rfind("qemu-img: ") + 10:] if p.returncode > 0 else None
    if kind == "json":
        return "ok"
    return "ok" + said + out.split("\n")[0].removeprefix("image: ")


def spent(command, text=None):
    """Milliseconds of processor, and MiB at the most."""
    with tempfile.TemporaryFile() as given, tempfile.NamedTemporaryFile("r") as said:
        given.write(text or b"")
        used = []
        # Memory apart, with `time`: what this program itself takes would be counted as theirs.
        for before in ([], ["/usr/bin/time", "-q", "-o", said.name, "-f", "%M"]):
            given.seek(0)
            p = subprocess.Popen(before + command, stdin=given, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
            used.append(os.wait4(p.pid, 0)[2])
            p.returncode = 0
        return (used[0].ru_utime + used[0].ru_stime) * 1000, int(said.read()) / 1024


def speed(theirs, ours, rounds):
    """By turns, a name as large as an argument can be, and an empty one, which is what starting the program costs."""
    small = "json:{}"
    for title, big in (
        ("many numbers", "json:" + json.dumps({"driver": "x", "a": list(range(20000))})),
        ("many objects", "json:" + json.dumps({"driver": "x", "a": [{"b": True, "c": "d"} for _ in range(5000)]})),
        ("one long text", "json:" + json.dumps({"driver": "x", "a": "b" * 120000})),
    ):
        seen = collections.defaultdict(list)
        for _ in range(rounds):
            for size, text in (("small", small), ("big", big)):
                seen["original", size].append(spent([theirs, "info", text]))
                seen["ours", size].append(spent([ours], b"name\0" + text.encode() + b"\0"))
        print(f"{title}, {len(big)} bytes, {rounds} rounds: median (least to most)")
        for (who, size), all in sorted(seen.items()):
            ms, mib = (sorted(x) for x in zip(*all))
            print(f"   {who:8} {size:5}  {ms[rounds // 2]:8.2f} ms ({ms[0]:.2f} to {ms[-1]:.2f})  {mib[rounds // 2]:7.2f} MiB ({mib[0]:.2f} to {mib[-1]:.2f})")


def main():
    p = argparse.ArgumentParser()
    p.add_argument("original")
    p.add_argument("ours")
    p.add_argument("--random", type=int, default=2000, help="of each way")
    p.add_argument("--seed", type=int, default=1)
    p.add_argument("--show", type=int, default=60)
    p.add_argument("--speed", type=int, metavar="ROUNDS", help="measure, and compare nothing")
    a = p.parse_args()
    if a.speed:
        return speed(a.original, a.ours, a.speed)
    r = random.Random(a.seed)
    cases = list(FIXED)
    for kind, make in (("json", some_json), ("name", tree_name), ("image", image_options), ("create", old_options), ("object", an_object)):
        cases += [(kind, make(r)) for _ in range(a.random)]
    cases = [c for c in dict.fromkeys(cases) if "\0" not in c[1]]
    sent = b"".join(k.encode() + b"\0" + t.encode() + b"\0" for k, t in cases)
    answers = subprocess.run([a.ours], input=sent, capture_output=True, check=True).stdout.decode().split("\0")[:-1]
    if len(answers) != len(cases):
        sys.exit(f"{len(cases)} cases and {len(answers)} answers")
    with ThreadPoolExecutor(os.cpu_count()) as pool:
        others = list(pool.map(lambda c: original(a.original, *c), cases))
    two = 0
    same, skipped, bad, known = collections.Counter(), collections.Counter(), [], collections.Counter()
    for (kind, text), them, us in zip(cases, others, answers):
        if them is None:
            # Then ours has to have read them too.
            reason = next((n for n, kinds, fits in KNOWN if kind in kinds.split() and fits(text, "", us[2:])), None)
            if us.startswith("ok"):
                skipped[kind] += 1
            elif kind == "image" and "support the option" in us:
                # Two things are wrong, a size and an option that nobody knows, and the original told the other one.
                two += 1
            elif reason:
                known[reason] += 1
            else:
                bad.append((kind, text, "read", us))
            continue
        them, us = them.strip("\n"), us.strip("\n")
        # Bytes that are not text come out as they can.
        if kind == "json" and us.startswith("ok"):
            us = "ok"
        if them == us or ("stray" in them and re.sub("\ufffd+", "?", them) == re.sub("\ufffd+", "?", us)):
            same[kind, us[:2]] += 1
            continue
        # Which one of several is told is not fixed.
        one = r"(does(n't| not) support the option|is unexpected|are unexpected)"
        if re.search(one, them) and re.search(one, us):
            same[kind, "no"] += 1
            continue
        reason = next((n for n, kinds, fits in KNOWN if kind in kinds.split() and fits(text, them[2:], us[2:])), None)
        if reason:
            known[reason] += 1
        else:
            bad.append((kind, text, them, us))
    print("the same:", ", ".join(f"{k} {'read' if ok == 'ok' else 'refused'} {n}" for (k, ok), n in sorted(same.items())))
    print("read by both, and not possible for the original afterwards:", dict(skipped))
    print("with two things wrong, and each told another:", two)
    for n, c in known.items():
        print(f"known: {n}: {c}")
    for kind, text, them, us in bad[:a.show]:
        print(f"DIFFERENT {kind} {text[:400]!r}\n   original {them[:300]!r}\n   ours     {us[:300]!r}")
    print(len(cases), "cases,", len(bad), "differences")
    sys.exit(bool(bad))


if __name__ == "__main__":
    main()
