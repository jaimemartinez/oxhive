#!/usr/bin/env python3
"""A Windows Server 2022 in our engine. Debian's QEMU installs it, with nobody at the keys, on a VirtIO disk, and turns it off. Then each program starts copies of that disk with the same order, by OVMF and without a
screen: its console of emergencies (EMS) is in the first serial port, and in the second one a small script of ours that carries out what it is told.

    packaging/engine/windows.py install ISO DRIVERS AT          ISO is the evaluation copy that Microsoft gives; DRIVERS, virtio-win.iso
    packaging/engine/windows.py start NAME=PROGRAM AT OUT [--restarts 3] [--rest 300]

Whoever starts it accepts Microsoft's licence for evaluation. It is only for a computer that is thrown away, with KVM, and the disk never leaves it. It needs qemu-utils, ovmf, xorriso, ntfs-3g, fdisk and 7z, and QEMU for `install`."""
import argparse, base64, json, os, re, secrets, shutil, socket, subprocess, sys, threading, time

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
        q("screendump", filename=f"{at}/screen-000.ppm")
        n = 0
        while p.poll() is None and time.monotonic() - began < 60 * 60:
            time.sleep(10)
            n += 1
            if p.poll() is None:
                try:
                    q("screendump", filename=f"{at}/screen-{n:03}.ppm")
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
    looked(at)


def looked(at):
    """That it ended what it had to do at its first start, by what it left in its disk."""
    raw, there = f"{at}/look.raw", f"{at}/look"
    must("qemu-img", "convert", "-O", "raw", f"{at}/windows.qcow2", raw)
    os.makedirs(there, exist_ok=True)
    try:
        part = max(json.loads(must("sfdisk", "-J", raw))["partitiontable"]["partitions"], key=lambda p: p["size"])
        must("mount", "-t", "ntfs-3g", "-o", f"ro,loop,offset={part['start'] * 512},sizelimit={part['size'] * 512}", raw, there)
        try:
            print("in its disk:", sorted(os.listdir(there)))
            for name in "trial/first.log", "Windows/Panther/setuperr.log", "Windows/Panther/UnattendGC/setuperr.log":
                if os.path.exists(f"{there}/{name}"):
                    with open(f"{there}/{name}", "rb") as f:
                        text = f.read()
                    print(f"== {name}:", text.decode("utf-16" if text[:2] in (b"\xff\xfe", b"\xfe\xff") else "utf-8", errors="replace")[-3000:], flush=True)
            assert os.path.exists(f"{there}/trial/answer.ps1"), "its first start did not do what it had to"
        finally:
            must("umount", there)
    finally:
        os.remove(raw)


def flashes(variables):
    return ["-drive", f"if=pflash,unit=0,format=raw,readonly=on,file={CODE}", "-drive", f"if=pflash,unit=1,format=raw,file={variables}"]


class Port:
    """One serial port, read from the beginning whether somebody waits for it or not: a guest that writes where nobody reads stops there. It is kept whole in a file, each line with its second."""

    def __init__(self, path, out, began):
        self.s, self.text, self.bell, self.ended = wait_for(path), b"", threading.Condition(), False
        self.out, self.began, self.line = open(out, "w", encoding="utf-8", newline="\n"), began, b""
        threading.Thread(target=self.listen, daemon=True).start()

    def listen(self):
        while True:
            try:
                got = self.s.recv(65536)
            except OSError:
                got = b""
            with self.bell:
                self.text += got
                *whole, self.line = (self.line + got).split(b"\n")
                for l in whole + ([] if got else [self.line]):
                    plain = re.sub(r"\x1b\[[0-9;?=]*[A-Za-z]", " ", l.decode(errors="replace")).strip()
                    self.out.write(f"{time.monotonic() - self.began:9.3f}  {plain}\n")
                self.out.flush()
                self.ended = not got
                self.bell.notify_all()
            if not got:
                return

    def until(self, what, limit):
        end = time.monotonic() + limit
        with self.bell:
            while True:
                if m := re.search(what, self.text):
                    self.text = self.text[m.end():]
                    return m
                if self.ended or not self.bell.wait(max(0, end - time.monotonic())) and time.monotonic() >= end:
                    raise TimeoutError(f"{what!r} did not come in {limit} s; the last: {self.text[-600:]!r}")


class Windows:
    def __init__(self, program, at, out, screen=False):
        self.at, self.out = at, out
        for n in ("disk.qcow2", "ems", "said", "qmp"):
            if os.path.exists(f"{at}/{n}"):
                os.remove(f"{at}/{n}")
        must("qemu-img", "create", "-q", "-f", "qcow2", "-b", f"{at}/windows.qcow2", "-F", "qcow2", f"{at}/disk.qcow2")
        shutil.copy(f"{at}/windows.vars", f"{at}/disk.vars")
        args = [program, "-machine", "q35", "-accel", "kvm", "-cpu", HYPER, "-smp", str(CORES), "-m", str(MEMORY), "-nodefaults", "-display", "none", *flashes(f"{at}/disk.vars"),
                "-drive", f"file={at}/disk.qcow2,format=qcow2,if=none,id=disk0,cache=none", "-device", "virtio-blk-pci,drive=disk0",
                "-serial", f"unix:{at}/ems,server=on,wait=off", "-serial", f"unix:{at}/said,server=on,wait=off", "-qmp", f"unix:{at}/qmp,server=on,wait=off", *(["-vga", "std"] if screen else [])]
        with open(f"{out}/order.txt", "w") as f:
            f.write(" \\\n    ".join(args) + "\n")
        self.began = time.monotonic()
        with open(f"{out}/program.txt", "w") as said:
            self.p = subprocess.Popen(args, stdout=said, stderr=said)
        if screen:
            threading.Thread(target=self.pictures, daemon=True).start()
        self.ems, self.port = Port(f"{at}/ems", f"{out}/ems.txt", self.began), Port(f"{at}/said", f"{out}/said.txt", self.began)

    def pictures(self):
        """What there is in the screen, each time that it changes, with its second in the name."""
        last = None
        try:
            q = Qmp(f"{self.at}/qmp")
            while self.p.poll() is None:
                q("screendump", filename=f"{self.at}/now.ppm")
                with open(f"{self.at}/now.ppm", "rb") as f:
                    now = f.read()
                if now != last:
                    last = now
                    with open(f"{self.out}/{time.monotonic() - self.began:07.1f}.ppm", "wb") as f:
                        f.write(now)
                time.sleep(1)
        except Exception as e:
            print("no more pictures:", repr(e), flush=True)

    def ready(self, since, limit=1200):
        self.port.until(rb"== READY", limit)
        return time.monotonic() - since

    def ask(self, order, limit=120):
        self.port.s.sendall(base64.b64encode(order.encode()) + b"\n")
        return base64.b64decode(self.port.until(rb"== SAID (\S*)\n", limit)[1]).decode(errors="replace").strip()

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

    def threads(self):
        """What each thread took of the processor, in seconds, and how many times it woke up. The kernel counts it in ns, and not in ticks, that miss who works a little many times."""
        all_ = {}
        for t in os.listdir(f"/proc/{self.p.pid}/task"):
            try:
                with open(f"/proc/{self.p.pid}/task/{t}/schedstat") as a, open(f"/proc/{self.p.pid}/task/{t}/comm") as b:
                    ran, _, times = a.read().split()
                    all_[t] = b.read().strip(), int(ran) / 1e9, int(times)
            except OSError:
                pass
        return all_

    def spent(self):
        return sum(t[1] for t in self.threads().values())

    def own(self):
        own = piece = 0
        with open(f"/proc/{self.p.pid}/smaps") as f:
            for l in f:
                if m := re.match(r"([0-9a-f]+)-([0-9a-f]+) ", l):
                    piece = int(m[2], 16) - int(m[1], 16)
                elif l.startswith("Pss:") and piece < 1 << 30:
                    own += int(l.split()[1])
        return own


EVENTS = "/sys/kernel/tracing/events/kvm"
COUNTED = {"kvm_exit": "exit_reason", "kvm_userspace_exit": "reason", "kvm_pio": "port.hex,rw", "kvm_mmio": "gpa.hex,type", "kvm_msr": "ecx.hex,write", "kvm_hv_hypercall": "code.hex", "kvm_set_irq": "gsi", "kvm_apic_accept_irq": "vec.hex"}


def root(order):
    return subprocess.run((["sudo"] if os.geteuid() else []) + ["sh", "-c", order], capture_output=True, text=True)


def counted(w, seconds):
    """Why the guest came out in some seconds, by kind, and what each thread did. Counting has its price: it is not done while the processor is measured."""
    root(f"[ -d {EVENTS} ] || mount -t tracefs tracefs /sys/kernel/tracing")
    there = [(e, keys) for e, keys in COUNTED.items() if root(f"echo 'hist:keys={keys}:size=4096' > {EVENTS}/{e}/trigger").returncode == 0]
    before = w.threads()
    time.sleep(seconds)
    after, figures = w.threads(), {}
    for e, keys in there:
        text = root(f"cat {EVENTS}/{e}/hist; echo '!hist:keys={keys}:size=4096' > {EVENTS}/{e}/trigger").stdout
        rows = [(int(n), re.sub(r"\s+", " ", k).strip()) for k, n in re.findall(r"^\{ (.*?) \} hitcount:\s+(\d+)", text, re.M)]
        figures[e] = {k: round(n / seconds, 1) for n, k in sorted(rows, reverse=True)[:16]}
    figures["not counted, as this kernel does not say it"] = sorted(set(COUNTED) - {e for e, _ in there})
    figures["threads: ms of processor and times that they woke up, each second"] = [
        (name, round((ran - before.get(t, (0, 0, 0))[1]) * 1000 / seconds, 2), round((times - before.get(t, (0, 0, 0))[2]) / seconds, 1)) for t, (name, ran, times) in after.items()]
    return figures


def start(name, program, at, out, restarts, rest, screen=False):
    out = f"{out}/{name}"
    os.makedirs(out, exist_ok=True)
    figures = {}
    def say(what, value):
        figures[what] = value
        print(f"{name}: {what}: {value}", flush=True)
        with open(f"{out}/figures.json", "w") as f:
            json.dump(figures, f, indent=1)
    w = Windows(program, at, out, screen)
    try:
        say("seconds from the start of the program until it answers", round(w.ready(w.began), 1))
        for what, order in (("system", "(Get-CimInstance Win32_OperatingSystem).Caption + ' ' + [Environment]::OSVersion.Version"), ("processors that it uses", "[Environment]::ProcessorCount"),
                            ("machine that it sees", "(Get-CimInstance Win32_ComputerSystem).HypervisorPresent"), ("source of its time, Hz", "[Diagnostics.Stopwatch]::Frequency"),
                            ("devices with a problem", "(Get-CimInstance Win32_PnPEntity | ? ConfigManagerErrorCode -ne 0 | % { \"$($_.Name) $($_.DeviceID) $($_.ConfigManagerErrorCode)\" }) -join '; '"),
                            ("stops that it remembers", "@(Get-WinEvent -FilterHashtable @{LogName='System'; Id=1001,41} -ErrorAction SilentlyContinue).Count")):
            say(what, w.ask(order))
        say("console of emergencies", "SAC>" if (w.ems.s.sendall(b"\r"), w.ems.until(rb"SAC>", 60)) else "")
        wrote = w.ask("$b = New-Object byte[] 104857600; (New-Object Random 7).NextBytes($b); [IO.File]::WriteAllBytes('C:\\trial\\kept', $b); (Get-FileHash C:\\trial\\kept).Hash", 300)
        assert re.fullmatch(r"[0-9A-F]{64}", wrote), wrote
        times = []
        for n in range(restarts):
            before = time.monotonic()
            w.ask("shutdown /r /t 2")
            times.append(round(w.ready(before), 1))
            kept = w.ask("(Get-FileHash C:\\trial\\kept).Hash", 300)
            assert kept == wrote, f"after restart {n + 1}: {kept}, and {wrote} was written"
        say("seconds of each restart, with the 100 MiB that were written still the same", times)
        time.sleep(min(120, rest))
        # After the last start: at each one it reads the clock of the board again, that has only seconds.
        first, clock = w.drift(), {}
        say("its clock beside this one, ms, and half of the way", first)
        before, moment = w.spent(), time.monotonic()
        while (left := rest - (time.monotonic() - moment)) > 0:
            time.sleep(min(600, left))
            its = w.drift()
            clock[f"{(time.monotonic() - moment) / 60:.0f} min"] = round(its[0] - first[0], 1), its[1]
            say("how far its clock went from this one since then, ms, and half of the way", clock)
        say("processor at rest, thousandths of one", round((w.spent() - before) / (time.monotonic() - moment) * 1000, 1))
        say("memory of its own, KiB", w.own())
        for what, value in counted(w, 60).items():
            say(f"each second at rest, {what}", value)
        say("stops that it remembers at the end", w.ask("@(Get-WinEvent -FilterHashtable @{LogName='System'; Id=1001,41} -ErrorAction SilentlyContinue).Count"))
        w.ask("shutdown /s /t 2")
        code = w.p.wait(300)
        say("it was turned off by itself, and the program ended with", code)
        assert code == 0
        print(f"ok: {name}", flush=True)
    except BaseException:
        with open(f"{out}/program.txt") as f:
            print("the program said:", f.read()[-3000:], "\nits end:", w.p.poll())
        with open(f"{out}/ems.txt", encoding="utf-8") as f:
            print("the last of the first port:", f.read()[-4000:])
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
    s.add_argument("--restarts", type=int, default=3), s.add_argument("--rest", type=int, default=300), s.add_argument("--screen", action="store_true")
    a = a.parse_args()
    if a.way == "install":
        install(a.iso, a.drivers, a.at)
    else:
        start(*a.program, a.at, a.out, a.restarts, a.rest, a.screen)


if __name__ == "__main__":
    main()
