#!/usr/bin/env python3
"""What a program that runs, QEMU's or ours, answers of each board: its tree of objects with the value of each property, and its registers when it has just been turned on.

    boards.py ask OUT.json.xz PROGRAM...           every board of each program, but `none`
    boards.py same THEIRS OURS [BOARD...]          two programs: every board that ours says, or those. It ends with 1 if something is different

The processors do not run. Nothing is read of how a program is made: only what it says."""
import concurrent.futures, json, lzma, os, re, sys
import pages

# More than this of one device is memory and not registers.
MOST = 0x1000
# What is of the program and not of the board, or is another one each time.
OTHER = {"dumpdtb", "thread-id"}


# Those that a distribution packs without what the tests use to touch the memory. They wait with their processors stopped, and the monitor reads it.
WITHOUT = {}


def start(program, board, *more):
    if program not in WITHOUT:
        try:
            pages.Machine("-machine", "none", program=program).__exit__()
            WITHOUT[program] = False
        except pages.Ended as e:
            if "invalid accelerator qtest" not in str(e):
                raise
            WITHOUT[program] = True
    if WITHOUT[program]:
        return pages.Machine("-nodefaults", "-machine", board, "-S", *more, program=program, accel="tcg", qtest=False)
    return pages.Machine("-nodefaults", "-machine", board, *more, program=program)


def read(m, program, how, at):
    """One access, of 1 or of 4 bytes. Nothing if the monitor cannot."""
    if not WITHOUT[program]:
        return m.rd(how, at)
    said = m.ok("human-monitor-command", command_line=f"xp/1{'b' if how == 'readb' else 'w'}x {at:#x}")
    got = re.search(r": 0x([0-9a-f]+)", said)
    return int(got[1], 16) if got else None


def tree(m):
    """Each path from /machine on: its type, and each property with its type and its value."""
    out, waiting = {}, ["/machine"]
    while waiting:
        path = waiting.pop(0)
        props = {}
        for p in m.ok("qom-list", path=path):
            name, kind = p["name"], p["type"]
            if kind.startswith("child<"):
                waiting.append(f"{path}/{name}")
            got = m.qmp("qom-get", path=path, property=name)
            props[name] = [kind, got["return"]] if "return" in got else [kind, None, got["error"]["desc"]]
        out[path] = props
    return out


def places(m):
    """Where the registers of each device are, as its tree of devices says."""
    out, dev = [], None
    for line in m.ok("human-monitor-command", command_line="info qtree").replace("\r", "").split("\n"):
        if at := re.match(r"\s*dev: ([^,]+),", line):
            dev = at[1]
        elif at := re.match(r"\s*mmio ([0-9a-f]{16})/([0-9a-f]{16})", line):
            where, size = int(at[1], 16), int(at[2], 16)
            if where != (1 << 64) - 1:
                out.append((dev, where, size))
    return out


def registers(program, board, all_places):
    """The first access that each one sees after power on, byte by byte and by four. One that ends the program is said."""
    out, m = [], start(program, board)
    for dev, at, size in all_places:
        of = {"device": dev, "at": at, "size": size}
        for how, by in (("readb", 1), ("readl", 4)):
            said = []
            for place in range(at, at + min(size, MOST) - by + 1, by):
                try:
                    said.append(read(m, program, how, place))
                except (OSError, pages.Ended):
                    said.append("ends")
                    m.__exit__()
                    m = start(program, board)
                    if said.count("ends") > 3:
                        break
            of[how] = said
        out.append(of)
    m.__exit__()
    return out


def one(program, board):
    try:
        with start(program, board["name"]) as m:
            out = {"about": board, "tree": tree(m), "places": places(m)}
            out["memory"] = m.ok("human-monitor-command", command_line="info mtree")
            out["devices"] = m.ok("human-monitor-command", command_line="info qtree")
    except (AssertionError, OSError, pages.Ended) as e:
        return {"about": board, "wrong": str(e)[-600:]}
    try:
        out["registers"] = registers(program, board["name"], out["places"])
    except (AssertionError, OSError, pages.Ended) as e:
        out["registers"] = str(e)[-600:]
    return out


def boards(program):
    with start(program, "none") as m:
        return [b for b in m.ok("query-machines") if b["name"] != "none"]


def ask(out, programs):
    all_ = {}
    with concurrent.futures.ThreadPoolExecutor(os.cpu_count()) as pool:
        for program in programs:
            of = boards(program)
            got = dict(zip([b["name"] for b in of], pool.map(lambda b: one(program, b), of)))
            all_[os.path.basename(program).removeprefix("qemu-system-")] = got
            print(program, len(got), "boards; did not start:", {n: g["wrong"][-150:] for n, g in got.items() if "wrong" in g}, flush=True)
    with lzma.open(out, "wt", encoding="utf-8") as f:
        json.dump(all_, f, sort_keys=True)


def differences(theirs, ours, name):
    if "wrong" in theirs or "wrong" in ours:
        return [f"{name}: theirs {theirs.get('wrong', 'starts')!r}, ours {ours.get('wrong', 'starts')!r}"]
    out = [f"{name} {k}: {v!r}, and ours {ours['about'].get(k)!r}" for k, v in theirs["about"].items() if ours["about"].get(k) != v]
    a, b = theirs["tree"], ours["tree"]
    out += [f"{name} {p}: ours has it not" for p in a if p not in b] + [f"{name} {p}: only ours has it" for p in b if p not in a]
    for p in a:
        for k, v in a[p].items():
            if p in b and k not in OTHER and b[p].get(k) != v:
                out.append(f"{name} {p}.{k}: {v}, and ours {b[p].get(k)}")
        out += [f"{name} {p}.{k}: only ours has it" for k in b.get(p, {}) if k not in a[p]]
    # Ours may not tell where its registers are by the monitor, so the places of the original are asked of both.
    for x, y in zip(theirs["registers"], ours["registers"]):
        for how in ("readb", "readl"):
            wrong = [(n, v, w) for n, (v, w) in enumerate(zip(x[how], y[how])) if v != w and v != "ends"]
            out += [f"{name} {x['device']} {how} {x['at'] + n * int(how == 'readb' or 4):#x}: {v}, and ours {w}" for n, v, w in wrong[:20]]
    return out


def same(theirs, ours, only):
    bad, mine = 0, {b["name"]: b for b in boards(ours)}
    for b in boards(theirs):
        name = b["name"]
        if (only and name not in only) or name not in mine:
            print(name, "is not asked for" if name in mine else "is not in ours")
            continue
        a, o = one(theirs, b), one(ours, mine[name])
        if "wrong" not in a and "wrong" not in o:
            o["registers"] = registers(ours, name, a["places"])
        found = differences(a, o, name)
        print(f"{'FAIL' if found else 'good'} {name}: {len(a.get('tree', ()))} objects, {len(a.get('places', ()))} places of registers, {len(found)} differences")
        print(*found[:200], sep="\n")
        bad += bool(found)
    return bad


if __name__ == "__main__":
    if sys.argv[1] == "ask":
        ask(sys.argv[2], sys.argv[3:])
    else:
        sys.exit(bool(same(sys.argv[2], sys.argv[3], sys.argv[4:])))
