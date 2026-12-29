#!/usr/bin/env python3
"""Inside a machine whose disks stop answering for a while: writes and says what it was told that was kept, and looks later whether it is.

    writer.py make FOLDER MIB       a file whose every block is known
    writer.py write FOLDER...       until /run/stop is there
    writer.py check FOLDER...       in JSON

Every write is waited for with fsync. What was answered goes to memory (/run), and to /root/kept.json at the end."""
import hashlib, json, os, random, sys, threading

B = 4096


def block(*what):
    return hashlib.shake_128(" ".join(map(str, what)).encode()).digest(B)


def make(folder, mib):
    with open(f"{folder}/area", "wb") as f:
        for n in range(int(mib) << 8):
            f.write(block(n))
    os.mkdir(f"{folder}/made")


def write(folders):
    kept, wrong, lock = {f: {"blocks": {}, "made": {}} for f in folders}, [], threading.Lock()

    def one(folder, part, parts=3):
        area, made = os.open(f"{folder}/area", os.O_RDWR), os.open(f"{folder}/made", os.O_RDONLY)
        size, seq = os.fstat(area).st_size // B // parts, 0
        while not os.path.exists("/run/stop"):
            seq += 1
            try:
                n = part * size + random.randrange(size)
                os.pwrite(area, block(folder, n, seq), n * B)
                os.fsync(area)
                with lock:
                    kept[folder]["blocks"][n] = seq
                if seq % 5 == 0:
                    name = f"{part}-{seq}"
                    f = os.open(f"{folder}/made/{name}.new", os.O_WRONLY | os.O_CREAT)
                    os.write(f, block(folder, name, 0) * (1 + seq % 7))
                    os.fsync(f)
                    os.close(f)
                    os.rename(f"{folder}/made/{name}.new", f"{folder}/made/{name}")
                    os.fsync(made)
                    with lock:
                        kept[folder]["made"][name] = 1 + seq % 7
            except OSError as e:
                with lock:
                    wrong.append(f"{folder}: {e}")
                if len(wrong) > 200:
                    return

    all_ = [threading.Thread(target=one, args=(f, p)) for f in folders for p in range(3)]
    [t.start() for t in all_]
    [t.join() for t in all_]
    with open("/root/kept.new", "w") as f:
        json.dump({"kept": kept, "wrong": wrong}, f)
        f.flush()
        os.fsync(f.fileno())
    os.rename("/root/kept.new", "/root/kept.json")


def check(folders):
    with open("/root/kept.json") as f:
        said = json.load(f)
    out = {"told of an error": said["wrong"][:5], "errors": len(said["wrong"]), "written": 0, "made": 0, "lost": []}
    for folder in folders:
        k = said["kept"][folder]
        out["written"] += len(k["blocks"])
        out["made"] += len(k["made"])
        with open(f"{folder}/area", "rb") as f:
            for n in range(os.fstat(f.fileno()).st_size // B):
                seq = k["blocks"].get(str(n))
                if f.read(B) != (block(folder, n, seq) if seq else block(n)):
                    out["lost"].append(f"{folder} {n} {seq}")
        for name, times in k["made"].items():
            try:
                with open(f"{folder}/made/{name}", "rb") as f:
                    good = f.read() == block(folder, name, 0) * times
            except OSError:
                good = False
            if not good:
                out["lost"].append(f"{folder}/made/{name}")
    out["how many lost"], out["lost"] = len(out["lost"]), out["lost"][:10]
    print(json.dumps(out))


if __name__ == "__main__":
    {"make": lambda a: make(*a), "write": write, "check": check}[sys.argv[1]](sys.argv[2:])
