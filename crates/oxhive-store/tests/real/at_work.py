#!/usr/bin/env python3
"""A database at work inside of a machine, which looks at itself at each start and says how far it got.

    python3 at_work.py FOLDER [OUTPUT [PAUSE]]

Each transaction adds a row with its number, changes an older one and moves money between accounts, and is
committed with an fsync. Only then is its number said, by the serial port, to somebody who is outside and who
remembers it whatever happens to the machine. At each start it looks at everything before going on, and says
which was the last one that it found: it cannot be older than what was said before.

OUTPUT is opened for each line: a login on the same port hangs it up, and what was open does not work any more.
PAUSE are the seconds between transactions, none by default.

Lines: `=AT boot=B found=N wrong=TEXT=` once and again, and `=DID boot=B n=N=` for what is committed."""
import hashlib, os, random, sqlite3, sys, time

KEEP, ACCOUNTS, MONEY = 20000, 50, 1000
mark = lambda n, boot, data: hashlib.sha256(b"%d %s " % (n, boot.encode()) + data).digest()


def opened(folder, boot):
    os.makedirs(folder, exist_ok=True)
    db = sqlite3.connect(folder + "/db", isolation_level=None, timeout=60)
    db.execute("pragma journal_mode=wal")
    db.execute("pragma synchronous=full")
    db.execute("begin immediate")
    db.execute("create table if not exists done (n integer primary key, data blob, mark blob, boot text)")
    # If a person gave up what came after some moment, nothing of the starts of then can be here again.
    db.execute("create table if not exists start (boot text primary key)")
    db.execute("create table if not exists account (id integer primary key, money integer)")
    db.execute("insert or ignore into account select value, ? from (with recursive c(value) as (select 0 union all select value + 1 from c where value < ?) select value from c)", (MONEY, ACCOUNTS - 1))
    db.execute("commit")
    found = look(db)
    db.execute("insert or ignore into start values (?)", (boot,))
    return db, *found


def look(db):
    """The last number, and what is wrong, or nothing."""
    wrong = [r[0] for r in db.execute("pragma integrity_check(5)") if r[0] != "ok"]
    first, last, count = db.execute("select min(n), max(n), count(*) from done").fetchone()
    if count and last - first + 1 != count:
        wrong.append(f"{last - first + 1 - count} rows are missing")
    bad = [n for n, data, m, boot in db.execute("select n, data, mark, boot from done") if mark(n, boot, data) != m]
    if bad:
        wrong.append(f"{len(bad)} rows are damaged, such as {bad[0]}")
    other = db.execute("select count(*), min(n) from done where boot not in (select boot from start)").fetchone()
    if other[0]:
        wrong.append(f"{other[0]} rows are of a start that is not in the database, such as {other[1]}")
    money = db.execute("select sum(money) from account").fetchone()[0]
    if money != ACCOUNTS * MONEY:
        wrong.append(f"there is {money} instead of {ACCOUNTS * MONEY}")
    return last or 0, "; ".join(wrong)


def step(db, r, n, boot):
    data = r.randbytes(r.choice((200, 2000, 9000)))
    db.execute("begin immediate")
    db.execute("insert into done values (?, ?, ?, ?)", (n, data, mark(n, boot, data), boot))
    old = r.randrange(max(1, n - KEEP), n + 1)
    data = r.randbytes(r.choice((200, 2000)))
    db.execute("update done set data = ?, mark = ?, boot = ? where n = ?", (data, mark(old, boot, data), boot, old))
    a, b, much = r.randrange(ACCOUNTS), r.randrange(ACCOUNTS), r.randrange(10)
    db.execute("update account set money = money - ? where id = ?", (much, a))
    db.execute("update account set money = money + ? where id = ?", (much, b))
    db.execute("delete from done where n <= ?", (n - KEEP,))
    db.execute("commit")


def main(folder, out="/dev/stdout", pause=0):
    def say(text):
        try:
            f = os.open(out, os.O_WRONLY | os.O_NOCTTY | os.O_APPEND)
            try:
                os.write(f, f"\n={text}=\n".encode())
            finally:
                os.close(f)
        except OSError:
            pass  # It is said again in a second.
    boot = open("/proc/sys/kernel/random/boot_id").read()[:8]
    try:
        db, found, wrong = opened(folder, boot)
    except (sqlite3.Error, OSError) as e:
        found, wrong = 0, f"{type(e).__name__}: {e}"
    n, r, said = found, random.Random(), 0
    while True:
        if time.time() - said > 1:
            said = time.time()
            say(f"AT boot={boot} found={found} wrong={wrong.replace('=', ':')}")
            # What was found wrong is not written over.
            if not wrong:
                say(f"DID boot={boot} n={n}")
        if wrong:
            time.sleep(1)
            continue
        try:
            step(db, r, n + 1, boot)
            n += 1
            time.sleep(pause)
        except (sqlite3.Error, OSError) as e:
            wrong = f"while working, {type(e).__name__}: {e}"


if __name__ == "__main__":
    main(sys.argv[1], *sys.argv[2:3], *map(float, sys.argv[3:4]))
