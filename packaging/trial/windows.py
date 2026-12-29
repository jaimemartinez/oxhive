#!/usr/bin/env python3
"""What docs/guide says of a Windows, done with one that is already installed. There is no image of Windows to download here:
its licence is accepted by whoever installs it.

    PASSWORD=... packaging/trial/windows.py --page http://127.0.0.1:8080 --vm 100 --ssh 18222 --key KEY [PART...]

It needs a machine with the VirtIO drivers and the guest agent, running, with OpenSSH inside for Administrator and that key, and its
port 22 published. Give it a copy or a linked machine: disks are added to it and taken away, and a backup of it is made.

`disc`: the disc is changed and taken out while it runs. It needs an image of the node, --disc, with the label PRICES and a readme.txt that says "prices of the shop".
`disks`: a VirtIO disk is added, used, refused while in use, taken out, put back and made bigger, with no new start.
`backup`: a backup while a program writes: whether Windows was at rest, and how long the program waited.
`lost`: the program of the node is ended with --meanwhile while Windows comes to rest, which must not stay waiting. Only if it is asked for.
`rest`: what the machine uses of the processors, once its drive is quiet. It has to run in the node, for /proc, and nobody may look at the screen.
`snapshot`: one made while it runs, and the machine taken back to it.
`restore`: a new machine from its newest backup, with the first one off. --place says where its disks go.
`card`: the video card is changed for the VirtIO one, or that one for the standard, and back.
`bus`: its first disk, on SATA, goes to VirtIO in the order of docs/WINDOWS.md, and back. With --bare, without that order: it is
expected not to start, and to start again on SATA. Give it a machine that never had a VirtIO disk, or --unseen: its
driver is taken out first and left as the installer of the drivers leaves it, in the store and never used.
`clock`: it is switched off and on, and the time that it has then is looked at.
`suspend`: it is suspended for --asleep seconds with a program at work, --meanwhile is run in the node, and it goes on.
`instant`: a snapshot with its memory, and the machine taken back to it, still running.
`generation`: the number by which it is told that it was put back in time, as Windows itself reads it: the same after a suspension, another one after each return.
`domain`: Windows Server is made the only controller of a domain, and has to notice by itself that it was put back in time, running and off.

Those nine switch the machine off and on, so they are only done if they are asked for."""
import argparse, base64, json, os, queue, secrets, subprocess, sys, threading, time, urllib.error, urllib.request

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

    def screen(self):
        r = urllib.request.Request(self.page + self.at + "/screen", headers={"x-oxhive": "1", "cookie": self.cookie})
        with urllib.request.urlopen(r, timeout=60) as a:
            return a.read()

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
    # Not its place: one that was taken out before keeps its number.
    mine = node.vm()["numbers"][-1]
    name = win("(Get-Disk | sort Number)[-1].Number")
    print("    it comes", win(f"Get-Disk {name} | % {{ \"$($_.OperationalStatus) $($_.OfflineReason)\" }}"))
    # As the guide says it.
    win(f"Set-Disk -Number {name} -IsOffline $false; Initialize-Disk -Number {name} -PartitionStyle GPT; "
        f"New-Partition -DiskNumber {name} -UseMaximumSize -AssignDriveLetter | Format-Volume -FileSystem NTFS -NewFileSystemLabel TRIAL")
    letter = win(LETTER)
    if not check(len(letter) == 1, "it is given a letter", repr(letter)):
        return
    kept = win(f"$b=New-Object byte[] 50MB; (New-Object Random 7).NextBytes($b); [IO.File]::WriteAllBytes('{letter}:\\sales.bin',$b); (Get-FileHash {letter}:\\sales.bin).Hash")
    r = node.do("POST", f"{node.at}/disks/{mine}/detach", {"sure": False})
    check(r["state"] == "error" and f"using it in {letter}:" in r["message"] and len(node.vm()["disks"]) == at + 1, "in use, it is refused and says where")

    def out(what):
        win(f"Set-Disk -Number {name} -IsOffline $true")
        r = node.do("POST", f"{node.at}/disks/{mine}/detach", {"sure": False})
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
    r = node.do("POST", f"{node.at}/disks/{mine}/resize", {"size_gib": 2})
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


def writes(win):
    win("New-Item -Force -ItemType Directory C:\\trial | Out-Null; Remove-Item C:\\trial\\stop -EA SilentlyContinue; Set-Content C:\\trial\\w.ps1 @'\n" + WRITER + "\n'@; "
        "Register-ScheduledTask -Force -TaskName trial -User SYSTEM -Action (New-ScheduledTaskAction -Execute powershell -Argument '-ep bypass -File C:\\trial\\w.ps1') | Out-Null; Start-ScheduledTask trial")
    ok, v, _ = win.until("Get-Content C:\\trial\\lines.txt -Tail 1 -EA SilentlyContinue", lambda v: v[:1].isdigit())
    return check(ok, "a program writes numbered lines", v)


class Drive(threading.Thread):
    """How the drive of the data of the node goes meanwhile, each second. Only in the node itself."""

    def __init__(self, data):
        super().__init__(daemon=True)
        at = os.stat(data).st_dev
        self.name_, self.end, self.each = [str(os.major(at)), str(os.minor(at))], threading.Event(), []

    def look(self):
        for line in open("/proc/diskstats"):
            f = line.split()
            if f[:2] == self.name_:
                # Reads, sectors and ms; writes, sectors and ms.
                return [int(f[i]) for i in (3, 5, 6, 7, 9, 10)]

    def run(self):
        was = self.look()
        while was and not self.end.wait(1):
            now = self.look()
            self.each.append([b - a for a, b in zip(was, now)])
            was = now

    def said(self):
        self.end.set()
        self.join()
        if not self.each:
            return "the drive of the node is not known"
        wait = lambda n, ms: sorted(d[ms] / d[n] for d in self.each if d[n]) or [0]
        w, r = wait(3, 5), wait(0, 2)
        return (f"the drive of the node, {len(self.each)} s: reads {sum(d[1] for d in self.each) / 2048 / len(self.each):.0f} MiB/s and writes {sum(d[4] for d in self.each) / 2048 / len(self.each):.0f} MiB/s; "
                f"a write takes {w[len(w) // 2]:.0f} ms in the middle second and {w[-1]:.0f} in the worst, and a read {r[len(r) // 2]:.0f} and {r[-1]:.0f}")


def backup(node, win, a):
    list_ = lambda: node.call("GET", "/backups")["items"]
    print("    in use inside:", win("$v=Get-Volume C; [int](($v.Size-$v.SizeRemaining)/1MB)"), "MB")
    if not writes(win):
        return
    had, since = {json.dumps(b, sort_keys=True) for b in list_()}, win("(Get-Date).ToString('o')")
    drive = Drive(a.data) if os.path.isdir(a.data) else None
    if drive:
        drive.start()
    r = node.do("POST", node.at + "/backups", {})
    if drive:
        print("   ", drive.said(), flush=True)
    node.on()
    new = [b for b in list_() if json.dumps(b, sort_keys=True) not in had]
    print("   ", json.dumps(new)[:1500])
    check(r["state"] == "ok" and len(new) == 1, "the backup ends well")
    check(len(new) == 1 and new[0].get("at_rest") is True, "Windows was at rest while it was made", new and (new[0].get("at_rest"), new[0].get("not_at_rest")))
    check(len(new) == 1 and new[0].get("rest_seconds"), "and it says after how many seconds it was", new and new[0].get("rest_seconds"))
    lines, missing, wait = win(COUNT, 600).split()
    check(missing == "0", f"{lines} lines and none missing. The longest wait of the program was {wait} s")
    v = win(f"Get-WinEvent -FilterHashtable @{{LogName='Application','System';Level=1,2,3;StartTime=[datetime]'{since}';EndTime=(Get-Date)}} -EA SilentlyContinue | ? ProviderName -match 'VSS|volsnap|QEMU|^disk|Ntfs|viostor' "
            "| % { \"$($_.TimeCreated.ToString('HH:mm:ss.fff')) $($_.ProviderName) $($_.Id) $($_.Message)\" }")
    check(not v, "Windows writes no error of its copies nor of its disks", v)
    v = win("vssadmin list writers | sls 'Last error' | group { $_.Line.Trim() } | % { $_.Name }")
    if not check(v == "Last error: No error", "its programs that take part are ready for the next one", repr(v)):
        print(win("vssadmin list writers | sls 'Writer name|State|Last error' | % { $_.Line.Trim() }"))


def lost(node, win, a):
    """--meanwhile ends the program of the node, and another one has to be there when it returns."""
    if not check(a.meanwhile, "it is said how to end the program of the node") or not writes(win):
        return
    node.call("POST", node.at + "/backups", {})
    time.sleep(10)
    r = subprocess.run(a.meanwhile, shell=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
    if not check(r.returncode == 0, "the program of the node is ended 10 s after the backup is asked for, while Windows comes to rest", r.stdout[-300:]):
        return
    began = time.time()
    node.call("POST", "/login", {"user": os.environ.get("NAME", "admin"), "password": os.environ["PASSWORD"]})
    while (state := (node.vm().get("agent") or {}).get("state")) != "up" and time.time() - began < 300:
        time.sleep(1)
    check(state == "up", f"{time.time() - began:.0f} s after the new one, the agent answers and nothing is waiting", node.vm().get("agent"))
    time.sleep(30)
    lines, missing, wait = win(COUNT, 600).split()
    check(missing == "0" and float(wait) < 15, f"{lines} lines and none missing. Nobody was told to go on, and the longest wait of the program was {wait} s")
    print("    then, another one:")
    backup(node, win, a)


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


# By the number of each event and not by its time, which is of the clock that Windows had then. 41 is of how it ended the last time.
WELL = "Repair-Volume -DriveLetter C -Scan; $b=(Get-WinEvent -FilterHashtable @{LogName='System';ProviderName='Microsoft-Windows-Kernel-General';Id=12} -MaxEvents 1).RecordId; Get-WinEvent -FilterHashtable @{LogName='System';Level=1,2} -EA SilentlyContinue | ? { $_.RecordId -gt $b -and $_.Id -ne 41 -and $_.ProviderName -match '^disk|Ntfs|viostor|Kernel-Power|volsnap' } | % { \"$($_.ProviderName) $($_.Id)\" }"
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
    # The settings leave out what is as usual.
    now = lambda: node.vm()["settings"].get("screen", {}).get("card", "standard")
    was = now()
    for to in ("virtio" if was == "standard" else "standard", was):
        s = node.vm()["settings"]
        s["screen"] = s.get("screen", {}) | {"card": to}
        r = node.do("PUT", node.at + "?at=next-start", s)
        check(r["state"] == "ok" and node.vm()["changes"], f"the {to} card waits for the next start", node.vm()["changes"])
        win.off(node)
        check(win.on(node) and now() == to, "it starts")
        v = win("Get-CimInstance Win32_VideoController | % { \"$($_.Name) $($_.Status) $($_.ConfigManagerErrorCode)\" }")
        check(" OK 0" in v and ("VirtIO" in v) == (to == "virtio"), "Windows has it with its driver", repr(v))


UNSEEN = r'''$d=Get-WindowsDriver -Online | ? OriginalFileName -match 'viostor.inf'
Remove-Item -Recurse -Force C:\trial\driver -EA SilentlyContinue; New-Item -Force -ItemType Directory C:\trial\driver | Out-Null
$d | % { pnputil /export-driver $_.Driver C:\trial\driver | Out-Null }
$inf=(Get-ChildItem -Recurse C:\trial\driver -Filter viostor.inf | select -First 1).FullName
if(-not $inf){ "no driver to keep"; return }
Get-PnpDevice | ? InstanceId -match 'VEN_1AF4&DEV_(1001|1042)' | % { pnputil /remove-device $_.InstanceId | Out-Null }
$d | % { pnputil /delete-driver $_.Driver /uninstall /force | Out-Null }
Remove-Item -Recurse -Force HKLM:\SYSTEM\CurrentControlSet\Services\viostor -EA SilentlyContinue
pnputil /add-driver $inf | Out-Null
"in the store: $(@(Get-WindowsDriver -Online | ? OriginalFileName -match 'viostor.inf').Count), service: $(Test-Path HKLM:\SYSTEM\CurrentControlSet\Services\viostor)"'''


# When Windows loads each driver: 0 is from the first moment, and 3 when something asks for it. What StartOverride says goes first.
WHEN = r'''foreach($n in 'viostor','vioscsi','storahci'){ $k="HKLM:\SYSTEM\CurrentControlSet\Services\$n"
"$n Start=$((Get-ItemProperty $k -EA SilentlyContinue).Start) StartOverride=$((Get-ItemProperty "$k\StartOverride" -EA SilentlyContinue).'0')" }
Get-PnpDevice | ? InstanceId -match 'VEN_1AF4&DEV_(1001|1042)' | % { "$($_.InstanceId) present=$($_.Present) $($_.Status)" }'''
ALWAYS = r"reg.exe delete HKLM\SYSTEM\CurrentControlSet\Services\viostor\StartOverride /f"
REPAIR = r'''Get-Content C:\Windows\System32\LogFiles\Srt\SrtTrail.txt -EA SilentlyContinue | ? { $_.Trim() } | select -Last 60
"----"; sls -Path C:\Windows\INF\setupapi.dev.log -Pattern 'viostor|DEV_1042' | select -Last 40 | % { $_.Line.Trim() }'''


def bus(node, win, a):
    kind = lambda: node.vm()["disks"][0]["bus"]
    boot_disk = "Get-Disk | ? IsBoot | % { \"$($_.BusType) $($_.FriendlyName)\" }; pnputil /enum-drivers | sls 'viostor|vioscsi' | % { $_.Line.Trim() }; Get-PnpDevice -PresentOnly | ? InstanceId -match 'VEN_1AF4&DEV_(1001|1042)' | % { \"$($_.InstanceId.Split('\\')[1]) $($_.Status)\" }"
    if not check(kind() == "sata", "its first disk is on SATA", kind()):
        return
    if a.unseen:
        v = win(UNSEEN)
        if not check(v == "in the store: 1, service: False", "the driver is in the store, and was never used", repr(v)):
            return
    print("    before:", win(boot_disk), win(WHEN), sep="\n")
    mark(win, "kept")
    small = None
    if not a.bare:
        win.off(node)
        check(node.do("POST", node.at + "/disks", {"size_gib": 1, "bus": "virtio"})["state"] == "ok" and win.on(node), "it starts with a small VirtIO disk")
        small = node.vm()["numbers"][-1]
        v = win(boot_disk)
        check(" OK" in v, "the small one works in the device manager", repr(v))
        print(win(WHEN))
        # Windows writes it down when it once started without any VirtIO disk, and seeing one again does not take it away.
        print("   ", win(ALWAYS))
        v = win(WHEN)
        check("viostor Start=0 StartOverride=\n" in v + "\n", "its driver will be loaded from the first moment", repr(v.splitlines()[0]))
    win.off(node)
    check(node.do("POST", node.at + "/disks/0/bus", {"bus": "virtio"})["state"] == "ok" and kind() == "virtio", "the first disk goes to VirtIO")
    started = win.on(node, 8 if a.bare else 12)
    if a.bare:
        check(not started, "without the driver Windows does not start: its screen is in stopped.png")
        with open(f"{a.pictures}/stopped.png", "wb") as f:
            f.write(node.screen())
        node.do("POST", node.at + "/power/stop")
    elif not check(started, "Windows starts from it"):
        with open(f"{a.pictures}/stopped-{int(time.time())}.png", "wb") as f:
            f.write(node.screen())
        node.do("POST", node.at + "/power/stop")
        # As it was, for what comes after, and to read there what happened.
        if check(node.do("POST", node.at + "/disks/0/bus", {"bus": "sata"})["state"] == "ok" and win.on(node), "back on SATA, it starts"):
            print(win(WHEN), win(REPAIR), sep="\n")
            v = win(f"{boot_disk}; Get-Content {MARK}")
            check("SATA" in v.splitlines()[0] and "kept" in v, "and has what it had", repr(v))
            win("Set-Disk -Number (Get-Disk | ? Size -eq 1GB).Number -IsOffline $true")
            node.do("POST", f"{node.at}/disks/{small}/detach", {"sure": False})
        return
    else:
        v = win(f"{boot_disk}; Get-Content {MARK}")
        check("SATA" not in v.splitlines()[0] and "kept" in v, "it starts from it", repr(v))
        well(win, "on VirtIO,")
        win("Set-Disk -Number (Get-Disk | ? Size -eq 1GB).Number -IsOffline $true")
        check(node.do("POST", f"{node.at}/disks/{small}/detach", {"sure": False})["state"] == "ok", "the small one goes")
        win.off(node)
        check(win.on(node), "it starts without it")
        win.off(node)
    check(node.do("POST", node.at + "/disks/0/bus", {"bus": "sata"})["state"] == "ok" and win.on(node), "back on SATA, it starts")
    v = win(f"{boot_disk}; Get-Content {MARK}")
    check("SATA" in v.splitlines()[0] and "kept" in v, "and has what it had", repr(v))
    well(win, "on SATA again,")


HOLDER = """$mine=[guid]::NewGuid().ToString(); Set-Content C:\\trial\\first $mine; Remove-Item C:\\trial\\say,C:\\trial\\said -EA SilentlyContinue
while($true){ if(Test-Path C:\\trial\\say){ Remove-Item C:\\trial\\say; Set-Content C:\\trial\\said $mine }; Start-Sleep -Milliseconds 300 }"""
ALIVE = "(Get-Process lsass,services,explorer,vdservice -EA SilentlyContinue | sort Id | % { \"$($_.Name) $($_.Id)\" }) -join ', '"


def task(win, name, script):
    win(f"New-Item -Force -ItemType Directory C:\\trial | Out-Null; Set-Content C:\\trial\\{name}.ps1 @'\n{script}\n'@; Stop-ScheduledTask {name} -EA SilentlyContinue; "
        f"Register-ScheduledTask -Force -TaskName {name} -User SYSTEM -Action (New-ScheduledTaskAction -Execute powershell -Argument '-ep bypass -File C:\\trial\\{name}.ps1') | Out-Null; Start-ScheduledTask {name}")


def back(node, win, what, asleep):
    """Goes on with what `what` does in between: it has to be the same start of Windows, with what its programs had only in memory."""
    win("Remove-Item C:\\trial\\stop,C:\\trial\\first -EA SilentlyContinue")
    task(win, "trial", WRITER)
    task(win, "holder", HOLDER)
    ok, mine, _ = win.until("Get-Content C:\\trial\\first -EA SilentlyContinue", lambda v: len(v) == 36)
    ok = ok and win.until("Get-Content C:\\trial\\lines.txt -Tail 1 -EA SilentlyContinue", lambda v: v[:1].isdigit())[0]
    if not check(ok, "a program writes numbered lines, and another one keeps something only in its memory"):
        return
    boot, alive, since = win(BOOT), win(ALIVE), win("(Get-WinEvent -LogName System -MaxEvents 1).RecordId")
    if not what():
        return
    # The connection that there was is not expected to last.
    win.p.kill()
    win.p, end, now = None, time.time() + 300, None
    while now is None and time.time() < end:
        try:
            now = win("[DateTimeOffset]::UtcNow.ToUnixTimeMilliseconds()", 60)
        except Silent:
            time.sleep(2)
    if not check(now, "its network is there again"):
        return
    check(win(BOOT) == boot, "it is the same start of Windows", boot)
    v = win(ALIVE)
    if not check(v == alive, "with the same processes", alive, v):
        print(win("Get-CimInstance Win32_Service | ? PathName -match 'vdservice' | % { \"$($_.Name) $($_.State) $($_.ExitCode)\" }; Get-WinEvent -FilterHashtable @{LogName='System','Application';Level=1,2,3} -MaxEvents 12 -EA SilentlyContinue | "
                  "% { \"$($_.TimeCreated.ToString('o')) $($_.ProviderName) $($_.Id) $($_.Message)\" }; Get-Content C:\\Windows\\Temp\\vdservice.log -Tail 20 -EA SilentlyContinue"))
    win("New-Item C:\\trial\\say | Out-Null")
    ok, v, _ = win.until("Get-Content C:\\trial\\said -EA SilentlyContinue", lambda v: len(v) == 36, 60)
    check(v == mine, "and what a program had only in its memory", v, mine)
    ok, v, _ = win.until("[DateTimeOffset]::UtcNow.ToUnixTimeMilliseconds()", lambda v: abs(int(v) / 1000 - time.time()) < 3, 60)
    check(ok, "its clock is right within 3 seconds, a minute later at most", int(v) / 1000 - time.time())
    lines, missing, wait = win(COUNT, 600).split()
    check(missing == "0" and float(wait) >= asleep, f"{lines} lines and none missing, with one wait of {wait} s")
    v = win(f"Get-WinEvent -FilterHashtable @{{LogName='System';Level=1,2,3}} -EA SilentlyContinue | ? {{ $_.RecordId -gt {since} -and $_.ProviderName -match '^disk|Ntfs|viostor|volsnap|Kernel-Power' }} "
            "| % { \"$($_.ProviderName) $($_.Id)\" }")
    check(not v, "Windows writes no error of its disks nor of its power", v)
    win("Stop-ScheduledTask holder")
    well(win, "after it,")


def clock(node, win, a):
    """Windows keeps the clock of the computer in the time of its zone, and has to find it right from the first moment of each start."""
    print("    its zone:", win("(Get-TimeZone).Id"))
    time.sleep(70)
    win.off(node)
    begun = time.time()
    if not check(win.on(node), "it starts"):
        return
    v = win("$e=Get-WinEvent -FilterHashtable @{LogName='System';ProviderName='Microsoft-Windows-Kernel-General';Id=12} -MaxEvents 1; "
            "$t=($e.Properties | ? { $_.Value -is [datetime] } | select -First 1).Value; [DateTimeOffset]::new($t.ToUniversalTime()).ToUnixTimeSeconds()")
    check(abs(int(v) - begun) < 120, "Windows starts with the right time", f"{int(v) - begun:.0f} s from it")


def suspend(node, win, a):
    def what():
        r = node.do("POST", node.at + "/power/suspend")
        v = node.vm()
        if not check(r["state"] == "ok" and v["status"] == "stopped" and v.get("suspended"), "it is suspended", r["message"], v["status"], v.get("suspended")):
            return False
        time.sleep(a.asleep)
        if a.meanwhile:
            r = subprocess.run(a.meanwhile, shell=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
            print("    meanwhile:", r.returncode, r.stdout[-500:])
            node.call("POST", "/login", {"user": os.environ.get("NAME", "admin"), "password": os.environ["PASSWORD"]})
            check(node.vm().get("suspended"), "it is still suspended after it")
        r = node.do("POST", node.at + "/power/start")
        v = node.vm()["status"]
        return check(r["state"] == "ok" and v == "running", "it goes on", r["message"], v)
    back(node, win, what, a.asleep)


def instant(node, win, a):
    name = f"instant-{int(time.time())}"

    def what():
        r = node.do("POST", node.at + "/snapshots", {"name": name, "memory": True})
        if not check(r["state"] == "ok", "a snapshot with its memory", r["message"]):
            return False
        mark(win, "after")
        r = node.do("POST", f"{node.at}/snapshots/{name}/rollback?memory=true")
        v = node.vm()["status"]
        return check(r["state"] == "ok" and v == "running", "it goes back to it, running", r["message"], v)
    mark(win, "before")
    back(node, win, what, 0)
    check(win(f"Get-Content {MARK}") == "before", "what was written later is not there")
    check(node.do("DELETE", f"{node.at}/snapshots/{name}")["state"] == "ok", "the snapshot is deleted")


COUNTER = r"""$ErrorActionPreference='Stop'
Add-Type -TypeDefinition @'
using System; using System.IO; using System.Runtime.InteropServices; using Microsoft.Win32.SafeHandles;
public static class Told {
  [DllImport("kernel32.dll", SetLastError=true, CharSet=CharSet.Unicode)] static extern SafeFileHandle CreateFile(string n, uint a, uint s, IntPtr p, uint c, uint f, IntPtr t);
  [DllImport("kernel32.dll", SetLastError=true)] static extern bool DeviceIoControl(SafeFileHandle h, uint c, IntPtr i, int il, byte[] o, int ol, out int r, IntPtr v);
  public static string Read() {
    using (var h = CreateFile(@"\\.\VmGenerationCounter", 0xC0000000, 3, IntPtr.Zero, 3, 0, IntPtr.Zero)) {
      if (h.IsInvalid) return "none " + Marshal.GetLastWin32Error();
      var b = new byte[16]; int r;
      return DeviceIoControl(h, 0x32C004, IntPtr.Zero, 0, b, 16, out r, IntPtr.Zero) ? new Guid(b).ToString() : "refused " + Marshal.GetLastWin32Error();
    } } }
'@
[Told]::Read()"""


def reached(win):
    """Its network again after what the connection did not live through."""
    if win.p:
        win.p.kill()
    win.p, end = None, time.time() + 300
    while time.time() < end:
        try:
            win("1", 60)
            return True
        except Silent:
            time.sleep(2)
    return check(False, "its network is there again")


def returns(node, win, name):
    r = node.do("POST", f"{node.at}/snapshots/{name}/rollback?memory=true")
    return check(r["state"] == "ok", "it goes back to its memory, running", r["message"]) and reached(win)


def counter(win):
    """What reads the number of its device as a program does."""
    path = "C:\\trial\\told.ps1"
    win(f"New-Item -Force -ItemType Directory C:\\trial | Out-Null; [IO.File]::WriteAllText('{path}', [Text.Encoding]::UTF8.GetString([Convert]::FromBase64String('{base64.b64encode(COUNTER.encode()).decode()}')))")
    return lambda: win(f"powershell -NoProfile -ep bypass -File {path}", 300)


def generation(node, win, a):
    read = counter(win)
    boot, first = win(BOOT), read()
    v = win("Get-PnpDevice -PresentOnly | ? { $_.InstanceId -match 'QEMUVGID|VMGENCOUNTER|VM_GEN' } | % { \"$($_.FriendlyName) $($_.Status) $($_.Service)\" }")
    check(" OK " in f" {v} ", "Windows has a driver of its own for the device:", v)
    v = win("Get-CimInstance Win32_PnPEntity | ? ConfigManagerErrorCode -ne 0 | % { \"$($_.Name) $($_.DeviceID) $($_.ConfigManagerErrorCode)\" }")
    check("QEMUVGID" not in v.upper(), "and shows nothing without a driver because of it", v)
    if not check(len(first) == 36, "it reads its number", first):
        return
    print("    its computer:", win("(Get-CimInstance Win32_ComputerSystemProduct).UUID"), "in its settings:", node.vm().get("uuid"))
    name, seen = f"told-{int(time.time())}", {first}
    r = node.do("POST", node.at + "/snapshots", {"name": name, "memory": True})
    check(r["state"] == "ok" and read() == first, "a snapshot with its memory changes nothing", r["message"])
    node.do("POST", node.at + "/power/suspend")
    node.do("POST", node.at + "/power/start")
    check(reached(win) and read() == first and win(BOOT) == boot, "suspended and resumed, the same")
    for _ in range(2):
        if returns(node, win, name):
            v = read()
            check(len(v) == 36 and v not in seen and win(BOOT) == boot, "another one, in the same start of Windows", v)
            seen.add(v)
    win.off(node)
    check(win.on(node), "it starts")
    v = read()
    check(v in seen and v != first, "started again, the same", v)
    win.off(node)
    r = node.do("POST", f"{node.at}/snapshots/{name}/rollback")
    check(r["state"] == "ok" and win.on(node), "taken back to its disks, Windows starts", r["message"])
    v = read()
    check(len(v) == 36 and v not in seen, "with another one", v)
    check(node.do("DELETE", f"{node.at}/snapshots/{name}")["state"] == "ok", "the snapshot is deleted")


def domain(node, win, a):
    print(win("(Install-WindowsFeature AD-Domain-Services -IncludeManagementTools).ExitCode", 2400))
    secret = f"Tr-{secrets.token_hex(8)}"
    print(win(f"(Install-ADDSForest -DomainName trial.test -DomainNetbiosName TRIAL -InstallDns -Force -NoRebootOnCompletion -SafeModeAdministratorPassword (ConvertTo-SecureString '{secret}' -AsPlainText -Force) -WarningAction SilentlyContinue).Status", 3600))
    win.off(node)
    check(win.on(node), "it starts as the controller of a domain")
    who = "(Get-ADObject (Get-ADDomainController -Server localhost).NTDSSettingsObjectDN -Server localhost -Properties invocationId | % { ([guid]$_.invocationId).ToString() })"
    ok, first, _ = win.until(who, lambda v: len(v) == 36, 1200)
    if not check(ok, "its directory answers", first):
        return
    # Once more, as one that has been there for some time: what it writes of its number the first time may still be only in its memory.
    win.off(node)
    win.on(node)
    ok, first, _ = win.until(who, lambda v: len(v) == 36, 1200)
    read = counter(win)
    kept = "$b=(Get-ADObject (Get-ADComputer $env:COMPUTERNAME -Server localhost) -Server localhost -Properties msDS-GenerationId).'msDS-GenerationId'; if ($b) { ($b | % { $_.ToString('x2') }) -join '' }"
    print("    its number:", read(), "the one that its directory keeps:", win(kept))
    name, seen = f"domain-{int(time.time())}", {first}
    r = node.do("POST", node.at + "/snapshots", {"name": name, "memory": True})
    check(r["state"] == "ok", "a snapshot with its memory", r["message"])
    win("New-ADUser later -Server localhost", 300)
    said = "Get-WinEvent -FilterHashtable @{LogName='Directory Service';Id=2170,1109} -EA SilentlyContinue | % { \"$($_.Id)\" } | sort -Unique"
    check(not win(said), "it says nothing of having been put back")

    def told(what):
        # It looks when it is going to write.
        win("New-ADUser after -Server localhost", 600)
        ok, v, _ = win.until(who, lambda v: len(v) == 36 and v not in seen, 600)
        check(ok, what, "it is another database for the others of its domain (invocationId)", v)
        seen.add(v)
        v = win(said).split()
        check(v == ["1109", "2170"], "and it says so in its log (1109 and 2170):", v)
        v = win("(Get-ADUser -Filter * -Server localhost).Name -join ','")
        check("after" in v and "later" not in v, "with the users of then", v)
        print("    its number:", read(), "the one that its directory keeps:", win(kept))
    if returns(node, win, name):
        told("back to its memory,")
    win.off(node)
    r = node.do("POST", f"{node.at}/snapshots/{name}/rollback")
    check(r["state"] == "ok" and win.on(node), "taken back to its disks, Windows starts", r["message"])
    win.until(who, lambda v: len(v) == 36, 1200)
    told("back to its disks,")
    check(node.do("DELETE", f"{node.at}/snapshots/{name}")["state"] == "ok", "the snapshot is deleted")


ALONE = {"disc": disc, "disks": disks, "backup": backup, "rest": rest, "lost": lost}
PARTS = ALONE | {"snapshot": snapshot, "restore": restore, "card": card, "bus": bus, "clock": clock, "suspend": suspend, "instant": instant, "generation": generation, "domain": domain}

if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--page", default="http://127.0.0.1:8080")
    p.add_argument("--vm", type=int, required=True)
    p.add_argument("--ssh", type=int, required=True)
    p.add_argument("--key", required=True)
    p.add_argument("--data", default="/var/lib/oxhive")
    p.add_argument("--disc", default="prices.iso")
    p.add_argument("--place")
    p.add_argument("--pictures", default=".", metavar="DIR")
    p.add_argument("--bare", action="store_true")
    p.add_argument("--unseen", action="store_true")
    p.add_argument("--asleep", type=int, default=600)
    p.add_argument("--meanwhile", metavar="COMMAND")
    p.add_argument("parts", nargs="*", metavar="PART")
    a = p.parse_args()
    node, win = Node(a.page, a.vm), Inside(a.ssh, a.key)
    try:
        boot = win(BOOT)
        print(win("$o=Get-CimInstance Win32_OperatingSystem; \"$($o.Caption) $($o.Version)\""), "started", boot)
        for part in a.parts or [p for p in ALONE if p != "lost"]:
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
