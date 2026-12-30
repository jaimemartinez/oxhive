#!/usr/bin/env python3
"""Asks a QEMU that is built, with everything it can emulate, what it has: list.py SOURCE BUILD OUT.json

What its own tools say: meson for the tests, each program of tests for its cases, make for the programs that try the processors, and each
qemu-system for its machines, devices and processors."""
import ast, concurrent.futures, glob, json, os, re, subprocess, sys

FORMATS = ["raw", "parallels", "qcow", "qcow2", "qed", "vdi", "vpc", "vhdx", "vmdk", "luks"]
# These are for the tests that name them, and not for those that say `generic`.
NAMED = ["bochs", "cloop", "dmg", "vvfat"]
PROTOCOLS = ["file", "rbd", "nbd", "ssh", "nfs", "fuse"]


def run(args, env=None, cwd=None, limit=180):
    try:
        r = subprocess.run(args, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.PIPE, env={**os.environ, **(env or {})}, cwd=cwd, timeout=limit)
        return r.returncode, r.stdout.decode(errors="replace"), r.stderr.decode(errors="replace")
    except subprocess.TimeoutExpired:
        return -1, "", "it did not end"


def cases(test):
    """The cases of one of the tests that meson knows."""
    cmd, suites = test["cmd"], [s.split(":")[-1] for s in test["suite"]]
    if "--tap" in cmd and "-k" in cmd:
        code, out, err = run([cmd[0], "-l", "-m", "thorough"], test["env"], BUILD)
        # The library that runs them writes each name after "# " since its version 2.80.
        found = re.findall(r"^(?:# )?(/.+)$", out, re.M)
        return found, "" if found else f"{code} {(err or out).strip()[-300:]}"
    if any(s.startswith("func-") for s in suites):
        with open(cmd[-1], encoding="utf-8") as f:
            tree = ast.parse(f.read())
        return [f"{c.name}.{m.name}" for c in tree.body if isinstance(c, ast.ClassDef) for m in c.body if isinstance(m, ast.FunctionDef) and m.name.startswith("test")], ""
    schemas = [os.path.basename(a) for a in cmd if a.endswith(".json")]
    return (schemas if len(schemas) > 1 else [test["name"]]), ""


def meson():
    code, out, err = run(["pyvenv/bin/meson", "introspect", "--tests", "."], cwd=BUILD)
    assert code == 0, err
    tests = json.loads(out)
    with concurrent.futures.ThreadPoolExecutor(os.cpu_count()) as pool:
        for t, (found, wrong) in zip(tests, pool.map(cases, tests)):
            yield {"name": t["name"], "suites": t["suite"], "cases": found, "wrong": wrong}


def processors():
    """The programs that try the instructions, with every one that a compiler that knew everything would build."""
    with open(f"{SOURCE}/configure", encoding="utf-8") as f:
        compilers = set(re.findall(r"^: \$\{cross_prefix_(\w+)=", f.read(), re.M))
    for path in sorted(glob.glob(f"{SOURCE}/configs/targets/*.mak")):
        target = os.path.basename(path)[:-4]
        cpu, kind = target.split("-", 1)
        if kind == "bsd-user" or cpu.replace("xtensaeb", "xtensa") not in compilers | {"xtensa"}:
            continue
        if kind == "softmmu" and not glob.glob(f"{SOURCE}/tests/tcg/{cpu}/Makefile.softmmu-target"):
            continue
        at = f"/tmp/tcg/{target}"
        os.makedirs(at, exist_ok=True)
        # `true` as a compiler has every option that it is asked about.
        code, out, err = run(["make", "-s", "-f", f"{SOURCE}/tests/tcg/Makefile.target", f"TARGET={target}", f"TARGET_NAME={cpu}", f"SRC_PATH={SOURCE}", "CC=true", "CONFIG_PLUGIN=y", "BUILD_STATIC=y",
                              f"QEMU={BUILD}/qemu-{cpu if kind == 'linux-user' else 'system-' + cpu}", "HAVE_GDB_BIN=/usr/bin/gdb-multiarch", "GDB=/usr/bin/gdb-multiarch",
                              "--eval=list-of-ours: ; @printf '%s\\n' $(sort $(RUN_TESTS))", "list-of-ours"], cwd=at)
        found = [l for l in out.split() if l.startswith("run-")]
        yield {"name": target, "cases": found, "wrong": "" if found else f"{code} {err.strip()[-300:]}"}


def disks():
    """Each file of the iotests, with the formats and protocols that it accepts by its own declaration: what QEMU's `check` would run and not skip. The cache, the
    way of reading and the options of an image are not counted. A file that declares twice has to accept both."""
    def declared(text, python):
        found = {}
        if python:
            for call in (n for n in ast.walk(ast.parse(text)) if isinstance(n, ast.Call)):
                for k in call.keywords:
                    m = re.fullmatch(r"(un)?supported_(fmt|protocol)s", k.arg or "")
                    if m and isinstance(k.value, (ast.List, ast.Tuple)):
                        found.setdefault((m[2][:5], bool(m[1])), []).append([ast.literal_eval(e) for e in k.value.elts])
        for un, what, words in re.findall(r"^\s*_(un)?supported_(fmt|proto)\s+([^#\n]+)", text, re.M):
            # The format that is being tried, in the branch of those whose options go another way: `check` does it only for luks.
            found.setdefault((what, bool(un)), []).append(words.replace("$IMGFMT", "luks").split())
        return found

    for path in sorted(glob.glob(f"{SOURCE}/tests/qemu-iotests/[0-9][0-9][0-9]") + glob.glob(f"{SOURCE}/tests/qemu-iotests/tests/*")):
        if path.endswith((".out", ".py", ".inc")) or ".out." in path:
            continue
        with open(path, encoding="utf-8", errors="replace") as f:
            text = f.read()
        found = declared(text, "python" in text.split("\n", 1)[0])
        def takes(what, name, generic):
            return all(name in d or generic and "generic" in d or not d for d in found.get((what, False), [])) and not any(name in d for d in found.get((what, True), []))
        named = {f for d in found.get(("fmt", False), []) for f in d}
        group = re.search(r"^# group: *(.*)$", text, re.M)
        yield {"name": os.path.relpath(path, f"{SOURCE}/tests/qemu-iotests").replace(os.sep, "/"), "formats": [f for f in FORMATS + NAMED if (f in FORMATS or f in named) and takes("fmt", f, f in FORMATS)],
               "protocols": [p for p in PROTOCOLS if takes("proto", p, True)], "groups": group[1].split() if group else []}


def programs():
    for path in sorted(glob.glob(f"{BUILD}/qemu-system-*")):
        if os.path.isdir(path) or not os.access(path, os.X_OK) or not re.fullmatch(r"qemu-system-\w+", os.path.basename(path)):
            continue
        out = {k: run([path, *a])[1] for k, a in {"machines": ["-machine", "help"], "devices": ["-device", "help"], "processors": ["-cpu", "help"], "accelerators": ["-accel", "help"]}.items()}
        yield {
            "name": os.path.basename(path)[len("qemu-system-"):],
            "machines": [m for m in re.findall(r"^(\S+) +(\S.*)$", out["machines"], re.M) if m[0] != "Supported"],
            "devices": re.findall(r'^name "([^"]+)"', out["devices"], re.M),
            "accelerators": out["accelerators"].splitlines()[1:],
            "processors": out["processors"].splitlines(),
        }


if __name__ == "__main__":
    SOURCE, BUILD = map(os.path.abspath, sys.argv[1:3])
    users = [os.path.basename(p) for p in glob.glob(f"{BUILD}/qemu-*") if os.path.isfile(p) and re.fullmatch(r"qemu-(?!img|io|nbd|ga|edid|keymap|system)\w+", os.path.basename(p))]
    whole = {"tests": list(meson()), "tcg": list(processors()), "iotests": list(disks()), "programs": list(programs()), "users": sorted(users)}
    with open(sys.argv[3], "w", encoding="utf-8", newline="\n") as f:
        json.dump(whole, f, indent=1, sort_keys=True)
    for k in ("tests", "tcg"):
        print(k, len(whole[k]), "with", sum(len(t["cases"]) for t in whole[k]), "cases")
        for t in whole[k]:
            if t["wrong"] or not t["cases"]:
                print("  not listed:", t["name"], t["wrong"])
    print("iotests", len(whole["iotests"]), "with", sum(len(t["formats"]) * len(t["protocols"]) for t in whole["iotests"]), "cases")
    for p in whole["programs"]:
        print(p["name"], len(p["machines"]), "machines", len(p["devices"]), "devices", len(p["processors"]), "lines of processors")
