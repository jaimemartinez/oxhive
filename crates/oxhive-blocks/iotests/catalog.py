"""What run.py and inventory.py share: which tests there are, what each one is for, and the files of results."""

import ast
import os
import re
import shlex
import sys
import warnings
from dataclasses import dataclass
from pathlib import Path

FORMATS = "raw bochs cloop parallels qcow qcow2 qed vdi vpc vhdx vmdk luks dmg vvfat".split()
PROTOCOLS = "file rbd nbd ssh nfs fuse".split()
ONLY_BY_NAME = {"bochs", "cloop", "dmg", "vvfat"}
STATES = ("pass", "fail", "notrun", "different")  # the last one, on purpose

BASH_WORDS = {
    "_supported_fmt": "supported_fmts",
    "_unsupported_fmt": "unsupported_fmts",
    "_supported_proto": "supported_protocols",
    "_unsupported_proto": "unsupported_protocols",
}
BASH_LINE = re.compile(rf"^([ \t]*)({'|'.join(BASH_WORDS)})[ \t]+(.*)$", re.M)


@dataclass(frozen=True)
class Test:
    name: str  # with its folder, if it has one
    groups: tuple
    formats: tuple
    protocols: tuple

    @property
    def base(self):
        return self.name.rpartition("/")[2]

    def is_for(self, fmt, protocol):
        return fmt in self.formats and protocol in self.protocols


def warn(text):
    print(f"warning: {text}", file=sys.stderr)


def said_in_bash(name, text):
    for indent, word, rest in BASH_LINE.findall(text.replace("\\\n", " ")):
        if indent and word != "_unsupported_fmt":
            continue
        try:
            words = shlex.split(rest, comments=True)
        except ValueError as error:
            warn(f"{name}: {word}: {error}")
            continue
        if indent:
            # Such a line acts when the options go in the syntax that check turns on for luks.
            words = ["luks" if w == "$IMGFMT" else w for w in words]
        yield BASH_WORDS[word], words


def said_in_python(name, text):
    try:
        with warnings.catch_warnings():
            warnings.simplefilter("ignore")
            tree = ast.parse(text)
    except (SyntaxError, ValueError) as error:
        warn(f"{name}: cannot be parsed, taken as for any format and protocol: {error}")
        return
    for node in ast.walk(tree):
        for argument in node.keywords if isinstance(node, ast.Call) else ():
            if argument.arg in BASH_WORDS.values():
                try:
                    words = ast.literal_eval(argument.value)
                except ValueError:
                    words = None
                if isinstance(words, (list, tuple)) and all(isinstance(w, str) for w in words):
                    yield argument.arg, list(words)
                else:
                    warn(f"{name}: {argument.arg} is not a list of texts, taken as not said")


def choose(name, said, kind, everything, generic):
    def expand(words):
        for word in words:
            if word not in everything and word != "generic":
                warn(f"{name}: {word} is not in the known {kind}")
        return set(words) | (generic if "generic" in words else set())

    # A test that says it more than once has to pass all of them.
    allowed = set(everything) if any(k == f"supported_{kind}" and w for k, w in said) else set(generic)
    for key, words in said:
        if key == f"supported_{kind}" and words:
            allowed &= expand(words)
        elif key == f"unsupported_{kind}":
            allowed -= expand(words)
    return tuple(x for x in everything if x in allowed)


def read_test(path, name):
    text = path.read_text(encoding="utf-8", errors="replace")
    first = text.partition("\n")[0]
    if "python" in first:
        said = list(said_in_python(name, text))
    else:
        if not re.search(r"\b(ba)?sh\b", first):
            warn(f"{name}: its first line names neither Bash nor Python")
        said = list(said_in_bash(name, text))
    groups = re.search(r"^# group:(.*)$", text, re.M)
    test = Test(
        name,
        tuple(groups[1].split()) if groups else (),
        choose(name, said, "fmts", FORMATS, set(FORMATS) - ONLY_BY_NAME),
        choose(name, said, "protocols", PROTOCOLS, set(PROTOCOLS)),
    )
    if not test.formats or not test.protocols:
        warn(f"{name}: is for no known format or protocol, and is not counted")
    return test


def find_tests(folder):
    """Every test of the folder, by the order of their names."""
    folder = Path(folder)
    found = [p for p in folder.iterdir()
             if re.fullmatch(r"[0-9]{3}", p.name) and p.is_file() and os.access(p, os.X_OK)]
    named = folder / "tests"
    if named.is_dir():
        found += [p for p in named.iterdir() if p.is_file() and ".out" not in p.name and ".py" not in p.name]
    if not found:
        raise SystemExit(f"error: there are no tests in {folder}")
    return [read_test(p, p.relative_to(folder).as_posix()) for p in sorted(found)]


def write_results(path, fmt, protocol, results):
    """results: {test: (state, reason)}"""
    with open(path, "w", encoding="utf-8", newline="\n") as file:
        for test, (state, reason) in results.items():
            file.write(f"{fmt} {protocol} {test} {state} {reason}".rstrip() + "\n")


def read_results(path):
    """{(test, format, protocol): (state, reason)}"""
    results = {}
    with open(path, encoding="utf-8") as file:
        for number, line in enumerate(file, 1):
            if not line.strip():
                continue
            words = line.rstrip("\n").split(" ", 4)
            if len(words) < 4 or words[3] not in STATES:
                raise SystemExit(f"error: {path}:{number}: this is not a result")
            fmt, protocol, test, state = words[:4]
            results[test, fmt, protocol] = (state, words[4] if len(words) == 5 else "")
    return results
