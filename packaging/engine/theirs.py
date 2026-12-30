#!/usr/bin/env python3
"""Runs each case of the qtest programs by itself, in the folder where they are: theirs.py CASES.tsv [TEST...]. theirs.sh prepares it.

One line for each case, passed, skipped or FAILED, and what the test and the program said if it did not pass. A case counts as passed only if it says so."""
import collections, concurrent.futures, os, re, signal, subprocess, sys, tempfile

LIMIT = float(os.environ.get("SECONDS_EACH", 120))
ENV = {**os.environ, "QTEST_QEMU_BINARY": "./qemu-system-x86_64", "QTEST_QEMU_IMG": "./qemu-img", "QTEST_QEMU_STORAGE_DAEMON_BINARY": "./storage-daemon/qemu-storage-daemon",
       "G_TEST_DBUS_DAEMON": os.path.abspath("tests/dbus-vmstate-daemon.sh"), "PYTHON": sys.executable}


def one(test, case):
    with tempfile.TemporaryFile() as out, tempfile.TemporaryFile() as err:
        p = subprocess.Popen([f"tests/qtest/{test}", "--tap", "-k", "-m", "thorough", "-p", case], stdin=subprocess.DEVNULL, stdout=out, stderr=err, env=ENV, start_new_session=True)
        try:
            code = p.wait(LIMIT)
        except subprocess.TimeoutExpired:
            code = None
        # What it started and left behind goes too.
        try:
            os.killpg(p.pid, signal.SIGKILL)
        except ProcessLookupError:
            pass
        p.wait()
        texts = []
        for f in (out, err):
            f.seek(0)
            texts.append(f.read().decode(errors="replace").splitlines())
    said, wrong = texts
    ends = [l for l in said if re.match(rf"(not )?ok \d+ {re.escape(case)}(\s|$)", l)]
    if code == 0 and len(ends) == 1 and ends[0].startswith("ok"):
        skipped = re.search(r"# SKIP *(.*)", ends[0])
        return ("skipped", [skipped[1]] if skipped[1] else []) if skipped else ("passed", [])
    why = [l for l in said if re.match(r"not ok|Bail out!", l)][:1]
    why += [l for l in wrong if l.strip() and not l.startswith("# ")][-3:]
    if code is None:
        why.append(f"it did not end in {LIMIT:g} s")
    elif not why:
        why.append(f"the test ended with {code}" if code else "it did not run that case")
    return "FAILED", why


def main():
    with open(sys.argv[1], encoding="utf-8") as f:
        every = [tuple(l.rstrip("\n").split("\t")) for l in f if not l.startswith("#")]
    names = {t for t, _ in every}
    for t in sys.argv[2:]:
        if t not in names:
            sys.exit(f"there is no test {t}")
    run = [c for c in every if not sys.argv[2:] or c[0] in sys.argv[2:]]
    count, by = collections.Counter(), collections.defaultdict(collections.Counter)
    with concurrent.futures.ThreadPoolExecutor(int(os.environ.get("JOBS", 0)) or os.cpu_count()) as pool:
        for (test, case), (how, why) in zip(run, pool.map(lambda c: one(*c), run)):
            count[how] += 1
            by[test][how] += 1
            print(f"{how:8} {test} {case}", flush=True)
            for l in dict.fromkeys(why):
                print(f"         {l[:400]}")
    print()
    for t, c in by.items():
        print(f"{c['passed']} of {sum(c.values())} {t}" + (f", {c['skipped']} skipped" if c["skipped"] else ""))
    print(f"\n{count['passed']} pass of {len(run)} that were run ({count['skipped']} skipped, {count['FAILED']} failed). The qtest of x86_64 are {len(every)}.")
    sys.exit(count["passed"] != len(run))


if __name__ == "__main__":
    main()
