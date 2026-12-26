#!/usr/bin/env python3
"""Whether "Write safely" cures what a server of drives loses when its power goes, with real machines, and with others beside them without it.

    sudo packaging/trial/safely.py --throwaway --deb oxhive.deb --image system.img --kernel vmlinuz [--turns N] [--rehearse] KIND...

KIND is iscsi or nvme. The server confirms a write once it has it in its memory, which is what Linux does if nobody says otherwise.
Four machines have their disks there. Then a person turns on "Write safely". Two disks are written again, and the other two cannot
be, because they have a snapshot: they are the control, in the same drive, with the same cuts and the same QEMU.

In each cut eight programs in each machine write a block, flush it, and only then write down in another disk, that is in the node, that it
was confirmed. After it every machine is ended by force and started again, and looks for everything that was confirmed to it. Something
has to be missing in the control in all the cuts, or they prove nothing, and nothing at all in the other two."""
import argparse, importlib.util, os, re, shutil, sys, time, traceback

sys.dont_write_bytecode = True
import servers
from servers import HERE, REHEARSE, check, pace, say

_s = importlib.util.spec_from_file_location("drives", f"{HERE}/separate-drives.py")
drives = importlib.util.module_from_spec(_s)
_s.loader.exec_module(drives)
from_page, machine, place, within = drives.done, drives.machine, drives.place, drives.within

broke = []
SAFE, TODAY, HANDS = (100, 101), (102, 103), 8

# The whole system of the machines. The blocks of each hand are far from each other, in a disk of 1 GiB.
drives.GUEST = r"""
#define _GNU_SOURCE
#include <fcntl.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mount.h>
#include <unistd.h>
#define HANDS 8
#define MANY 1500
#define AT(i) ((off_t)(((i) % MANY * HANDS + hand) * 17 + 17) * 4096)
static char *b;
static int put(int fd, off_t at) { return pwrite(fd, b, 4096, at) == 4096 && !fsync(fd); }
int main(void) {
    int disk, book, hand;
    long kept = 0, missing = 0, i;
    char which[200] = "";
    mount("none", "/dev", "devtmpfs", 0, 0);
    while ((disk = open("/dev/vda", O_RDWR | O_DIRECT)) < 0) usleep(100000);
    while ((book = open("/dev/vdb", O_RDWR | O_DIRECT)) < 0) usleep(100000);
    close(disk), close(book);
    for (hand = 1; hand < HANDS; hand++) if (!fork()) break;
    hand %= HANDS;
    disk = open("/dev/vda", O_RDWR | O_DIRECT), book = open("/dev/vdb", O_RDWR | O_DIRECT);
    const off_t page = (off_t)hand * 3 * 4096;
    b = aligned_alloc(4096, 4096);
    if (pread(book, b, 4096, page) == 4096) sscanf(b, "kept=%ld", &kept);
    for (i = kept > MANY ? kept - MANY + 1 : 1; i <= kept; i++) {
        memset(b, 0, 4096);
        /* The next one may have been written over the oldest, and not confirmed. */
        if (pread(disk, b, 4096, AT(i)) != 4096 || atol(b) < i || atol(b) != atol(b + 2048))
            if (missing++ < 5) sprintf(which + strlen(which), " %d:%ld(%ld)", hand, i, atol(b));
    }
    memset(b, 0, 4096);
    sprintf(b, "looked=%ld missing=%ld which=%s;", kept, missing, which);
    put(book, page + 4096);
    for (i = kept + 1;; i++) {
        for (;;) {
            memset(b, 0, 4096);
            sprintf(b, "%ld", i), sprintf(b + 2048, "%ld", i);
            if (put(disk, AT(i))) break;
            sprintf(b, "error=%ld;", i);
            put(book, page + 8192);
            sleep(1);
        }
        memset(b, 0, 4096);
        sprintf(b, "kept=%ld;", i);
        put(book, page);
    }
}
"""


def broken(*what):
    say("short" if REHEARSE else "BROKE", *what)
    if not REHEARSE:
        broke.append(what)


def book(node, id):
    """What each hand of a machine has written down: up to where it was confirmed, and what it found when it started."""
    text = node.sh(f"qemu-img dd -U -f qcow2 -O raw bs=4096 count={3 * HANDS} if=/var/lib/oxhive/vms/{id}/disk-1.qcow2 of=/tmp/seen{id} && tr -d '\\0' </tmp/seen{id}; rm -f /tmp/seen{id}")
    all = lambda k: [int(n) for n in re.findall(rf"\b{k}=(\d+)", text)]
    return {"kept": sum(all("kept")), "hands": len(all("kept")), "looked": all("looked"), "missing": sum(all("missing")), "which": " ".join(w.strip() for w in re.findall(r"which=([^;]*)", text) if w.strip())}


def goes_on(node, ids, limit=120):
    before = {i: book(node, i)["kept"] for i in ids}
    return within(lambda: all(book(node, i)["kept"] > before[i] + 20 for i in ids), limit, 2)[0]


def end(node, id):
    if machine(node, id)["status"] == "stopped":
        return
    r = from_page(node, "POST", f"/vms/{id}/power/stop")
    if not within(lambda: machine(node, id)["status"] == "stopped", 60)[0]:
        raise servers.Failed(f"machine {id} cannot be ended by force: {r or machine(node, id)}")


def look(node, id):
    """Ends it by force and starts it, and it looks for all that was confirmed to it: what is wrong, and what is missing."""
    end(node, id)
    before = book(node, id)
    if r := from_page(node, "POST", f"/vms/{id}/power/start"):
        return f"it does not start: {r}", {}
    # It has looked at all once every hand goes on. The pages of the last time are there until then.
    within(lambda: sum(book(node, id)["looked"]) >= before["kept"], 240, 1)
    after = book(node, id)
    return "" if len(after["looked"]) == HANDS and sum(after["looked"]) >= before["kept"] > 0 else f"it does not write: {before}, {after}", after


def make(node, id):
    settings = {"name": f"m{id}", "cores": 1, "memory_mib": 256, "networks": [], "iso": "numbers.iso"}
    if r := from_page(node, "POST", "/vms", {"id": id, "settings": settings, "disks": [{"size_gib": 1, "location": "nas"}, {"size_gib": 1}]}):
        raise servers.Failed(f"machine {id}: {r}")


def left(node):
    return sorted((d["machine"], d["why"]) for d in (place(node).get("safely") or {}).get("left", []))


def part(kind):
    what = f"safely {kind}:"
    with drives.servers(["nas", "b"], "nas") as s:
        nas, b = s
        drives.raise_nas(nas, kind, "plain")
        drives.ready_node(b, kind)
        drives.connect(b, nas, kind)
        b.put(A.iso, "/var/lib/oxhive/iso/numbers.iso")
        b.sh("chown oxhive: /var/lib/oxhive/iso/numbers.iso")
        check((place(b).get("safely") or {"since": 0})["since"] is None, what, "it is offered in a new drive, and nobody turns it on:", place(b).get("safely"))
        for i in SAFE + TODAY:
            make(b, i)
        for i in TODAY:
            check(not (r := from_page(b, "POST", f"/vms/{i}/snapshots", {"name": "one"})), what, f"machine {i} gets a snapshot", r)
        for i in SAFE + TODAY:
            check(not (r := from_page(b, "POST", f"/vms/{i}/power/start")), what, f"machine {i} starts", r)
        if not check(goes_on(b, SAFE + TODAY, 240), what, "all of them write"):
            return
        r, t = "", time.time()
        r = from_page(b, "PUT", "/storage/nas/write-safely", {"on": True}, 3600)
        say(what, f"turned on in {time.time() - t:.0f} s with the machines running: {r or 'well'}")
        # Some versions of QEMU can lose a write if a disk is copied while its machine runs, and then it is not done without asking.
        if stay := [i for i in SAFE if i in dict(left(b))]:
            say(what, f"these have to be stopped for it: {stay}")
            for i in stay:
                end(b, i)
            r = from_page(b, "PUT", "/storage/nas/write-safely", {"on": True}, 3600)
            check(not r, what, "stopped, it goes well", r)
            for i in stay:
                check(not (r := from_page(b, "POST", f"/vms/{i}/power/start")), what, f"machine {i} starts", r)
        now = left(b)
        if not check([i for i, _ in now] == list(TODAY) and all("snapshots" in w for _, w in now), what, "the page says which disks are left out, and why:", now):
            return
        check(any("not in all its disks" in w for w in place(b)["warnings"]), what, "and so does the warning:", place(b)["warnings"])
        say(what, "the files:", b.sh("cd $(dirname $(find /var/lib /mnt /run -path '*oxhive-disks*' -name '*.qcow2' 2>/dev/null | head -n 1)) && lsattr; ls -ls").replace("\n", " | "))
        lost, confirmed = {i: [] for i in SAFE + TODAY}, {i: 0 for i in SAFE + TODAY}
        alive = list(SAFE + TODAY)
        for turn in range(A.turns):
            if not check(goes_on(b, alive, 240), what, f"{turn}: all of them write"):
                return say({i: machine(b, i) for i in alive})
            time.sleep(4 + turn * 3.7 % 9)
            nas.cut_power()
            time.sleep([3, 15, 40][turn % 3])
            nas.start()
            if not drives.back(b, what, f"{turn}:"):
                return
            # What was waiting for it is written and confirmed.
            time.sleep(8)
            for i in list(alive):
                why, n = look(b, i)
                if why and i in TODAY:
                    # The tables of a disk that was not kept can be damaged too.
                    say(what, f"MEASURE {turn}: machine {i}, as today, is lost: {why}")
                    lost[i].append((turn, "all"))
                    alive.remove(i)
                    continue
                if not check(not why, what, f"{turn}: machine {i} starts and looks for what was confirmed:", why):
                    return
                confirmed[i] = n["kept"]
                if n["missing"]:
                    lost[i].append((turn, n["missing"]))
                    say(what, f"MEASURE {turn}: machine {i}, {'WRITING SAFELY' if i in SAFE else 'as today'}: {n['missing']} that were confirmed are missing: {n['which']}")
        for i in SAFE:
            check(not lost[i], what, f"machine {i}, writing safely: nothing is missing of {confirmed[i]} confirmed writes in {A.turns} cuts", lost[i])
        check([i for i, _ in left(b)] == list(TODAY), what, "and the page still says the same of each disk")
        say(what, f"RESULT writing safely: {sum(map(len, (lost[i] for i in SAFE)))} losses of {sum(confirmed[i] for i in SAFE)}; as today: {[lost[i] for i in TODAY]} of {sum(confirmed[i] for i in TODAY)}; {A.turns} cuts")
        if not any(lost[i] for i in TODAY):
            broken(what, "nothing is missing in the control either, so these cuts prove nothing")
        drives.proved(nas, what)


if __name__ == "__main__":
    a = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    a.add_argument("--throwaway", action="store_true", required=True)
    a.add_argument("--deb", required=True)
    a.add_argument("--image", required=True)
    a.add_argument("--kernel", required=True, help="of the small machines")
    a.add_argument("--work", default="/var/tmp/safely")
    a.add_argument("--turns", type=int, default=pace(20, 2))
    a.add_argument("--rehearse", action="store_true", help="all the steps, with two cuts")
    # Nothing of what was not flushed stays: it is where the control loses the most.
    a.add_argument("--keeps", type=float, default=0.0, help="the share that stays of what was not flushed")
    a.add_argument("parts", nargs="+", choices=["iscsi", "nvme"])
    A = a.parse_args()
    A.deb, A.image, A.work = map(os.path.abspath, (A.deb, A.image, A.work))
    drives.A = A
    shutil.rmtree(A.work, ignore_errors=True)
    os.makedirs(A.work)
    A.iso = drives.numbers_iso(A.work)
    for p in A.parts:
        print(f"\n=== {p}", flush=True)
        try:
            part(p)
        except (Exception, SystemExit) as e:
            traceback.print_exc()
            check(False, p, "was cut short:", e)
    failed, broke = servers.failed + drives.failed, broke + drives.broke
    say(f"END: {len(failed)} failed, {len(broke)} proved nothing")
    sys.exit(1 if failed else 2 if broke else 0)
