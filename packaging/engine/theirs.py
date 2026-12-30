#!/usr/bin/env python3
"""The judge of our engine: runs the tests of QEMU, each case by itself, with our programs in the place of its own. theirs.sh prepares it and calls it.

    theirs.py programs CASES.tsv [FAMILY...]   which programs of tests that asks for
    theirs.py targets CASES.tsv [FAMILY...]    which architectures of the translator it asks for
    theirs.py functional CASES.tsv [FAMILY...] how many functional tests it asks for
    theirs.py emulators CASES.tsv [FAMILY...]  which programs of QEMU those would need, to try the judge with them
    theirs.py fetch CASES.tsv FOLDER [FAMILY...]  brings what the functional tests start, to FOLDER/cache
    theirs.py judge FOLDER [FAMILY...]         runs them; FOLDER/results.tsv has every case, results.md the total and the causes
    theirs.py join CASES.tsv OUT FILE...       puts together the results of several runs, and those of the round of the disks (*.results)

REPEAT=N runs each case of the translator N times, to find what only fails now and then: a case passes if all its turns do, and turns.tsv says of each one how long it took,
how it ended and, if it failed, the last lines that our program said of itself, where what it wrote is not what is expected (places and figures of ours), and what its threads did if it did not end.
What the program of the guest said is not told, only a mark of it: the same mark, the same words.

PART=I/N runs one of N parts. MINUTES closes it in time: what was not reached is not run, and says so.

It never shows what a test says, for whoever writes the engine may not see it: only names, results, and a cause in words of ours, which is taken from the orders that
arrived at our program and what our program answered. The total is always over all the tests of QEMU."""
import collections, concurrent.futures, hashlib, itertools, json, os, re, signal, subprocess, sys, tempfile, threading, time

LIMIT, AGAIN = float(os.environ.get("SECONDS_EACH", 60)), 15
LIMITS = {"bios-tables-test": 180}  # Those of qtest that start a whole guest and wait for it.
# Programs of tests that start our program once for all their cases, or leave a file from one to the next: alone, some of their cases do not find what those before them leave, and
# fail with QEMU too. One of these that fails alone is judged by what it does in its place, when its program is run whole.
TOGETHER = {"fdc-test", "usb-hcd-ehci-test", "ipmi-bt-test", "aspeed_smc-test", "ast2700-smc-test", "virtio-net-failover", "test-x86-cpuid-compat"}
# The name of a case begins with its processor. That of this one does not.
WITHOUT_ITS_PROCESSOR = {("test-x86-cpuid-compat", "/x86/cpuid/parsing-plus-minus")}
IN_ITS_PLACE = "in its place, after those before it in its program"
SLOW = 130  # The tests of the translator have 120 s by themselves.
ASKED = r"(clock_(step|set)|irq_intercept_(in|out)|set_irq_in|(in|out|read|write)[bwlq]|(b64)?(read|write)|memset|endianness|rtas|module_load)( |$)"
REPEAT = min(int(os.environ.get("REPEAT") or 0), 2000)
END = time.monotonic() + 60 * float(os.environ.get("MINUTES", 1e6))
EQUAL = "by an equivalent of ours, not by the test itself"
STATES = ("passed", "failed", "did not end", "not run")
PLACE = "No program of QEMU was called in the place of ours: before and after, those with its names were ours byte for byte, or traps."
if os.environ.get("CALIBRATE"):
    PLACE = "**The program judged is that of QEMU itself, to try the judge: it says nothing of ours.**"
# What is not run yet, and why. What joins the functions of QEMU can only be proved by one of ours that proves the same: EQUALS.tsv says which.
LATER = {
    "unit": "it tries functions of QEMU from inside: it needs one of ours that proves the same, named in EQUALS.tsv",
    "schema": "it tries the reader of schemas of QEMU: it needs one of ours that proves the same, named in EQUALS.tsv",
    "decode": "it tries the reader of instructions of QEMU: it needs one of ours that proves the same, named in EQUALS.tsv",
    "float": "it tries the floating point of QEMU from inside: it needs one of ours that proves the same, named in EQUALS.tsv",
    "func": "there is no program of ours for it yet",
    "tcg": "there is no program of ours for it yet, or no compiler of its architecture in the judge",
    "disk": "it has a round of its own (crates/oxhive-blocks/iotests), whose results are joined with these",
}

# Starts one case of the functional tests by itself, which their own way of starting does not do, and says only how it ended: never the words of the test.
ONE = r"""
import importlib, os, sys, unittest
what, module, case, answer = sys.argv[1:]
name, method = case.split(".")
kind = getattr(importlib.import_module(module), name)
if what == "fetch":
    from qemu_test import Asset
    lost = 0
    for k in dir(kind):
        if k.startswith("ASSET_") and isinstance(getattr(kind, k), Asset):
            try:
                getattr(kind, k).fetch()
            except Exception:
                lost += 1
    sys.exit(3 if lost else 0)
os.environ["QEMU_TEST_NO_DOWNLOAD"] = "1"
result = unittest.TestResult()
kind(method).run(result)
if result.skipped:
    text = result.skipped[0][1]
    known = (("no support for machine", "our program does not have the machine"), ("no support for device", "our program does not have the device"), ("networking", "our program does not have that kind of network"),
             ("accelerator", "our program does not have the accelerator"), ("assets", "what it downloads could not be had"), ("not installed", "the judge does not have a program or a module that it needs"),
             ("untrusted", "it is of those that only run if programs of strangers are allowed"))
    said = "skipped\t" + next((w for k, w in known if k in text), "the test passed it over")
elif result.wasSuccessful() and result.testsRun == 1:
    said = "passed\t"
else:
    # Of the error, only its kind: the last line begins with its name.
    last = [l for l in (result.errors + result.failures)[0][1].splitlines() if l and not l[0].isspace()][-1] if result.errors or result.failures else "?"
    said = "failed\t" + last.split(":", 1)[0].rsplit(".", 1)[-1][:60]
with open(answer, "w") as f:
    f.write(said)
"""


def read(path, families):
    """Every case, as (kind, target, program, case), and whether it was asked for."""
    every = []
    with open(path, encoding="utf-8") as f:
        for l in f:
            if not l.startswith("#"):
                kind, test, case, targets = l.rstrip("\n").split("\t")
                every += [(kind, t, test, case) for t in targets.split(",")]
    names = {"/".join(p for p in c[:3][:n] if p) for c in every for n in (1, 2, 3)}
    for f in families:
        if f not in names:
            sys.exit(f"there is no family {f}: it is KIND, KIND/TARGET or KIND/TARGET/PROGRAM, as in CASES.tsv")
    return every, {c for c in every if not families or any("/".join(p for p in c[:3][:n] if p) in families for n in (1, 2, 3))}


def ran(command, env, limit, cwd=None):
    """How it ended (None if it did not), and what it wrote in each way."""
    with tempfile.TemporaryFile() as out, tempfile.TemporaryFile() as err:
        p = subprocess.Popen(command, stdin=subprocess.DEVNULL, stdout=out, stderr=err, env=env, cwd=cwd, start_new_session=True)
        try:
            code = p.wait(limit)
        except subprocess.TimeoutExpired:
            code = None
        try:
            os.killpg(p.pid, signal.SIGKILL)  # What it started and left behind goes too.
        except ProcessLookupError:
            pass
        p.wait()
        texts = []
        for f in (out, err):
            f.seek(0)
            texts.append(f.read(16 << 20).decode(errors="replace"))
    return code, *texts


def objects(text):
    """The objects of JSON that there are in a text, in order."""
    reader, at = json.JSONDecoder(), 0
    while (at := text.find("{", at)) >= 0:
        try:
            one, at = reader.raw_decode(text, at)
            yield one
        except ValueError:
            at += 1


def named(order):
    """An order of QMP and the device, type or property that it is about: never the rest of what it carries."""
    a = order.get("arguments")
    about = [str(a[k]) for k in ("driver", "qom-type", "typename", "type", "property", "command-line") if isinstance(a, dict) and isinstance(a.get(k), str)]
    return f"`{order.get('execute') or order.get('exec-oob') or '?'}`" + (f" ({', '.join(about)})" if about else "")


def mark(line):
    """What a program of a test said, without its words: addresses and numbers do not count."""
    return hashlib.sha256(re.sub(r"0x[0-9a-f]+.*|\d+", "", line).strip().encode()).hexdigest()[:6]


def place(line):
    """The mark of a line that says what failed; if it begins with the file and the line of the test, those are said."""
    m = re.match(r"(?:\S*/)?([\w.-]+\.c):(\d+): (.*)", line)
    e = re.search(r"\berrno=(\d+)", line)
    return (f"{mark(m[3])} at {m[1]} line {m[2]}" if m else mark(line)) + (f" errno {e[1]}" if e else "")


def marks_of(lines):
    """The marks of all these lines in their order, each one once with how many times it comes; not more than forty."""
    times = {}
    for l in lines:
        if l.strip():
            times[place(l)] = times.get(place(l), 0) + 1
    return [m if n == 1 else f"{m} x{n}" for m, n in times.items()][:40]


def heard(why):
    """What was written down while a program for programs of Linux ran: whether it started, with what it ended, what it said of itself, and the marks of what the test said."""
    time.sleep(0.2)
    said = why.read().split("\n")
    own = [re.sub(r"\S*/(qemu-[\w-]+)", r"\1", l) for l in said if l and l[0] not in "\x1d\x1e\x1f"]
    return "\x1f" in said, [l[1:] for l in said if l.startswith("\x1e")], own, marks_of(l[1:] for l in said if l.startswith("\x1d"))


def threads_of(at):
    """What each thread of the programs that work in this folder does, in numbers: number of the thread, state, time in the program and in the kernel (hundredths of a second), number of the call where it waits, and place of the kernel."""
    found = []
    for pid in filter(str.isdigit, os.listdir("/proc")):
        try:
            if os.path.realpath(os.readlink(f"/proc/{pid}/cwd")) != os.path.realpath(at) or "/tcg/qemu-" not in os.readlink(f"/proc/{pid}/exe"):
                continue
            for n in sorted(os.listdir(f"/proc/{pid}/task"), key=int):
                words = []
                for f in ("stat", "syscall", "wchan"):
                    try:
                        with open(f"/proc/{pid}/task/{n}/{f}") as g:
                            words.append(g.read())
                    except OSError:
                        words.append("?")
                s = words[0].rsplit(")", 1)[-1].split() + ["?"] * 13
                found.append(f"{n} {s[0]} {s[11]} {s[12]} {(words[1].split() or ['?'])[0]} {words[2].strip() or '?'}")
        except OSError:
            continue
    return found


def apart(ours, theirs):
    """Where what a program wrote is not what is expected: the number of the line and of the word, and our word if it is a figure. What is expected is not said."""
    said = []
    for n, (a, b) in enumerate(itertools.zip_longest(ours, theirs), 1):
        if a == b:
            continue
        words = [f"{k}={x if re.fullmatch(r'[-+(]*[0-9a-fx.]+[),:]*', x) else 'other'}" for k, (x, y) in enumerate(itertools.zip_longest((a or "").split(), (b or "").split(), fillvalue=""), 1) if x != y]
        said.append(f"line {n} " + (" ".join(words) if a is not None and b is not None else "is missing" if a is None else "is too much"))
    return [f"{len(said)} lines differ", *said[:60]] if said else []


class Judge:
    def __init__(self, folder):
        self.folder, self.ours, self.trap = folder, f"{folder}/ours", f"{folder}/traps"
        self.sprung, self.lock = f"{folder}/sprung", threading.Lock()
        self.wholes, self.wholes_lock = {}, threading.Lock()

    def whole(self, target):
        """The program for an architecture: one of its own, if there is, or that of all."""
        own = f"{self.ours}/qemu-system-{target}"
        return own if os.path.exists(own) else f"{self.ours}/qemu-system"

    def prepare(self, targets, translated=()):
        os.makedirs("storage-daemon", exist_ok=True)
        os.makedirs("why", exist_ok=True)
        for t in sorted(targets):
            os.link(self.whole(t), f"qemu-system-{t}")
            # Through a pipe: the program opens its own way of errors again to write the conversation in it, and in a file it would write over what is there.
            with open(f"why/qemu-system-{t}", "w") as f:
                f.write('#!/bin/bash\n(IFS=$\'\\x1f\'; printf "\\x1e%s\\n" "${*//$\'\\n\'/ }") >>"$THEIRS_WHY"\n' f'exec {os.getcwd()}/qemu-system-{t} "$@" 2> >(exec setsid cat >>"$THEIRS_WHY")\n')
            os.chmod(f"why/qemu-system-{t}", 0o755)
        os.makedirs(f"{self.folder}/tcg/why", exist_ok=True)
        self.users = {}
        for t in sorted(translated):
            name = f"qemu-{'system-' if t.endswith('softmmu') else ''}{t.split('-', 1)[0]}"
            path = f"{self.folder}/tcg/{name}"
            os.link(self.user(t), path)
            self.users[path] = self.digest(path)
            # The program of the guest writes in the same place: only what ours says of itself is kept, and of the test only the lines that say what failed, for their marks.
            with open(f"{self.folder}/tcg/why/{name}", "w") as f:
                f.write(f"""#!/bin/bash\nprintf '\\x1f\\n' >>"$THEIRS_WHY"\n{path} "$@" 2> >(exec sed -nE "s/^(fail |[^ ]+\\.c:[0-9]+: )/\\x1d&/p; t; /^(\\S*qemu[-:]|oxhive|thread '|Unsupported |not known at )/{{p;b}}; s/^/\\x1d/p" >>"$THEIRS_WHY")\ns=$?; printf '\\x1e%s\\n' $s >>"$THEIRS_WHY"; exit $s\n""")
            os.chmod(f"{self.folder}/tcg/why/{name}", 0o755)
        self.few = threading.Semaphore(max(1, (os.cpu_count() or 2) // 2))
        self.limits = {}
        if os.path.isdir("tests/functional"):
            with open("tests/functional/meson.build", encoding="utf-8") as f:
                self.limits = {k: int(v) for k, v in re.findall(r"^ *'(\w+)' *: *(\d+),", f.read(), re.M)}
            if self.user("arm-linux-user"):
                path = os.path.abspath("qemu-arm")
                os.link(self.user("arm-linux-user"), path)
                self.users[path] = self.digest(path)
        # Any other program of QEMU that a test calls and that is not ours yet: it writes down that it was called, and fails.
        for name in ("qemu-img", "qemu-io", "qemu-nbd", "qemu-storage-daemon", "qemu-system-x86_64", "qemu-ga", "qemu-kvm"):
            path = f"{self.trap}/{name}"
            if os.path.exists(f"{self.ours}/{name}"):
                os.symlink(f"{self.ours}/{name}", path)
                continue
            with open(path, "w") as f:
                f.write(f'#!/bin/sh\necho "{name}	$THEIRS_CASE" >>{self.sprung}\necho "a trap: there is no {name} of ours" >&2\nexit 99\n')
            os.chmod(path, 0o755)
        self.env = {**os.environ, "PATH": f"{self.trap}:{os.environ['PATH']}", "QTEST_QEMU_IMG": f"{self.trap}/qemu-img", "QTEST_QEMU_STORAGE_DAEMON_BINARY": f"{self.trap}/qemu-storage-daemon",
                    "G_TEST_DBUS_DAEMON": os.path.abspath("tests/dbus-vmstate-daemon.sh"), "PYTHON": sys.executable}
        self.sums = {t: self.digest(self.whole(t)) for t in targets}
        self.sure("before")

    @staticmethod
    def digest(path):
        with open(path, "rb") as f:
            return hashlib.file_digest(f, "sha256").hexdigest()

    def sure(self, when):
        """That no program of QEMU can have been called in the place of ours: those with its names are ours, byte for byte, or traps, and there is no other that can be opened."""
        for t, sum in self.sums.items():
            assert self.digest(f"qemu-system-{t}") == sum, f"{when}: qemu-system-{t} is not ours"
        for path, sum in self.users.items():
            assert self.digest(path) == sum, f"{when}: {path} is not ours"
        found = subprocess.run(["find", "/", "-xdev", "(", "-name", "qemu-*", "-o", "-name", "kvm", ")", "-type", "f", "-executable", "-not", "-path", f"{self.folder}/*"], capture_output=True, text=True).stdout.split()
        assert not found, f"{when}: there are programs that are not ours: {found}"
        # And the trap works.
        code = subprocess.run(["qemu-storage-daemon", "--version"], env={**self.env, "THEIRS_CASE": "itself"}, capture_output=True).returncode if not os.path.exists(f"{self.ours}/qemu-storage-daemon") else 99
        with open(self.sprung, "a+", encoding="utf-8") as f:
            f.seek(0)
            assert code == 99 and ("\titself\n" in f.read() or os.path.exists(f"{self.ours}/qemu-storage-daemon")), f"{when}: the trap does not work"

    def user(self, target):
        """The program for the tests of the translator of a target, or none."""
        arch, what = target.split("-", 1)[0], target.rsplit("-", 1)[1]
        if what == "softmmu":
            return self.whole(arch)
        own = f"{self.ours}/qemu-{arch}"
        own = own if os.path.exists(own) else f"{self.ours}/qemu-user"
        return own if os.path.exists(own) else None

    def translated(self, c):
        """A case of the translator: `make` knows how each one is started and what is compared; the program is ours."""
        _, target, test, case = c
        name = f"qemu-{'system-' if target.endswith('softmmu') else ''}{target.split('-', 1)[0]}"
        at = f"{self.folder}/tcg/build/tests/tcg/{target}"
        command = ["make", "-rR", "-s", "-C", at, f"QEMU={self.folder}/tcg/{name}", f"SRC_PATH={self.folder}/tcg/source", case]
        env = {**self.env, "THEIRS_CASE": "/".join(c)}
        code, out, err = ran(command, env, SLOW)
        if code == 0:
            # What only says that there is nothing to compare with is not a case passed over.
            return self.by_itself(target, case, at, f"{self.folder}/tcg/{name}", env) if re.search(r"^ *SKIPPED (?!.* check on )", out, re.M) else ("passed", "")
        if re.search(r"No rule to make target", err):
            return "not run", "its program was not built: there is no compiler for it in the judge"
        with tempfile.NamedTemporaryFile("r", errors="replace") as why:
            command[4] = f"QEMU={self.folder}/tcg/why/{name}"
            again, _, _ = ran(command, {**env, "QEMU_LOG": "unimp", "OXHIVE_COUNTS": "1", "THEIRS_WHY": why.name}, 2 * AGAIN)
            started, ends, own, _ = heard(why)
        # A call that is not there is not always why: the C library goes on without some of them. It is said beside how it ended.
        calls = sorted({l.rsplit(" ", 1)[1] for l in own if l.startswith("Unsupported syscall")}, key=lambda n: (len(n), n))
        own = [l for l in own if not l.startswith("Unsupported syscall")]
        own = [l for l in own if l.startswith("not known at ")][:1] or own  # An instruction that ours does not know says more than how it ended.
        with_ = " with a plugin" if test.startswith("plugin-") else " with a debugger" if "gdbstub" in case else ""
        if own:
            why = f"our program{with_} said: {own[-1][:200]}"
        elif not ends:
            why = f"our program{with_} does not end" if started or again is None or code is None else f"our program{with_} was not started"
        elif int(ends[-1]) > 128:
            why = f"it ended{with_} by the signal {int(ends[-1]) - 128}"
        elif int(ends[-1]):
            why = f"it ended{with_} with {ends[-1]}"
        else:
            # Of those with a plugin only one is compared in what it writes; the others only have to end well.
            compared = not test.startswith("plugin-") or test.startswith("plugin-test-plugin-mem-access")
            why = f"it ended well{with_}, and what it wrote is not what is expected" if compared else "it failed, and when it was asked again it ended well: it does not always fail"
        if calls:
            why += f" (calls that it does not have: {', '.join(calls[:6])})"
        return ("did not end" if code is None else "failed"), why

    def turn(self, c, n):
        """One of the many turns of a case: (result, seconds, how it ended, what it said). Each has its own folder, beside that of its architecture, because they go several at a time and write files."""
        if time.monotonic() > END:
            return None
        _, target, test, case = c
        name = f"qemu-{'system-' if target.endswith('softmmu') else ''}{target.split('-', 1)[0]}"
        built = f"{self.folder}/tcg/build/tests/tcg/{target}"
        with tempfile.TemporaryDirectory(dir=os.path.dirname(built)) as at, tempfile.NamedTemporaryFile("r", errors="replace") as why:
            for f in os.listdir(built):
                if not re.search(r"\.(p?out|err|log)$", f):
                    os.symlink(f"{built}/{f}", f"{at}/{f}")
            command = ["make", "-rR", "-s", "-C", at, f"QEMU={self.folder}/tcg/why/{name}", f"SRC_PATH={self.folder}/tcg/source", case]
            began, seen = time.monotonic(), []
            # Twice, a little before its time is over: a thread that sleeps has the same times in both.
            looks = [threading.Timer(s, lambda s=s: seen.append(f"at {s} s: " + "; ".join(threads_of(at)))) for s in (110, 115)]
            for l in looks:
                l.start()
            code, out, err = ran(command, {**self.env, "THEIRS_CASE": "/".join(c), "THEIRS_WHY": why.name}, SLOW)
            for l in looks:
                l.cancel()
            took = time.monotonic() - began
            started, ends, own, marks = heard(why)
            differ, out_marks = [], []
            wrote, expected = f"{at}/{test}.out", f"{self.folder}/tcg/source/tests/tcg/{target.split('-', 1)[0]}/{test}.ref"
            if code and ends == ["0"] and os.path.isfile(wrote) and os.path.isfile(expected):
                with open(wrote, errors="replace") as a, open(expected, errors="replace") as b:
                    differ = apart(a.read().splitlines(), b.read().splitlines())
            elif code != 0 and os.path.isfile(wrote):
                with open(wrote, errors="replace") as a:
                    lines = a.read().splitlines()
                out_marks = [f"it wrote {len(lines)} lines", *(f"wrote {m}" for m in marks_of(lines))]
        if code == 0:
            return ("not run" if re.search(r"^ *SKIPPED (?!.* check on )", out, re.M) else "passed"), took, "0", ""
        # The time limit of the test itself, shorter than ours, ends it without leaving how it ended.
        hangs = code is None or started and not ends
        ended = "does not end" if hangs else "was not started" if not ends else f"signal {int(ends[-1]) - 128}" if int(ends[-1]) > 128 else ends[-1]
        return ("did not end" if hangs else "failed"), took, ended, " // ".join([*(l[:300] for l in own[-8:]), *(f"mark {m}" for m in marks), *out_marks, *differ, *(seen if hangs else [])]).replace("\t", " ")

    def turns(self, run):
        """All the turns of these cases, mixed; the results of the cases."""
        todo = [(c, n) for n in range(1, REPEAT + 1) for c in run]
        of = {c: [] for c in run}
        with open(f"{self.folder}/turns.tsv", "w", encoding="utf-8", newline="\n") as f, concurrent.futures.ThreadPoolExecutor(int(os.environ.get("JOBS", 0)) or os.cpu_count()) as pool:
            f.write("# target, case, turn, result, seconds, how it ended, what our program said and the marks of what the guest said\n")
            for (c, n), r in zip(todo, pool.map(lambda x: self.turn(*x), todo)):
                if r:
                    of[c].append(r[0])
                    f.write("\t".join((c[1], c[3], str(n), r[0], f"{r[1]:.2f}", r[2], r[3])) + "\n")
                    f.flush()
        results = {}
        for c, rs in of.items():
            bad = len(rs) - rs.count("passed")
            results[c] = ("not run", "the time of this run was over") if not rs else ("passed", "") if not bad and len(rs) == REPEAT else ("not run", f"only {len(rs)} turns of {REPEAT} had time, and all were good") if not bad else (
                next(r for r in rs if r != "passed"), f"{bad} of {len(rs)} turns were not good: turns.tsv has each one")
        return results

    def by_itself(self, target, case, at, program, env):
        """Those that their own rules pass over: they are for somebody who types, or do not always end well in QEMU. They are built, so they are started here as those beside them."""
        test, _, plugin = case.removeprefix("run-").removeprefix("plugin-").partition("-with-")
        if not re.fullmatch(r"signals|threadcount|semiconsole(-arm)?", test) or not os.path.exists(f"{at}/{test}"):
            return "not run", "the test passed it over"
        command = [program]
        if target.endswith("softmmu"):
            command += "-M virt -cpu max -display none -serial none -chardev stdio,mux=on,id=stdio0 -semihosting-config enable=on,chardev=stdio0 -mon chardev=stdio0,mode=readline -kernel".split()
        if plugin:
            command += ["-plugin", f"../plugins/{plugin}" + (",inline=true" if plugin == "libmem.so" else ""), "-d", "plugin", "-D", f"{case}.pout"]
        p = subprocess.Popen([*command, test], cwd=at, env={**env, "QEMU": program}, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, start_new_session=True)
        out = b""
        try:
            if test == "semiconsole":
                # It says each letter that is typed, and ends with an X.
                for letter in b"aX":
                    time.sleep(3)
                    p.stdin.write(bytes([letter]))
                    p.stdin.flush()
            out = p.communicate(timeout=SLOW)[0]
        except subprocess.TimeoutExpired:
            return "did not end", "started by the judge itself, it does not end"
        except BrokenPipeError:
            pass
        finally:
            try:
                os.killpg(p.pid, signal.SIGKILL)
            except ProcessLookupError:
                pass
            p.wait()
        if p.returncode:
            return "failed", "started by the judge itself, it ended " + (f"by the signal {-p.returncode}" if p.returncode < 0 else f"with {p.returncode}")
        # The one called semiconsole-arm is built from another program, which reads no letters: it only has to end well.
        if test == "semiconsole" and not re.search(rb":\s*a\s*X\s*$" if target.endswith("softmmu") else rb"'a'.*'X'", out, re.S):
            return "failed", "it did not say the letters that were typed"
        return "passed", ""

    def started(self, target, test):
        """The program that a functional test asks for, or none: nearly all are of whole systems."""
        with open(f"tests/functional/test_{test}.py", encoding="utf-8") as f:
            if "QemuUserTest" not in f.read():
                return f"./qemu-system-{target}"
        return os.path.abspath(f"qemu-{target}") if os.path.exists(f"qemu-{target}") else None

    def functional(self, c):
        """A case that starts a whole system, with what it downloads brought before its time begins to count."""
        _, target, test, case = c
        program = self.started(target, test)
        if not program:
            return "not run", LATER["func"]
        wheel = next((f"{self.folder}/python/wheels/{w}" for w in os.listdir(f"{self.folder}/python/wheels") if w.startswith("pycotap")), "")
        env = {**self.env, "QEMU_TEST_QEMU_BINARY": program, "QEMU_TEST_QEMU_IMG": f"{self.trap}/qemu-img", "QEMU_BUILD_ROOT": os.getcwd(), "QEMU_TEST_CACHE_DIR": f"{self.folder}/cache",
               "QEMU_TEST_ALLOW_SLOW": "1", "QEMU_TEST_ALLOW_LARGE_STORAGE": "1", "QEMU_TEST_FLAKY_TESTS": "1", "PYTHONDONTWRITEBYTECODE": "1",
               "PYTHONPATH": f"{self.folder}/python:{self.folder}/modules:{wheel}:{os.path.abspath('tests/functional')}", "THEIRS_CASE": "/".join(c)}
        limit = self.limits.get(test, 90)
        with self.few, tempfile.TemporaryDirectory() as at:
            command = [sys.executable, "-c", ONE, "run", f"test_{test}", case, f"{at}/answer"]
            code, _, _ = ran(command, env, limit)
            state, why = "", ""
            if os.path.exists(f"{at}/answer"):
                with open(f"{at}/answer") as f:
                    state, why = f.read().split("\t", 1)
                os.unlink(f"{at}/answer")
            if state == "passed" and code == 0:
                return "passed", ""
            if state == "skipped":
                return "not run", why
            with open(self.sprung, encoding="utf-8") as f:
                for l in f:
                    if l.rstrip("\n").split("\t")[1] == env["THEIRS_CASE"]:
                        return "failed", f"it calls `{l.split(chr(9))[0]}`, and there is none of ours"
            if program.startswith("./"):
                with open(f"{at}/why", "w"):
                    pass
                ran(command, {**env, "QEMU_TEST_QEMU_BINARY": f"./why/qemu-system-{target}", "THEIRS_WHY": f"{at}/why"}, min(limit, 4 * AGAIN))
                time.sleep(0.2)
                with open(f"{at}/why", encoding="utf-8", errors="replace") as f:
                    said = f.read().split("\n")
                starts = [i for i, l in enumerate(said) if l.startswith("\x1e")]
                words = said[starts[-1]][1:].split("\x1f") if starts else []
                own = [re.sub(r"\S*/(qemu-system-\w+)", r"\1", l) for l in said[starts[-1] + 1:] if l.strip()] if starts else []
                machine = next((f" with `-machine {v.split(',')[0][:60]}`" for o, v in zip(words, words[1:]) if o in ("-machine", "-M")), "")
                if own:
                    why = f"our program said{machine}: {own[-1][:240]}"
                elif not starts:
                    why = f"the test ended before it started our program ({why or 'no answer'})"
                else:
                    why = f"our program started{machine}, and it does not come to what the test waits for ({why or 'no answer'})"
        return ("did not end" if code is None else "failed"), why or "the test does not say how it ended"

    def timely(self, c):
        """A case, if there is still time for it; it is written down as soon as it is known."""
        if time.monotonic() > END:
            return "not run", "the time of this run was over: ask for its family, or for more parts"
        r = {"tcg": self.translated, "func": self.functional}.get(c[0], self.one)(c)
        with self.lock:
            with open(f"{self.folder}/soon.tsv", "a", encoding="utf-8", newline="\n") as f:
                f.write("\t".join((*c, *r)) + "\n")
        return r

    def beside(self, command, env, limit):
        """It is run where the programs are. That of the devices shares a folder that it makes in the place where it is, with attributes larger than the disk of the judge can keep: it goes to one in memory where everything is seen as here."""
        if not command[0].endswith("/qos-test"):
            return ran(command, env, limit)
        with tempfile.TemporaryDirectory(dir="/tmp") as at:
            for name in os.listdir():
                os.symlink(os.path.abspath(name), f"{at}/{name}")
            return ran(command, env, limit, at)

    def together(self, target, test):
        """The cases that pass when the whole program of a test is run, once for all that ask."""
        with self.wholes_lock:
            if (target, test) not in self.wholes:
                self.wholes[target, test] = concurrent.futures.Future()
                mine = True
            else:
                mine = False
            f = self.wholes[target, test]
        if mine:
            good = set()
            try:
                env = {**self.env, "QTEST_QEMU_BINARY": f"./qemu-system-{target}", "THEIRS_CASE": f"qtest/{target}/{test}, whole"}
                _, out, _ = self.beside([f"tests/qtest/{test}", "--tap", "-k", "-m", "thorough"], env, 600)
                good = {m[1] for l in out.splitlines() if "# SKIP" not in l and (m := re.match(r"ok \d+ (\S+)", l))}
            finally:
                f.set_result(good)
        return f.result()

    def one(self, c):
        r = self.alone(c)
        if c[2] in TOGETHER and r[0] in ("failed", "did not end") and f"/{c[1]}{c[3]}" in self.together(c[1], c[2]):
            return "passed", IN_ITS_PLACE
        return r

    def alone(self, c):
        kind, target, test, case = c
        if case.endswith("/local/deep_absolute_path"):
            # It makes a path of 64 KiB, and AppArmor's profile for containers refuses one longer than 7 KiB or so, whoever asks for it. It was measured; the profile stays.
            # So it is only passed over when our program has what the case is about: if not, that is what stops it.
            _, out, _ = self.beside([f"tests/qtest/{test}", "-l", "-m", "thorough"], {**self.env, "QTEST_QEMU_BINARY": f"./qemu-system-{target}", "THEIRS_CASE": "/".join(c[:3]) + case}, LIMIT)
            if f"/{target}{case}" not in out.split():
                return "failed", "the test does not offer the case: our program does not say that it has what the case is about"
            return "not run", "it needs a path longer than what the closed container allows, and the container is not opened for it"
        name = case if (test, case) in WITHOUT_ITS_PROCESSOR else f"/{target}{case}"
        command = [f"tests/qtest/{test}", "--tap", "-k", "-m", "thorough", "-p", name]
        env = {**self.env, "QTEST_QEMU_BINARY": f"./qemu-system-{target}", "THEIRS_CASE": "/".join(c[:3]) + case}
        code, out, err = self.beside(command, env, max(LIMIT, LIMITS.get(test, 0)))
        ends = [l for l in out.splitlines() if re.match(rf"(not )?ok \d+ {re.escape(name)}(\s|$)", l)]
        if code == 0 and len(ends) == 1 and ends[0].startswith("ok"):
            return ("not run", "the test passed it over: it asked our program for something and it is not there") if "# SKIP" in ends[0] else ("passed", "")
        why = self.cause(command, env, target, bool(ends) or code != 0)
        if os.environ.get("CALIBRATE") and (m := re.search(r"assertion failed \([^\n]*: \((\w+) \S+ (\w+)\)\s*$", err or "", re.M)):
            # Only when the program is that of QEMU itself: with ours it would be to tell what is expected.
            why += f"; the numbers were {m[1]} and {m[2]}"
        return ("did not end" if code is None else "failed"), why

    def cause(self, command, env, target, began):
        """It is run again, with what our program is asked and what it says written down."""
        with tempfile.NamedTemporaryFile("r", errors="replace") as why:
            code, _, err = self.beside(command, {**env, "QTEST_LOG": "1", "QTEST_QEMU_BINARY": f"./why/qemu-system-{target}", "THEIRS_WHY": why.name}, AGAIN)
            time.sleep(0.2)
            said = why.read().split("\n")
        with open(self.sprung, encoding="utf-8") as f:
            for l in f:
                if l.rstrip("\n").split("\t")[1] == env["THEIRS_CASE"]:
                    return f"it calls `{l.split(chr(9))[0]}`, and there is none of ours"
        if not began:
            # It ended well and said nothing of the case. It asks first what there is, with no machine, and that was not what failed.
            return "the test does not offer the case: our program does not say that it has what the case is about"
        starts = [i for i, l in enumerate(said) if l.startswith("\x1e")]
        words = said[starts[-1]][1:].split("\x1f") if starts else []
        said = said[starts[-1] + 1:] if starts else []
        about = ("-machine", "-M", "-device", "-object", "-cpu", "-netdev", "-blockdev", "-drive", "-kernel", "-tpmdev", "-preconfig", "--preconfig")
        start = [f"`{o}`" if o.endswith("preconfig") else f"`{o} {v.split(',')[0][:60]}`" for o, v in zip(words, words[1:] + [""]) if o in about and (v or o.endswith("preconfig"))]
        start = " with " + ", ".join(dict.fromkeys(start)) if start else ""
        # Ours writes that conversation without saying in each line whose it is.
        said = [f"[S] {l}" if re.match(r"(OK|FAIL|ERR|IRQ)\b", l) else f"[R] {l}" if re.match(ASKED, l) else l for l in said]
        log = [l for l in said if re.match(r"\[[RSI] ?\+?[\d.]*\]", l)]
        own = [re.sub(r"\S*/(qemu-system-\w+)", r"\1", l) for l in said if l not in log and l.strip()]
        # A line that the test cut when only the name of the program was written says nothing.
        own = [l for l in own if not re.fullmatch(r"qemu-system-\w+:?\s*", l)]
        if own and not any(l.startswith("[S") for l in log):
            return f"our program ended{start}: {own[-1][:240]}"
        orders, answers = [], []
        for o in objects(err):
            if "execute" in o or "exec-oob" in o:
                orders.append(o)
            elif "return" in o or "error" in o:
                answers.append(o)
        if own and code is not None and re.search(r"thread '.*' panicked|panicked at", " ".join(own)):
            return f"our program broke{start}: {next(l for l in own if 'panicked' in l)[:240]}"
        if orders:
            last = named(orders[-1])
            if len(answers) < len(orders):
                return f"the order {last} has no answer{start}"
            e = answers[-1].get("error")
            if isinstance(e, dict):
                if e.get("class") == "CommandNotFound":
                    return f"the order {last} is not there{start}"
                return f"the order {last} is refused{start}: {str(e.get('desc'))[:200]}"
        asked = [m for l in log if (m := re.match(r"\[R ?\+?[\d.]*\] (\S+)(?: (0x[0-9a-fA-F]+))?", l))]
        if asked and log[-1].startswith("[R"):
            return f"the request `{asked[-1][1]}` of qtest has no answer{start}"
        if asked and "FAIL" in log[-1]:
            return f"the request `{asked[-1][1]}` of qtest is refused{start}"
        if asked and not orders:
            return f"it answers otherwise; the last request was `{asked[-1][1]}`" + (f" at {asked[-1][2]}" if asked[-1][2] else "") + start
        if orders:
            return f"it answers otherwise; the last order was {named(orders[-1])}" + (f", and the last request `{asked[-1][1]}`" + (f" at {asked[-1][2]}" if asked[-1][2] else "") if asked else "") + start
        if own:
            return f"our program ended{start}: {own[-1][:240]}"
        if starts and code is None:
            return f"our program started{start}, and it does not say what the test waits for"
        return f"our program started{start}, and the test ended before it asked for anything" if starts else "the test ended before it started our program"

    def equals(self):
        """The cases that one of ours proves: what `cargo test` said of it."""
        path, log = f"{self.folder}/EQUALS.tsv", f"{self.folder}/equals.log"
        if not os.path.exists(path) or not os.path.exists(log):
            return {}
        with open(log, encoding="utf-8", errors="replace") as f:
            said = dict(re.findall(r"^test (\S+) \.\.\. (ok|FAILED)$", f.read(), re.M))
        with open(path, encoding="utf-8") as f:
            rows = [l.rstrip("\n").split("\t") for l in f if l.strip() and not l.startswith("#")]
        ends = {"ok": lambda _: ("passed", EQUAL), "FAILED": lambda o: ("failed", f"`{o}` of ours did not pass"), None: lambda o: ("not run", f"this tree does not have `{o}`, which proves the same, or it was not built")}
        return {(k, "", t, c): ends[said.get(ours)](ours) for k, t, c, ours in rows}


def write(out, every, asked, results, families, place=PLACE):
    """The total, always over all, by families and by causes."""
    assert len(results) == len(every)
    with open(f"{out}/results.tsv", "w", encoding="utf-8", newline="\n") as f:
        f.write("# kind, target, program, case, result, cause in our words\n")
        for c in sorted(results):
            if c in asked:
                f.write("\t".join((*c, *results[c])) + "\n")
    count = collections.Counter(r[0] for r in results.values())
    total = f"**{count['passed']:,} pass of {len(every):,}.** " + ", ".join(f"{count[s]:,} {s}" for s in STATES[1:]) + f". Asked for this time: {len(asked):,}."
    equal = sum(r == ("passed", EQUAL) for r in results.values())
    total += f" Of those that pass, {equal:,} do {EQUAL}." if equal else ""
    rows = collections.defaultdict(collections.Counter)
    for c in asked:
        rows["/".join(p for p in c[:3 if families else 2] if p)][results[c][0]] += 1
    causes = collections.Counter((results[c][0], results[c][1]) for c in asked if results[c][0] != "passed")
    with open(f"{out}/results.md", "w", encoding="utf-8", newline="\n") as f:
        f.write(total + "\n\n" + place + "\n\n| | " + " | ".join(STATES) + " | of |\n|---" + "|---:" * 5 + "|\n")
        for k, r in sorted(rows.items()):
            f.write(f"| {k} | " + " | ".join(str(r[s]) for s in STATES) + f" | {sum(r.values())} |\n")
        f.write("\n| Cases | Result | Cause |\n|---:|---|---|\n")
        for (s, w), n in causes.most_common(150):
            f.write(f"| {n} | {s} | {w.replace('|', '/')} |\n")
    with open(f"{out}/results.md", encoding="utf-8") as f:
        print(f.read())


def called(files):
    """Which programs each test of the disks starts, from what the stand-ins of record.sh wrote down."""
    found = collections.defaultdict(set)
    for path in files:
        with open(path, encoding="utf-8", errors="replace") as f:
            for l in f:
                a = l.rstrip("\n").split("\t")
                name = a[0].split("-", 2)
                # To ask for the lists is not to use it: the frame of the tests does so before each one.
                if len(name) == 3 and len(a) > 1 and not (a[1].startswith("qemu-system-") and "help" in " ".join(a[2:])):
                    found[name[2]].add(a[1])
    return found


def join(cases, out, files):
    """Several runs in one. A case that was run in any of them counts as it ended there; in two of them, as in the last one.

    Of the round of the disks: the files *.results, each with its *.log beside it, and those of record.sh, named calls*. There a program may be missing and that of QEMU be in its
    place: a case counts as passed only if it is known which programs it starts, and all of them were ours."""
    calls = called([f for f in files if os.path.basename(f).startswith("calls")])
    files = [f for f in files if not os.path.basename(f).startswith("calls")]
    own = {}
    for path in files:
        if path.endswith(".results"):
            log = path[:-len(".results")] + ".log"
            with open(log if os.path.exists(log) else os.devnull, encoding="utf-8", errors="replace") as f:
                at = set(re.findall(r'^Q\w+ +-- "([^"]+)"', f.read(), re.M))
            own[path] = {os.path.basename(p) for p in at if p.startswith("/ours/")} - {os.path.basename(p) for p in at if not p.startswith("/ours/")}
    every, _ = read(cases, [])
    listed, results = set(every), {}
    for path in files:
        with open(path, encoding="utf-8") as f:
            for l in f:
                if l.startswith("#") or not l.strip():
                    continue
                a = l.rstrip("\n").split("\t")
                if path.endswith(".results"):
                    a = l.split()
                    # Format, protocol, test, state and reason. The reason has words of the test: it is not repeated.
                    fmt, protocol, test, state = a[:4]
                    c = ("disk", protocol, test, fmt)
                    if state == "notrun" and c not in listed:
                        continue  # It is not for that format: it is not a case.
                    r = {"pass": ("passed", ""), "notrun": ("not run", "the test passed it over"), "different": ("failed", "it is different on purpose: see docs/BLOCKS.md")}.get(state, ("failed", "it says something else than is expected"))
                    others = calls.get(os.path.basename(test), set()) - own[path]
                    if r[0] == "passed" and os.path.basename(test) not in calls:
                        r = "not run", "it passes, but it is not known which programs it starts"
                    elif r[0] == "passed" and others:
                        r = "not run", f"it passes, but with {' and '.join(sorted(others))} of QEMU: ours is missing"
                else:
                    c, r = tuple(a[:4]), tuple((a[4:] + [""])[:2])
                if c in results and r[0] == "not run" and results[c][0] != "not run":
                    continue
                results[c] = r
    unknown = set(results) - listed
    if unknown:
        sys.exit(f"{len(unknown)} results are of no case of the list, as {sorted(unknown)[0]}")
    asked = set(results)
    write(out, every, asked, {c: results.get(c) or ("not run", "not asked for this time") for c in every}, [], "What each run says of itself is what is put together here. Of the disks, only those that pass with programs of ours alone count as passed.")


def share(asked):
    """Those of this part."""
    part, parts = map(int, os.environ.get("PART", "1/1").split("/"))
    return set(sorted(asked)[part - 1::parts])


def fetch(cases, folder, families):
    """What the functional tests of this part start is brought here, where there is network: where they run there is none. What does not come leaves its tests not run."""
    source = f"{folder}/qemu"
    wheel = next((f"{source}/python/wheels/{w}" for w in os.listdir(f"{source}/python/wheels") if w.startswith("pycotap")), "")
    env = {**os.environ, "QEMU_BUILD_ROOT": folder, "QEMU_TEST_CACHE_DIR": f"{folder}/cache", "PYTHONDONTWRITEBYTECODE": "1", "PYTHONPATH": f"{source}/python:{folder}/modules:{wheel}:{source}/tests/functional"}
    ones = {(c[2], c[3].split(".")[0]): c[3] for c in share(read(cases, families)[1]) if c[0] == "func"}
    with concurrent.futures.ThreadPoolExecutor(4) as pool:
        ends = list(pool.map(lambda o: ran([sys.executable, "-c", ONE, "fetch", f"test_{o[0][0]}", o[1], ""], env, 900)[0], sorted(ones.items())))
    print(f"what the functional tests start: whole for {ends.count(0)} of {len(ends)} groups")


def main():
    what = sys.argv[1]
    if what == "fetch":
        return fetch(sys.argv[2], sys.argv[3], sys.argv[4:])
    if what == "emulators":
        names = set()
        for kind, target, _, _ in read(sys.argv[2], sys.argv[3:])[1]:
            if kind in ("qtest", "func"):
                names |= {f"qemu-system-{target}"} | ({"qemu-arm"} if (kind, target) == ("func", "arm") else set())
            elif kind == "tcg":
                names.add(f"qemu-{'system-' if target.endswith('softmmu') else ''}{target.split('-', 1)[0]}")
        return print("\n".join(sorted(names)))
    if what == "join":
        return join(sys.argv[2], sys.argv[3], sys.argv[4:])
    if what == "functional":
        return print(len([c for c in read(sys.argv[2], sys.argv[3:])[1] if c[0] == "func"]))
    if what in ("programs", "targets"):
        kind, field = ("qtest", 2) if what == "programs" else ("tcg", 1)
        for n in sorted({c[field] for c in read(sys.argv[2], sys.argv[3:])[1] if c[0] == kind}):
            print(n)
        return
    folder, families = sys.argv[2], sys.argv[3:]
    every, asked = read(f"{folder}/CASES.tsv", families)
    asked = share(asked)
    judge, results = Judge(folder), {}
    equal = judge.equals()
    translated = {c[1] for c in asked if c[0] == "tcg" and os.path.isdir(f"{folder}/tcg/build/tests/tcg/{c[1]}") and judge.user(c[1])}
    whole = os.path.isdir("tests/functional") and any(n.startswith("qemu-system") for n in os.listdir(judge.ours))
    run = sorted(c for c in asked if c[0] == "qtest" or c[0] == "tcg" and c[1] in translated or c[0] == "func" and whole)
    judge.prepare({c[1] for c in run if c[0] in ("qtest", "func")}, translated)
    for sum in sorted({*judge.sums.values(), *judge.users.values()}):
        print(f"the program: sha256 {sum}")
    if REPEAT:
        run = [c for c in run if c[0] == "tcg"]
        results.update(judge.turns(run))
        run = []
    with concurrent.futures.ThreadPoolExecutor(int(os.environ.get("JOBS", 0)) or os.cpu_count()) as pool:
        for n, (c, r) in enumerate(zip(run, pool.map(judge.timely, run)), 1):
            results[c] = r
            if n % 500 == 0:
                print(f"{n} of {len(run)}", flush=True)
    judge.sure("after")
    for c in every:
        if c not in asked:
            results[c] = ("not run", "not asked for this time")
        elif c not in results:
            results[c] = equal.get(c) or ("not run", LATER[c[0]])
    write(folder, every, asked, results, families)


if __name__ == "__main__":
    main()
