#!/usr/bin/env python3
"""Runs the iotests of a format and a protocol, and leaves one line for each in OUT/FORMAT-PROTOCOL.results.

With --part I/N the files are FORMAT-PROTOCOL.I-N.results and .log, and inventory.py takes them all together.

The programs come from the environment, as whole paths: QEMU_PROG, QEMU_IMG_PROG, QEMU_IO_PROG, QEMU_NBD_PROG
and QSD_PROG. The tests write in folders made below TEST_DIR (OUT if it is not set) and SOCK_DIR (/tmp).
Each test has a check of its own, so that one that never ends can be stopped with all that it started, and the
others go on. The results are written as each one ends: a run that is cut short leaves those that it had.
What is different on purpose is counted apart, and is neither a pass nor a failure.
It ends with 1 if any test failed, and with 2 if check ran none.
"""

import argparse
import collections
import ctypes
import hashlib
import os
import re
import shutil
import signal
import subprocess
import sys
import tempfile
import time
from dataclasses import dataclass
from pathlib import Path

import catalog

PROGRAMS = ("QEMU_PROG", "QEMU_IMG_PROG", "QEMU_IO_PROG", "QEMU_NBD_PROG", "QSD_PROG")
# Where ours says something else on purpose: docs/BLOCKS.md, "Different on purpose".
# Each one has its reason, and the fingerprints of the differences that somebody has looked at: with none, or with
# another one, it is a failure, which says the fingerprint that it has.
ON_PURPOSE = {
    ("098", "qcow2"): ("a fault while an image is emptied leaves it sound",
        {"30b0da949c026f2d23adb0140e609a45da9a66e10ab1895c13e16b3fcc99c944"}),
    ("190", "qcow2"): ("a bitmap that did not change is not written again, so the file is shorter",
        {"c64262694d66ccd16aa213cf02ff8a53c7e472c0fb12dcb37fbd8ce48bee350f"}),
    ("112", "qcow2"): ("a snapshot that cannot be made gives back the cluster of its table",
        {"1bde536c659512fd8ff54ed6543eb5cb680b0058fdfc0bc56b14df8bf7f1392a"}),
    ("233", "qcow2"): ("a refusal by TLS is told with its alert, and is not like a connection that was cut", {
        "eb6c025fb29ef0e21f84c8e31e0e04e8af5979d5c8d17deae5eae33f307f1b1b",
    }),
    ("303", "qcow2"): (
        "bitmaps that did not change stay in their place",
        {"5566351e80fa4e630fff4bf663ce2691430222329e8d519bf354ca5c6bb595cb"}),
    ("tests/qemu-img-bitmaps", "qcow2"): (
        "bitmaps are marked in use at the first change, not on opening",
        {"b245d519aa554dbe468a5d89654efaca8b68fa8cd287a43bbdccf330c9c7fc6e"}),
    ("tests/qemu-img-close-errors", "qcow2"): (
        "bitmaps need less room, so they are kept where the original has none left",
        {"1083730b0d9fa74f75dbfa717543f30e52a7749e8523670325aceba00cffab71"}),
}
PR_SET_CHILD_SUBREAPER = 36

ANSWER = re.compile(
    r"(?P<name>\S+)\s+\[?(?P<state>pass|fail|not run)\]?(?:\s*\[[^\]]*\]){1,2}"
    r"(?:\s*(?P<took>[\d.]+s)\b)?(?:\s*\(last:[^)]*\))?\s*(?P<text>.*)")
NO_ANSWER = "no answer: check ended with"
NO_END = "it did not end in"
CRASHED = re.compile(
    r"^\+(?!\+\+ ).*(core dumped|Aborted|Segmentation fault|Bus error|Illegal instruction|Floating point exception"
    r"|breakpoint trap|Killed|panicked at|Traceback \()", re.M)
STARTED = re.compile(r"(?P<name>\S+)\s.*\bstarted\b")


def one_line(text):
    return "".join(c if c.isprintable() else " " for c in text).strip()[:300]


def adopt_orphans():
    """Makes the daemons that a test leaves behind children of this process, so that they can be found."""
    if sys.platform == "linux":
        libc = ctypes.CDLL(None, use_errno=True)
        if libc.prctl(PR_SET_CHILD_SUBREAPER, 1, 0, 0, 0):
            raise OSError(ctypes.get_errno(), "prctl")


def parents():
    """{process: its parent}"""
    found = {}
    for stat in Path("/proc").glob("[0-9]*/stat"):
        try:
            # The name of the program goes between parentheses, and may have anything inside.
            found[int(stat.parent.name)] = int(stat.read_bytes().rpartition(b")")[2].split()[1])
        except (OSError, IndexError):
            continue
    return found


def descendants(roots, parent_of):
    children = collections.defaultdict(list)
    for pid, parent in parent_of.items():
        children[parent].append(pid)
    found, left = set(), list(roots)
    while left:
        new = [pid for pid in children[left.pop()] if pid not in found]
        found.update(new)
        left += new
    return found


@dataclass
class Run:
    """A check that runs one test."""
    test: str
    command: list
    check: subprocess.Popen
    output: object
    work: str
    sockets: str
    start: float

    def is_of_this(self, pid):
        """Whether a process has the TEST_DIR of this run, which stays when the one that started it has ended."""
        try:
            variables = Path(f"/proc/{pid}/environ").read_bytes().split(b"\0")
        except OSError:
            return False
        mine = b"TEST_DIR=" + os.fsencode(self.work)
        return any(v == mine or v.startswith(mine + b"/") for v in variables)

    def processes(self):
        parent_of = parents()
        ours = descendants([os.getpid()], parent_of)
        roots = {pid for pid in ours if pid == self.check.pid or self.is_of_this(pid)}
        return roots | descendants(roots, parent_of)


def reap(running):
    """Takes the status of all that ended. A test may wait for a daemon that it left to be gone, and until this
    process, which adopted it, takes its status, it is not."""
    checks = {run.check.pid: run.check for run in running}
    while True:
        try:
            ended = os.waitid(os.P_ALL, 0, os.WEXITED | os.WNOHANG | os.WNOWAIT)
        except ChildProcessError:
            return
        if ended is None:
            return
        if ended.si_pid in checks:
            checks[ended.si_pid].poll()
        else:
            os.waitpid(ended.si_pid, 0)


def kill(processes, running):
    """Kills what `processes` gives, until it gives nothing."""
    end = time.monotonic() + 30
    while left := processes():
        for pid in left:
            try:
                os.kill(pid, signal.SIGKILL)
            except (ProcessLookupError, PermissionError):
                pass
        reap(running)
        if time.monotonic() > end:
            catalog.warn(f"these processes cannot be killed: {sorted(left)}")
            return
        time.sleep(0.02)


def kill_everything(running):
    kill(lambda: descendants([os.getpid()], parents()), running)


def read_answers(output, bases):
    """{base name: (state, reason)} of those that ended, the set of those that are known to have started, and that
    of those that said something else than what was expected."""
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
                answers[match["name"]] = (match["state"].replace(" ", ""), one_line(match["text"]), match["took"])
        elif (match := STARTED.match(line)) and match["name"] in bases:
            started.add(match["name"])
    for base, (state, text, took) in answers.items():
        if state == "fail":
            text = differs.get(base) or text or "check gave no reason"
            text += f" ({took})" if took else ""
        answers[base] = (state, "" if state == "pass" else text)
    return answers, started, set(differs)


def start(options, test):
    # check takes the name without its folder.
    command = ["./check", f"-{options.format}", f"-{options.protocol}", "-j", "1", "--color", "off",
               test.rpartition("/")[2]]
    # No dot in its name: some tests refuse a path that has one.
    work = os.path.abspath(tempfile.mkdtemp(prefix="run_", dir=os.environ.get("TEST_DIR") or options.out))
    # Sockets are made in it, and the path of a socket has to be short.
    sockets = os.path.abspath(tempfile.mkdtemp(prefix="s.", dir=os.environ.get("SOCK_DIR") or "/tmp"))
    # A file and not a pipe, which would stay open for as long as any daemon has it.
    output = tempfile.TemporaryFile(dir=options.out)
    # A session of its own: a test that sends a signal to its whole group must not reach the others.
    check = subprocess.Popen(command, cwd=options.tests, env=dict(os.environ, TEST_DIR=work, SOCK_DIR=sockets),
                             stdin=subprocess.DEVNULL, stdout=output, stderr=subprocess.STDOUT,
                             start_new_session=True)
    return Run(test, command, check, output, work, sockets, time.monotonic())


def finish(run, ending, log):
    """Writes in the log what check said, and gives it. Nothing of this run may be alive."""
    run.output.seek(0)
    said = run.output.read()
    run.output.close()
    with open(log, "ab") as file:
        file.write(f"== {' '.join(run.command)}\n".encode() + said + f"\n== {ending}\n".encode())
    for folder in (run.work, run.sockets):
        shutil.rmtree(folder, ignore_errors=True)
        if os.path.exists(folder):
            catalog.warn(f"{folder} could not be removed")
    return said.decode("utf-8", "surrogateescape")


def fingerprint(output, folders):
    """The SHA-256 of the lines with + or - of the difference, without the two of its header. Of each one go out the
    folders, which change from one run to another, and the white space at its end; and each one ends with \\n."""
    header = re.search(r"^--- .*\n\+\+\+ .*$", output, re.M)
    total = hashlib.sha256()
    for line in output[header.end():].split("\n") if header else ():
        if line.startswith(("+", "-")):
            for folder in folders:
                line = line.replace(folder, "")
            total.update((line.rstrip(" \t\r\f\v") + "\n").encode("utf-8", "surrogateescape"))
    return total.hexdigest()


def result_of(options, run, status, output):
    base = run.test.rpartition("/")[2]
    answers, started, differ = read_answers(output, {base})
    if base in started and base not in answers:
        return "fail", f"it started, but gave no answer: check ended with {status}"
    if base not in answers:
        said = [line for line in map(one_line, output.splitlines()) if line] or ["it said nothing"]
        return "fail", f"{NO_ANSWER} {status}: {said[-1]}"
    if status and answers[base][0] != "fail":
        catalog.warn(f"{run.test}: check ended with {status}, but the test did not fail")
    state, reason = answers[base]
    why, expected = ON_PURPOSE.get((run.test, options.format), ("", ()))
    # Only for what it says: a crash, or a check that broke, is a failure as in any other.
    if why and state == "fail" and base in differ and status == 1 and not CRASHED.search(output):
        found = fingerprint(output, (run.work, run.sockets, os.path.abspath(options.tests)))
        if found in expected:
            return "different", f"{reason}; on purpose: {why}"
        return "fail", f"differs in something else than what was decided, with fingerprint {found}: {reason}"
    return state, reason


def run_tests(options, tests, jobs, log, limit=None):
    """Runs each test, so many at once, and gives (test, (state, reason)) as each one ends."""
    waiting, running = collections.deque(tests), []
    end = time.monotonic() + limit if limit else float("inf")
    try:
        while waiting or running:
            if time.monotonic() > end:
                kill_everything(running)
                reason = f"had not ended after {options.limit:g} minutes"
                while running:
                    run = running.pop()
                    finish(run, "killed at the limit of time of all", log)
                    yield run.test, ("fail", f"started, but {reason}")
                for test in waiting:
                    yield test, ("fail", reason)
                return
            while waiting and len(running) < jobs:
                running.append(start(options, waiting.popleft()))
            time.sleep(0.05)
            reap(running)
            for run in list(running):
                status = run.check.poll()
                if status is None and time.monotonic() - run.start < options.each:
                    continue
                kill(run.processes, running)
                running.remove(run)
                if status is None:
                    finish(run, f"killed after {options.each:g} s", log)
                    yield run.test, ("fail", f"{NO_END} {options.each:g} s")
                else:
                    yield run.test, result_of(options, run, status, finish(run, f"ended with {status}", log))
    finally:
        # Also what is not known to be of any test.
        kill_everything(running)
        for run in running:
            finish(run, "killed: the run was stopped", log)


def run_all(options, tests, log, save):
    """Gives {test: (state, reason)}, and calls `save` with it each time that it changes."""
    results = {}
    for test, result in run_tests(options, tests, options.jobs, log, options.limit * 60):
        results[test] = result
        save(results)
    if len(tests) == 1 or all(reason.startswith(NO_ANSWER) for _, reason in results.values()):
        return results
    for test in tests:
        state, reason = results[test]
        # One that had no time already had all that there was.
        if state != "fail" or reason.startswith(NO_END) or "had not ended after" in reason:
            continue
        print(f"{test} failed, trying it alone", file=sys.stderr)
        for _, alone in run_tests(options, [test], 1, log):
            if alone[0] == "pass":
                results[test] = ("pass", f"failed beside others: {reason}")
            elif alone[0] == "fail":
                results[test] = alone
        save(results)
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
                        help="time for all of them, without those that are tried again alone (%(default)s)")
    parser.add_argument("--each", type=positive(float), default=120, metavar="SECONDS",
                        help="time for each test (%(default)s)")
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

    signal.signal(signal.SIGTERM, lambda *_: sys.exit(143))
    adopt_orphans()

    def save(results):
        # Whole or not at all, also if this process is killed.
        new = result_file.with_name(result_file.name + ".new")
        catalog.write_results(new, options.format, options.protocol, {t: results[t] for t in tests if t in results})
        os.replace(new, result_file)

    save({})
    results = run_all(options, tests, log, save)
    if results and all(reason.startswith(NO_ANSWER) for _, reason in results.values()):
        print(f"{options.format} over {options.protocol}: no test ran; {results[tests[0]][1]}")
        return 2
    count = collections.Counter(state for state, _ in results.values())
    print(f"{options.format} over {options.protocol}: {len(results)} tests, {count['pass']} pass, "
          f"{count['fail']} fail, {count['notrun']} not run, {count['different']} different on purpose")
    for test in tests:
        state, reason = results[test]
        if state == "fail":
            print(f"  {test}: {reason}")
    for test in tests:
        state, reason = results[test]
        if state == "different":
            print(f"  different on purpose, {test}: {reason}")
        elif state == "pass" and (test, options.format) in ON_PURPOSE:
            print(f"  {test} passes: take it off ON_PURPOSE in run.py, and off docs/BLOCKS.md")
    return 1 if count["fail"] else 0


if __name__ == "__main__":
    sys.exit(main())
