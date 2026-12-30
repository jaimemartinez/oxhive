#!/usr/bin/env python3
"""Runs the iotests of a format and a protocol, and leaves one line for each in OUT/FORMAT-PROTOCOL.results.

With --part I/N the files are FORMAT-PROTOCOL.I-N.results and .log, and inventory.py takes them all together.

The programs come from the environment, as whole paths: QEMU_PROG, QEMU_IMG_PROG, QEMU_IO_PROG, QEMU_NBD_PROG
and QSD_PROG. The tests write in folders made below TEST_DIR (OUT if it is not set) and SOCK_DIR (/tmp).
It ends with 1 if any test failed, and with 2 if check ran none.
"""

import argparse
import collections
import ctypes
import os
import re
import shutil
import signal
import subprocess
import sys
import tempfile
import time
from pathlib import Path

import catalog

PROGRAMS = ("QEMU_PROG", "QEMU_IMG_PROG", "QEMU_IO_PROG", "QEMU_NBD_PROG", "QSD_PROG")
PR_SET_CHILD_SUBREAPER = 36

ANSWER = re.compile(
    r"(?P<name>\S+)\s+\[?(?P<state>pass|fail|not run)\]?(?:\s*\[[^\]]*\]){1,2}"
    r"(?:\s*[\d.]+s\b)?(?:\s*\(last:[^)]*\))?\s*(?P<text>.*)")
STARTED = re.compile(r"(?P<name>\S+)\s.*\bstarted\b")


class NothingRan(Exception):
    """check ended without a word about any test. Has the results, and the last line that it said."""


def one_line(text):
    return "".join(c if c.isprintable() else " " for c in text).strip()[:300]


def adopt_orphans():
    """Makes the daemons that a test leaves behind children of this process, so that they can be found."""
    if sys.platform == "linux":
        libc = ctypes.CDLL(None, use_errno=True)
        if libc.prctl(PR_SET_CHILD_SUBREAPER, 1, 0, 0, 0):
            raise OSError(ctypes.get_errno(), "prctl")


def descendants():
    children = collections.defaultdict(list)
    for stat in Path("/proc").glob("[0-9]*/stat"):
        try:
            # The name of the program goes between parentheses, and may have anything inside.
            parent = stat.read_bytes().rpartition(b")")[2].split()[1]
        except (OSError, IndexError):
            continue
        children[int(parent)].append(int(stat.parent.name))
    found, left = [], [os.getpid()]
    while left:
        new = children.pop(left.pop(), [])
        found += new
        left += new
    return found


def kill_all(check):
    """Kills check and all that came from it, also what went to another session."""
    end = time.monotonic() + 30
    while left := descendants():
        for pid in left:
            try:
                os.kill(pid, signal.SIGKILL)
            except (ProcessLookupError, PermissionError):
                pass
        check.poll()  # before the others, or its status would be lost
        try:
            while check.returncode is not None and os.waitpid(-1, os.WNOHANG)[0]:
                pass
        except ChildProcessError:
            pass
        if time.monotonic() > end:
            catalog.warn(f"these processes cannot be killed: {left}")
            return
        time.sleep(0.02)
    check.wait()


def read_answers(output, bases):
    """{base name: (state, reason)} of those that ended, and the set of those that are known to have started."""
    answers, started, differs = {}, set(), {}
    lines = [line.rpartition("\r")[2] for line in output.replace("\r\n", "\n").split("\n")]
    current = None
    for line, following in zip(lines, lines[1:] + [""]):
        if line.startswith("--- ") and following.startswith("+++ "):
            expected = line[4:].split("\t")[0].strip().rpartition("/")[2]
            named = [b for b in bases if re.fullmatch(re.escape(b) + r"(\.[^.]+)?\.out(\.[^.]+)?", expected)]
            current = max(named, key=len, default=None)
        elif line.startswith("+++ ") and current and current not in differs:
            continue
        elif line[:1] in ("-", "+"):
            if current:
                differs.setdefault(current, one_line(line))
        elif (match := ANSWER.fullmatch(line)) and match["name"] in bases:
            if answers.get(match["name"], ("",))[0] != "fail":
                answers[match["name"]] = (match["state"].replace(" ", ""), one_line(match["text"]))
        elif (match := STARTED.match(line)) and match["name"] in bases:
            started.add(match["name"])
    for base, (state, text) in answers.items():
        if state == "fail":
            answers[base] = (state, differs.get(base) or text or "check gave no reason")
        elif state == "pass":
            answers[base] = (state, "")
    return answers, started


def run_check(options, tests, jobs, log):
    """Runs check once. Gives {test: (state, reason)} for all the tests, and those that had no time to end."""
    # check takes the names without their folder.
    bases = {test.rpartition("/")[2]: test for test in tests}
    command = ["./check", f"-{options.format}", f"-{options.protocol}", "-j", str(jobs), "--color", "off", *bases]
    work = tempfile.mkdtemp(prefix="run.", dir=os.environ.get("TEST_DIR") or options.out)
    # Sockets are made in it, and the path of a socket has to be short.
    sockets = tempfile.mkdtemp(prefix="s.", dir=os.environ.get("SOCK_DIR") or "/tmp")
    environment = dict(os.environ, TEST_DIR=os.path.abspath(work), SOCK_DIR=os.path.abspath(sockets))
    try:
        with open(log, "ab") as file:
            file.write(f"== {' '.join(command)}\n".encode())
            file.flush()
            start = file.tell()
            # Straight to the file: a pipe would stay open for as long as any daemon has it.
            check = subprocess.Popen(command, cwd=options.tests, env=environment, stdin=subprocess.DEVNULL,
                                     stdout=file, stderr=subprocess.STDOUT)
            try:
                status = check.wait(options.limit * 60)
            except subprocess.TimeoutExpired:
                status = None
            finally:
                kill_all(check)
            file.seek(0, os.SEEK_END)
            ending = "killed at the limit of time" if status is None else f"ended with {status}"
            file.write(f"== {ending}\n".encode())
    finally:
        for folder in (work, sockets):
            shutil.rmtree(folder, ignore_errors=True)
            if os.path.exists(folder):
                catalog.warn(f"{folder} could not be removed")
    with open(log, "rb") as file:
        file.seek(start)
        output = file.read().decode("utf-8", "replace").rpartition("== ")[0]

    answers, started = read_answers(output, bases)
    results = {}
    for base, test in bases.items():
        if base in answers:
            results[test] = answers[base]
        elif status is None:
            results[test] = ("fail", f"{'started, but ' if base in started else ''}had not ended"
                                     f" after {options.limit:g} minutes")
        else:
            results[test] = ("fail", f"no answer: check ended with {status}")
    if status is not None and not answers and not started:
        said = [line for line in map(one_line, output.splitlines()) if line] or ["it said nothing"]
        raise NothingRan(results, f"check ended with {status} and ran nothing: {said[-1]}")
    if status and answers and all(state != "fail" for state, _ in results.values()):
        catalog.warn(f"check ended with {status}, but no test failed: see {log}")
    return results, {bases[b] for b in bases if b not in answers} if status is None else set()


def run_all(options, tests, log):
    results, out_of_time = run_check(options, tests, options.jobs, log)
    if len(tests) == 1:
        return results
    for test, (state, reason) in results.items():
        # One that had no time already had all that there was.
        if state != "fail" or test in out_of_time:
            continue
        print(f"{test} failed, trying it alone", file=sys.stderr)
        try:
            alone = run_check(options, [test], 1, log)[0][test]
        except NothingRan as error:
            alone = ("fail", error.args[1])
        if alone[0] == "pass":
            results[test] = ("pass", f"failed beside others: {reason}")
        elif alone[0] == "fail":
            results[test] = alone
    return results


def choose_tests(options):
    tests = catalog.find_tests(options.tests)
    if not options.test:
        chosen = [t.name for t in tests if t.is_for(options.format, options.protocol)]
    else:
        names = {t.base: t.name for t in tests} | {t.name: t.name for t in tests}
        if unknown := [t for t in options.test if t not in names]:
            raise SystemExit(f"error: there is no test {' '.join(unknown)}")
        chosen = list(dict.fromkeys(names[t] for t in options.test))
    if not chosen:
        raise SystemExit(f"error: no test is for {options.format} over {options.protocol}")
    if len({name.rpartition("/")[2] for name in chosen}) != len(chosen):
        raise SystemExit("error: two tests have the same name, and check would not tell them apart")
    part, parts = options.part
    return chosen[part - 1::parts]


def positive(kind):
    def convert(text):
        value = kind(text)
        if not 0 < value < 1e6:
            raise ValueError
        return value
    convert.__name__ = "positive number"
    return convert


def part_of(text):
    if not (match := re.fullmatch(r"([0-9]+)/([0-9]+)", text)) or not 1 <= int(match[1]) <= int(match[2]):
        raise argparse.ArgumentTypeError(f"{text} is not I/N, with I from 1 to N")
    return int(match[1]), int(match[2])


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("tests", metavar="TESTS", type=Path, help="the folder tests/qemu-iotests")
    parser.add_argument("out", metavar="OUT", type=Path, help="where the results and the log are left")
    parser.add_argument("format", metavar="FORMAT", choices=catalog.FORMATS)
    parser.add_argument("protocol", metavar="PROTOCOL", choices=catalog.PROTOCOLS)
    parser.add_argument("test", metavar="TEST", nargs="*", help="only these; if none, all that are for it")
    parser.add_argument("--jobs", type=positive(int), default=os.cpu_count() or 1, metavar="N")
    parser.add_argument("--limit", type=positive(float), default=60, metavar="MINUTES",
                        help="time for each run of check (%(default)s)")
    parser.add_argument("--part", type=part_of, default=(1, 1), metavar="I/N",
                        help="only the tests whose place, counted from 0, gives I-1 as the rest of dividing it by N")
    options = parser.parse_intermixed_args()

    for variable in PROGRAMS:
        program = os.environ.get(variable, "")
        if not (os.path.isabs(program) and os.path.isfile(program) and os.access(program, os.X_OK)):
            raise SystemExit(f"error: {variable} has to be the whole path of a program, and is '{program}'")
    if not (options.tests / "check").is_file():
        raise SystemExit(f"error: there is no check in {options.tests}")
    tests = choose_tests(options)

    options.out = options.out.resolve()
    options.out.mkdir(parents=True, exist_ok=True)
    name = f"{options.format}-{options.protocol}"
    if options.part != (1, 1):
        name += ".{}-{}".format(*options.part)
    log, result_file = options.out / f"{name}.log", options.out / f"{name}.results"
    # Those of an earlier run must not pass for the ones of a run that is cut short.
    log.write_bytes(b"")
    result_file.unlink(missing_ok=True)

    signal.signal(signal.SIGTERM, lambda *_: sys.exit(143))
    adopt_orphans()
    broken = None
    try:
        results = run_all(options, tests, log) if tests else {}  # with no names, check would run them all
    except NothingRan as error:
        results, broken = error.args
    catalog.write_results(result_file, options.format, options.protocol, results)

    if broken:
        print(f"{options.format} over {options.protocol}: {broken}")
        return 2
    count = collections.Counter(state for state, _ in results.values())
    print(f"{options.format} over {options.protocol}: {len(results)} tests, {count['pass']} pass, "
          f"{count['fail']} fail, {count['notrun']} not run")
    for test, (state, reason) in results.items():
        if state == "fail":
            print(f"  {test}: {reason}")
    return 1 if count["fail"] else 0


if __name__ == "__main__":
    sys.exit(main())
