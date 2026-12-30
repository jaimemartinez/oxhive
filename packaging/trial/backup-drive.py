#!/usr/bin/env python3
"""Copies of backups to a drive that gives errors for a while, read as a power cut would leave it.

    CI=true python3 packaging/trial/backup-drive.py SOURCE NEW HALFWAY OLD     what must be there
    CI=true python3 packaging/trial/backup-drive.py SOURCE --measure NAME=PROGRAM...

SOURCE is a repository with a backup of 200 pieces: `make_a_source` in tests/repo.rs makes one. The programs are
`oxhive-backup`: the one to try, one that only writes again what a copy left halfway, and one from before both corrections. The last
two are the controls: in each case one of them has to lose something and say that all is well, or the trial tries nothing.
"""
import os, re, signal, statistics, subprocess, sys, time
from failing import ROOT, Drive, case, check, drop, end, forget, run, say, sudo, until

SOURCE = os.path.abspath(sys.argv[1])


def ready(name, program, mib=512):
    """A repository with nothing in it, and room for the names of its pieces, so that only what is in them can fail."""
    d = Drive(name, mib)
    d.repo = f"{d.at}/repo"
    run(program, "--repo", d.repo, "init", "--unencrypted")
    for i in range(256):
        os.makedirs(f"{d.repo}/chunks/{i:02x}", exist_ok=True)
    os.sync()
    d.spoil()
    return d


def copy(program, d):
    r = subprocess.run([program, "--repo", SOURCE, "sync", "--to", d.repo], text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    return r.returncode == 0, r.stdout.strip()


def whole(program, d):
    """Whether what the drive has is a whole backup."""
    at = d.cut()
    try:
        ids = re.findall(r"^\S+-\d+-\S+", subprocess.run([program, "--repo", f"{at}/repo", "list"], text=True, stdout=subprocess.PIPE).stdout, re.M)
        if len(ids) != 1:
            return False, f"{len(ids)} backups"
        r = subprocess.run([program, "--repo", f"{at}/repo", "verify", ids[0]], text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
        return r.returncode == 0, r.stdout.strip()[-400:]
    finally:
        forget(at)


def judge(what, good, said, loses):
    if loses:
        check(f"the control: {what}, it is said to be whole and is not", not good, said)
    else:
        check(f"{what}: it is whole on the drive", good, said)


def again(which, program, loses):
    """The copy fails, the drive gets well, and the copy is repeated."""
    d = ready(f"again-{which}", program)
    d.turn("bad")
    good, said = copy(program, d)
    check("with a bad drive the copy says that it failed", not good, said)
    d.turn("good")
    good, said = copy(program, d)
    check("repeated with the drive well, it says that it is copied", good, said)
    judge("a copy that was repeated", *whole(program, d), loses)


def early(which, program, loses):
    """The system could not write some pieces out, long before the copy asks, and forgot the files for lack of memory."""
    d = ready(f"early-{which}", program)
    waiting = lambda: len(os.listdir(f"{d.repo}/tmp"))
    pieces = lambda: waiting() + sum(len(f) for _, _, f in os.walk(f"{d.repo}/chunks"))
    p = subprocess.Popen([program, "--repo", SOURCE, "sync", "--to", d.repo], text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    while p.poll() is None and pieces() < 20:
        time.sleep(0.001)
    p.send_signal(signal.SIGSTOP)
    there = pieces(), waiting()
    check("it was stopped in the middle, with pieces that the drive does not have", p.poll() is None and 20 <= there[0] < 190 and (loses or there[1]), there)
    d.turn("bad")
    r = subprocess.run(["sync", "-f", d.at], text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    say("       the system, asked to write everything out:", r.returncode, r.stdout.strip())
    drop()
    d.turn("good")
    p.send_signal(signal.SIGCONT)
    said = p.communicate(timeout=300)[0].strip()
    say("       the copy:", p.returncode, said[-300:])
    if loses:
        check("the control: it says that it is copied", p.returncode == 0, said)
    else:
        check("it says that it failed, as nobody else would", p.returncode != 0, said)
        good, said = copy(program, d)
        check("repeated, it says that it is copied", good, said)
    judge("a copy whose pieces failed early", *whole(program, d), loses)


def measure(programs):
    for name, slow in (("drive", 0), ("drive-10ms", 10)):
        d = Drive(name, 4096, slow)
        took = {n: [] for n in programs}
        for turn in range(4):
            for n, program in programs.items():
                repo = f"{d.at}/{n}"
                run(program, "--repo", repo, "init", "--unencrypted")
                os.sync()
                # What is read comes from memory, so that only writing counts.
                run("sh", "-c", f"find {SOURCE} -type f -exec cat {{}} + >/dev/null")
                began = time.time()
                run(program, "--repo", SOURCE, "sync", "--to", repo)
                if turn:
                    took[n].append(time.time() - began)
                sudo("rm", "-rf", repo)
                os.sync()
        for n, t in took.items():
            say(f"{name:12} {n:8} {statistics.median(t):6.2f} s   {' '.join(f'{x:.2f}' for x in t)}")


try:
    if sys.argv[2] == "--measure":
        case(measure, {n: os.path.abspath(p) for n, p in (a.split("=") for a in sys.argv[3:])})
    else:
        new, halfway, old = map(os.path.abspath, sys.argv[2:5])
        case(again, "new", new, False)
        case(early, "new", new, False)
        case(again, "old", old, True)
        case(early, "halfway", halfway, True)
finally:
    end()
