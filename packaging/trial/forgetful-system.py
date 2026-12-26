#!/usr/bin/env python3
"""Whether forgetful.py can be trusted: a whole Linux that starts from it, whose power is cut while a database writes.

    sudo packaging/trial/forgetful-system.py --image ubuntu-24.04-server-cloudimg-amd64.img --work DIR [--cuts 8]

PostgreSQL confirms one row after another, and each number is said by the serial port only after that. The power is cut, the same system starts
again, and every number that was said has to be there. Then the same with a drive that lies and keeps nothing: there the system
starts and a number that was said has to be missing, or this trial sees no faults. Any other end is not taken for that.
In every cut the witness of forgetful.py looks at all that was written: nothing that had been flushed may be missing.

What the packages of the system leave without flushing is not of the database: a cut in the first seconds may take it away, and that
is tried too, to know it, and to see that it is that. In the others the first start flushes all once. It needs KVM, qemu-utils, genisoimage and the Internet, inside of the machine, for its packages."""
import argparse, os, re, signal, subprocess, sys, time

HERE = os.path.dirname(os.path.abspath(__file__))
failed = []

# Others write meanwhile without rest. The confirmations come in groups: each one empties the drive, and in between much is pending.
# What it says goes through a port of its own: the login of the console hangs up whoever has that one open.
WORK = r"""#!/bin/bash
say() { echo "TRIAL $*" > /dev/ttyS1; }
q() { runuser -u postgres -- psql -qAtX -v ON_ERROR_STOP=1 "$@"; }
say "root $(findmnt -no SOURCE,FSTYPE /) $(dmesg | grep -ciE 'ext4-fs (error|warning)') errors of the file system"
for i in $(seq 60); do q -c 'select 1' >/dev/null 2>&1 && break; sleep 1; done
say "CACHE of the drive: $(cat /sys/block/vda/queue/write_cache), FUA $(cat /sys/block/vda/queue/fua)"
if ! q -c 'select 1' >/dev/null 2>&1; then
    { echo "clusters:"; pg_lsclusters; systemctl --no-pager -l status 'postgresql@16-main'; journalctl --no-pager -b -u 'postgresql*' | tail -n 15
      echo "its log:"; tail -n 15 /var/log/postgresql/*.log
      echo "its settings:"; ls -la --time-style=full-iso /etc/postgresql/16/main /var/lib/postgresql/16/main
      echo "empty files, or of zeros only, of its packages and its settings:"
      find /etc/postgresql /etc/postgresql-common /usr/lib/postgresql /usr/share/postgresql /var/lib/postgresql/16/main/global -type f | while read -r f; do [ "$(head -c 4096 "$f" | tr -d '\0' | wc -c)" = 0 ] && ls -la "$f"; done
    } 2>&1 | sed 's/^/TRIAL WHY /' > /dev/ttyS1
    say "DEAD the database does not start"; exit
fi
[ SETTLES = yes ] && [ ! -e /var/lib/trial-settled ] && { touch /var/lib/trial-settled; sync; say "SETTLED"; }
q -c 'create table if not exists kept (n bigint primary key)' 2>/dev/null
q -c 'create extension if not exists amcheck' 2>/dev/null
last=$(q -c 'select coalesce(max(n), 0) from kept' 2>&1)
count=$(q -c 'set enable_indexscan = off; set enable_indexonlyscan = off; set enable_bitmapscan = off; select count(*) from kept' 2>&1)
index=$(q -c "select bt_index_check('kept_pkey', true)" 2>&1)
say "FOUND last=$last count=$count index=${index:-right}"
( while :; do dd if=/dev/urandom of=/var/tmp/noise bs=1M count=100 oflag=direct conv=notrunc 2>/dev/null; done ) &
runuser -u postgres -- sh -c 'pgbench -i -q -s 5 >/dev/null 2>&1; while :; do pgbench -c 4 -T 2 >/dev/null 2>&1; sleep 2; done' &
case $last in *[!0-9]*|'') exit;; esac
i=$last
while :; do i=$((i + 1)); echo "insert into kept values ($i);"; echo "\\! echo TRIAL KEPT $i"; [ $((i % 100)) = 0 ] && echo '\! sleep 1.5'; done | q > /dev/ttyS1
say "DEAD the database does not accept more"
"""
UNIT = """[Unit]
After=postgresql.service
[Service]
ExecStart=/usr/local/sbin/trial-work
[Install]
WantedBy=multi-user.target
"""


def check(good, *what):
    print("ok  " if good else "FAIL", *what, flush=True)
    if not good:
        failed.append(what)
    return good


def sh(*a, **k):
    subprocess.run(a, check=True, **k)


def seed(work, name, settles):
    block = lambda t: "".join(f"      {l}\n" for l in t.splitlines())
    os.makedirs(f"{work}/{name}")
    with open(f"{work}/{name}/user-data", "w") as f:
        f.write(f"""#cloud-config
package_update: true
packages: [postgresql, postgresql-contrib]
write_files:
  - path: /usr/local/sbin/trial-work
    permissions: "0755"
    content: |
{block(WORK.replace("SETTLES", settles))}  - path: /etc/systemd/system/trial-work.service
    content: |
{block(UNIT)}runcmd:
  - systemctl daemon-reload
  - systemctl enable trial-work
  - systemctl start --no-block trial-work
""")
    with open(f"{work}/{name}/meta-data", "w") as f:
        f.write("instance-id: trial\nlocal-hostname: trial\n")
    sh("genisoimage", "-quiet", "-output", f"{work}/{name}.iso", "-volid", "cidata", "-joliet", "-rock", "user-data", "meta-data", cwd=f"{work}/{name}")


class System:
    """A computer with one drive, that is forgetful."""

    def __init__(self, work, name, *options, seed="settles"):
        self.work, self.name, self.starts, self.cuts = work, name, 0, 0
        self.raw, self.door, self.log = f"{work}/{name}.raw", f"{work}/{name}.sock", f"{work}/{name}.drive"
        self.layer, self.seed = None, seed
        self.drive(*options)

    def drive(self, *options):
        if self.layer:
            self.layer.terminate()
            self.layer.wait()
        if os.path.exists(self.door):
            os.remove(self.door)
        with open(self.log, "a") as out:
            self.layer = subprocess.Popen([sys.executable, "-u", f"{HERE}/forgetful.py", "--file", self.raw, "--socket", self.door, "--witness", *options], stdout=out, stderr=out)
        while not os.path.exists(self.door):
            time.sleep(0.1)
        time.sleep(0.5)

    def start(self):
        self.starts += 1
        self.serial, self.console = (f"{self.work}/{self.name}.{self.starts}.{n}" for n in ("said", "serial"))
        self.qemu = subprocess.Popen(["qemu-system-x86_64", "-accel", "kvm", "-cpu", "host", "-smp", "2", "-m", "2048", "-display", "none", "-serial", f"file:{self.console}", "-serial", f"file:{self.serial}", "-monitor", "none",
            "-drive", f"if=virtio,format=raw,discard=unmap,file=nbd:unix:{self.door}", "-drive", f"if=virtio,format=raw,readonly=on,file={self.work}/{self.seed}.iso", "-nic", "user,model=virtio-net-pci"])

    def said(self, what):
        try:
            return re.findall(rf"TRIAL {what}", open(self.serial, errors="replace").read())
        except FileNotFoundError:
            return []

    def until(self, what, limit):
        t = time.time()
        while time.time() - t < limit and self.qemu.poll() is None:
            if r := self.said(what):
                return r[-1]
            if self.said("DEAD"):
                return
            time.sleep(1)

    def cut(self):
        self.qemu.send_signal(signal.SIGKILL)
        self.qemu.wait()
        t = time.time()
        while len(cuts := re.findall(r"^witness: (\d+) .*$", open(self.log).read(), re.M)) == self.cuts:
            if time.time() - t > 300 or self.layer.poll() is not None:
                raise SystemExit("the layer does not notice the cut: " + open(self.log).read()[-2000:])
            time.sleep(0.2)
        self.cuts, text = len(cuts), open(self.log).read()
        print("     ", re.findall(r"^witness: .*$", text, re.M)[-1], flush=True)
        cuts, broken = re.findall(r"power cut: (\d+) blocks lost of (\d+)", text), int(cuts[-1])
        # What was on its way through the serial port is there already: it is a file.
        return max([int(n) for n in self.said(r"KEPT (\d+)\s*\n")] or [0]), tuple(map(int, cuts[-1])), broken


def trial(s, cuts, first=900):
    """The faults, each one with its turn, its kind and what it was, and how many blocks were lost. "lost" is that something
    confirmed is missing, "damaged" that what is there is wrong or does not start, "layer" that the drive lost what had been flushed, and
    "trial" that the trial itself failed."""
    faults, most, lost = [], 0, 0
    s.start()
    for turn in range(cuts + 1):
        found = s.until(r"FOUND (.*)", first if turn == 0 else 240)
        if turn == 0 and not found:
            print(open(s.console, errors="replace").read()[-3000:])
            raise SystemExit("the system does not start")
        if turn:
            m = re.match(r"last=(\d+) count=(\d+) index=(.*)", found or "")
            kind, why = ("", "") if m else ("damaged", "its table cannot be read" if found else "it does not start")
            if m and int(m[1]) < most:
                kind, why = "lost", f"it had confirmed {most} and has {m[1]}"
            elif m and (m[1] != m[2] or m[3].strip() != "right"):
                kind, why = "damaged", "the table and its index do not agree"
            for l in s.said("WHY .*"):
                print("        ", l[4:].rstrip(), flush=True)
            print(f"      {turn}: {(s.said('CACHE .*') or [''])[-1].rstrip()} | {found or (s.said('DEAD .*') or [open(s.console, errors='replace').read()[-600:]])[-1]} | {(s.said('root .*') or [''])[-1]} | {why or 'nothing missing'}", flush=True)
            if why:
                faults.append((turn, kind, why))
                break
        if turn == cuts:
            break
        if not s.until(r"KEPT (\d+)\s*\n", 120):
            print(f"      {turn}: it does not write. It said:", open(s.serial, errors="replace").read()[-1000:], flush=True)
            faults.append((turn, "trial", "it does not write"))
            break
        time.sleep(4 + turn * 7.3 % 13)
        most, (gone, had), broken = s.cut()
        if broken:
            faults.append((turn, "layer", f"{broken} blocks that had been flushed are lost"))
        lost += gone
        print(f"      power cut {turn + 1}: it had confirmed {most}; {gone} blocks lost of {had} pending", flush=True)
        s.start()
    if s.cut()[2]:
        faults.append((turn, "layer", "blocks that had been flushed are lost in the last cut"))
    return faults, lost


if __name__ == "__main__":
    a = argparse.ArgumentParser()
    a.add_argument("--image", required=True)
    a.add_argument("--work", required=True)
    a.add_argument("--cuts", type=int, default=8)
    A = a.parse_args()
    A.work = os.path.abspath(A.work)
    os.makedirs(A.work, exist_ok=True)
    seed(A.work, "settles", "yes")
    seed(A.work, "fresh", "no")
    raw = f"{A.work}/real.raw"
    sh("qemu-img", "convert", "-O", "raw", A.image, raw)
    sh("qemu-img", "resize", "-q", "-f", "raw", raw, "12G")
    # As it is after installing it. What does not start here has to be explained by files that nobody flushed, and never by the layer.
    fresh = []
    for n in range(3):
        copy = f"{A.work}/fresh{n}.raw"
        sh("cp", "--sparse=always", raw, copy)
        f = System(A.work, f"fresh{n}", "--keeps", "0.5", "--seed", str(n), seed="fresh")
        fresh.append(trial(f, 1)[0])
        f.layer.terminate()
        f.layer.wait()
        os.remove(copy)
    print("      a cut some seconds after installing the packages:", fresh, flush=True)
    check(not [x for f in fresh for x in f if x[1] not in ("damaged",)], "a cut some seconds after installing them loses nothing that was flushed, nor any row that was confirmed:", fresh)
    s = System(A.work, "real", "--keeps", "0.5", "--seed", "1")
    faults, lost = trial(s, A.cuts)
    good = check(not faults, f"some of what was pending is lost, {A.cuts} cuts, {lost} blocks: nothing that was confirmed is missing", faults or "")
    check(lost > 1000, "and what is lost is enough to prove something:", lost)
    if not good:
        sys.exit(f"END {len(failed)} failed, and the rest needs that system")
    s.drive("--keeps", "0")
    faults, lost = trial(s, 3, 240)
    check(not faults, f"all that was pending is lost, 3 cuts, {lost} blocks: nothing that was confirmed is missing", faults or "")
    # The same system goes on with a drive that lies.
    s.layer.terminate()
    s.layer.wait()
    for keeps, times in (("0", 3), ("0.5", 3)):
        seen = []
        for n in range(times):
            copy = f"{A.work}/lies{keeps}-{n}.raw"
            sh("cp", "--sparse=always", raw, copy)
            l = System(A.work, f"lies{keeps}-{n}", "--lies", "--keeps", keeps, "--seed", str(n), "--room", "4096")
            faults, _ = trial(l, 1, 240)
            l.layer.terminate()
            l.layer.wait()
            os.remove(copy)
            seen.append(faults)
        if keeps == "0":
            check(all([x[1] for x in f][:2] == ["layer", "lost"] for f in seen), "with a drive that lies and keeps nothing, the witness sees it, and a row that was confirmed is missing, each time:", seen)
        else:
            # Nobody can say what is left of that: it may not even start. It is only told.
            print("      with a drive that lies and keeps half, in any order:", seen, flush=True)
    print(f"END {len(failed)} failed", flush=True)
    sys.exit(bool(failed))
