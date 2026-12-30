#!/usr/bin/env python3
"""A Windows Server 2022 in our engine. Debian's QEMU installs it, with nobody at the keys, on a VirtIO disk, and turns it off. Then each program starts copies of that disk with the same order, by OVMF and without a
screen: its console of emergencies (EMS) is in the first serial port, and in the second one a small script of ours that carries out what it is told.

    packaging/engine/windows.py install ISO DRIVERS AT          ISO is the evaluation copy that Microsoft gives; DRIVERS, virtio-win.iso
    packaging/engine/windows.py start NAME=PROGRAM AT OUT [--restarts 3] [--rest 300]

Whoever starts it accepts Microsoft's licence for evaluation. It is only for a computer that is thrown away, with KVM, and the disk never leaves it. It needs qemu-utils, ovmf, xorriso and 7z, and QEMU for `install`."""
import argparse, base64, json, os, re, secrets, shutil, socket, subprocess, sys, time

CODE, VARS = "/usr/share/OVMF/OVMF_CODE_4M.fd", "/usr/share/OVMF/OVMF_VARS_4M.fd"
MEMORY, CORES = 4096, 2
# What Windows is told of the machine: the same for both.
HYPER = "host,hv-relaxed,hv-vapic,hv-spinlocks=0x1fff,hv-time,hv-vpindex,hv-runtime,hv-synic,hv-stimer,hv-frequencies,hv-tlbflush,hv-ipi,hv-reset"
OF = 'processorArchitecture="amd64" publicKeyToken="31bf3856ad364e35" language="neutral" versionScope="nonSxS"'
ANSWERS = """<?xml version="1.0" encoding="utf-8"?>
<unattend xmlns="urn:schemas-microsoft-com:unattend" xmlns:wcm="http://schemas.microsoft.com/WMIConfig/2002/State">
<settings pass="windowsPE">
<component name="Microsoft-Windows-International-Core-WinPE" OF><SetupUILanguage><UILanguage>en-US</UILanguage></SetupUILanguage>
<InputLocale>en-US</InputLocale><SystemLocale>en-US</SystemLocale><UILanguage>en-US</UILanguage><UserLocale>en-US</UserLocale></component>
<component name="Microsoft-Windows-Setup" OF>
<DiskConfiguration><Disk wcm:action="add"><DiskID>0</DiskID><WillWipeDisk>true</WillWipeDisk>
<CreatePartitions><CreatePartition wcm:action="add"><Order>1</Order><Type>EFI</Type><Size>260</Size></CreatePartition>
<CreatePartition wcm:action="add"><Order>2</Order><Type>MSR</Type><Size>16</Size></CreatePartition>
<CreatePartition wcm:action="add"><Order>3</Order><Type>Primary</Type><Extend>true</Extend></CreatePartition></CreatePartitions>
<ModifyPartitions><ModifyPartition wcm:action="add"><Order>1</Order><PartitionID>1</PartitionID><Format>FAT32</Format></ModifyPartition>
<ModifyPartition wcm:action="add"><Order>2</Order><PartitionID>3</PartitionID><Format>NTFS</Format></ModifyPartition></ModifyPartitions></Disk></DiskConfiguration>
<ImageInstall><OSImage><InstallFrom><MetaData wcm:action="add"><Key>/IMAGE/INDEX</Key><Value>1</Value></MetaData></InstallFrom>
<InstallTo><DiskID>0</DiskID><PartitionID>3</PartitionID></InstallTo></OSImage></ImageInstall>
<UserData><AcceptEula>true</AcceptEula><FullName>trial</FullName><Organization>trial</Organization></UserData></component></settings>
<settings pass="specialize"><component name="Microsoft-Windows-Shell-Setup" OF><ComputerName>TRIAL-WIN</ComputerName><TimeZone>UTC</TimeZone></component></settings>
<settings pass="oobeSystem"><component name="Microsoft-Windows-Shell-Setup" OF>
<OOBE><HideEULAPage>true</HideEULAPage><ProtectYourPC>3</ProtectYourPC></OOBE>
<UserAccounts><AdministratorPassword><Value>SECRET</Value><PlainText>true</PlainText></AdministratorPassword></UserAccounts>
<AutoLogon><Username>Administrator</Username><Password><Value>SECRET</Value><PlainText>true</PlainText></Password><Enabled>true</Enabled><LogonCount>1</LogonCount></AutoLogon>
<FirstLogonCommands><SynchronousCommand wcm:action="add"><Order>1</Order>
<CommandLine>cmd /c for %i in (D E F G H) do if exist %i:\\first.ps1 powershell -NoProfile -ExecutionPolicy Bypass -File %i:\\first.ps1</CommandLine></SynchronousCommand></FirstLogonCommands>
</component></settings></unattend>
""".replace(" OF>", f" {OF}>")
# At its first start: the console of emergencies, who answers in the second port, and nothing that begins to work by itself while it is measured.
FIRST = r"""mkdir C:\trial | Out-Null
Start-Transcript C:\trial\first.log
Copy-Item "$PSScriptRoot\answer.ps1" C:\trial
bcdedit /emssettings EMSPORT:1 EMSBAUDRATE:115200
bcdedit /ems '{current}' on
bcdedit /bootems '{bootmgr}' on
powercfg /change standby-timeout-ac 0
schtasks /create /f /tn trial /sc onstart /ru SYSTEM /rl highest /tr "powershell -NoProfile -ExecutionPolicy Bypass -File C:\trial\answer.ps1"
Set-Service wuauserv -StartupType Disabled
Stop-Transcript
shutdown /s /t 5
"""
ANSWER = r"""$p = New-Object IO.Ports.SerialPort 'COM2', 115200
$p.NewLine = "`n"
$p.Open()
$p.Write("`n== READY`n")
while ($true) {
  $order = [Text.Encoding]::UTF8.GetString([Convert]::FromBase64String($p.ReadLine().Trim()))
  try { $said = Invoke-Expression $order 2>&1 | Out-String -Width 200 } catch { $said = "ERROR $_" }
  $p.Write("`n== SAID " + [Convert]::ToBase64String([Text.Encoding]::UTF8.GetBytes($said)) + "`n")
}
"""


def must(*a, **k):
    return subprocess.run(a, check=True, stdout=subprocess.PIPE, text=True, **k).stdout


def wait_for(path, limit=30):
    s, end = socket.socket(socket.AF_UNIX), time.monotonic() + limit
    while True:
        try:
            s.connect(path)
            return s
        except OSError:
            if time.monotonic() > end:
                raise
            time.sleep(0.02)


class Qmp:
    def __init__(self, path):
        self.f = wait_for(path).makefile("rw")
        self.f.readline()
        self("qmp_capabilities")

    def __call__(self, name, **given):
        self.f.write(json.dumps({"execute": name, "arguments": given}) + "\n")
        self.f.flush()
        while True:
            line = self.f.readline()
            if not line:
                raise OSError("the program is not there any more")
            got = json.loads(line)
            if "error" in got:
                raise RuntimeError(got["error"])
            if "return" in got:
                return got["return"]


def install(iso, drivers, at):
    os.makedirs(at, exist_ok=True)
    disc = f"{at}/answers"
    shutil.rmtree(disc, ignore_errors=True)
    os.makedirs(f"{disc}/$WinPEDriver$")
    # The installer takes by itself the drivers that it finds in that directory.
    for d in "viostor", "NetKVM", "vioserial", "Balloon":
        must("7z", "e", "-y", f"-o{disc}/$WinPEDriver$/{d}", drivers, f"{d}/2k22/amd64/*")
    # Of this machine alone, that is thrown away: nobody has to know it.
    secret = secrets.token_urlsafe(18) + "aA1!"
    for name, text in (("Autounattend.xml", ANSWERS.replace("SECRET", secret)), ("first.ps1", FIRST), ("answer.ps1", ANSWER)):
        with open(f"{disc}/{name}", "w", newline="") as f:
            f.write(text.replace("\n", "\r\n"))
    must("xorriso", "-as", "mkisofs", "-quiet", "-J", "-r", "-V", "ANSWERS", "-o", f"{at}/answers.iso", disc)
    shutil.rmtree(disc)
    must("qemu-img", "create", "-q", "-f", "qcow2", f"{at}/windows.qcow2", "40G")
    shutil.copy(VARS, f"{at}/windows.vars")
    args = ["qemu-system-x86_64", "-machine", "q35", "-accel", "kvm", "-cpu", HYPER, "-smp", str(os.cpu_count()), "-m", str(MEMORY), "-display", "none", "-vga", "std", "-nic", "none", *flashes(f"{at}/windows.vars"),
            "-drive", f"file={at}/windows.qcow2,format=qcow2,if=none,id=disk0,cache=unsafe,discard=unmap", "-device", "virtio-blk-pci,drive=disk0,bootindex=0",
            "-drive", f"file={iso},format=raw,if=none,id=cd0,media=cdrom,readonly=on", "-device", "ide-cd,drive=cd0,bus=ide.0,bootindex=1",
            "-drive", f"file={at}/answers.iso,format=raw,if=none,id=cd1,media=cdrom,readonly=on", "-device", "ide-cd,drive=cd1,bus=ide.1", "-qmp", f"unix:{at}/qmp,server=on,wait=off"]
    began = time.monotonic()
    p = subprocess.Popen(args)
    try:
        q = Qmp(f"{at}/qmp")
        # "Press any key to boot from CD": it is only there for some seconds.
        for _ in range(45):
            q("send-key", keys=[{"type": "qcode", "data": "ret"}])
            time.sleep(1)
        n = 0
        while p.poll() is None and time.monotonic() - began < 60 * 60:
            time.sleep(30)
            n += 1
            if n % 6 == 0 and p.poll() is None:
                try:
                    q("screendump", filename=f"{at}/screen-{n // 6:02}.ppm")
                    print(f"minute {(time.monotonic() - began) / 60:.0f}: {os.stat(f'{at}/windows.qcow2').st_blocks >> 11} MiB", flush=True)
                except OSError:
                    pass
        if p.poll() is None:
            q("screendump", filename=f"{at}/screen-last.ppm")
            sys.exit("it did not end by itself")
        assert p.returncode == 0, p.returncode
        print(f"installed, and turned off by itself, in {(time.monotonic() - began) / 60:.1f} minutes: {os.stat(f'{at}/windows.qcow2').st_blocks >> 11} MiB")
    finally:
        p.kill()
        p.wait()


def flashes(variables):
    return ["-drive", f"if=pflash,unit=0,format=raw,readonly=on,file={CODE}", "-drive", f"if=pflash,unit=1,format=raw,file={variables}"]


class Port:
    """One serial port, kept whole in a file."""

    def __init__(self, path, out):
        self.s, self.text, self.out = wait_for(path), b"", open(out, "ab")

    def until(self, what, limit, alive):
        end = time.monotonic() + limit
        while True:
            if m := re.search(what, self.text):
                self.text = self.text[m.end():]
                return m
            left = end - time.monotonic()
            if left <= 0 or alive.poll() is not None:
                raise TimeoutError(f"{what!r} did not come in {limit} s; the end of the program: {alive.poll()}; the last: {self.text[-600:]!r}")
            self.s.settimeout(min(left, 1))
            try:
                got = self.s.recv(65536)
            except TimeoutError:
                continue
            self.out.write(got)
            self.out.flush()
            self.text += got
            if not got:
                time.sleep(0.2)


class Windows:
    def __init__(self, program, at, out):
        self.at, self.out = at, out
        for n in ("disk.qcow2", "ems", "said", "qmp"):
            if os.path.exists(f"{at}/{n}"):
                os.remove(f"{at}/{n}")
        must("qemu-img", "create", "-q", "-f", "qcow2", "-b", f"{at}/windows.qcow2", "-F", "qcow2", f"{at}/disk.qcow2")
        shutil.copy(f"{at}/windows.vars", f"{at}/disk.vars")
        args = [program, "-machine", "q35", "-accel", "kvm", "-cpu", HYPER, "-smp", str(CORES), "-m", str(MEMORY), "-nodefaults", "-display", "none", *flashes(f"{at}/disk.vars"),
                "-drive", f"file={at}/disk.qcow2,format=qcow2,if=none,id=disk0,cache=none", "-device", "virtio-blk-pci,drive=disk0",
                "-serial", f"unix:{at}/ems,server=on,wait=off", "-serial", f"unix:{at}/said,server=on,wait=off", "-qmp", f"unix:{at}/qmp,server=on,wait=off"]
        with open(f"{out}/order.txt", "w") as f:
            f.write(" \\\n    ".join(args) + "\n")
        self.began = time.monotonic()
        with open(f"{out}/program.txt", "w") as said:
            self.p = subprocess.Popen(args, stdout=said, stderr=said)
        self.ems, self.port = Port(f"{at}/ems", f"{out}/ems.txt"), Port(f"{at}/said", f"{out}/said.txt")

    def ready(self, since, limit=600):
        self.port.until(rb"== READY", limit, self.p)
        return time.monotonic() - since

    def ask(self, order, limit=120):
        self.port.s.sendall(base64.b64encode(order.encode()) + b"\n")
        return base64.b64decode(self.port.until(rb"== SAID (\S*)\n", limit, self.p)[1]).decode(errors="replace").strip()

    def drift(self):
        """Its clock beside that of this computer, in ms, with the least that the way took of ten times."""
        best = None
        for _ in range(10):
            a = time.time()
            its = int(self.ask("([DateTimeOffset]::UtcNow).ToUnixTimeMilliseconds()"))
            b = time.time()
            if best is None or b - a < best[0]:
                best = b - a, its - (a + b) * 500
        return round(best[1], 1), round(best[0] * 500, 1)

    def spent(self):
        with open(f"/proc/{self.p.pid}/stat") as f:
            after = f.read().rsplit(")", 1)[1].split()
        return (int(after[11]) + int(after[12])) / os.sysconf("SC_CLK_TCK")

    def own(self):
        own = piece = 0
        with open(f"/proc/{self.p.pid}/smaps") as f:
            for l in f:
                if m := re.match(r"([0-9a-f]+)-([0-9a-f]+) ", l):
                    piece = int(m[2], 16) - int(m[1], 16)
                elif l.startswith("Pss:") and piece < 1 << 30:
                    own += int(l.split()[1])
        return own


def start(name, program, at, out, restarts, rest):
    out = f"{out}/{name}"
    os.makedirs(out, exist_ok=True)
    figures = {}
    def say(what, value):
        figures[what] = value
        print(f"{name}: {what}: {value}", flush=True)
        with open(f"{out}/figures.json", "w") as f:
            json.dump(figures, f, indent=1)
    w = Windows(program, at, out)
    try:
        say("seconds from the start of the program until it answers", round(w.ready(w.began), 1))
        for what, order in (("system", "(Get-CimInstance Win32_OperatingSystem).Caption + ' ' + [Environment]::OSVersion.Version"), ("processors that it uses", "[Environment]::ProcessorCount"),
                            ("machine that it sees", "(Get-CimInstance Win32_ComputerSystem).HypervisorPresent"), ("source of its time, Hz", "[Diagnostics.Stopwatch]::Frequency"),
                            ("devices with a problem", "(Get-CimInstance Win32_PnPEntity | ? ConfigManagerErrorCode -ne 0 | % { \"$($_.Name) $($_.DeviceID) $($_.ConfigManagerErrorCode)\" }) -join '; '"),
                            ("stops that it remembers", "@(Get-WinEvent -FilterHashtable @{LogName='System'; Id=1001,41} -ErrorAction SilentlyContinue).Count")):
            say(what, w.ask(order))
        say("console of emergencies", "SAC>" if (w.ems.s.sendall(b"\r"), w.ems.until(rb"SAC>", 60, w.p)) else "")
        wrote = w.ask("$b = New-Object byte[] 104857600; (New-Object Random 7).NextBytes($b); [IO.File]::WriteAllBytes('C:\\trial\\kept', $b); (Get-FileHash C:\\trial\\kept).Hash", 300)
        assert re.fullmatch(r"[0-9A-F]{64}", wrote), wrote
        first = w.drift()
        since = time.monotonic()
        say("its clock beside this one, ms, and half of the way", first)
        times = []
        for n in range(restarts):
            before = time.monotonic()
            w.ask("shutdown /r /t 2")
            times.append(round(w.ready(before), 1))
            kept = w.ask("(Get-FileHash C:\\trial\\kept).Hash", 300)
            assert kept == wrote, f"after restart {n + 1}: {kept}, and {wrote} was written"
        say("seconds of each restart, with the 100 MiB that were written still the same", times)
        time.sleep(min(120, rest))
        before, moment = w.spent(), time.monotonic()
        time.sleep(rest)
        say("processor at rest, thousandths of one", round((w.spent() - before) / (time.monotonic() - moment) * 1000, 1))
        say("memory of its own, KiB", w.own())
        last = w.drift()
        say(f"its clock beside this one after {(time.monotonic() - since) / 60:.0f} minutes, ms, and half of the way", last)
        say("stops that it remembers at the end", w.ask("@(Get-WinEvent -FilterHashtable @{LogName='System'; Id=1001,41} -ErrorAction SilentlyContinue).Count"))
        w.ask("shutdown /s /t 2")
        code = w.p.wait(300)
        say("it was turned off by itself, and the program ended with", code)
        assert code == 0
        print(f"ok: {name}", flush=True)
    except BaseException:
        with open(f"{out}/program.txt") as f:
            print("the program said:", f.read()[-3000:], "\nits end:", w.p.poll())
        with open(f"{out}/ems.txt", "rb") as f:
            print("the last of the first port:", re.sub(rb"\x1b\[[0-9;?]*[A-Za-z]", b" ", f.read())[-3000:].decode(errors="replace"))
        raise
    finally:
        w.p.kill()
        w.p.wait()


def main():
    a = argparse.ArgumentParser()
    way = a.add_subparsers(dest="way", required=True)
    i = way.add_parser("install")
    i.add_argument("iso"), i.add_argument("drivers"), i.add_argument("at")
    s = way.add_parser("start")
    s.add_argument("program", type=lambda t: t.split("=", 1)), s.add_argument("at"), s.add_argument("out")
    s.add_argument("--restarts", type=int, default=3), s.add_argument("--rest", type=int, default=300)
    a = a.parse_args()
    if a.way == "install":
        install(a.iso, a.drivers, a.at)
    else:
        start(*a.program, a.at, a.out, a.restarts, a.rest)


if __name__ == "__main__":
    main()
