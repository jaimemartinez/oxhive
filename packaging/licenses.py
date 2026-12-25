#!/usr/bin/env python3
"""The licences of the libraries that are compiled inside Oxhive.

    packaging/licenses.py check         fails if a library cannot be used under one of ALLOWED, and nobody READ its own
    packaging/licenses.py text TARGET   writes the notices of what is inside the programs for that system

Whoever receives the package receives those libraries, and their licences ask that their notices go with it.
The texts come from the sources that cargo downloads. If one is missing it fails: a package without
the notices that it owes is not made."""
import collections, html, json, os, re, subprocess, sys

# All of them let the programs be given away with no more than their notices. A new one is for a person to read first.
ALLOWED = {"0BSD", "Apache-2.0", "Apache-2.0 WITH LLVM-exception", "BSD-3-Clause", "CC0-1.0", "ISC", "MIT", "MIT-0", "Unicode-3.0", "Zlib"}
# Read by a person, for that library only: another one under the same licence is for a person to read again.
# Both have their text in THIRD-PARTY.md.
READ = {
    "jpeg-encoder": "(MIT OR Apache-2.0) AND IJG",  # asks to say that it is based on the work of the Independent JPEG Group
    "webpki-roots": "CDLA-Permissive-2.0",  # data, the roots of the certificates: asks to give its text with it
}
# Texts that carry another name, or that are not texts.
NAME = re.compile(r"^(un)?licen[cs]e|^copying|^notice|^copyright|^patents", re.I)
CODE = re.compile(r"\.(rs|c|h|py|js|go|toml|json|ya?ml|sh|pl|S)$", re.I)


def allowed(expression):
    """Whether some choice of the expression (SPDX) needs only what is in ALLOWED."""
    words = re.findall(r"\(|\)|[^\s()]+", expression.replace("/", " OR "))

    def either():
        good = both()
        while words and words[0] == "OR":
            words.pop(0)
            good = both() or good
        return good

    def both():
        good = one()
        while words and words[0] == "AND":
            words.pop(0)
            good = one() and good
        return good

    def one():
        if not words or words[0] in ("OR", "AND", "WITH", ")"):
            raise ValueError(f"not understood: {expression!r}")
        word = words.pop(0)
        if word == "(":
            good = either()
            if not words or words.pop(0) != ")":
                raise ValueError(f"not understood: {expression!r}")
            return good
        if words and words[0] == "WITH":
            words.pop(0)
            word += " WITH " + (words.pop(0) if words else "")
        return word in ALLOWED

    good = either()
    if words:
        raise ValueError(f"not understood: {expression!r}")
    return good


def metadata(*more):
    out = subprocess.run(["cargo", "metadata", "--locked", "--format-version", "1", *more], stdout=subprocess.PIPE, check=True).stdout
    return json.loads(out)


def check():
    bad = []
    for p in metadata()["packages"]:
        if p["source"] is None:
            continue
        try:
            good = p["license"] and (allowed(p["license"]) or READ.get(p["name"]) == p["license"])
        except ValueError:
            good = False
        if not good:
            bad.append(f"{p['name']} {p['version']}: {p['license'] or 'it does not say its licence'}")
    if bad:
        sys.exit("These libraries have a licence that nobody has accepted yet (ALLOWED and READ, in packaging/licenses.py):\n  " + "\n  ".join(bad))


def inside(meta):
    """What ends in the programs, or helps to write a part of them: neither the tests nor the tools of a build."""
    nodes, seen = {n["id"]: n for n in meta["resolve"]["nodes"]}, set()
    todo = list(meta["workspace_members"])
    while todo:
        i = todo.pop()
        if i in seen:
            continue
        seen.add(i)
        todo += [d["pkg"] for d in nodes[i]["deps"] if any(k["kind"] is None for k in d["dep_kinds"])]
    return sorted((p for p in meta["packages"] if p["id"] in seen and p["source"]), key=lambda p: (p["name"], p["version"]))


def texts(folder):
    for at, below, files in os.walk(folder):
        below[:] = sorted(d for d in below if d not in ("target", ".git", "tests"))
        for f in sorted(files):
            if (NAME.search(f) or os.path.basename(at).lower() in ("licenses", "license")) and not CODE.search(f):
                with open(os.path.join(at, f), "rb") as t:
                    text = t.read().decode("utf-8", "replace").replace("\r\n", "\n").strip("\n")
                # Some are only the name of the one that they were a link to.
                if len(text) > 60:
                    yield text


def heading(folder):
    """Some have their licence only at the beginning of the code."""
    try:
        with open(os.path.join(folder, "src/lib.rs"), encoding="utf-8") as f:
            top = re.match(r"\s*/\*(.*?)\*/", f.read(), re.S)
    except OSError:
        return []
    words = "\n".join(re.sub(r"^ \*? ?", "", l).rstrip() for l in top[1].split("\n")).strip("\n") if top else ""
    return [words] if "Copyright" in words and "Permission is hereby granted" in words else []


def text(target):
    # A build does not download all that is needed to list them: cargo brings the rest, with the sums of the lock file.
    meta = metadata("--filter-platform", target)
    packages, found, silent = inside(meta), collections.defaultdict(list), []
    called = lambda p: f"{p['name']} {p['version']}"
    kept = {}
    for p in packages:
        folder = os.path.dirname(p["manifest_path"])
        mine = {" ".join(t.split()): t for t in list(texts(folder)) or heading(folder)}
        for k, t in mine.items():
            kept.setdefault(k, t)
            found[k].append(called(p))
        if not mine:
            silent.append(p)
    apache = max((k for k in found if "Apache License Version 2.0, January 2004" in k and "END OF TERMS AND CONDITIONS" in k), key=lambda k: len(found[k]), default=None)
    lost = [called(p) for p in silent if not (apache and re.search(r"(^|[\s(/])Apache-2\.0($|[\s)/])", p["license"] or "") and " AND " not in p["license"])]
    if lost:
        sys.exit("These libraries bring no text of their licence, and it has to be found: " + ", ".join(lost))
    for p in silent:
        found[apache].append(called(p))
    out = ["Oxhive is under the Apache License 2.0 (see the file copyright). Its programs have these libraries inside,", "each with the licence that it declares. Their notices follow, each text once.", ""]
    out += [f"  {called(p)}: {p['license']}" + (f" ({p['repository']})" if p["repository"] else "") for p in packages]
    out += ["", "They also have the standard library of Rust (https://github.com/rust-lang/rust), under MIT OR Apache-2.0."]
    if any("IJG" in p["license"] for p in packages):
        # Those words are a condition of that licence.
        out += ["", "This software is based in part on the work of the Independent JPEG Group."]
    if silent:
        out += ["", "These bring no text of their own, and are used here under the Apache License 2.0:"]
        out += [f"  {called(p)}, by {', '.join(re.sub(r' *<[^>]*>', '', a) for a in p['authors']) or 'its contributors'}" for p in silent]
    for k in sorted(found, key=lambda k: (-len(found[k]), found[k])):
        out += ["", "=" * 100, *(f"  {n}" for n in found[k]), "=" * 100, "", kept[k]]
    root = subprocess.run(["rustc", "--print", "sysroot"], stdout=subprocess.PIPE, text=True, check=True).stdout.strip()
    rust = os.path.join(root, "share/doc/rust/COPYRIGHT-library.html")
    if os.path.exists(rust):
        with open(rust, encoding="utf-8") as f:
            page = re.sub(r"<(style|script).*?</\1>|<!--.*?-->", "", f.read(), flags=re.S)
        page = html.unescape(re.sub(r"<[^>]+>", "", page))
        out += ["", "=" * 100, "  the standard library of Rust", "=" * 100, "", re.sub(r"\n\s*\n\s*\n+", "\n\n", page).strip()]
    else:
        print("the notices of the standard library of Rust are not in this toolchain: only its licence is told", file=sys.stderr)
    sys.stdout.reconfigure(encoding="utf-8", newline="\n")
    print("\n".join(out))


def test():
    good = ["MIT", "MIT/Apache-2.0", "MIT OR LGPL-2.1-or-later", "ISC AND (Apache-2.0 OR GPL-2.0)", "Apache-2.0 WITH LLVM-exception", "(MIT)"]
    bad = ["GPL-3.0", "MIT AND GPL-3.0", "(MIT OR ISC) AND MPL-2.0", "GPL-2.0 WITH Classpath-exception-2.0", "MIT WITH x", "mit", "GPL-2.0 OR LGPL-2.1 AND MIT"]
    broken = ["", "MIT OR", "MIT ISC", "(MIT", "MIT)", "AND MIT"]
    assert all(map(allowed, good)) and not any(map(allowed, bad))
    for b in broken:
        try:
            allowed(b)
        except ValueError:
            continue
        raise AssertionError(b)


if __name__ == "__main__":
    os.chdir(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
    if sys.argv[1:] == ["check"]:
        test()
        check()
    elif len(sys.argv) == 3 and sys.argv[1] == "text":
        text(sys.argv[2])
    else:
        sys.exit(__doc__)
