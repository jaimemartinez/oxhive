#!/usr/bin/env python3
"""What each program says when a flush fails while an image closes. closing.py THEIRS_IMG THEIRS_IO OURS_IMG OURS_IO"""
import os, re, subprocess, sys, tempfile

theirs, ours = sys.argv[1:3], sys.argv[3:5]


def run(tools, tool, args, before):
    with tempfile.TemporaryDirectory() as d:
        def do(name, *a):
            env = {**os.environ, "LC_ALL": "C"}
            try:
                p = subprocess.run([name, *a], cwd=d, capture_output=True, text=True, errors="replace", timeout=60, env=env, stdin=subprocess.DEVNULL)
            except subprocess.TimeoutExpired:
                return "does not end"
            text = re.sub(r"[\d.]+ (sec|MiB/sec|KiB/sec|GiB/sec|ops/sec)", "T", p.stdout + "--\n" + p.stderr)
            text = re.sub(r"\([^()]*T[^()]*\)", "(T)", text)
            return re.sub(r"(?m)^\S*(qemu|oxhive)-(img|io): ", r"\2: ", text) + f"exit {p.returncode}\n"

        for name, text in before.items():
            with open(os.path.join(d, name), "w") as f:
                f.write(text)
        # The images that both start from are of the same program.
        for a in (["create", "-q", "-f", "qcow2", "base", "1M"], ["create", "-q", "-f", "qcow2", "-b", "base", "-F", "qcow2", "top"], ["create", "-q", "-f", "raw", "raw", "1M"]):
            do(theirs[0], *a)
        do(theirs[1], "-c", "write -P 5 0 256k", "top")
        do(theirs[1], "-f", "raw", "-c", "write -P 5 0 256k", "raw")
        said = do(tools[tool], *args)
        checked = [do(theirs[0], "check", "-f", "qcow2", n).replace("\n", " | ") for n in ("base", "top")]
        return said, checked


def cases():
    events = ["none", "flush_to_os", "flush_to_disk", "l2_update", "l1_update", "refblock_update_part", "refblock_alloc", "cluster_alloc_space", "write_aio", "empty_image_prepare", "reftable_update"]
    for event in events:
        for more in ([], ["once=on"], ["iotype=flush"], ["iotype=write"], ["errno=28"]):
            keys = [m.split("=") for m in more]
            conf = f'[inject-error]\nevent = "{event}"\n' + "".join(f'{k} = "{v}"\n' for k, v in keys)
            opts = f"driver=qcow2,file.driver=blkdebug,file.inject-error.0.event={event}" + "".join(f",file.inject-error.0.{k}={v}" for k, v in keys) + ",file.image.filename="
            rules = {"rules": conf}
            named = "blkdebug:rules:"
            yield f"io {event} {more}", 1, ["-c", "write 512k 64k", named + "top"], rules
            yield f"io, a flush {event} {more}", 1, ["-c", "write 512k 64k", "-c", "flush", named + "top"], rules
            yield f"commit {event} {more}", 0, ["commit", "--image-opts", opts + "top"], rules
            yield f"commit, name {event} {more}", 0, ["commit", named + "top"], rules
            for cache in ("", "none", "writeback", "writethrough", "unsafe"):
                yield f"convert {event} {more} {cache}", 0, ["convert", *(["-t", cache] if cache else []), "-n", "--target-image-opts", "raw", opts + "base"], rules


same = different = 0
seen = {}
for name, tool, args, before in cases():
    a, b = run(theirs, tool, args, before), run(ours, tool, args, before)
    if "Failed flush for" not in a[0]:
        # Those before 10.0.16 do not say it.
        b = (re.sub(r"(?m)^.*Failed flush for .*\n", "", b[0]), b[1])
    if a[0] == b[0] and a[1] == b[1]:
        same += 1
        continue
    different += 1
    seen.setdefault((a[0], b[0], *a[1], *b[1]), []).append((name, args))
for (a, b, *checked), names in seen.items():
    print("=" * 20, "; ".join(n for n, _ in names))
    print(" ".join(names[0][1]))
    if a != b:
        print("THEIRS\n" + a + "OURS\n" + b, end="")
    else:
        print("SAID THE SAME\n" + a, end="")
    if checked[:2] != checked[2:]:
        print("CHECK", *checked, sep="\n   ")
print(same, "the same", different, "different")
