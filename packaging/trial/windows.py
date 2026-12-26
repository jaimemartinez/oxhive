#!/usr/bin/env python3
"""What docs/guide says of a Windows, done with one that is already installed. There is no image of Windows to download here:
its licence is accepted by whoever installs it.

    PASSWORD=... packaging/trial/windows.py --page http://127.0.0.1:8080 --vm 100 --ssh 18222 --key KEY [PART...]

It needs a machine with the VirtIO drivers and the guest agent, running, with OpenSSH inside for Administrator and that key, and its
port 22 published. Give it a copy or a linked machine: disks are added to it and taken away, and a backup of it is made.

`disc`: the disc is changed and taken out while it runs. It needs an image of the node, --disc, with the label PRICES and a readme.txt that says "prices of the shop".
`disks`: a VirtIO disk is added, used, refused while in use, taken out, put back and made bigger, with no new start.
`backup`: a backup while a program writes: whether Windows was at rest, and how long the program waited.
`rest`: what the machine uses of the processors, once its drive is quiet. It has to run in the node, for /proc, and nobody may look at the screen.
`snapshot`: one made while it runs, and the machine taken back to it.
`restore`: a new machine from its newest backup, with the first one off. --place says where its disks go.
`card`: the video card is changed for the VirtIO one, or that one for the standard, and back.
`bus`: its first disk, on SATA, goes to VirtIO in the order of docs/WINDOWS.md, and back. With --bare, without that order: it is
expected not to start, and to start again on SATA. Give it a machine that never had a VirtIO disk.

Those four switch the machine off and on, so they are only done if they are asked for."""
import argparse, base64, json, os, queue, subprocess, sys, threading, time, urllib.error, urllib.request

failed = []


def check(good, *what):
    print("ok  " if good else "FAIL", *what, flush=True)
    if not good:
        failed.append(what)
    return good


class Node:
    cookie = None

    def __init__(self, page, vm):
        self.page, self.at = page.rstrip("/") + "/api", f"/vms/{vm}"
        self.call("POST", "/login", {"user": os.environ.get("NAME", "admin"), "password": os.environ["PASSWORD"]})

    def call(self, method, path, body=None):
        head = {"x-oxhive": "1", "content-type": "application/json"} | ({"cookie": self.cookie} if self.cookie else {})
        r = urllib.request.Request(self.page + path, method=method, data=None if body is None else json.dumps(body).encode(), headers=head)
        try:
            with urllib.request.urlopen(r, timeout=120) as a:
                self.cookie = (a.headers.get("set-cookie") or self.cookie or "").split(";")[0]
                text = a.read()
                return json.loads(text) if text else None
        except urllib.error.HTTPError as e:
            return {"state": "error", "message": e.read().decode(errors="replace")}

    def do(self, method, path, body=None):
        """How it ended, whatever it was."""
        began, r = time.time(), self.call(method, path, body)
        while isinstance(r, dict) and "task" in r:
            t = self.call("GET", f"/tasks/{r['task']}")
            if t.get("state") in ("ok", "error"):
                r = t
            else:
                time.sleep(0.3)
        r = {"state": "ok", "message": None} | (r or {})
        print(f"    {method} {path}: {r['state']} in {time.time() - began:.1f} s, {r['message']}", flush=True)
        return r

    def vm(self):
        return self.call("GET", self.at)

    def on(self):
        """What is seen with the machine off says nothing."""
        if self.vm()["status"] != "running":
            raise SystemExit("the machine is not running: what came before does not count")


class Silent(SystemExit):
    """Nobody answers inside."""


class Inside:
    """One PowerShell that stays open: to start one costs a Windows a good while."""

    def __init__(self, port, key):
        self.a = ["ssh", "-q", "-i", key, "-p", str(port)]
        for o in ("BatchMode=yes", "ConnectTimeout=60", "ServerAliveInterval=20", "ServerAliveCountMax=15", "StrictHostKeyChecking=no", "UserKnownHostsFile=/dev/null"):
            self.a += ["-o", o]
        self.a += ["Administrator@127.0.0.1", "powershell -NoProfile -NoLogo -Command -"]
        self.p = None

    def open(self):
        self.p = subprocess.Popen(self.a, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, errors="replace", bufsize=1)
        self.said = queue.Queue()

        def read(p, said):
            for line in p.stdout:
                said.put(line)
            said.put(None)
        threading.Thread(target=read, args=(self.p, self.said), daemon=True).start()

    def __call__(self, command, seconds=300):
        if not self.p or self.p.poll() is not None:
            self.open()
        code = base64.b64encode(command.encode("utf-16le")).decode()
        self.p.stdin.write('$ProgressPreference="SilentlyContinue";try{Invoke-Expression ([Text.Encoding]::Unicode.GetString([Convert]::FromBase64String("' + code
                           + '"))) 2>&1 | Out-String -Stream -Width 300}catch{"ERROR $_"};"END-OF-IT"\n')
        self.p.stdin.flush()
        out, end = [], time.time() + seconds
        while True:
            try:
                line = self.said.get(timeout=max(0.1, end - time.time()))
            except queue.Empty:
                self.p.kill()
                raise Silent(f"Windows does not answer in {seconds} s: {command[:80]}")
            if line is None:
                raise Silent(f"the connection with Windows ended: {''.join(out)[-300:]}")
            if line.strip() == "END-OF-IT":
                return "".join(out).strip()
            out.append(line)

    def off(self, node):
        """As docs/WINDOWS.md says: the fast startup would leave it half asleep."""
        try:
            self("shutdown /s /t 0", 60)
        except Silent:
            pass
        if self.p:
            self.p.kill()
        end = time.time() + 900
        while node.vm()["status"] != "stopped":
            if time.time() > end:
                raise SystemExit("Windows does not shut down in 15 minutes")
            time.sleep(2)

    def on(self, node, minutes=20):
        """Whether it is started and answers."""
        r, began = node.do("POST", node.at + "/power/start"), time.time()
        if r["state"] != "ok":
            raise SystemExit("the machine does not start")
        while time.time() - began < minutes * 60:
            try:
                self("hostname", 90)
                print(f"    Windows answers {time.time() - began:.0f} s after the start", flush=True)
                return True
            except Silent:
                time.sleep(3)
        return False

    def until(self, command, good, seconds=120):
        began = time.time()
        while True:
            v = self(command)
            if good(v) or time.time() - began > seconds:
                return good(v), v, f"{time.time() - began:.1f} s"
            time.sleep(1)


BOOT = "(Get-CimInstance Win32_OperatingSystem).LastBootUpTime.ToString('o')"
SIZES = "Update-HostStorageCache; (Get-Disk | sort Number | % Size) -join ' '"
LETTER = "(Get-Volume | ? FileSystemLabel -eq TRIAL).DriveLetter"


def disc(node, win, a):
    r = node.do("PUT", node.at + "/disc", {"iso": a.disc})
    ok, v, took = win.until("Get-Volume | ? DriveType -eq 'CD-ROM' | % { $_.FileSystemLabel; Get-Content \"$($_.DriveLetter):\\readme.txt\" -EA SilentlyContinue }",
                            lambda v: "PRICES" in v and "prices of the shop" in v)
    check(r["state"] == "ok" and ok, "the new disc is read inside after", took, repr(v))
    r = node.do("PUT", node.at + "/disc", {"iso": None})
    ok, v, took = win.until("Get-Volume | ? DriveType -eq 'CD-ROM' | % { \"[$($_.FileSystemLabel)]\" }", lambda v: "PRICES" not in v)
    check(r["state"] == "ok" and ok, "taken out, it is gone inside after", took, repr(v))


def disks(node, win, a):
    at, before = len(node.vm()["disks"]), win(SIZES).split()
    r = node.do("POST", node.at + "/disks", {"size_gib": 1, "bus": "virtio"})
    ok, v, took = win.until(SIZES, lambda v: len(v.split()) == len(before) + 1)
    if not check(r["state"] == "ok" and ok and not node.vm()["changes"], "a VirtIO disk is seen inside after", took, v):
        return
    name = win("(Get-Disk | sort Number)[-1].Number")
    print("    it comes", win(f"Get-Disk {name} | % {{ \"$($_.OperationalStatus) $($_.OfflineReason)\" }}"))
    # As the guide says it.
    win(f"Set-Disk -Number {name} -IsOffline $false; Initialize-Disk -Number {name} -PartitionStyle GPT; "
        f"New-Partition -DiskNumber {name} -UseMaximumSize -AssignDriveLetter | Format-Volume -FileSystem NTFS -NewFileSystemLabel TRIAL")
    letter = win(LETTER)
    if not check(len(letter) == 1, "it is given a letter", repr(letter)):
        return
    kept = win(f"$b=New-Object byte[] 50MB; (New-Object Random 7).NextBytes($b); [IO.File]::WriteAllBytes('{letter}:\\sales.bin',$b); (Get-FileHash {letter}:\\sales.bin).Hash")
    r = node.do("POST", f"{node.at}/disks/{at}/detach", {"sure": False})
    check(r["state"] == "error" and f"using it in {letter}:" in r["message"] and len(node.vm()["disks"]) == at + 1, "in use, it is refused and says where")

    def out(what):
        win(f"Set-Disk -Number {name} -IsOffline $true")
        r = node.do("POST", f"{node.at}/disks/{at}/detach", {"sure": False})
        ok, v, took = win.until(SIZES, lambda v: v.split() == before)
        node.on()
        return check(r["state"] == "ok" and ok and len(node.vm()["disks"]) == at, what, "gone inside after", took, v)

    if not out("offline, it is taken out:"):
        return
    number = node.vm()["detached"][-1]["disk"]["number"]
    r = node.do("POST", f"{node.at}/detached/{number}/attach", {})
    ok, _, took = win.until(SIZES, lambda v: len(v.split()) == len(before) + 1)
    win(f"Set-Disk -Number {name} -IsOffline $false")
    good, letter, _ = win.until(LETTER, lambda v: len(v) == 1)
    check(r["state"] == "ok" and ok and good, "put back, it is seen after", took, repr(letter))
    v = win(f"(Get-FileHash {letter}:\\sales.bin).Hash; Repair-Volume -DriveLetter {letter} -Scan; chkdsk {letter}: /scan | Out-Null; \"chkdsk $LASTEXITCODE\"", 900)
    check(kept in v and "NoErrorsFound" in v and "chkdsk 0" in v, "its file is the same and its file system is well", repr(v))
    r = node.do("POST", f"{node.at}/disks/{at}/resize", {"size_gib": 2})
    ok, v, took = win.until(SIZES, lambda v: str(2 << 30) in v.split())
    check(r["state"] == "ok" and ok, "in use, it is made bigger and seen after", took, v)
    v = win(f"Resize-Partition -DriveLetter {letter} -Size (Get-PartitionSupportedSize -DriveLetter {letter}).SizeMax; [int]((Get-Volume {letter}).Size/1MB)")
    check(v.split()[-1:] and v.split()[-1].isdigit() and int(v.split()[-1]) > 1900, "and so is its partition:", v, "MB")
    out("bigger, it is taken out again:")
    print("    left detached:", json.dumps(node.vm().get("detached")))


WRITER = """$f=[IO.File]::Open('C:\\trial\\lines.txt','Create','Write','Read'); $n=0
while($n -lt 12000 -and -not (Test-Path C:\\trial\\stop)){ $n++; $b=[Text.Encoding]::ASCII.GetBytes(('{0} {1:HH:mm:ss.fff}' -f $n,(Get-Date))+"`r`n"); $f.Write($b,0,$b.Length); $f.Flush($true); Start-Sleep -Milliseconds 100 }
$f.Close()"""
COUNT = """New-Item C:\\trial\\stop | Out-Null; sleep 2; $p=$null; $m=0; $k=0; $bad=0
foreach($l in [IO.File]::ReadLines('C:\\trial\\lines.txt')){ $n,$h=$l.Split(' '); $t=[datetime]::ParseExact($h,'HH:mm:ss.fff',$null); $k++; if([int]$n -ne $k){$bad++}; if($p){ $s=($t-$p).TotalSeconds; if($s -gt $m){$m=$s} }; $p=$t }
\"$k $bad $([math]::Round($m,1))\""""


def backup(node, win, a):
    list_ = lambda: node.call("GET", "/backups")["items"]
    print("    in use inside:", win("$v=Get-Volume C; [int](($v.Size-$v.SizeRemaining)/1MB)"), "MB")
    win("New-Item -Force -ItemType Directory C:\\trial | Out-Null; Remove-Item C:\\trial\\stop -EA SilentlyContinue; Set-Content C:\\trial\\w.ps1 @'\n" + WRITER + "\n'@; "
        "Register-ScheduledTask -Force -TaskName trial -User SYSTEM -Action (New-ScheduledTaskAction -Execute powershell -Argument '-ep bypass -File C:\\trial\\w.ps1') | Out-Null; Start-ScheduledTask trial")
    ok, v, _ = win.until("Get-Content C:\\trial\\lines.txt -Tail 1 -EA SilentlyContinue", lambda v: v[:1].isdigit())
    if not check(ok, "a program writes numbered lines", v):
        return
    had, since = {json.dumps(b, sort_keys=True) for b in list_()}, win("(Get-Date).ToString('o')")
    r = node.do("POST", node.at + "/backups", {})
    node.on()
    new = [b for b in list_() if json.dumps(b, sort_keys=True) not in had]
    print("   ", json.dumps(new)[:1500])
    check(r["state"] == "ok" and len(new) == 1, "the backup ends well")
    check(len(new) == 1 and new[0].get("at_rest") is True, "Windows was at rest while it was made", new and new[0].get("at_rest"))
    lines, missing, wait = win(COUNT, 600).split()
    check(missing == "0", f"{lines} lines and none missing. The longest wait of the program was {wait} s")
    v = win(f"Get-WinEvent -FilterHashtable @{{LogName='Application','System';Level=1,2,3;StartTime=[datetime]'{since}'}} -EA SilentlyContinue | ? ProviderName -match 'VSS|volsnap|QEMU|^disk|Ntfs|viostor' "
            "| % { \"$($_.ProviderName) $($_.Id) $($_.Message.Substring(0,[math]::Min(200,$_.Message.Length)))\" }")
    check(not v, "Windows writes no error of its copies nor of its disks", v)
    v = win("vssadmin list writers | sls 'Last error' | group { $_.Line.Trim() } | % { $_.Name }")
    check(v == "Last error: No error", "its programs that take part are ready for the next one", repr(v))


def rest(node, win, a):
    pid = json.load(open(f"{a.data}/vms/{a.vm}/runtime.json"))["pid"]
    used = lambda: (lambda f: (int(f[11]) + int(f[12])) / os.sysconf("SC_CLK_TCK"))(open(f"/proc/{pid}/stat").read().rsplit(")", 1)[1].split())
    moved = lambda: sum(int(l.split()[1]) for l in open(f"/proc/{pid}/io") if l.startswith(("read_bytes", "write_bytes")))
    calm = 0
    for _ in range(40):
        was = moved()
        time.sleep(60)
        calm = calm + 1 if moved() - was < 9 << 20 else 0
        if calm == 4:
            break
    check(calm == 4, "its drive is quiet")
    each = []
    for _ in range(15):
        was = used()
        time.sleep(60)
        each.append((used() - was) / 60)
        print(f"    {each[-1]:.3f} cores, load of the node {os.getloadavg()[0]:.1f}", flush=True)
    print(f"    in the middle {sorted(each)[7]:.3f} cores, from {min(each):.3f} to {max(each):.3f}")
    v = win("$t=Get-Process vdagent -EA SilentlyContinue; $c=$t.CPU; sleep 20; $n=Get-Process vdagent -EA SilentlyContinue; \"$(@($n).Count) $([math]::Round($n.CPU-$c,2))\"").split()
    check(v[0] == "1" and float(v[-1]) < 2, "its SPICE agent runs and does not work without end: processes, and seconds of processor in 20", v)


WELL = "Repair-Volume -DriveLetter C -Scan; Get-WinEvent -FilterHashtable @{LogName='System';Level=1,2;StartTime=(Get-CimInstance Win32_OperatingSystem).LastBootUpTime} -EA SilentlyContinue | ? ProviderName -match '^disk|Ntfs|viostor|Kernel-Power|volsnap' | % { \"$($_.ProviderName) $($_.Id)\" }"
MARK = "C:\\trial\\mark.txt"


def well(win, what):
    v = win(WELL, 1800)
    check(v == "NoErrorsFound", what, "its file system is well and it writes no error of its disks", repr(v))


def mark(win, text):
    win(f"New-Item -Force -ItemType Directory C:\\trial | Out-Null; $f=[IO.File]::Open('{MARK}','Create'); $b=[Text.Encoding]::ASCII.GetBytes('{text}'); $f.Write($b,0,$b.Length); $f.Flush($true); $f.Close()")


def snapshot(node, win, a):
    name = f"trial-{int(time.time())}"
    mark(win, "before")
    r = node.do("POST", node.at + "/snapshots", {"name": name})
    check(r["state"] == "ok", "a snapshot is made while it runs", r["message"])
    mark(win, "after")
    win.off(node)
    r = node.do("POST", f"{node.at}/snapshots/{name}/rollback")
    check(r["state"] == "ok" and win.on(node), "taken back to it, Windows starts")
    v = win(f"Get-Content {MARK}")
    check(v == "before", "and has what it had then", repr(v))
    well(win, "after going back,")
    r = node.do("DELETE", f"{node.at}/snapshots/{name}")
    check(r["state"] == "ok" and name not in json.dumps(node.call("GET", node.at + "/snapshots")), "the snapshot is deleted")


def restore(node, win, a):
    mine = [b for b in node.call("GET", "/backups")["items"] if b["vm"] == a.vm]
    if not check(mine, "there is a backup of it"):
        return
    b = max(mine, key=lambda b: b["created"])
    who = win("hostname")
    win.off(node)
    machines = lambda: {v["id"] for v in node.call("GET", "/vms")}
    had = machines()
    r = node.do("POST", f"/backups/{b['id']}/restore", {"locations": [a.place] if a.place else []})
    new = machines() - had
    if check(r["state"] == "ok" and len(new) == 1, "a new machine is made from the backup", new, r["message"]):
        first, node.at = node.at, f"/vms/{new.pop()}"
        try:
            check(win.on(node, 40) and win("hostname") == who, "it starts and is the same Windows")
            v = win("Get-Content C:\\trial\\lines.txt -Tail 1")
            check(v[:1].isdigit(), "the last line that the backup caught:", v)
            well(win, "restored,")
            win.off(node)
        finally:
            if node.vm()["status"] != "stopped":
                node.do("POST", node.at + "/power/stop")
            check(node.do("DELETE", node.at)["state"] == "ok", "the new machine is deleted")
            node.at = first
    check(win.on(node), "the first one starts again")


def card(node, win, a):
    was = node.vm()["settings"]["screen"]["card"]
    for to in ("virtio" if was == "standard" else "standard", was):
        s = node.vm()["settings"]
        s["screen"]["card"] = to
        r = node.do("PUT", node.at + "?at=next-start", s)
        check(r["state"] == "ok" and node.vm()["changes"], f"the {to} card waits for the next start", node.vm()["changes"])
        win.off(node)
        check(win.on(node), "it starts")
        v = win("Get-CimInstance Win32_VideoController | % { \"$($_.Name) $($_.Status) $($_.ConfigManagerErrorCode)\" }")
        check(" OK 0" in v and ("VirtIO" in v) == (to == "virtio"), "Windows has it with its driver", repr(v))


def bus(node, win, a):
    kind = lambda: node.vm()["disks"][0]["bus"]
    boot_disk = "Get-Disk | ? IsBoot | % { \"$($_.BusType) $($_.FriendlyName)\" }; pnputil /enum-drivers | sls 'viostor|vioscsi' | % { $_.Line.Trim() }; Get-PnpDevice -PresentOnly | ? InstanceId -match 'VEN_1AF4&DEV_(1001|1042)' | % { \"$($_.InstanceId.Split('\\')[1]) $($_.Status)\" }"
    if not check(kind() == "sata", "its first disk is on SATA", kind()):
        return
    print("    before:", win(boot_disk))
    mark(win, "kept")
    small = None
    if not a.bare:
        small = len(node.vm()["disks"])
        win.off(node)
        check(node.do("POST", node.at + "/disks", {"size_gib": 1, "bus": "virtio"})["state"] == "ok" and win.on(node), "it starts with a small VirtIO disk")
        v = win(boot_disk)
        check(" OK" in v, "the small one works in the device manager", repr(v))
    win.off(node)
    check(node.do("POST", node.at + "/disks/0/bus", {"bus": "virtio"})["state"] == "ok" and kind() == "virtio", "the first disk goes to VirtIO")
    started = win.on(node, 8 if a.bare else 20)
    if a.bare:
        check(not started, "without the driver Windows does not start: look at the screen of the machine now, it stays so for a minute")
        time.sleep(60)
        node.do("POST", node.at + "/power/stop")
    else:
        v = win(f"{boot_disk}; Get-Content {MARK}")
        check(started and "SATA" not in v.splitlines()[0] and "kept" in v, "it starts from it", repr(v))
        well(win, "on VirtIO,")
        win(f"Set-Disk -Number (Get-Disk | ? Size -eq 1GB).Number -IsOffline $true")
        check(node.do("POST", f"{node.at}/disks/{small}/detach", {"sure": False})["state"] == "ok", "the small one goes")
        win.off(node)
        check(win.on(node), "it starts without it")
        win.off(node)
    check(node.do("POST", node.at + "/disks/0/bus", {"bus": "sata"})["state"] == "ok" and win.on(node), "back on SATA, it starts")
    v = win(f"{boot_disk}; Get-Content {MARK}")
    check("SATA" in v.splitlines()[0] and "kept" in v, "and has what it had", repr(v))
    well(win, "on SATA again,")


ALONE = {"disc": disc, "disks": disks, "backup": backup, "rest": rest}
PARTS = ALONE | {"snapshot": snapshot, "restore": restore, "card": card, "bus": bus}

if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--page", default="http://127.0.0.1:8080")
    p.add_argument("--vm", type=int, required=True)
    p.add_argument("--ssh", type=int, required=True)
    p.add_argument("--key", required=True)
    p.add_argument("--data", default="/var/lib/oxhive")
    p.add_argument("--disc", default="prices.iso")
    p.add_argument("--place")
    p.add_argument("--bare", action="store_true")
    p.add_argument("parts", nargs="*", metavar="PART")
    a = p.parse_args()
    node, win = Node(a.page, a.vm), Inside(a.ssh, a.key)
    try:
        boot = win(BOOT)
        print(win("$o=Get-CimInstance Win32_OperatingSystem; \"$($o.Caption) $($o.Version)\""), "started", boot)
        for part in a.parts or ALONE:
            print(f"== {part}", flush=True)
            PARTS[part](node, win, a)
            if part in ALONE:
                check(win(BOOT) == boot, "Windows has not started again")
            else:
                boot = win(BOOT)
    except SystemExit as e:
        check(False, e)
    print(f"{len(failed)} failed", *(" ".join(map(str, f))[:300] for f in failed), sep="\n  ")
    sys.exit(bool(failed))
