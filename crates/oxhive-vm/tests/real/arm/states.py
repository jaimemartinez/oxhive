#!/usr/bin/env python3
"""A work that goes at one speed or at another each time that the machine is started: how often, and where the time goes then.

    sudo python3 states.py DIR WORK TIMES NAME=QEMU ...    after `trial.py prepare DIR`

Starts a machine TIMES times with each QEMU, taking turns, and looks at each one as hotspots.py does. Tells all the
speeds, how many were slow (under seven tenths of the median of that QEMU), and the whole profile of the slowest and
the fastest of each. The builds need their symbols.
"""
import contextlib, io, os, re, statistics, sys
import hotspots, trial

SLOW = 0.7


def look(qemu, work):
    """Its speed, and what the profile says."""
    out = io.StringIO()
    with contextlib.redirect_stdout(out):
        groups, _, n = hotspots.profile(qemu, work)
    text = out.getvalue()
    speed = re.search(rf"^R {re.escape(work)}\S* ([\d.]+)", text, re.M)
    if not speed:
        raise SystemExit(f"FAILED: no speed in: {text[:600]}")
    return float(speed[1]), ", ".join(f"{k} {100 * v / n:.0f}%" for k, v in groups.most_common(4)), text


def main(work, times, builds):
    hotspots.prepare_node()
    hotspots.SECONDS, hotspots.WARM = 3, 1
    found, failed = {name: [] for name, _ in builds}, []
    for t in range(times):
        for name, qemu in builds[t % len(builds):] + builds[:t % len(builds)]:
            try:
                speed, where, text = look(qemu, work)
            except (SystemExit, Exception) as e:
                failed.append(f"{t + 1} {name}")
                print(f"{t + 1} {name}: FAILED: {type(e).__name__}: {str(e)[:600]}", flush=True)
                continue
            found[name].append((speed, where, text))
            print(f"{t + 1} {name}: {speed:,.0f}; {where}", flush=True)
    if not all(found.values()):
        raise SystemExit(f"FAILED: {failed}")
    print(f"\n| | median | slow | the slow ones |\n|---|---|---|---|")
    for name, runs in found.items():
        middle = statistics.median(s for s, _, _ in runs)
        slow = sorted(s for s, _, _ in runs if s < SLOW * middle)
        print(f"| {name} | {middle:,.0f} | {len(slow)} of {len(runs)} | {' '.join(f'{s:,.0f}' for s in slow)} |")
    for name, runs in found.items():
        for what, one in ("slowest", min(runs, key=lambda x: x[0])), ("fastest", max(runs, key=lambda x: x[0])):
            print(f"\n######## {name}, the {what}: {one[0]:,.0f}\n{one[2]}", flush=True)
    if failed:
        raise SystemExit(f"FAILED: {failed}")


if __name__ == "__main__":
    if len(sys.argv) < 5 or not all("=" in b for b in sys.argv[4:]):
        raise SystemExit(__doc__)
    trial.DIR = os.path.abspath(sys.argv[1])
    main(sys.argv[2], int(sys.argv[3]), [tuple(b.split("=", 1)) for b in sys.argv[4:]])
