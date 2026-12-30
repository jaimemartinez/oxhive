#!/usr/bin/env python3
"""That no test counts as passed without having been run.

    packaging/ignored.py check     fails if there is something to correct
    packaging/ignored.py list      each ignored test with who runs it

A test that needs what a computer may not have is ignored, with its reason, and is written in packaging/ignored.txt with who runs it:
a workflow, a program that a workflow calls, or another test of its own file. It never returns instead: without what it needs, it
fails. Here it is looked at that each ignored one is on the list, that whoever is there really names it, and that no test leaves
because something is missing. That last thing is known by how it is usually written, so it does not see everything."""
import pathlib, re, subprocess, sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
LIST = "packaging/ignored.txt"
# Those that were there before anybody looked. No new one may say this.
NOBODY = "nobody-yet"
TEST = re.compile(r"\s*#\[(tokio::)?test\b")
IGNORED = re.compile(r"\s*#\[(?:cfg_attr\(.+?, *)?ignore\b(?: *= *\"([^\"]*)\")?")
FN = re.compile(r"\s*(?:pub(?:\([^)]*\))? )?(?:async )?fn (\w+)")
VAR = r"env::var(?:_os)?\("
SAYS = r"(?:e?println!\([^;]*;\s*)?"
# In a test: it looks whether something is there, and leaves.
LEAVES = [
    (re.compile(VAR + r"[^;{]*?\belse \{\s*" + SAYS + "return"), "leaves without a variable"),
    (re.compile(r"^    if [^{;]*(?:\.is_none\(\)|\.is_err\(\)|\.exists\(\)|\.is_file\(\))[^{;]*\{\s*" + SAYS + r"return;?\s*\}", re.M), "leaves if something is missing"),
    (re.compile(r"^    let Some\([^=]*= \w+\(\) else \{\s*" + SAYS + "return", re.M), "leaves if something is missing"),
    (re.compile(r"println!\(\"[^\"]*\b(?:not tried|skipped)"), "says that it was not tried, and passes"),
]


def files():
    out = subprocess.run(["git", "ls-files", "-z", "--", "crates", "packaging", ".github"], cwd=ROOT, stdout=subprocess.PIPE, check=True).stdout.decode()
    return [f for f in out.split("\0") if f and (ROOT / f).is_file()]


def read(f):
    return (ROOT / f).read_text(encoding="utf-8", errors="replace")


def tests(text):
    """Each test: its name, its line, whether it is ignored, why, and its body."""
    lines, i = text.split("\n"), 0
    while i < len(lines):
        if not TEST.match(lines[i]):
            i += 1
            continue
        # Its other attributes may be before this one or after.
        first = i
        while first and lines[first - 1].lstrip().startswith("#["):
            first -= 1
        n = next(k for k in range(i, len(lines)) if FN.match(lines[k]))
        marks = [m for l in lines[first:n] if (m := IGNORED.match(l))]
        ind = len(lines[n]) - len(lines[n].lstrip())
        end = n if lines[n].rstrip().endswith("}") else next((k for k in range(n + 1, len(lines)) if lines[k] == " " * ind + "}"), n)
        yield FN.match(lines[n]).group(1), n + 1, bool(marks), marks[0].group(1) if marks else None, "\n".join(l[ind:] for l in lines[n:end + 1])
        i = end + 1


def without_comments(text):
    return "\n".join(l for l in text.splitlines() if not l.lstrip().startswith("#"))


def names(own, name, stem, text):
    """Whether that file names the test, or asks for all the ignored ones of its file."""
    if own:
        return len(re.findall(rf"\b{name}\b", text)) > 1
    text = without_comments(text)
    whole = re.compile(rf"--test {re.escape(stem)}(?![\w-])")
    every = any(whole.search(p) and "--ignored" in p and "--exact" not in p for p in re.split(r"\n|&&", text))
    return every or bool(re.search(rf"\b{name}\b", text)) or "--ignored" in text and "--exact" not in text and bool(whole.search(text))


def look():
    wrong, seen, every = [], {}, files()
    for n, l in enumerate(read(LIST).splitlines(), 1):
        parts = l.split()
        if not parts or l.startswith("#"):
            continue
        if len(parts) != 3 or tuple(parts[:2]) in seen:
            wrong.append(f"{LIST}:{n}: it has to be FILE TEST WHO, once")
            continue
        seen[tuple(parts[:2])] = parts[2]
    workflows = {f: without_comments(read(f)) for f in every if f.startswith(".github/workflows/")}
    programs = {f: without_comments(read(f)) for f in every if f.endswith((".sh", ".py", ".mjs"))}

    def called(f, been=()):
        """By a workflow, or by a program that one calls."""
        name = re.compile(rf"(?<![\w-]){re.escape(pathlib.Path(f).name)}\b")
        return any(name.search(t) for t in workflows.values()) or any(p not in (f, *been) and name.search(t) and called(p, (*been, f)) for p, t in programs.items())

    left = dict(seen)
    for f in every:
        if not f.startswith("crates/") or not f.endswith(".rs"):
            continue
        text = read(f)
        for name, line, ignored, why, body in tests(text):
            at, who = f"{f}:{line}: {name}", seen.get((f, name))
            if ignored:
                left.pop((f, name), None)
                if not why:
                    wrong.append(f"{at} is ignored without saying why")
                if not who:
                    wrong.append(f"{at} is ignored, and {LIST} does not say who runs it")
                elif who == NOBODY:
                    pass
                elif who not in every:
                    wrong.append(f"{at}: {who} is not in the repository")
                elif not names(who == f, name, pathlib.Path(f).stem, read(who)):
                    wrong.append(f"{at}: {who} does not name it")
                elif who != f and who not in workflows and not called(who):
                    wrong.append(f"{at}: no workflow calls {who}")
                # It is a part of another test, started as a program: without who starts it, it has nothing to do.
                if who == f:
                    continue
            wrong += [f"{at} {what}" for how, what in LEAVES if how.search(body)]
        # What the tests share.
        if "/tests/" in f or f.endswith("tests.rs"):
            for m in re.finditer(VAR + r"\"OXHIVE_\w*\"[^;{]*?\belse \{\s*return [^}\s]", text):
                wrong.append(f"{f}:{text[:m.start()].count(chr(10)) + 1}: without that variable it gives nothing, and whoever asks passes")
    return seen, wrong + [f"{LIST}: {f} has no ignored test {name}" for f, name in left]


if __name__ == "__main__":
    if sys.argv[1:] not in (["check"], ["list"]):
        sys.exit(__doc__)
    seen, wrong = look()
    if sys.argv[1] == "list":
        for (f, name), who in seen.items():
            print(f"{name}\n    {f}\n    {who}")
    if wrong:
        sys.exit("\n".join(wrong))
    alone = [name for (_, name), who in seen.items() if who == NOBODY]
    print(f"{len(seen)} tests are ignored" + (f", and nobody runs these {len(alone)} yet: {', '.join(alone)}" if alone else ", and somebody runs each one"))
